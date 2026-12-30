//! Headless network test harness.
//!
//! A real server app and N headless client apps (the production wiring from
//! `citronad-server` / `citronad-client`, no window) exchange real UDP over
//! loopback, optionally through Lightyear's receive-side link conditioner for
//! latency, jitter and loss. Scripted key presses go through the real keyboard
//! system; traces on both sides record what each simulation executed per tick.
//!
//! Everything runs on one thread, stepping all apps every ~1 ms of wall time,
//! so a scenario costs its simulated duration in real time. The conditioner
//! uses unseeded randomness: assert invariants, not exact numbers.

#![allow(clippy::unwrap_used, clippy::expect_used)] // dev harness: fail fast on bad input

pub mod analysis;
pub mod client;
pub mod humans;
pub mod proxy;
pub mod server;

use std::net::{SocketAddr, UdpSocket};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use glam::Vec2;
use lightyear::link::LinkConditioner;
use lightyear::prelude::*;

pub use client::{LEFT, RIGHT, TestClient};
pub use proxy::{OneWayLink, ProxyConfig, UdpProxy};
pub use server::TestServer;

/// Network tests share the CPU clock; run them one at a time so timing
/// measurements aren't distorted by sibling tests.
pub fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Round-trip impairment, applied symmetrically: each direction gets half the
/// RTT, `jitter_ms` of uniform ± variation and `loss` drop probability.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Impairment {
    pub rtt_ms: u64,
    pub jitter_ms: u64,
    pub loss: f32,
}

impl Impairment {
    pub const NONE: Self = Self::new(0, 0, 0.0);

    pub const fn new(rtt_ms: u64, jitter_ms: u64, loss: f32) -> Self {
        Self {
            rtt_ms,
            jitter_ms,
            loss,
        }
    }

    fn is_none(&self) -> bool {
        *self == Self::NONE
    }

    fn one_way(&self) -> LinkConditionerConfig {
        LinkConditionerConfig {
            incoming_latency: Duration::from_millis(self.rtt_ms / 2),
            incoming_jitter: Duration::from_millis(self.jitter_ms),
            good_loss: self.loss,
            bad_loss: self.loss,
            good_to_bad: 0.0,
            bad_to_good: 1.0,
        }
    }
}

impl std::fmt::Display for Impairment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "rtt {} ms, jitter ±{} ms, loss {:.0}%",
            self.rtt_ms,
            self.jitter_ms,
            self.loss * 100.0
        )
    }
}

/// Condition everything this app receives on any link (client link, or each
/// server-side client link as it appears).
pub(crate) fn install_conditioner(app: &mut App, impairment: Impairment) {
    if impairment.is_none() {
        return;
    }
    let config = impairment.one_way();
    app.add_observer(move |trigger: On<Add<Link>>, mut links: Query<&mut Link>| {
        if let Ok(mut link) = links.get_mut(trigger.entity) {
            link.recv.conditioner = Some(LinkConditioner::new(config.clone()));
        }
    });
}

/// A currently free loopback UDP port.
pub fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .expect("a free loopback port")
        .port()
}

/// One server plus its clients, advanced together.
pub struct Net {
    pub server: TestServer,
    pub clients: Vec<TestClient>,
    proxies: Vec<UdpProxy>,
    port: u16,
    /// WebTransport port and certificate digest, when the server has one.
    web: Option<(u16, String)>,
    impairment: Impairment,
    last_step: Instant,
    /// The production server wakes once per tick (`run_per_tick`), so it
    /// polls inbound packets less often than the clients' 1 ms frames. The
    /// default is one tick, like the shipped loop. Zero updates the server on
    /// every frame, the gentler case for latency checks (commands are read
    /// sooner); `NETTEST_SERVER_WAIT_US` overrides the wait.
    server_wait: Duration,
    last_server_update: Instant,
    /// Target deadlines for frame-paced mode (when any client has an explicit
    /// render FPS). Unused by the legacy 1 ms stepping path.
    next_server_update: Instant,
    server_manual_tick: Option<Duration>,
    client_periods: Vec<Option<Duration>>,
    next_client_updates: Vec<Instant>,
}

/// `NETTEST_SERVER_WAIT_US`: the server loop's wait between updates, in
/// microseconds (default: one tick at `hz`, as the shipped server; 0 updates
/// on every harness frame).
fn server_wait_from_env(hz: f64) -> Duration {
    std::env::var("NETTEST_SERVER_WAIT_US")
        .ok()
        .and_then(|raw| raw.trim().parse().ok())
        .map_or(Duration::from_secs_f64(1.0 / hz), Duration::from_micros)
}

impl Net {
    /// Server only; add clients with [`Net::add_client`].
    pub fn new(impairment: Impairment) -> Self {
        let port = free_port();
        Self::around(TestServer::new(port, impairment), port, impairment)
    }

    /// Like [`Net::new`], the whole session at `hz` ticks per second.
    pub fn at_rate(hz: f64) -> Self {
        let port = free_port();
        let mut net = Self::around(
            TestServer::at_rate(port, hz, Impairment::NONE),
            port,
            Impairment::NONE,
        );
        net.server_wait = server_wait_from_env(hz);
        net
    }

    /// Spawn a client running at `hz` ticks per second; returns its index.
    pub fn add_client_at_rate(&mut self, hz: f64) -> usize {
        let mut client = TestClient::at_rate(hz, self.impairment);
        client.connect_as(self.port, "Player");
        self.push_client(client, None)
    }

    /// Like [`Net::new`], with the server playing matches by `rules`.
    pub fn with_rules(rules: shared::MatchRules) -> Self {
        let port = free_port();
        Self::around(
            TestServer::with_rules(port, rules, Impairment::NONE),
            port,
            Impairment::NONE,
        )
    }

    /// Like [`Net::new`], with the server playing the room in `config`.
    pub fn in_room(config: &str) -> Self {
        Self::in_room_over(config, Impairment::NONE)
    }

    /// Like [`Net::in_room`], with the room's config file on disk, beside which
    /// its script is looked up.
    pub fn in_room_file(path: &std::path::Path) -> Self {
        Self::in_room_file_over(path, Impairment::NONE)
    }

    /// A scripted room on disk over an impaired network.
    pub fn in_room_file_over(path: &std::path::Path, impairment: Impairment) -> Self {
        let port = free_port();
        let server = TestServer::in_room_file(port, path, impairment);
        Self::around(server, port, impairment)
    }

    /// [`Net::in_room`] over an impaired network.
    pub fn in_room_over(config: &str, impairment: Impairment) -> Self {
        let port = free_port();
        Self::around(
            TestServer::in_room(port, config, impairment),
            port,
            impairment,
        )
    }

    fn around(server: TestServer, port: u16, impairment: Impairment) -> Self {
        let now = Instant::now();
        Self {
            server,
            clients: Vec::new(),
            proxies: Vec::new(),
            port,
            web: None,
            impairment,
            last_step: now,
            server_wait: server_wait_from_env(shared::TICK_HZ),
            last_server_update: now,
            next_server_update: now,
            server_manual_tick: None,
            client_periods: Vec::new(),
            next_client_updates: Vec::new(),
        }
    }

    fn push_client(&mut self, client: TestClient, period: Option<Duration>) -> usize {
        self.clients.push(client);
        self.client_periods.push(period);
        self.next_client_updates.push(Instant::now());
        self.clients.len() - 1
    }

    /// Like [`Net::with_rules`], in a room tuned by `tuning`.
    pub fn with_tuning(
        rules: shared::MatchRules,
        tuning: citronad_server::tuning::MatchTuning,
    ) -> Self {
        let port = free_port();
        Self::around(
            TestServer::with_tuning(port, rules, tuning, Impairment::NONE),
            port,
            Impairment::NONE,
        )
    }

    /// Like [`Net::new`], with a WebTransport listener beside the UDP one.
    pub fn new_with_web(impairment: Impairment) -> Self {
        let port = free_port();
        let web_port = free_port();
        let endpoint = citronad_server::web::WebEndpoint::self_signed(web_port)
            .expect("self-signed certificate");
        let cert_hash = endpoint.cert_hash.clone().expect("self-signed digest");
        let mut net = Self::around(
            TestServer::with_web(port, endpoint, impairment),
            port,
            impairment,
        );
        net.web = Some((web_port, cert_hash));
        net
    }

    /// Spawn a client that joins over WebTransport (needs [`Net::new_with_web`]).
    pub fn add_web_client(&mut self, name: &'static str) -> usize {
        let (web_port, cert_hash) = self
            .web
            .clone()
            .expect("server has a WebTransport listener");
        let mut client = TestClient::new(self.impairment);
        client.connect_web_as(web_port, &cert_hash, name);
        self.push_client(client, None)
    }

    /// Spawn a client app and start connecting; returns its index.
    pub fn add_client(&mut self) -> usize {
        self.add_client_with("Player", |_| {})
    }

    /// Spawn a client asking for `name`, after `configure` has adjusted it
    /// (e.g. a different protocol version); returns its index.
    pub fn add_client_with(
        &mut self,
        name: &'static str,
        configure: impl FnOnce(&mut TestClient),
    ) -> usize {
        let mut client = TestClient::new(self.impairment);
        configure(&mut client);
        client.connect_as(self.port, name);
        self.push_client(client, None)
    }

    /// Spawn a client behind the client-side simulation (`CITRONAD_SIM_*`).
    pub fn add_simulated_client(&mut self, sim: citronad_client_session::sim::NetSim) -> usize {
        let mut client = TestClient::with_sim(self.impairment, sim);
        client.connect(self.port);
        self.push_client(client, None)
    }

    /// Spawn a client connected through a deterministic real-time UDP delay
    /// proxy, optionally paced at a target wall-clock render `fps`. Requires a
    /// server created with `Impairment::NONE` so Lightyear's conditioner does
    /// not double-impair the link.
    pub fn add_proxied_client(
        &mut self,
        name: &'static str,
        proxy: ProxyConfig,
        seed: u64,
        fps: Option<f64>,
    ) -> usize {
        assert!(
            self.impairment.is_none(),
            "proxied clients require Net::new(Impairment::NONE)"
        );
        let server_addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let udp_proxy = UdpProxy::start(server_addr, proxy, seed);
        let mut client = TestClient::new(Impairment::NONE);
        client.connect_as(udp_proxy.client_port(), name);
        self.proxies.push(udp_proxy);
        self.push_client(client, fps.map(|hz| Duration::from_secs_f64(1.0 / hz)))
    }

    /// Advance apps one step: when any client has an explicit render FPS,
    /// wakes at the next exact server (120 Hz, 1 tick/frame) or client frame
    /// deadline; otherwise steps every app on the legacy ~1 ms grid.
    pub fn step(&mut self) {
        if self.client_periods.iter().any(Option::is_some) {
            self.step_paced();
            return;
        }
        while self.last_step.elapsed() < Duration::from_millis(1) {
            std::thread::yield_now();
        }
        self.last_step = Instant::now();
        if self.last_server_update.elapsed() >= self.server_wait {
            self.last_server_update = Instant::now();
            self.server.app.update();
        }
        for client in &mut self.clients {
            client.update();
        }
    }

    fn step_paced(&mut self) {
        const MAX_CATCH_UP: u32 = 4;

        let mut earliest = self.next_server_update;
        for (next, period) in self.next_client_updates.iter().zip(&self.client_periods) {
            if period.is_some() && *next < earliest {
                earliest = *next;
            }
        }
        while Instant::now() < earliest {
            std::thread::yield_now();
        }

        let now = Instant::now();
        if now >= self.next_server_update {
            // Match production `run_per_tick`: feed one fixed tick per server
            // frame so scheduler jitter never turns a frame into 0 or 2 ticks.
            let tick = self.server.app.world().resource::<Time<Fixed>>().timestep();
            if self.server_manual_tick != Some(tick) {
                self.server
                    .app
                    .insert_resource(TimeUpdateStrategy::ManualDuration(tick));
                self.server_manual_tick = Some(tick);
            }
            self.server.app.update();
            self.next_server_update += self.server_wait;
            if now.saturating_duration_since(self.next_server_update)
                > self.server_wait * MAX_CATCH_UP
            {
                self.next_server_update = now + self.server_wait;
            }
        }

        for i in 0..self.clients.len() {
            let Some(period) = self.client_periods[i] else {
                self.clients[i].update();
                continue;
            };
            let now = Instant::now();
            if now >= self.next_client_updates[i] {
                self.clients[i].update();
                self.next_client_updates[i] += period;
                if now.saturating_duration_since(self.next_client_updates[i])
                    > period * MAX_CATCH_UP
                {
                    self.next_client_updates[i] = now + period;
                }
            }
        }
    }

    /// Step until `done` or `timeout`; returns whether `done` became true.
    pub fn run_until(&mut self, timeout: Duration, mut done: impl FnMut(&mut Net) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            self.step();
            if done(self) {
                return true;
            }
        }
        false
    }

    /// Step until the server has simulated `ticks` more ticks.
    pub fn run_server_ticks(&mut self, ticks: u32) {
        let target = self.server.tick() + ticks;
        let budget = Duration::from_secs_f64(f64::from(ticks) / shared::TICK_HZ + 10.0);
        assert!(
            self.run_until(budget, |net| net.server.tick() >= target),
            "server did not reach tick {target}"
        );
    }

    /// Connect every client, put each rider on its own lane heading +x from
    /// the arena's lower left, and wait until the initial corrections settle.
    /// Returns each client's player id.
    pub fn join_and_settle(&mut self) -> Vec<String> {
        let ready = self.run_until(Duration::from_secs(15), |net| {
            net.clients
                .iter_mut()
                .all(|c| c.is_playing() && c.player_id().is_some() && c.rider_alive())
        });
        assert!(ready, "clients did not reach Playing in time");
        let ids: Vec<String> = self
            .clients
            .iter_mut()
            .map(|c| c.player_id().expect("player id"))
            .collect();
        for (lane, id) in ids.iter().enumerate() {
            self.server.place_rider(id, lane_start(lane), Vec2::X);
        }
        // Let replication deliver the pose and any rollback finish.
        self.run_server_ticks(180);
        ids
    }
}

/// The start of rider `lane`, heading +x: near the default arena's lower
/// left, the lanes 250 units apart.
pub fn lane_start(lane: usize) -> Vec2 {
    Vec2::new(
        -shared::ARENA_WIDTH * 0.5 + 100.0,
        -shared::ARENA_HEIGHT * 0.5 + 100.0 + 250.0 * lane as f32,
    )
}

/// Alternating left/right presses `spacing` ticks apart starting at
/// `first_tick` on the client timeline: a staircase that stays inside the
/// arena for dozens of turns when started heading +x from the lower left.
pub fn staircase(client: &mut TestClient, first_tick: u32, turns: usize, spacing: u32) {
    for i in 0..turns {
        let key = if i % 2 == 0 { LEFT } else { RIGHT };
        client.schedule(first_tick + spacing * i as u32, key);
    }
}

impl Net {
    /// UDP port the server listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Delay everything the server receives from clients by `extra` on top of
    /// the configured impairment (queued packets keep their delivery times).
    /// Needs a conditioned network, i.e. an impairment other than `NONE`.
    pub fn set_uplink_latency(&mut self, extra: Duration) {
        let base = self.impairment.one_way();
        let config = LinkConditionerConfig {
            incoming_latency: base.incoming_latency + extra,
            ..base
        };
        let world = self.server.app.world_mut();
        let mut links = world.query_filtered::<&mut Link, With<LinkOf>>();
        for mut link in links.iter_mut(world) {
            let mut next = LinkConditioner::new(config.clone());
            if let Some(old) = link.recv.conditioner.take() {
                next.time_queue = old.time_queue;
            }
            link.recv.conditioner = Some(next);
        }
    }
}
