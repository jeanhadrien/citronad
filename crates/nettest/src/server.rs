//! Headless server for network tests: the production server wiring
//! (`citronad_server::add_core`), no bots, plus tracing.

use std::collections::BTreeMap;

use bevy::prelude::*;
use citronad_server as ts;
use game::api::{MatchSetup, ModeApi, ModeSetup};
use game::mode::ModeController;
use game::player::Human;
use glam::Vec2;
use lightyear::prelude::input::native::NativeBuffer;
use lightyear::prelude::*;
use shared::{
    ActionState, DeathCause, DeathLog, DeathRecord, Life, PlayerId, PlayerInput, Pose, Trail,
};
use ts::turns::TurnLog;

use crate::{Impairment, install_conditioner};

/// A mode that leaves the match to its rules.
#[derive(Debug)]
struct RulesOnly;

impl ModeController for RulesOnly {
    fn on_tick(&mut self, _: &mut ModeApi) {}
}

/// What the server knew about one rider at the end of one fixed tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServerTick {
    pub position: glam::DVec2,
    pub direction: Vec2,
    pub alive: bool,
    /// The `ActionState` `simulate_riders` consumed: the executed turn.
    pub executed: PlayerInput,
    /// What the native Lightyear input buffer held for this tick. The server
    /// ignores it for humans; recorded as an oracle for the shared timeline.
    pub native: Option<PlayerInput>,
}

/// Per-`(player id, tick)` history of the authoritative simulation.
#[derive(Resource, Default)]
pub struct ServerTrace(pub BTreeMap<(String, u32), ServerTick>);

pub struct TestServer {
    pub app: App,
    /// Where a tuned room takes proposals from.
    tuning: Option<ts::tuning::TuningCell>,
}

impl TestServer {
    /// A server running [`TestServer::endless`].
    pub fn new(port: u16, impairment: Impairment) -> Self {
        Self::build(port, None, Self::endless(), impairment)
    }

    /// A server playing matches by `rules`.
    pub fn with_rules(port: u16, rules: shared::MatchRules, impairment: Impairment) -> Self {
        Self::build(port, None, rules, impairment)
    }

    /// A server playing matches by `rules` in a room tuned by `tuning`: its
    /// physics, arena and turn timing as the config would set them.
    pub fn with_tuning(
        port: u16,
        rules: shared::MatchRules,
        tuning: ts::tuning::MatchTuning,
        impairment: Impairment,
    ) -> Self {
        Self::build_tuned(port, None, rules, Some(tuning), impairment)
    }

    /// A server running [`TestServer::endless`] at `hz` ticks per second.
    pub fn at_rate(port: u16, hz: f64, impairment: Impairment) -> Self {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.insert_resource(shared::TickRate::new(hz).expect("a tick rate"));
        Self::finish_build(app, port, None, Self::endless(), None, impairment)
    }

    /// A server that also accepts WebTransport sessions on `web_port`, with a
    /// fresh self-signed certificate (its digest is `endpoint.cert_hash`).
    pub fn with_web(port: u16, web: ts::web::WebEndpoint, impairment: Impairment) -> Self {
        Self::build(port, Some(web), Self::endless(), impairment)
    }

    /// A server of the room in `config` (a server config file's text), built
    /// as the shipped server builds it (`add_game`), without bots.
    pub fn in_room(port: u16, config: &str, impairment: Impairment) -> Self {
        let config = ts::config::ServerConfig::parse(config, std::path::Path::new(""))
            .expect("a server config");
        Self::configured(port, &config, impairment)
    }

    /// [`Server::in_room`] of the config file at `path`, loaded from disk.
    pub fn in_room_file(port: u16, path: &std::path::Path, impairment: Impairment) -> Self {
        let config = ts::config::ServerConfig::load(path).expect("a server config file");
        Self::configured(port, &config, impairment)
    }

    fn configured(port: u16, config: &ts::config::ServerConfig, impairment: Impairment) -> Self {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let mut mode = config
            .load_mode(config.tick_rate().hz())
            .expect("a playable mode");
        mode.roster.clear();
        let cell = ts::add_game(
            &mut app,
            config,
            mode,
            ([0, 0, 0, 0], port).into(),
            game::bot::BotDebugConfig::default(),
        )
        .expect("a playable room");
        Self::instrument(app, Some(cell), impairment)
    }

    /// The rules most tests play by: one endless round with respawns, which
    /// starts on the tick after the first human arrives (no countdown).
    pub fn endless() -> shared::MatchRules {
        shared::MatchRules {
            respawn: shared::Respawn::After(shared::match_rules::RESPAWN_DELAY_TICKS),
            end: shared::EndRules::default(),
            rounds: 1,
            intermission: 0,
            wind_down: 0,
            final_intermission: 0,
            needs_human: true,
        }
    }

    fn build(
        port: u16,
        web: Option<ts::web::WebEndpoint>,
        rules: shared::MatchRules,
        impairment: Impairment,
    ) -> Self {
        Self::build_tuned(port, web, rules, None, impairment)
    }

    fn build_tuned(
        port: u16,
        web: Option<ts::web::WebEndpoint>,
        rules: shared::MatchRules,
        tuning: Option<ts::tuning::MatchTuning>,
        impairment: Impairment,
    ) -> Self {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        Self::finish_build(app, port, web, rules, tuning, impairment)
    }

    fn finish_build(
        mut app: App,
        port: u16,
        web: Option<ts::web::WebEndpoint>,
        rules: shared::MatchRules,
        tuning: Option<ts::tuning::MatchTuning>,
        impairment: Impairment,
    ) -> Self {
        let cell = tuning.map(|tuning| {
            // As `add_game` does: before the core, so the arena is spawned
            // with the room's values.
            let source = ts::tuning::TuningSource::cell(tuning);
            let cell = source.state();
            ts::tuning::install(&mut app, source);
            cell
        });
        // Some tests want rules no mode setup allows (no countdown), so the
        // match starts from a default setup and takes `rules` directly.
        let hz = app
            .world()
            .get_resource::<shared::TickRate>()
            .map_or(shared::TICK_HZ, |rate| rate.hz());
        let setup = ModeSetup {
            match_config: Some(MatchSetup::default()),
            ..ModeSetup::default()
        };
        ts::add_core(
            &mut app,
            ([0, 0, 0, 0], port).into(),
            ts::Director::Mode {
                setup: setup.validate(hz).expect("a default match"),
                controller: Box::new(RulesOnly),
                fog: None,
            },
        );
        app.world_mut()
            .resource_mut::<game::MatchState>()
            .set_rules(rules);
        if let Some(cell) = &cell {
            let start = ts::tuning::lock(cell).applied.clone();
            let world = app.world_mut();
            let arena = world
                .query_filtered::<Entity, With<shared::Arena>>()
                .single(world)
                .expect("one arena");
            world.entity_mut(arena).insert((
                start.physics,
                start.arena,
                shared::TurnInterval::from_secs(start.turn_interval_secs, hz),
            ));
            let walls = shared::arena_walls(start.arena.width, start.arena.height);
            world.entity_mut(arena).insert(shared::WallSegments(walls));
        }
        if let Some(web) = web {
            ts::add_web(&mut app, web);
        }
        Self::instrument(app, cell, impairment)
    }

    /// The test's recorders and link conditioner, then the first update.
    fn instrument(
        mut app: App,
        cell: Option<ts::tuning::TuningCell>,
        impairment: Impairment,
    ) -> Self {
        app.init_resource::<TurnLog>();
        app.init_resource::<ServerTrace>();
        app.add_systems(FixedLast, record_server_tick);
        app.init_resource::<SentBytes>();
        // After the transport has written this frame's packets into each link,
        // before the IO backend drains them.
        app.add_systems(
            PostUpdate,
            count_sent_bytes
                .after(lightyear_transport::plugin::TransportSystems::Send)
                .before(LinkSystems::Send),
        );
        install_conditioner(&mut app, impairment);
        // Startup systems (arena + listener) run on the first update.
        app.finish();
        app.cleanup();
        app.update();
        Self { app, tuning: cell }
    }

    /// Ask a tuned room for `tuning` at its next break (what the hosted
    /// server's `propose` does). A room without tuning ignores it.
    pub fn propose(&self, tuning: ts::tuning::MatchTuning) {
        if let Some(cell) = &self.tuning {
            ts::tuning::lock(cell).propose(tuning);
        }
    }

    /// The arena's physics, size and turn timing as the server has them.
    pub fn arena_values(&mut self) -> (shared::SimParams, shared::ArenaSize, shared::NetParams) {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(
            &shared::SimParams,
            &shared::ArenaSize,
            &shared::NetParams,
        ), With<shared::Arena>>();
        let (sim, size, net) = query.single(world).expect("one arena");
        (*sim, *size, *net)
    }

    /// The server's last simulated tick.
    pub fn tick(&self) -> u32 {
        self.app.world().resource::<LocalTimeline>().tick().0
    }

    /// Payload bytes the server has handed to client links so far, summed over
    /// every link (packet payloads, without UDP/IP headers).
    pub fn sent_bytes(&self) -> u64 {
        self.app.world().resource::<SentBytes>().0
    }

    pub fn turn_log(&self) -> &TurnLog {
        self.app.world().resource::<TurnLog>()
    }

    pub fn trace(&self) -> &ServerTrace {
        self.app.world().resource::<ServerTrace>()
    }

    /// Ids of the connected human riders.
    pub fn player_ids(&mut self) -> Vec<String> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&PlayerId, With<Human>>();
        query.iter(world).map(|id| id.0.clone()).collect()
    }

    /// Cap the number of human riders (what `server.max_players` does in production).
    pub fn set_max_players(&mut self, max: u32) {
        self.app
            .world_mut()
            .insert_resource(ts::admission::MaxPlayers(max));
    }

    /// Number of client links the server currently holds (admitted or not).
    pub fn link_count(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<(), With<lightyear::prelude::server::ClientOf>>()
            .iter(world)
            .count()
    }

    /// Number of client links subscribed to the server figures.
    pub fn figure_subscribers(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<(), With<ts::figures::FiguresSubscriber>>()
            .iter(world)
            .count()
    }

    /// Number of client links the server replicates the world to.
    pub fn replicating_link_count(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<(), (
                With<lightyear::prelude::server::ClientOf>,
                With<ReplicationSender>,
            )>()
            .iter(world)
            .count()
    }

    /// Display names of the human riders, sorted.
    pub fn human_names(&mut self) -> Vec<String> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&shared::Profile, With<Human>>();
        let mut names: Vec<String> = query.iter(world).map(|p| p.name.clone()).collect();
        names.sort();
        names
    }

    /// Player id of the human rider displayed as `name`.
    pub fn player_id_named(&mut self, name: &str) -> Option<String> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(&PlayerId, &shared::Profile), With<Human>>();
        query
            .iter(world)
            .find(|(_, profile)| profile.name == name)
            .map(|(id, _)| id.0.clone())
    }

    /// Color of the human rider displayed as `name`.
    pub fn look_of(&mut self, name: &str) -> Option<u32> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&shared::Profile, With<Human>>();
        query
            .iter(world)
            .find(|profile| profile.name == name)
            .map(|profile| profile.color.0)
    }

    /// Spawn a brainless rider with an explicit look. It is replicated and
    /// interpolated like a bot (`replicate_riders`) but is only a reduced stand-in for
    /// `spawn_bot_entity`'s bundle (no bot components).
    pub fn spawn_bot_rider(&mut self, name: &str, color: u32) {
        let world = self.app.world_mut();
        let player = world
            .spawn((
                shared::Player,
                game::Seated,
                shared::PlayerId("bot-test".into()),
                shared::Profile {
                    name: name.into(),
                    color: shared::PlayerColor(color),
                },
            ))
            .id();
        world.spawn((
            shared::Rider,
            shared::PawnOf(player),
            Pose::default(),
            Life::living(None),
        ));
    }

    /// Rider entity and its owning link, by player id.
    pub fn rider(&mut self, player_id: &str) -> Option<(Entity, Entity)> {
        let world = self.app.world_mut();
        let mut query =
            world.query_filtered::<(&shared::Pawn, &PlayerId, &ControlledBy), With<Human>>();
        query
            .iter(world)
            .find(|(_, id, _)| id.0 == player_id)
            .map(|(pawn, _, controlled)| (pawn.get(), controlled.owner))
    }

    /// Put a rider at a known pose with a fresh trail, so scripted turns stay
    /// inside the arena. Replication hands the pose to the client, which
    /// corrects itself once; tests settle before they start measuring.
    pub fn place_rider(&mut self, player_id: &str, position: Vec2, direction: Vec2) {
        let (rider, _) = self.rider(player_id).expect("rider exists");
        self.app.world_mut().entity_mut(rider).insert((
            Pose::new(position.as_dvec2(), direction),
            Trail::new(position.as_dvec2()),
        ));
    }

    /// Replace a rider's trail corners (the head stays its `Pose`).
    pub fn set_trail(&mut self, player_id: &str, corners: Vec<Vec2>) {
        let (rider, _) = self.rider(player_id).expect("rider exists");
        self.app
            .world_mut()
            .entity_mut(rider)
            .insert(Trail(corners.iter().map(|c| c.as_dvec2()).collect()));
    }

    /// The authoritative `Trail` corners of a rider, by player id.
    pub fn trail_of(&mut self, player_id: &str) -> Option<Trail> {
        let (rider, _) = self.rider(player_id)?;
        self.app.world().get::<Trail>(rider).cloned()
    }

    /// Record a death in the sim's death log, as `simulate_riders` would
    /// (the rider itself is left as it is): `killer` is the owner of the trail
    /// hit, `None` for a wall.
    pub fn log_death(&mut self, victim: &str, killer: Option<&str>) {
        let (victim, _) = self.rider(victim).expect("rider exists");
        let cause = match killer {
            Some(killer) => DeathCause::Trail(self.rider(killer).expect("killer exists").0),
            None => DeathCause::Wall,
        };
        self.app
            .world_mut()
            .resource_mut::<DeathLog>()
            .0
            .push(DeathRecord {
                tick: None,
                victim,
                cause,
            });
    }

    /// Ask every client for a sound, as a scripted mode would.
    pub fn play_cue(&mut self, cue: shared::ModeCue) {
        self.app.world_mut().write_message(cue);
    }

    /// Crash a rider at `at`, riding along `heading`, as the sim would: dead,
    /// stopped, and its death in the log the match reads this tick (on foot,
    /// a human goes on as a soldier there).
    pub fn crash_rider(&mut self, player_id: &str, at: Vec2, heading: Vec2) {
        let (rider, _) = self.rider(player_id).expect("rider exists");
        let world = self.app.world_mut();
        world
            .entity_mut(rider)
            .insert(Pose::new(at.as_dvec2(), heading));
        game::rider::stop(world, &[rider]);
        world.resource_mut::<DeathLog>().0.push(DeathRecord {
            tick: None,
            victim: rider,
            cause: DeathCause::Wall,
        });
    }

    /// Whether the rider of `player_id` lives, as the server has it.
    pub fn rider_alive(&mut self, player_id: &str) -> bool {
        let (rider, _) = self.rider(player_id).expect("rider exists");
        self.app.world().get::<Life>(rider).is_some_and(|l| l.alive)
    }

    /// The soldier of `player_id`, alive or fallen, with its state.
    pub fn soldier_of(
        &mut self,
        player_id: &str,
    ) -> Option<(Entity, shared::Footing, shared::SoldierState)> {
        let world = self.app.world_mut();
        let mut query = world.query::<(&PlayerId, &shared::OnFoot)>();
        let soldier = query
            .iter(world)
            .find(|(id, _)| id.0 == player_id)
            .map(|(_, on_foot)| on_foot.get())?;
        let footing = *world.get::<shared::Footing>(soldier)?;
        let state = *world.get::<shared::SoldierState>(soldier)?;
        Some((soldier, footing, state))
    }

    /// Soldiers in the server's world, alive or fallen.
    pub fn soldier_count(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<(), With<shared::Soldier>>()
            .iter(world)
            .count()
    }

    /// Kill a rider as if it had crashed (the queue and life rules must cope).
    pub fn kill_rider(&mut self, player_id: &str) {
        let (rider, _) = self.rider(player_id).expect("rider exists");
        self.app
            .world_mut()
            .get_mut::<Life>(rider)
            .expect("rider has a life")
            .alive = false;
    }
}

/// Running total behind [`TestServer::sent_bytes`].
#[derive(Resource, Default)]
struct SentBytes(u64);

/// Adds up the payloads queued on every client link this frame. The queue is
/// drained and refilled in order, since `LinkSender` only iterates by draining.
fn count_sent_bytes(
    mut links: Query<&mut Link, With<lightyear::prelude::server::ClientOf>>,
    mut total: ResMut<SentBytes>,
    mut scratch: Local<Vec<lightyear::link::SendPayload>>,
) {
    for mut link in &mut links {
        scratch.extend(link.send.drain());
        for payload in scratch.drain(..) {
            total.0 += payload.len() as u64;
            link.send.push(payload);
        }
    }
}

fn record_server_tick(
    timeline: Res<LocalTimeline>,
    riders: Query<(
        &shared::PawnOf,
        &Pose,
        &Life,
        &ActionState<PlayerInput>,
        Option<&NativeBuffer<PlayerInput>>,
    )>,
    humans: Query<&PlayerId, With<Human>>,
    mut trace: ResMut<ServerTrace>,
) {
    let tick = timeline.tick();
    for (of, pose, life, action, native) in &riders {
        let Ok(id) = humans.get(of.0) else {
            continue;
        };
        trace.0.insert(
            (id.0.clone(), tick.0),
            ServerTick {
                position: pose.position,
                direction: pose.heading,
                alive: life.alive,
                executed: action.0,
                native: native.and_then(|buffer| buffer.get(tick)).map(|a| a.0),
            },
        );
    }
}
