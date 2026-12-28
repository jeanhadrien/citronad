//! Citronad — headless game server.
//!
//! Runs the authoritative simulation, replicates state to clients and executes
//! their turn commands. The library holds all gameplay wiring so integration
//! tests (`citronad-nettest`) run the same app as `main.rs`.

pub mod admission;
pub mod announce;
pub mod bench;
pub mod bot;
pub mod budget;
pub mod chat;
pub mod config;
mod cpu;
pub mod debug_http;
pub mod elimination;
pub mod embedded;
pub mod figures;
pub mod game;
mod look;
pub mod probe;
pub mod ranked;
pub mod replay;
pub mod replicate;
pub mod roster;
pub mod seed;
pub mod session;
pub mod shots;
pub mod stats;
pub mod systems;
pub mod tuning;
pub mod turns;
pub mod web;

use ::game::{GameSet, MatchState, SessionTick};
use bevy::app::PluginsState;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use core::time::Duration;
use lightyear::prelude::server::*;
use lightyear::prelude::{LinkSystems, MessageSystems};
use lightyear_transport::plugin::TransportSystems;
use std::time::Instant;

/// How many ticks the loop may be late before it stops catching up and drops
/// the backlog (the game then runs slower than real time instead of spiralling).
const MAX_CATCH_UP_TICKS: u32 = 4;

/// A headless app that wakes once per fixed tick (see [`run_per_tick`]; the
/// default runner spins flat out and burns a whole core doing nothing). Add
/// logging to it before [`add_game`] when the caller owns the process.
pub fn new_app() -> App {
    let mut app = App::new();
    app.add_plugins(
        MinimalPlugins
            .build()
            .disable::<bevy::app::ScheduleRunnerPlugin>(),
    );
    app.set_runner(run_per_tick);
    app
}

/// The server's main loop: one frame per fixed tick, woken at the deadlines
/// `start + k * tick`, so every frame runs exactly one `FixedUpdate`.
///
/// Why not poll faster: turn commands are consumed only at the tick, the
/// server sends nothing between ticks (replication goes out on tick frames, and
/// it never sends ack-only packets, so the acks that feed the RTT estimate
/// already wait for the next tick), and a UDP socket is drained to the end on
/// every frame, so an OS buffer holds one tick of traffic. Only a first reply
/// (hello, chat, turn ack) may wait up to one tick. Polling at 1 kHz bought
/// nothing and its per-frame overhead dominated the server's CPU.
///
/// The clock is fed by hand, one tick per frame, so scheduler jitter cannot
/// make a frame run zero ticks and the next two. The tick is read from the
/// app's `Time<Fixed>` each frame (the session's rate, not the compiled one).
/// A late frame is followed by frames without a wait, up to
/// [`MAX_CATCH_UP_TICKS`] behind; beyond that the backlog is dropped.
fn run_per_tick(mut app: App) -> AppExit {
    // The embedded host has built its plugins already (`listening`).
    if app.plugins_state() != PluginsState::Cleaned {
        while app.plugins_state() == PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
    }

    // Only a bench server measures its pacing.
    let benched = app.world().contains_resource::<bench::Pacing>();
    let mut deadline = Instant::now();
    let mut fed = Duration::ZERO;
    loop {
        let tick = app.world().resource::<Time<Fixed>>().timestep();
        if tick != fed {
            app.insert_resource(TimeUpdateStrategy::ManualDuration(tick));
            fed = tick;
        }
        app.update();
        if let Some(exit) = app.should_exit() {
            return exit;
        }
        deadline += tick;
        let now = Instant::now();
        let mut dropped = 0;
        if let Some(wait) = deadline.checked_duration_since(now) {
            std::thread::sleep(wait);
        } else if now - deadline > tick * MAX_CATCH_UP_TICKS {
            dropped = (now - deadline).div_duration_f64(tick) as u32;
            deadline = now;
        }
        if benched {
            let mut pacing = app.world_mut().resource_mut::<bench::Pacing>();
            pacing.late = Instant::now().saturating_duration_since(deadline);
            pacing.dropped = dropped;
        }
    }
}

/// The game a config describes, listening on `bind` over UDP: [`add_core`]
/// with the config's rules and player cap, and `roster` (empty: no bots) driven
/// by [`bot::add_bots`]. Shared by the server binary and the hosted server of
/// the client; each adds what only it has (announce, ranked, web, signals).
/// Returns the room's tuning cell (`tuning`): what plays now, and where a
/// proposal for the next break goes.
pub fn add_game(
    app: &mut App,
    config: &config::ServerConfig,
    bind: core::net::SocketAddr,
    roster: Vec<bots::config::BotBuild>,
    debug: ::game::bot::BotDebugConfig,
) -> Result<tuning::TuningCell, String> {
    // A rate set on the app (the embedded host, the binary's env var) wins
    // over the config's `[session]`.
    let rate = app
        .world()
        .get_resource::<shared::TickRate>()
        .copied()
        .unwrap_or_else(|| config.tick_rate());
    app.insert_resource(rate);
    let hz = rate.hz();
    tracing::info!(hz, "Tick rate");
    // A restarted room brings its own values; they are taken as written. A
    // room from a file runs the file's checks.
    let (start, rules, fog, interval) =
        match app.world_mut().remove_resource::<tuning::InitialTuning>() {
            Some(tuning::InitialTuning(start)) => {
                let rules = start.rules.to_rules(hz);
                let interval = shared::TurnInterval::from_secs(start.turn_interval_secs, hz);
                let fog = start.fog;
                (start, rules, fog, interval)
            }
            None => (
                config.tuning(hz)?,
                config.rules(hz)?,
                config.fog()?,
                config.game.turn_interval(hz)?,
            ),
        };
    tracing::info!(?rules, "Match rules");
    // First: a script that is missing or does not compile stops the start.
    let seed = config.session.seed.unwrap_or_else(|| {
        let seed = rand::random();
        info!(seed, "Scripted mode: unseeded server, random seed drawn");
        seed
    });
    let mode = script::room_mode(&config.game, seed)?;
    // A seeded session replays what the server decides alone (`seed`).
    if let Some(seed) = config.session.seed {
        tracing::info!(seed, "Session seed: bot brains and spawn spots are seeded");
    }
    seed::install(app, config.session.seed);
    app.insert_resource(admission::MaxPlayers(config.server.max_players));
    tracing::info!(ticks = interval.0, "Minimum turn interval");
    // Before `add_core`: the arena is spawned at startup from the tuning.
    let source = tuning::TuningSource::cell(start);
    let cell = source.state();
    tuning::install(app, source);
    add_core(app, bind, Director::Match(rules));
    if config.replay.enabled {
        replay::enable(app, &config.server.name, hz);
    }
    // The room's mode (teams, zones, walls, rules) lasts as long as the server.
    if let Some(mut state) = app.world_mut().remove_resource::<MatchState>() {
        state.fog = fog;
        app.insert_resource(state.with_mode(mode));
    }
    tracing::info!(roster = %config.game.bots.roster, bots = roster.len(), "Bot roster");
    // The roster's text, for the workbench's Bots tab; none in a room without bots.
    if !roster.is_empty() {
        tuning::lock(&cell).roster = config.game.roster_text().unwrap_or_default();
    }
    bot::add_bots(app, roster, config.server.min_riders, debug);
    Ok(cell)
}

/// What decides who rides when: a match of rounds. (The tutorial is a local
/// script of the client, `script::TUTORIAL`; no server hosts it.)
pub enum Director {
    Match(shared::MatchRules),
}

/// Everything a server needs except bots, the manager announcer and logging:
/// Lightyear, protocol, connection lifecycle, the `director`, respawns, turns
/// and simulation. Expects `MinimalPlugins` to be present; `bind` is the UDP
/// address to listen on. Browser players need [`add_web`] on top.
pub fn add_core(app: &mut App, bind: core::net::SocketAddr, director: Director) {
    // Required by lightyear replication internals.
    app.add_plugins(bevy::state::app::StatesPlugin);
    // The session's rate: set by whoever built the app, else the compiled one.
    let rate = app
        .world()
        .get_resource::<shared::TickRate>()
        .copied()
        .unwrap_or_default();
    app.insert_resource(rate);
    app.add_plugins(ServerPlugins {
        tick_duration: rate.duration(),
    });
    // Register components + input type so protocol checksums match.
    shared::protocol::register_protocol(app);
    replicate::add_visibility_filters(app);

    app.insert_resource(systems::UdpBind(bind));
    // New client observer — runs after RawConnectionPlugin sets up Connected + ClientOf.
    app.add_observer(systems::on_client_connected);
    // Disconnect observer — cleans up zombie players and their riders.
    app.add_observer(systems::on_client_disconnected);
    app.init_resource::<systems::PendingRespawns>();
    // `add_game` inserts the configured cap first; the default only serves tests.
    app.init_resource::<admission::MaxPlayers>();
    // Bots and scene riders get their replication when seated (`replicate`):
    // the player, then its rider.
    app.add_observer(replicate::replicate_seated);
    app.add_observer(replicate::replicate_seated_riders);
    // Soldiers, spawned by `game` when a human goes on foot.
    app.add_observer(replicate::replicate_soldiers);
    app.init_resource::<shots::PendingShots>();
    // A player that is neither a human nor seated would reach no client.
    app.add_observer(::game::player::assert_player_is_classified);
    // Discovery probes are answered before the transport parses them as packets.
    app.add_systems(
        PreUpdate,
        probe::answer_probes
            .after(LinkSystems::Receive)
            .before(TransportSystems::Receive),
    );
    app.add_systems(
        PreUpdate,
        (
            systems::collect_respawn_requests,
            turns::collect_turn_commands,
            shots::collect_shots,
            chat::collect_chat,
            session::receive_session_requests,
            // Before the hello is answered: a look sent with it is on the link
            // by the time the rider is spawned.
            look::collect_looks.before(admission::handle_hello),
            admission::handle_hello,
            admission::discard_late_handshakes.after(admission::handle_hello),
        )
            .after(MessageSystems::Receive),
    );
    app.add_systems(
        PostUpdate,
        (
            // One coalesced ack per link per frame, queued before the
            // transport serializes messages.
            turns::send_turn_acks.before(MessageSystems::Send),
            session::close_sessions.after(lightyear::prelude::LinkSystems::Send),
        ),
    );
    // Links that die without a clean leave are never despawned by Lightyear.
    // Unordered against Lightyear's own `Last` disconnect on purpose: links it
    // is closing carry `Disconnecting` and are skipped, and the despawn is a
    // `try_despawn`, so either order is safe.
    app.add_systems(Last, systems::reap_dead_links);

    // `apply_turn_commands` runs after Lightyear's `UpdateActionState`
    // (FixedPreUpdate) and overwrites its native-input fallback for human
    // riders, so only sequenced turn commands can turn a human.
    app.insert_resource(shared::SimulationRole::Server);
    // Only the server collects deaths: simulate_riders re-runs on client
    // rollback, so a client must never hold a DeathLog.
    app.init_resource::<shared::DeathLog>();
    // Shots too are the server's alone: orders in, fired shots out.
    app.init_resource::<shared::ShotOrders>();
    app.init_resource::<shared::ShotLog>();
    app.init_resource::<elimination::Eliminations>();
    // The tick is `::game::GameSet`: Spawn, Input, Simulate, Observe, Direct,
    // Break, Publish, chained. Every FixedUpdate system below states its set,
    // which is its order against `simulate_riders` (Input before it, Observe
    // and after, behind it).
    ::game::configure_sets(app);
    app.add_observer(replicate::replicate_status);
    app.add_observer(replicate::replicate_zones);
    app.add_systems(
        FixedUpdate,
        (
            // Humans are placed before the bots (`game::bot::respawn_bots`, in
            // `Spawn` too), which then see them.
            systems::handle_respawns
                .in_set(GameSet::Spawn)
                .before(::game::bot::respawn_bots),
            // Overwrites Lightyear's native-input fallback; humans' input
            // before the bots' (`BotDrive`), both before the sim.
            // Not during a countdown: no sim tick would run the turn.
            turns::apply_turn_commands
                .in_set(GameSet::Input)
                .before(::game::bot::BotDrive)
                .run_if(::game::sim_running),
            // A link's shots become its soldier's orders, like turns before
            // the sim that fires them.
            shots::order_shots.in_set(GameSet::Input),
            shared::simulate_riders.in_set(GameSet::Simulate),
            // Soldiers walk among the riders' new trails, and shots and
            // splats meet their new heads.
            shared::simulate_soldiers
                .in_set(GameSet::Simulate)
                .after(shared::simulate_riders),
            // Everything that reads the death log, after `count_scores` of
            // `game` (a match): the log is drained only at the end of
            // `Publish`. `resolve_deaths` reads the end-of-tick state before
            // anything is despawned.
            (
                chat::broadcast_kills,
                shots::broadcast_shots,
                game::count_deaths,
                elimination::resolve_deaths,
            )
                .chain()
                .in_set(GameSet::Observe)
                .after(::game::round::count_scores),
            // What the director asked to sound, this tick.
            chat::broadcast_cues.in_set(GameSet::Publish),
            // Only ranked servers report results (see `ranked`); after the
            // director.
            ranked::forward_eliminations
                .run_if(resource_exists::<ranked::RankedMode>)
                .in_set(GameSet::Publish),
        ),
    );
    // The director judges this tick's deaths, then places riders for the next.
    match director {
        Director::Match(rules) => {
            ::game::round::add_match(
                app,
                ::game::round::MatchState::new(rules).at_rate(rate.hz()),
            );
            app.init_resource::<game::RoundClock>();
            // The tick a countdown ends on is told to the clients from it.
            app.init_resource::<SessionTick>();
            app.add_systems(
                FixedUpdate,
                stamp_session_tick
                    .in_set(GameSet::Direct)
                    .before(::game::round::advance_match),
            );
            app.add_systems(
                FixedUpdate,
                // Counts what `advance_match` just reported, this tick.
                game::count_match_events
                    .in_set(GameSet::Direct)
                    .after(::game::round::advance_match),
            );
        }
    }
    app.add_systems(
        Update,
        (
            ranked::publish_roster.run_if(resource_exists::<ranked::RankedMode>),
            systems::publish_round_trips,
        ),
    );

    // Tick timings, counts and link figures (`ServerStats`); exported only
    // where `main.rs` adds `stats::add_publish`.
    stats::add(app);
    // Those figures, once per period, to the links that subscribed.
    figures::add(app);
    replay::add(app);

    app.add_systems(
        Startup,
        (
            systems::spawn_server_arena_and_start,
            ::game::round::sync_walls,
        )
            .chain(),
    );
}

/// Hand the match this tick's number.
fn stamp_session_tick(
    timeline: Res<lightyear::prelude::LocalTimeline>,
    mut tick: ResMut<SessionTick>,
) {
    tick.0 = timeline.tick().0;
}

/// Also accept WebTransport sessions (browser players) on `endpoint.port`.
/// Call after [`add_core`]; the listener opens with the server at startup.
pub fn add_web(app: &mut App, endpoint: web::WebEndpoint) {
    web::add_observers(app);
    app.insert_resource(endpoint);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// Every frame after the first runs exactly one fixed tick at the app's own rate, and the
    /// loop ends on `AppExit`.
    #[test]
    fn runner_runs_one_tick_per_frame_and_exits() {
        const FRAMES: u32 = 12;
        let tick = Duration::from_millis(10);
        let (frames, ticks) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let mut app = new_app();
        app.insert_resource(Time::<Fixed>::from_duration(tick));
        let counter = ticks.clone();
        app.add_systems(FixedUpdate, move || {
            counter.fetch_add(1, Relaxed);
        });
        let counter = frames.clone();
        app.add_systems(Update, move |mut exit: MessageWriter<AppExit>| {
            if counter.fetch_add(1, Relaxed) + 1 == FRAMES {
                exit.write(AppExit::Success);
            }
        });
        let started = Instant::now();
        assert_eq!(app.run(), AppExit::Success);
        assert_eq!(frames.load(Relaxed), FRAMES);
        // Bevy's first frame only starts the clock.
        assert_eq!(ticks.load(Relaxed), FRAMES - 1);
        assert!(
            started.elapsed() >= tick * (FRAMES - 1),
            "frames are paced by the tick"
        );
    }
}
