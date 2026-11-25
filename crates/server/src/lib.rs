//! Tron Zero — headless game server.
//!
//! Runs the authoritative simulation, replicates state to clients and executes
//! their turn commands. The library holds all gameplay wiring so integration
//! tests (`tron-zero-nettest`) run the same app as `main.rs`.

pub mod admission;
pub mod announce;
pub mod bench;
pub mod bot;
pub mod budget;
pub mod chat;
pub mod config;
pub mod elimination;
pub mod embedded;
pub mod figures;
pub mod game;
mod look;
pub mod probe;
pub mod ranked;
pub mod replicate;
pub mod roster;
pub mod seed;
pub mod session;
pub mod stats;
pub mod systems;
pub mod tuning;
pub mod turns;
pub mod web;

use ::game::GameSet;
use bevy::prelude::*;
use core::time::Duration;
use lightyear::prelude::server::*;
use lightyear::prelude::{LinkSystems, MessageSystems};
use lightyear_transport::plugin::TransportSystems;

/// Pause between main-loop iterations. Packets are read (and replies sent)
/// only once per iteration, so this bounds the polling latency added to every
/// message: 1 ms is 0.12 of a tick, in exchange for an idle cost of about 1-2%
/// of a core, where the flat-out loop burned 100%+ (measured in
/// `docs/specs/netcode-design.md`). Waiting a full tick (8.3 ms) saves nothing
/// measurable and adds up to a tick of latency each way.
const LOOP_WAIT: Duration = Duration::from_millis(1);

/// A headless app that paces its main loop (`LOOP_WAIT`; the default runner
/// spins flat out and burns a whole core doing nothing). Add logging to it
/// before [`add_game`] when the caller owns the process.
pub fn new_app() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins.set(bevy::app::ScheduleRunnerPlugin::run_loop(LOOP_WAIT)));
    app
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
    // A seeded session replays what the server decides alone (`seed`).
    if let Some(seed) = config.session.seed {
        tracing::info!(seed, "Session seed: bot brains and spawn spots are seeded");
    }
    seed::install(app, config.session.seed);
    app.insert_resource(admission::MaxPlayers(config.server.max_players));
    tracing::info!(ticks = interval.0, "Minimum turn interval");
    app.insert_resource(::game::rider::TurnRules { interval });
    // Before `add_core`: the arena is spawned at startup from the tuning.
    let source = tuning::TuningSource::cell(start);
    let cell = source.state();
    tuning::install(app, source);
    add_core(app, bind, Director::Match(rules));
    app.world_mut()
        .resource_mut::<::game::round::MatchState>()
        .fog = fog;
    tracing::info!(roster = %config.game.bots.roster, bots = roster.len(), "Bot roster");
    // The roster's text, for the workbench's Bots tab; none in a room without bots.
    if !roster.is_empty() {
        tuning::lock(&cell).roster = config.game.roster_text().unwrap_or_default();
    }
    bot::add_bots(app, roster, debug);
    Ok(cell)
}

/// What decides who rides when: a match of rounds. (The tutorial is a local
/// game of the client, `game::tutorial`; no server hosts it.)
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

    app.insert_resource(systems::UdpBind(bind));
    // New client observer — runs after RawConnectionPlugin sets up Connected + ClientOf.
    app.add_observer(systems::on_client_connected);
    // Disconnect observer — cleans up zombie player entities.
    app.add_observer(systems::on_client_disconnected);
    app.init_resource::<systems::PendingRespawns>();
    // `add_game` inserts the configured cap first; the default only serves tests.
    app.init_resource::<admission::MaxPlayers>();
    // Likewise the turn interval; every rider is stamped with it at spawn.
    app.init_resource::<::game::rider::TurnRules>();
    app.add_observer(::game::rider::stamp_turn_interval);
    // Bots and scene riders get their replication when seated (`replicate`).
    app.add_observer(replicate::replicate_riders);
    // A rider that is neither a human nor seated would reach no client.
    app.add_observer(::game::rider::assert_rider_is_classified);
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
    // Only the server collects deaths: simulate_players re-runs on client
    // rollback, so a client must never hold a DeathLog.
    app.init_resource::<shared::DeathLog>();
    app.init_resource::<elimination::Eliminations>();
    // The tick is `::game::GameSet`: Spawn, Input, Simulate, Observe, Direct,
    // Break, Publish, chained. Every FixedUpdate system below states its set,
    // which is its order against `simulate_players` (Input before it, Observe
    // and after, behind it).
    ::game::configure_sets(app);
    app.add_observer(replicate::replicate_status);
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
            turns::apply_turn_commands
                .in_set(GameSet::Input)
                .before(::game::bot::BotDrive),
            shared::simulate_players.in_set(GameSet::Simulate),
            // Everything that reads the death log, after `count_scores` of
            // `game` (a match): the log is drained only at the end of
            // `Publish`. `resolve_deaths` reads the end-of-tick state before
            // anything is despawned.
            (
                chat::broadcast_kills,
                game::count_deaths,
                elimination::resolve_deaths,
            )
                .chain()
                .in_set(GameSet::Observe)
                .after(::game::round::count_scores),
            // Only ranked servers report results (see `ranked`); after the
            // director, as it always ran.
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

    // Spawn the arena once on startup (replicated to all clients).
    app.add_systems(Startup, systems::spawn_server_arena_and_start);
}

/// Also accept WebTransport sessions (browser players) on `endpoint.port`.
/// Call after [`add_core`]; the listener opens with the server at startup.
pub fn add_web(app: &mut App, endpoint: web::WebEndpoint) {
    web::add_observers(app);
    app.insert_resource(endpoint);
}
