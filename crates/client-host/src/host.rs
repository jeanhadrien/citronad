//! The server the player hosts from the menu ("Host a server"). Desktop only:
//! the server runs on its own thread (`server::embedded`) and listens on all
//! interfaces, on the first free port of the local-scan range, so it also
//! shows up in the local server list and friends on the LAN can join. It
//! stops with the button or when the client exits. In the browser the module
//! compiles to an empty state and the menu hides the buttons.

// The server is native-only, so on wasm the bookkeeping is unused.
#![cfg_attr(target_family = "wasm", allow(dead_code))]

pub use crate::draft::MatchDraft;
use bevy::prelude::*;
use client_core::platform::LOCAL_PORTS;
pub use client_core::play::{HostAction, HostCommand, HostPanel, HostView};
use client_core::replays::ReplayStore;
use client_core::settings::PlayerName;
use client_session::connection::{ConnectionPhase, Session};
use server::embedded::{HostStatus, TuningState};
use tracing::{info, warn};

/// The hosted server, if any, and what the menu knows about it.
#[derive(Resource, Default)]
pub struct HostState {
    view: HostView,
    /// The player dialed their own server from the menu.
    joined: bool,
    /// Stop pressed while joined: stop once the session is offline.
    stop_when_offline: bool,
    /// The preset or custom TOML the hosted room plays, kept for a restart.
    #[cfg(not(target_family = "wasm"))]
    room: Option<String>,
    /// The [`MatchDraft`] was filled from this server's applied values.
    #[cfg(not(target_family = "wasm"))]
    seeded: bool,
    #[cfg(not(target_family = "wasm"))]
    handle: Option<server::embedded::HostHandle>,
    /// A restart at another tick rate in progress ([`HostState::restart`]).
    #[cfg(not(target_family = "wasm"))]
    restart: Option<Restart>,
}

/// "Restart room": the hosted server is stopped, the client switches its tick
/// rate, a new server starts at it with the old one's values, and the client
/// joins it again.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug)]
struct Restart {
    /// The rate the room restarts at.
    hz: f64,
    carry: server::embedded::Carry,
    phase: RestartPhase,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestartPhase {
    /// Leaving the session and waiting for the server thread to end.
    Stopping,
    /// The new server is starting; join it once it listens.
    Starting,
}

impl HostState {
    pub fn view(&self) -> &HostView {
        &self.view
    }

    /// Note that the player joined their own server (see [`HostState::stop`]).
    pub fn joined_own(&mut self) {
        self.joined = true;
    }
}

#[cfg(not(target_family = "wasm"))]
impl HostState {
    /// Start hosting at `hz` ticks per second (the client's own rate: the
    /// hello must match): bots on, all interfaces, first free local-scan port.
    pub fn start(&mut self, hz: f64, room: Option<String>, store: Option<ReplayStore>) {
        if self.handle.is_none() {
            self.room = room;
        }
        self.spawn(hz, None, store);
    }

    fn spawn(
        &mut self,
        hz: f64,
        carry: Option<server::embedded::Carry>,
        store: Option<ReplayStore>,
    ) {
        if self.handle.is_some() {
            return;
        }
        self.view = HostView::Starting;
        self.stop_when_offline = false;
        let replay_sink = store.map(|store| {
            server::embedded::LocalReplaySink(std::sync::Arc::new(move |bytes| {
                store.save(bytes);
            }))
        });
        self.handle = Some(server::embedded::spawn(server::embedded::HostConfig {
            transport: server::embedded::Transport::udp_any(LOCAL_PORTS),
            mode: match &self.room {
                Some(room) => server::embedded::HostMode::Preset {
                    bots: true,
                    room: room.clone(),
                },
                None => server::embedded::HostMode::Play { bots: true },
            },
            tick_hz: Some(hz),
            carry,
            replay_sink,
        }));
    }

    /// Restart the hosted room at `hz`, keeping its values (the pending match
    /// tuning, else what plays, and the roster that plays; the net timing is
    /// kept in seconds, not ticks). The client leaves the room, switches its
    /// tick rate once the server is gone, and joins the new one. False when
    /// no match is hosted, or a restart is already under way.
    pub fn restart(&mut self, hz: f64, current_hz: f64, session: &mut Session) -> bool {
        if self.restart.is_some() {
            return false;
        }
        // Connected to another server: the client cannot change its rate.
        if !self.joined && session.phase() != ConnectionPhase::Offline {
            return false;
        }
        let Some(state) = self.tuning() else {
            return false;
        };
        let mut tuning = state.pending.unwrap_or(state.applied);
        // The turn timing is ticks: the same seconds at the new rate.
        let scale = |ticks: u32| (f64::from(ticks) * hz / current_hz).round() as u32;
        tuning.net.late_window_ticks = scale(tuning.net.late_window_ticks);
        tuning.net.resend_ticks = scale(tuning.net.resend_ticks);
        let roster = state.pending_roster.unwrap_or(state.roster);
        self.restart = Some(Restart {
            hz,
            carry: server::embedded::Carry {
                tuning,
                roster: (!roster.is_empty()).then_some(roster),
            },
            phase: RestartPhase::Stopping,
        });
        self.stop(session);
        true
    }

    /// Whether a restart is under way (the Session tab says so).
    pub fn restarting(&self) -> bool {
        self.restart.is_some()
    }

    /// What the hosted match plays, waits for and says (a snapshot); `None`
    /// without a hosted match (not hosting, still starting, or a tutorial).
    pub fn tuning(&self) -> Option<TuningState> {
        self.handle.as_ref().and_then(|h| h.tuning())
    }

    /// Ask the hosted match for the draft's values at its next break. Never
    /// refuses a value; false when no match is hosted.
    pub fn propose(&self, draft: &MatchDraft) -> bool {
        let Some(handle) = &self.handle else {
            return false;
        };
        handle.propose(draft.to_tuning());
        true
    }

    /// Ask the hosted match for the roster `text` (TOML) at its next break.
    /// Never refuses; false when no match is hosted.
    pub fn propose_roster(&self, text: String) -> bool {
        let Some(handle) = &self.handle else {
            return false;
        };
        handle.propose_roster(text);
        true
    }

    /// Stop hosting. A player on their own server leaves it first, so the
    /// server gets the leave; one on another server stays connected.
    pub fn stop(&mut self, session: &mut Session) {
        if self.joined && session.phase() != ConnectionPhase::Offline {
            if session.phase() != ConnectionPhase::Disconnecting {
                session.disconnect("Disconnected from server.");
            }
            self.stop_when_offline = true;
        } else if let Some(handle) = &self.handle {
            handle.stop();
            self.view = HostView::Stopping;
        }
    }
}

#[cfg(target_family = "wasm")]
impl HostState {
    pub fn start(&mut self, _hz: f64, _room: Option<String>) {}

    pub fn stop(&mut self, _session: &mut Session) {}

    pub fn restart(&mut self, _hz: f64, _current_hz: f64, _session: &mut Session) -> bool {
        false
    }

    pub fn restarting(&self) -> bool {
        false
    }
}

/// Registers the state everywhere, and the systems that follow the thread on
/// the desktop.
pub fn add_host(app: &mut App) {
    app.init_resource::<HostState>();
    app.init_resource::<HostView>();
    app.add_message::<HostCommand>();
    #[cfg(not(target_family = "wasm"))]
    {
        app.register_type::<MatchDraft>();
        app.init_resource::<MatchDraft>();
        app.init_resource::<crate::draft::RoomView>();
        app.add_message::<ApplyMatchDraft>();
        app.add_systems(
            PreUpdate,
            (
                poll_host,
                drive_restart,
                rejoin_restarted,
                sync_host_view,
                seed_draft,
            )
                .chain(),
        );
        app.add_systems(Update, (apply_draft, crate::draft::read_room));
        app.add_systems(
            PostUpdate,
            (handle_host_commands, sync_host_view)
                .chain()
                .before(client_session::connection::sync_session_snapshot),
        );
        app.add_systems(Last, stop_host_on_exit);
    }
}

/// Apply menu-issued [`HostCommand`]s to [`HostState`].
#[cfg(not(target_family = "wasm"))]
fn handle_host_commands(
    mut commands: MessageReader<HostCommand>,
    mut host: ResMut<HostState>,
    mut session: ResMut<Session>,
    store: Option<Res<ReplayStore>>,
) {
    for cmd in commands.read() {
        match cmd {
            HostCommand::Start { hz, room } => {
                host.start(*hz, room.clone(), store.as_deref().cloned());
            }
            HostCommand::Stop => host.stop(&mut session),
            HostCommand::JoinedOwn => host.joined_own(),
        }
    }
}

/// Mirror `HostState::view` into the read-only [`HostView`] resource.
#[cfg(not(target_family = "wasm"))]
fn sync_host_view(host: Res<HostState>, mut view: ResMut<HostView>) {
    if *view != host.view {
        *view = host.view.clone();
    }
}

/// Send the [`MatchDraft`] to the hosted match ("Apply at next break"). The
/// workbench's Match tab writes it; `apply_draft` carries it out.
#[cfg(not(target_family = "wasm"))]
#[derive(Message, Clone, Copy, Debug)]
pub struct ApplyMatchDraft;

/// Hand the draft to the hosted server as a proposal.
#[cfg(not(target_family = "wasm"))]
fn apply_draft(
    mut asked: MessageReader<ApplyMatchDraft>,
    draft: Res<MatchDraft>,
    host: Res<HostState>,
) {
    if asked.read().count() == 0 {
        return;
    }
    if host.propose(&draft) {
        info!("Match draft proposed: it lands at the next break");
    } else {
        warn!("Match draft not proposed: no hosted match");
    }
}

/// Fill the draft from what a freshly hosted server plays, once, so editing
/// starts from the room's own values (the config's rules and fog included).
#[cfg(not(target_family = "wasm"))]
fn seed_draft(mut host: ResMut<HostState>, mut draft: ResMut<MatchDraft>) {
    let host = host.bypass_change_detection();
    if host.handle.is_none() {
        host.seeded = false;
        return;
    }
    if host.seeded {
        return;
    }
    if let Some(state) = host.tuning() {
        host.seeded = true;
        *draft = MatchDraft::from_tuning(&state.applied);
    }
}

/// Follow the server thread's status, and carry out a stop that waited for
/// the session to end.
#[cfg(not(target_family = "wasm"))]
fn poll_host(mut host: ResMut<HostState>, session: Res<Session>) {
    let host = host.bypass_change_detection();
    if session.phase() == ConnectionPhase::Offline {
        host.joined = false;
        if host.stop_when_offline {
            host.stop_when_offline = false;
            if let Some(handle) = &host.handle {
                handle.stop();
            }
        }
    }
    // No server: a pending stop has nothing to stop and must not hit the next one.
    let Some(handle) = &host.handle else {
        host.stop_when_offline = false;
        return;
    };
    // Finished first, status second: a thread writes its final status before
    // it ends, so a finished thread's status is final.
    let finished = handle.is_finished();
    let view = resolve_view(handle.status(), finished);
    // A finished thread is joined at once; the view keeps the failure.
    if finished {
        host.handle = None;
    }
    host.view = view;
}

/// The old server is gone: switch the client's tick rate, start the new
/// server at it with the carried values. A server that failed to stop cleanly
/// ends the restart (the failure stays on the menu).
#[cfg(not(target_family = "wasm"))]
fn drive_restart(world: &mut World) {
    let offline = world.resource::<Session>().phase() == ConnectionPhase::Offline;
    let go = {
        let host = world.resource::<HostState>();
        match &host.restart {
            Some(r) if offline && r.phase == RestartPhase::Stopping && host.handle.is_none() => {
                Some((
                    r.hz,
                    r.carry.clone(),
                    matches!(host.view, HostView::Failed(_)),
                ))
            }
            _ => None,
        }
    };
    let Some((hz, carry, failed)) = go else {
        return;
    };
    if failed {
        warn!("Room restart cancelled: the old server failed");
        world.resource_mut::<HostState>().restart = None;
        return;
    }
    let rate = client_session::set_tick_rate(world, hz);
    let store = world.get_resource::<ReplayStore>().cloned();
    let mut host = world.resource_mut::<HostState>();
    host.spawn(rate.hz(), Some(carry), store);
    if let Some(r) = host.restart.as_mut() {
        r.phase = RestartPhase::Starting;
    }
    info!(hz = rate.hz(), "Room restarting");
}

/// The new server listens: join it, like "Join my server".
#[cfg(not(target_family = "wasm"))]
fn rejoin_restarted(
    mut host: ResMut<HostState>,
    mut session: ResMut<Session>,
    name: Res<PlayerName>,
    time: Res<Time<Real>>,
    mut commands: Commands,
) {
    let host = host.bypass_change_detection();
    if !matches!(&host.restart, Some(r) if r.phase == RestartPhase::Starting) {
        return;
    }
    match host.view.clone() {
        HostView::Running { port } => {
            host.restart = None;
            if session.phase() == ConnectionPhase::Offline {
                host.joined_own();
                let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
                session.connect(
                    addr,
                    &shared::protocol::sanitize_name(&name.0),
                    time.elapsed_secs_f64(),
                    &mut commands,
                );
            }
        }
        HostView::Failed(reason) => {
            warn!(%reason, "Room restart failed: the new server did not start");
            host.restart = None;
        }
        _ => {}
    }
}

/// The view for a thread status. A finished thread never shows a live status.
#[cfg(not(target_family = "wasm"))]
fn resolve_view(status: HostStatus, finished: bool) -> HostView {
    match status {
        HostStatus::Failed(reason) => HostView::Failed(reason),
        HostStatus::Stopped => HostView::Stopped,
        _ if finished => HostView::Stopped,
        HostStatus::Starting => HostView::Starting,
        HostStatus::Running { port } => HostView::Running { port },
        HostStatus::Stopping => HostView::Stopping,
    }
}

/// The client is quitting (its session is already over): stop the server and
/// wait for its thread, so the port is free and nothing outlives the process.
#[cfg(not(target_family = "wasm"))]
fn stop_host_on_exit(mut exits: MessageReader<AppExit>, mut host: ResMut<HostState>) {
    if exits.read().count() > 0 {
        // Dropping the handle stops the server and joins its thread.
        host.handle = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn finished_thread_never_shows_live_view() {
        let live = [
            HostStatus::Starting,
            HostStatus::Running { port: 5000 },
            HostStatus::Stopping,
        ];
        for status in live {
            assert_eq!(resolve_view(status, true), HostView::Stopped);
        }
        assert_eq!(
            resolve_view(HostStatus::Running { port: 5000 }, false),
            HostView::Running { port: 5000 }
        );
        assert_eq!(
            resolve_view(HostStatus::Failed("x".into()), true),
            HostView::Failed("x".into())
        );
    }

    /// A hosted match fills the draft from its applied values once, and a
    /// sent draft is the server's pending proposal, nonsense included.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_hosted_match_seeds_the_draft_and_takes_its_proposal() {
        use server::embedded::{HostConfig, HostMode, Transport, spawn};
        use std::time::{Duration, Instant};

        let port = std::net::UdpSocket::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let handle = spawn(HostConfig {
            transport: Transport::udp_loopback([port]),
            mode: HostMode::Play { bots: false },
            tick_hz: None,
            carry: None,
            replay_sink: None,
        });
        let end = Instant::now() + Duration::from_secs(15);
        while handle.tuning().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let applied = handle.tuning().expect("the match server is built").applied;

        let mut app = App::new();
        app.add_message::<ApplyMatchDraft>();
        app.insert_resource(HostState {
            handle: Some(handle),
            ..default()
        });
        app.insert_resource(MatchDraft::from_tuning(
            &server::embedded::MatchTuning::default(),
        ));
        app.add_systems(Update, (seed_draft, apply_draft).chain());
        app.update();
        assert_eq!(
            *app.world().resource::<MatchDraft>(),
            MatchDraft::from_tuning(&applied),
            "seeded from the server"
        );

        // Nonsense goes through; seeding happened once and does not undo it.
        app.world_mut()
            .resource_mut::<MatchDraft>()
            .physics
            .rubber_approach_per_sec = 0.0;
        app.world_mut().write_message(ApplyMatchDraft);
        app.update();
        let state = app.world().resource::<HostState>().tuning().unwrap();
        assert_eq!(state.pending.unwrap().physics.rubber_approach_per_sec, 0.0);
        assert_eq!(state.applied, applied, "nothing lands outside a break");
        assert_eq!(
            app.world()
                .resource::<MatchDraft>()
                .physics
                .rubber_approach_per_sec,
            0.0
        );
    }

    #[test]
    fn buttons_follow_the_host_status() {
        let stopped = HostView::Stopped.panel();
        assert_eq!(stopped.action, Some(HostAction::Start));
        assert_eq!(stopped.join_port, None);

        for busy in [HostView::Starting, HostView::Stopping] {
            let panel = busy.panel();
            assert_eq!((panel.action, panel.join_port), (None, None));
        }

        let running = HostView::Running { port: 5002 }.panel();
        assert_eq!(running.caption, "Stop server");
        assert_eq!(running.action, Some(HostAction::Stop));
        assert_eq!(running.join_port, Some(5002));
        assert!(running.line.unwrap().contains("5002"));

        let failed = HostView::Failed("port 5000: in use".into()).panel();
        assert_eq!(failed.action, Some(HostAction::Start), "retry is allowed");
        assert!(failed.line.unwrap().contains("in use"));
    }
}
