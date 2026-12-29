//! The lab world: a runner of `game`. The real `simulate_riders` and `game`'s
//! match and bot respawns in `game`'s sets of the fixed tick, plus the lab's
//! scripted or bot inputs (both `game`'s), its fixtures' respawns and an event log.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::SingleThreadedExecutor;
use bots::drive::{Fan, Job};
use bots::schedule::Level;
use game::api::ValidatedSetup;
use game::bot::{
    BotBrain, BotDebugConfig, BotDrive, BotFan, BotLives, BotLooks, BotPin, BotTickCost, BotValve,
    respawn_bots,
};
use game::mode::{ModeController, add_mode_systems, begin_mode};
use game::script::Script;
use game::{Draws, GameSet, Human, JoinOrder, MatchEvent, MatchState, Seated, ZoneIndex, round};
use glam::Vec2;
use serde::Serialize;
use shared::spawn::{SpawnField, placed_at};
use shared::*;

use crate::decisions::DecisionHash;
use crate::forced;
use crate::scenario::{Action, Heading, Scenario, TierPin};
use crate::stats::{IDLE_RANGE, RiderStats, RoundResult};

/// `LAB_SERVER_PATH=<threads>`: a tick's bot time is the whole of `game`'s
/// drive (snapshot, atlas and looks), as the server's figure, and with more
/// than one thread the looks run on a `game::bot::BotFan` pool of that many
/// threads. Use `--threads 1` so games do not compete. Timing only; the
/// decisions do not depend on it (`tests/server_path.rs`).
struct ServerPath(rayon::ThreadPool);

impl ServerPath {
    /// The pool of `threads` looks, `None` for 0 or 1 (looks in order).
    fn new(threads: usize) -> Option<Self> {
        (threads > 1).then(|| {
            Self(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .expect("a thread pool"),
            )
        })
    }
}

impl Fan for ServerPath {
    fn each(&self, jobs: &mut [Job<'_>], work: &(dyn Fn(&mut Job<'_>) + Sync)) {
        use rayon::prelude::*;
        self.0.install(|| jobs.par_iter_mut().for_each(work));
    }
}

/// One pool shared by every lab of the process (`LAB_SERVER_PATH`): the fan of
/// each world.
struct SharedPath(Arc<ServerPath>);

impl Fan for SharedPath {
    fn each(&self, jobs: &mut [Job<'_>], work: &(dyn Fn(&mut Job<'_>) + Sync)) {
        self.0.each(jobs, work);
    }
}

/// `LAB_SERVER_PATH`: set when the variable names a thread count, with the
/// pool when that is more than one.
fn env_server_path() -> Option<Option<Arc<ServerPath>>> {
    static PATH: std::sync::OnceLock<Option<Option<Arc<ServerPath>>>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let threads: usize = std::env::var("LAB_SERVER_PATH").ok()?.parse().ok()?;
        Some(ServerPath::new(threads).map(Arc::new))
    })
    .clone()
}

/// Floats in traces are rounded so goldens survive last-bit platform noise.
fn round(x: f32) -> f64 {
    (x as f64 * 1000.0).round() / 1000.0
}

fn point(p: Vec2) -> [f64; 2] {
    [round(p.x), round(p.y)]
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    pub tick: u32,
    pub rider: String,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EventKind {
    Turn {
        at: [f64; 2],
        heading: &'static str,
    },
    /// Front sensor came within the rubber zone (`SLOW_DOWN_DISTANCE` at least,
    /// wider with speed): the rider closes in exponentially and pays rubber.
    EnterRubberZone {
        at: [f64; 2],
        rubber: f64,
    },
    LeaveRubberZone {
        at: [f64; 2],
        rubber: f64,
    },
    /// A side sensor came within `GRIND_RANGE`: target speed grows.
    SlideStart {
        at: [f64; 2],
        target: f64,
    },
    SlideEnd {
        at: [f64; 2],
        target: f64,
    },
    /// `cause` is what the front sensor faced at the start of the fatal tick:
    /// `wall`, `own_trail`, `trail:<rider>` or `unknown`.
    Death {
        at: [f64; 2],
        cause: String,
    },
    Respawn {
        at: [f64; 2],
        heading: &'static str,
    },
    /// Match events carry no rider (`rider` is empty). Riders are reset and
    /// placed before the first tick of the round.
    RoundStart {
        round: u32,
    },
    /// Stamped on the round's last tick. `winner` is the last rider alive.
    RoundEnd {
        round: u32,
        winner: Option<String>,
        reason: RoundEnd,
    },
    RespawnFailed {
        reason: &'static str,
    },
    Sample {
        at: [f64; 2],
        heading: &'static str,
        speed: f64,
        target: f64,
        rubber: f64,
        sliding: bool,
        colliding: bool,
        trail: f64,
    },
}

/// Read-only view of one rider, for assertions and rendering.
#[derive(Clone, Debug)]
pub struct RiderView {
    pub name: String,
    pub index: usize,
    /// Its team in a room with teams.
    pub team: Option<TeamId>,
    pub alive: bool,
    pub position: Vec2,
    pub direction: Vec2,
    pub speed: f32,
    pub target: f32,
    pub rubber: f32,
    pub sliding: bool,
    pub colliding: bool,
    /// Trail geometry: tail, corners, head.
    pub trail: Vec<Vec2>,
    pub deaths: Vec<Vec2>,
    pub is_bot: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Score {
    pub name: String,
    /// Death count per cause (`wall`, `own_trail`, `trail:<rider>`, ...).
    pub deaths: BTreeMap<String, u32>,
    pub kills: u32,
}

/// A death on a wall or the rider's own trail, with the opponent that forced
/// it, if any (see `forced`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForcedDeath {
    pub tick: u32,
    pub victim: usize,
    pub by: Option<usize>,
}

struct LabRider {
    name: String,
    /// The seat: identity, standing, a bot's brain.
    player: Entity,
    /// The pawn: what the sim steps and the deaths name.
    entity: Entity,
    deaths: Vec<Vec2>,
    was_colliding: bool,
    was_sliding: bool,
    /// Identity in the rating pool: the bot build id, or the rider's name.
    rated_id: String,
    /// The fixture's "comes back this many ticks after a death" (outside a
    /// match; see the lab's AGENTS file), and the tick it is due.
    respawn_after: Option<u32>,
    respawn_at: Option<u32>,
    /// Tick the current life began, `None` while dead.
    life_start: Option<u32>,
    /// Distance to the nearest living enemy at the end of the last tick.
    prev_nearest: Option<f32>,
    stats: RiderStats,
    /// Wall-clock cost of each `Brain::act` that looked at the world, in
    /// nanoseconds. Not part of
    /// any deterministic output.
    think_nanos: Vec<u32>,
    /// Looks on the reaction cadence, and those of them in a quiet world
    /// (`bots::Decision::quiet`).
    cadence_looks: u64,
    quiet_looks: u64,
}

/// A rider's state at one moment, without its trail or its history.
struct Sample {
    alive: bool,
    position: Vec2,
    direction: Vec2,
    speed: f32,
    target: f32,
    rubber: f32,
    sliding: bool,
    colliding: bool,
}

/// What a run keeps, as a resource of the game's world: the lab's systems of
/// the tick (see [`Lab::with_seed`]) read and write it, and [`Lab`] reads it
/// back.
#[derive(Resource)]
struct LabState {
    riders: Vec<LabRider>,
    size: ArenaSize,
    /// The bots' grid over the arena (the forced-kill measure floods it).
    grid: bots::space::Grid,
    /// The arena's physics, as spawned (the defaults until a scenario sets them).
    params: SimParams,
    walls: Vec<[f32; 4]>,
    tick: u32,
    /// A countdown holds the sim this tick: no looks and nothing to trace.
    paused: bool,
    /// Ticks the bots' drive has run (`BotLooks::tick`): it skips the paused.
    driven: u32,
    events: Vec<Event>,
    forced: Vec<ForcedDeath>,
    eliminations: Vec<Elimination<String>>,
    /// Whether the scenario has a `[match]`: `game`'s round flow runs it, with
    /// no break between the rounds.
    matched: bool,
    round_start: u32,
    done: bool,
    rounds: Vec<RoundResult>,
    /// Wall-clock nanoseconds the bots spent on each tick run so far: the sum
    /// of that tick's looks, 0 for a tick without any. Not deterministic.
    tick_nanos: Vec<u32>,
    /// Looks per detail level (`Level::index`).
    looks_by_level: [u64; Level::ALL.len()],
    /// Hash of every decision so far (see `decisions`).
    decisions: DecisionHash,
    /// A tick's bot time is the whole drive, as the server's figure (see
    /// [`ServerPath`]); else the sum of its looks.
    server_path: bool,
    /// Wall-clock nanoseconds of each tick's `Simulate` set (`simulate_riders`
    /// alone: from the end of the lab's input system to the start of its
    /// observer). Not deterministic: for cost reports only.
    sim_nanos: Vec<u32>,
    sim_started: Option<Instant>,
    /// The riders' state before the tick's simulation (after respawns).
    pre: Vec<RiderView>,
    /// Per rider: alive at the end of the last tick, once the match placed or
    /// retired everyone. A rider that is alive now and was not is a respawn
    /// of `game`'s.
    alive_at_end: Vec<bool>,
}

pub struct Lab {
    app: App,
}

impl Lab {
    pub fn new(scenario: &Scenario) -> Self {
        Self::with_seed(scenario, scenario.seed)
    }

    /// Like `new`, with `seed` in place of the scenario's own.
    ///
    /// The lab is a runner of `game`: an `App` whose `FixedUpdate` schedule is
    /// run by hand once per tick (`World::run_schedule`, no `App::update`:
    /// there is no frame, no time and no plugin to pay for), on the
    /// single-threaded executor (a tick is a handful of systems; fanning them
    /// out would cost more than it saves). The sets are `game::GameSet`s:
    /// `game`'s match and bot respawns where the scenario has a `[match]`,
    /// `shared::simulate_riders` in `Simulate`, and the lab's own systems
    /// (its respawns, bot driving and scripts in `Input`, the trace in
    /// `Observe`, the round log in `Break`).
    pub fn with_seed(scenario: &Scenario, seed: u64) -> Self {
        Self::build(scenario, seed, None)
    }

    /// Like `new`, in a mode (teams, zones, inner walls, script): a scenario
    /// of the same setup ([`Scenario::from_mode`]), whose match rules may be
    /// edited. The match begins itself: the first tick rides free, then a
    /// countdown places every rider by the mode's layout.
    pub fn in_mode(
        scenario: &Scenario,
        setup: ValidatedSetup,
        controller: Box<dyn ModeController>,
    ) -> Self {
        Self::build(scenario, scenario.seed, Some((setup, controller)))
    }

    fn build(
        scenario: &Scenario,
        seed: u64,
        mode: Option<(ValidatedSetup, Box<dyn ModeController>)>,
    ) -> Self {
        let size = scenario
            .arena
            .map_or_else(ArenaSize::default, |[width, height]| ArenaSize {
                width,
                height,
            });
        let mut walls = arena_walls(size.width, size.height);
        walls.extend(scenario.scene.walls.iter().copied());
        if let Some((setup, _)) = &mode {
            walls.extend_from_slice(&setup.setup().arena.walls);
        }

        let mut app = App::new();
        app.edit_schedule(FixedUpdate, |schedule| {
            schedule.set_executor(SingleThreadedExecutor::new());
        });
        game::configure_sets(&mut app);
        app.add_systems(
            FixedUpdate,
            (
                (lab_respawns, lab_pre_tick)
                    .chain()
                    .in_set(GameSet::Input)
                    .before(BotDrive),
                simulate_riders.in_set(GameSet::Simulate),
                // A room on foot plays its soldiers as the server does.
                shared::simulate_soldiers
                    .in_set(GameSet::Simulate)
                    .after(simulate_riders),
                lab_observe.in_set(GameSet::Observe),
                lab_flow.in_set(GameSet::Break),
            ),
        );
        // The bots are driven by `game`'s system, as the server's are, and the
        // scripted riders by `game`'s script player, before it.
        game::bot::add_drive(&mut app, BotDebugConfig::default());
        game::script::add_script_systems(&mut app);
        app.add_systems(
            FixedUpdate,
            lab_looks.in_set(GameSet::Input).after(BotDrive),
        );
        let matched = scenario.rules.is_some();
        if mode.is_some() {
            add_mode_systems(&mut app);
        }
        if matched {
            round::add_match_systems(&mut app);
            app.add_systems(FixedUpdate, respawn_bots.in_set(GameSet::Spawn));
        }

        let world = app.world_mut();
        world.insert_resource(SimulationRole::Server);
        world.insert_resource(DeathLog::default());
        // The valve's cap reads wall-clock cost: the lab's decisions must not
        // follow the machine's speed.
        world.insert_resource(BotValve::off());
        world.insert_resource(BotPin(scenario.tier.map(TierPin::tier)));
        // The record of each tick's looks (decision hash, figures); also turns
        // the per-look clock on.
        world.init_resource::<BotLooks>();
        // Every draw of `game` (round-start spots, bot respawns and brains) is
        // the one function of the seed the server's seeded matches use.
        world.insert_resource(Draws::Seeded(seed));
        let params = scenario.physics.unwrap_or(SimParams::DEFAULT);
        world.spawn((Arena, size, params, WallSegments(walls.clone())));
        // No break between two rounds: the lab chains them.
        let rules = scenario.rules.map(|rules| MatchRules {
            intermission: 0,
            ..rules
        });
        let in_mode = mode.is_some();
        if let Some((mut setup, controller)) = mode {
            setup.set_match_rules(rules.expect("a mode's scenario has a match"));
            begin_mode(world, setup, controller, shared::TICK_HZ, true, None);
        }

        let specs = &scenario.scene.riders;
        let mut riders: Vec<LabRider> = Vec::with_capacity(specs.len());
        let mut field = SpawnField::walls(world).expect("the arena was just spawned");
        let placements = scenario
            .scene
            .place(&mut field, seed, shared::TICK_HZ)
            .unwrap_or_else(|e| panic!("{e}"));
        for (index, ((spec, respawn_after), placement)) in specs
            .iter()
            .zip(&scenario.respawn_after)
            .zip(placements)
            .enumerate()
        {
            // A rider whose script asks to respawn stands in for a human
            // pressing Space: `game` places it as it places a human, on a life.
            let human =
                placement.brain.is_none() && spec.script.values().any(|a| *a == Action::Respawn);
            let generation = human.then(LifeGeneration::default);
            let mut player = world.spawn((
                Player,
                Profile::named(spec.name.clone()),
                Standing::default(),
            ));
            let rated_id = placement
                .brain
                .as_ref()
                .map_or_else(|| spec.name.clone(), |b| b.build.rating_id());
            if human {
                player.insert((Human, JoinOrder(index as u64)));
            } else {
                player.insert(Seated);
            }
            let has_brain = placement.brain.is_some();
            if let Some(brain) = placement.brain {
                player.insert(BotBrain { brain });
            }
            let player = player.id();
            // Placed at once: the placement brings the rider's life.
            let mut rider = world.spawn((
                Rider,
                PawnOf(player),
                placed_at(&placement.start, generation),
            ));
            // Scripts are `game`'s (`game::script`): every rider that is not a
            // bot holds when its script is silent; a bot's script only asks to
            // respawn.
            if !has_brain || !spec.script.is_empty() {
                rider.insert(Script(spec.script.clone()));
            }
            riders.push(LabRider {
                name: spec.name.clone(),
                player,
                entity: rider.id(),
                deaths: Vec::new(),
                was_colliding: false,
                was_sliding: false,
                rated_id,
                // In a match the rules' respawns are `game`'s (bots; a human
                // asks for its own).
                respawn_after: if matched { None } else { *respawn_after },
                respawn_at: None,
                life_start: Some(0),
                prev_nearest: None,
                stats: RiderStats::default(),
                think_nanos: Vec::new(),
                cadence_looks: 0,
                quiet_looks: 0,
            });
        }
        if let Some(rules) = rules
            && !in_mode
        {
            round::begin_match(world, MatchState::in_round(rules));
        }

        let mut state = LabState {
            alive_at_end: vec![true; riders.len()],
            riders,
            size,
            grid: bots::space::Grid::for_arena(size).0,
            params,
            walls,
            tick: 0,
            paused: false,
            driven: 0,
            events: Vec::new(),
            forced: Vec::new(),
            eliminations: Vec::new(),
            matched,
            round_start: 0,
            done: false,
            rounds: Vec::new(),
            tick_nanos: Vec::new(),
            looks_by_level: [0; Level::ALL.len()],
            decisions: DecisionHash::default(),
            server_path: false,
            sim_nanos: Vec::new(),
            sim_started: None,
            pre: Vec::new(),
        };
        if matched && !in_mode {
            state.push_match(EventKind::RoundStart { round: 1 }, 0);
        }
        world.insert_resource(state);
        let mut lab = Self { app };
        if let Some(pool) = env_server_path() {
            lab.set_server_path(pool);
        }
        lab
    }

    /// Decide as the server does: the whole drive is a tick's bot time, and a
    /// pool, if any, is the looks' `BotFan`.
    fn set_server_path(&mut self, pool: Option<Arc<ServerPath>>) {
        self.state_mut().server_path = true;
        let world = self.app.world_mut();
        match pool {
            Some(pool) => world.insert_resource(BotFan::new(SharedPath(pool))),
            None => {
                world.remove_resource::<BotFan>();
            }
        }
    }

    fn state(&self) -> &LabState {
        self.app.world().resource::<LabState>()
    }

    fn state_mut(&mut self) -> Mut<'_, LabState> {
        self.app.world_mut().resource_mut::<LabState>()
    }

    /// Decide as the server does (`game::bot::BotFan`): looks in order for
    /// `threads` < 2, else on a pool of that many threads. The decisions are
    /// the same; the time of a tick is the whole drive, atlas included.
    #[must_use]
    pub fn with_server_path(mut self, threads: usize) -> Self {
        self.set_server_path(ServerPath::new(threads).map(Arc::new));
        self
    }

    /// The last `count` riders count as humans for the match rules (stand-ins
    /// a bot or a script plays): they carry `game`'s `Human` and a `JoinOrder`
    /// instead of the `Seated` marker, so a round with `no_human_left` ends
    /// when the last of them is out, as on the server. Without it the lab has
    /// no humans.
    #[must_use]
    pub fn with_humans(mut self, count: usize) -> Self {
        let entities: Vec<(Entity, Entity)> = self
            .state()
            .riders
            .iter()
            .map(|r| (r.player, r.entity))
            .collect();
        let first = entities.len().saturating_sub(count);
        for (order, &(player, entity)) in entities[first..].iter().enumerate() {
            self.app
                .world_mut()
                .entity_mut(player)
                .remove::<Seated>()
                .insert((Human, JoinOrder(order as u64)));
            let mut rider = self.app.world_mut().entity_mut(entity);
            // A human is on a life: it has a generation.
            if let Some(mut life) = rider.get_mut::<Life>() {
                life.generation.get_or_insert_with(LifeGeneration::default);
            }
        }
        self
    }

    /// True once a match has played all its rounds; always false without a
    /// `[match]` block.
    pub fn done(&self) -> bool {
        self.state().done
    }

    /// The match as clients would see it; `None` without a match.
    pub fn status(&self) -> Option<&MatchStatus> {
        self.on_status()
    }

    /// The room's latest announcement.
    pub fn announcement(&self) -> Option<&Announcement> {
        self.on_status()
    }

    /// The room's teams and their scores; `None` for a free for all.
    pub fn teams(&self) -> Option<&Teams> {
        self.on_status()
    }

    /// A component of the match status entity.
    fn on_status<C: Component>(&self) -> Option<&C> {
        let world = self.app.world();
        let entity = world.get_resource::<MatchState>()?.status_entity()?;
        world.get::<C>(entity)
    }

    /// The zones and their conquest levels, in the room's order.
    pub fn zones(&mut self) -> Vec<(Zone, ZoneMeter)> {
        let world = self.app.world_mut();
        let mut query = world.query::<(&ZoneIndex, &Zone, &ZoneMeter)>();
        let mut zones: Vec<_> = query.iter(world).collect();
        zones.sort_by_key(|(index, ..)| **index);
        zones
            .into_iter()
            .map(|(_, zone, meter)| (*zone, *meter))
            .collect()
    }

    /// Finished rounds, in order.
    pub fn rounds(&self) -> &[RoundResult] {
        &self.state().rounds
    }

    /// Measurements per rider, in `riders()` order.
    pub fn stats(&self) -> Vec<&RiderStats> {
        self.state().riders.iter().map(|r| &r.stats).collect()
    }

    /// Wall-clock nanoseconds of each bot decision per rider (empty for
    /// scripted riders). Not deterministic: for cost reports only.
    pub fn think_nanos(&self) -> Vec<&[u32]> {
        self.state()
            .riders
            .iter()
            .map(|r| r.think_nanos.as_slice())
            .collect()
    }

    /// Per rider, in `riders()` order: looks on the reaction cadence, and the
    /// ones among them in a quiet world (no news, see `bots::news`).
    pub fn news_looks(&self) -> Vec<(u64, u64)> {
        self.state()
            .riders
            .iter()
            .map(|r| (r.cadence_looks, r.quiet_looks))
            .collect()
    }

    /// Wall-clock nanoseconds the bots spent per tick (all looks of the tick
    /// summed; 0 for a tick nobody looked in), one entry per tick run. Not
    /// deterministic: for cost reports only.
    pub fn tick_nanos(&self) -> &[u32] {
        &self.state().tick_nanos
    }

    /// Wall-clock nanoseconds of `simulate_riders`, one entry per tick run.
    /// Not deterministic: for cost reports only.
    pub fn sim_nanos(&self) -> &[u32] {
        &self.state().sim_nanos
    }

    /// Looks per detail level, indexed by `Level::index`.
    pub fn looks_by_level(&self) -> &[u64; Level::ALL.len()] {
        &self.state().looks_by_level
    }

    /// Hash of every bot decision so far: the oracle of `tests/decisions.rs`.
    pub fn decision_hash(&self) -> DecisionHash {
        self.state().decisions
    }

    pub fn tick(&self) -> u32 {
        self.state().tick
    }

    /// Rated eliminations so far, in tick order (see `shared::Elimination`).
    pub fn eliminations(&self) -> &[Elimination<String>] {
        &self.state().eliminations
    }

    pub fn events(&self) -> &[Event] {
        &self.state().events
    }

    pub fn size(&self) -> ArenaSize {
        self.state().size
    }

    /// The physics of the run: the arena's `SimParams` (the defaults unless the
    /// scenario has a `[physics]` table).
    pub fn params(&self) -> SimParams {
        self.state().params
    }

    /// Every death on a wall or a rider's own trail, with who forced it.
    pub fn forced(&self) -> &[ForcedDeath] {
        &self.state().forced
    }

    /// Arena boundary followed by scenario walls, as `[x1, y1, x2, y2]`.
    pub fn walls(&self) -> &[[f32; 4]] {
        &self.state().walls
    }

    pub fn riders(&self) -> Vec<RiderView> {
        self.state().views(self.app.world())
    }

    pub fn rider(&self, name: &str) -> Option<RiderView> {
        let state = self.state();
        let index = state.riders.iter().position(|r| r.name == name)?;
        Some(state.view(self.app.world(), index))
    }

    /// Each rider's deaths by cause, and kills: other riders' deaths on its
    /// trail. Rider order matches `riders()`.
    pub fn scores(&self) -> Vec<Score> {
        let state = self.state();
        let mut scores: Vec<Score> = state
            .riders
            .iter()
            .map(|r| Score {
                name: r.name.clone(),
                ..Score::default()
            })
            .collect();
        for event in &state.events {
            let EventKind::Death { cause, .. } = &event.kind else {
                continue;
            };
            if let Some(score) = scores.iter_mut().find(|s| s.name == event.rider) {
                *score.deaths.entry(cause.clone()).or_default() += 1;
            }
            let killer = cause.strip_prefix("trail:");
            if let Some(score) = scores.iter_mut().find(|s| Some(s.name.as_str()) == killer) {
                score.kills += 1;
            }
        }
        scores
    }

    /// Run until `until` (exclusive), sampling every `sample` ticks if > 0.
    pub fn run(&mut self, until: u32, sample: u32) {
        while self.tick() < until && !self.done() {
            if sample > 0 && self.tick().is_multiple_of(sample) {
                self.sample();
            }
            self.step();
        }
    }

    /// Append a `sample` event for every living rider.
    pub fn sample(&mut self) {
        let views = self.riders();
        let mut state = self.state_mut();
        for view in views {
            if !view.alive {
                continue;
            }
            let trail = shared::polyline::length(&view.trail);
            state.push(
                view.index,
                EventKind::Sample {
                    at: point(view.position),
                    heading: Heading::label(view.direction),
                    speed: round(view.speed),
                    target: round(view.target),
                    rubber: round(view.rubber),
                    sliding: view.sliding,
                    colliding: view.colliding,
                    trail: round(trail),
                },
            );
        }
    }

    /// One tick of the game: `FixedUpdate`, in the order of `game::GameSet`
    /// (respawns, the lab's inputs, `simulate_riders`, the trace, the match,
    /// the round log).
    pub fn step(&mut self) {
        self.app.world_mut().run_schedule(FixedUpdate);
        self.state_mut().tick += 1;
        #[cfg(feature = "tracy")]
        tracy_client::frame_mark();
    }
}

/// `Input`: `game` places the bots' respawns in `Spawn`; the lab's own
/// respawns (scripted, and timed outside a match) come before the inputs.
fn lab_respawns(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<LabState>| state.respawns(world));
}

/// `Input`, before `game`'s `BotDrive`: scripted inputs and the pre-tick state.
fn lab_pre_tick(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<LabState>| state.pre_tick(world));
}

/// `Input`, after `BotDrive`: what the bots' looks decided and cost, and the
/// start of the `simulate_riders` clock.
fn lab_looks(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<LabState>| state.looks(world));
}

/// `Observe`: the tick's trace (turns, deaths, rubber and slide zones, stats),
/// from the state before the simulation and the one right after it, before
/// the match retires or places anybody.
fn lab_observe(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<LabState>| state.observe(world));
}

/// `Break`: what the match did this tick (`game::MatchEvent`), as rounds and
/// round events, once `Direct` has run.
fn lab_flow(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<LabState>| state.flow(world));
}

impl LabState {
    /// Read-only view of every rider.
    fn views(&self, world: &World) -> Vec<RiderView> {
        (0..self.riders.len())
            .map(|i| self.view(world, i))
            .collect()
    }

    fn view(&self, world: &World, index: usize) -> RiderView {
        let rider = &self.riders[index];
        let mut view = RiderView {
            name: rider.name.clone(),
            index,
            team: None,
            alive: false,
            position: Vec2::ZERO,
            direction: Vec2::ZERO,
            speed: 0.0,
            target: 0.0,
            rubber: 0.0,
            sliding: false,
            colliding: false,
            trail: Vec::new(),
            deaths: rider.deaths.clone(),
            is_bot: world.get::<BotBrain>(rider.player).is_some(),
        };
        self.refresh(world, &mut view);
        view
    }

    /// Bring `view` up to the rider's present state, its trail into the
    /// view's own buffer (a tick's two views are the lab's hottest allocs).
    /// The name, the deaths and the bot flag are left as they are.
    fn refresh(&self, world: &World, view: &mut RiderView) {
        let e = self.riders[view.index].entity;
        let w = world;
        let pose = self.pose(world, view.index);
        view.team = w
            .get::<Standing>(self.riders[view.index].player)
            .and_then(|standing| standing.team);
        view.alive = pose.alive;
        view.position = pose.position;
        view.direction = pose.direction;
        view.speed = pose.speed;
        view.target = pose.target;
        view.rubber = pose.rubber;
        view.sliding = pose.sliding;
        view.colliding = pose.colliding;
        w.get::<Trail>(e).unwrap().points_f32_into(
            w.get::<Pose>(e).unwrap().position,
            self.params.trail_max_length,
            &mut view.trail,
        );
    }

    /// The rider's present state, without its trail.
    fn pose(&self, world: &World, index: usize) -> Sample {
        let e = self.riders[index].entity;
        Sample {
            alive: world.get::<Life>(e).unwrap().alive,
            position: world.get::<Pose>(e).unwrap().pos_f32(),
            direction: world.get::<Pose>(e).unwrap().heading,
            speed: world.get::<SpeedMult>(e).unwrap().0,
            target: world.get::<Drive>(e).unwrap().target_speed,
            rubber: world.get::<Drive>(e).unwrap().rubber,
            sliding: world.get::<Grinding>(e).unwrap().any(),
            colliding: world.get::<IsColliding>(e).unwrap().0,
        }
    }

    /// The run's physics at the sim's tick length.
    fn tick_params(&self) -> TickParams {
        TickParams::from(&self.params, TICK_SECS)
    }

    /// Bring back the riders that are due: those `game` placed in `Spawn`
    /// (they get their event), then the lab's own (a scripted `respawn`, or
    /// `respawn_after` outside a match).
    fn respawns(&mut self, world: &mut World) {
        let tick = self.tick;
        if self.matched {
            for index in 0..self.riders.len() {
                let entity = self.riders[index].entity;
                if self.alive_at_end[index] || !world.get::<Life>(entity).unwrap().alive {
                    continue;
                }
                let at = world.get::<Pose>(entity).unwrap().pos_f32();
                let heading = world.get::<Pose>(entity).unwrap().heading;
                self.riders[index].life_start = Some(tick);
                self.push(
                    index,
                    EventKind::Respawn {
                        at: point(at),
                        heading: Heading::label(heading),
                    },
                );
            }
        }
        for index in 0..self.riders.len() {
            let rider = &self.riders[index];
            let scripted = world
                .get::<Script>(rider.entity)
                .is_some_and(|script| script.at(tick) == Some(Action::Respawn));
            if scripted || rider.respawn_at == Some(tick) {
                self.riders[index].respawn_at = None;
                self.respawn(world, index);
            }
        }
    }

    /// A fixture's respawn of a dead rider, placed by `game` as it places the
    /// same rider anywhere else: a bot by `game::bot::place_bot`, a rider that
    /// stands in for a human by `game::respawn::place_human`. Both draw the
    /// spot (and the bot's new brain) from the game's seeded `Draws`.
    fn respawn(&mut self, world: &mut World, index: usize) {
        let (player, entity) = (self.riders[index].player, self.riders[index].entity);
        if world.get::<Life>(entity).unwrap().alive {
            self.push(index, EventKind::RespawnFailed { reason: "alive" });
            return;
        }
        let placed = if let Some(slot) = world.get::<BotBrain>(player).map(|b| b.brain.slot()) {
            let lives = world.get::<BotLives>(player).map_or(0, |lives| lives.0);
            let draws = *world.resource::<Draws>();
            game::bot::place_bot(world, player, slot, lives, draws)
        } else {
            let generation = world
                .get::<Life>(entity)
                .and_then(|life| life.generation)
                .map_or(0, |g| g.0);
            game::respawn::place_human(world, player, generation, 0)
                == shared::protocol::RespawnOutcome::Accepted
        };
        if !placed {
            self.push(
                index,
                EventKind::RespawnFailed {
                    reason: "no_safe_space",
                },
            );
            return;
        }
        self.riders[index].life_start = Some(self.tick);
        let at = world.get::<Pose>(entity).unwrap().pos_f32();
        let heading = world.get::<Pose>(entity).unwrap().heading;
        self.push(
            index,
            EventKind::Respawn {
                at: point(at),
                heading: Heading::label(heading),
            },
        );
    }

    /// The state the tick starts from. The scripted inputs (`game::script`)
    /// and the bots' (`game`'s `BotDrive`) are written by `game`.
    fn pre_tick(&mut self, world: &mut World) {
        self.paused = world
            .get_resource::<MatchState>()
            .is_some_and(|state| state.phase() == MatchPhase::Countdown);
        // The views of last tick's start, refreshed in place: the trails keep
        // their buffers.
        let mut pre = std::mem::take(&mut self.pre);
        if pre.len() == self.riders.len() {
            for view in &mut pre {
                self.refresh(world, view);
            }
        } else {
            pre = self.views(world);
        }
        self.pre = pre;
    }

    /// The tick's looks (`BotLooks`): the decision hash, the looks per level
    /// and the per-rider counts and times, then the clock of the simulation.
    fn looks(&mut self, world: &World) {
        if self.paused {
            self.tick_nanos.push(0);
            return;
        }
        let record = world.resource::<BotLooks>();
        debug_assert_eq!(
            record.tick, self.driven,
            "the drive and the lab share a clock"
        );
        debug_assert!(
            !world.resource::<BotValve>().enabled(),
            "a valve would make the decisions follow the machine's speed"
        );
        let mut summed = 0u32;
        for look in &record.looks {
            let decision = &look.decision;
            let index = self.riders.iter().position(|r| r.entity == look.entity);
            let riders = &self.riders;
            self.decisions
                .look(self.tick, index.unwrap_or(usize::MAX), decision, |bits| {
                    riders
                        .iter()
                        .position(|r| r.entity.to_bits() == bits)
                        .map_or(bits, |i| i as u64)
                });
            self.looks_by_level[decision.level.index()] += 1;
            summed = summed.saturating_add(look.nanos);
            if let Some(rider) = index.map(|i| &mut self.riders[i]) {
                rider.cadence_looks += u64::from(decision.cadence);
                rider.quiet_looks += u64::from(decision.quiet);
                rider.think_nanos.push(look.nanos);
            }
        }
        let cost = world.resource::<BotTickCost>();
        self.tick_nanos.push(match (self.server_path, cost.looked) {
            (_, 0) => 0,
            (true, _) => (f64::from(cost.ms) * 1e6) as u32,
            (false, _) => summed,
        });
        self.driven += 1;
        self.sim_started = Some(Instant::now());
    }

    /// The tick's trace, between `simulate_riders` and the match.
    fn observe(&mut self, world: &mut World) {
        if self.paused {
            self.sim_nanos.push(0);
            return;
        }
        if let Some(started) = self.sim_started.take() {
            self.sim_nanos
                .push(u32::try_from(started.elapsed().as_nanos()).unwrap_or(u32::MAX));
        }
        let tick = self.tick;
        // The sim reports what each dying rider was draining against. In a
        // match `game` reads the log too and drains it at the end of the tick.
        let deaths = world.resource::<DeathLog>().0.clone();
        if !self.matched {
            world.resource_mut::<DeathLog>().0.clear();
        }
        self.resolve_eliminations(world, &deaths);

        let pre = std::mem::take(&mut self.pre);
        let after: Vec<Sample> = (0..self.riders.len())
            .map(|i| self.pose(world, i))
            .collect();
        let heads: Vec<Option<Vec2>> = after
            .iter()
            .map(|pose| pose.alive.then_some(pose.position))
            .collect();
        for (index, before) in pre.iter().enumerate() {
            let after = &after[index];
            if !before.alive {
                continue;
            }
            if after.direction != before.direction {
                self.push(
                    index,
                    EventKind::Turn {
                        at: point(before.position),
                        heading: Heading::label(after.direction),
                    },
                );
            }
            if !after.alive {
                let rider = &mut self.riders[index];
                rider.deaths.push(before.position);
                rider.was_colliding = false;
                rider.was_sliding = false;
                rider.respawn_at = rider.respawn_after.map(|after| tick + after.max(1));
                rider.prev_nearest = None;
                if let Some(start) = rider.life_start.take() {
                    rider.stats.lifetimes.push(tick - start);
                }
                let entity = self.riders[index].entity;
                let cause = deaths
                    .iter()
                    .find(|d| d.victim == entity)
                    .map_or_else(|| "unknown".into(), |d| self.cause_label(d.cause));
                if cause == "wall" || cause == "own_trail" {
                    let by = forced::forced_by(
                        &pre,
                        &self.walls,
                        &self.events,
                        tick,
                        index,
                        &self.grid,
                        &self.tick_params(),
                    );
                    self.forced.push(ForcedDeath {
                        tick,
                        victim: index,
                        by,
                    });
                }
                self.push(
                    index,
                    EventKind::Death {
                        at: point(before.position),
                        cause,
                    },
                );
                continue;
            }
            let at = point(after.position);
            let rider = &mut self.riders[index];
            track(rider, index, after, &heads);
            let zone = (rider.was_colliding, after.colliding);
            let slide = (rider.was_sliding, after.sliding);
            rider.was_colliding = after.colliding;
            rider.was_sliding = after.sliding;
            let rubber = round(after.rubber);
            let target = round(after.target);
            match zone {
                (false, true) => self.push(index, EventKind::EnterRubberZone { at, rubber }),
                (true, false) => self.push(index, EventKind::LeaveRubberZone { at, rubber }),
                _ => {}
            }
            match slide {
                (false, true) => self.push(index, EventKind::SlideStart { at, target }),
                (true, false) => self.push(index, EventKind::SlideEnd { at, target }),
                _ => {}
            }
        }
        self.pre = pre;
    }

    /// The match's steps of this tick, as the lab's rounds and events. A round
    /// ends on the tick whose deaths decided it. The next tick is the break,
    /// the one after places the riders, then a one-tick countdown holds them,
    /// so the next round's first tick is four after the last.
    fn flow(&mut self, world: &mut World) {
        let steps: Vec<MatchEvent> = world
            .get_resource_mut::<Messages<MatchEvent>>()
            .map(|mut messages| messages.drain().collect())
            .unwrap_or_default();
        for step in steps {
            match step {
                MatchEvent::Started => {}
                MatchEvent::RoundOver { reason } => self.round_over(world, reason),
                MatchEvent::Begun { round, .. } => self.round_begun(world, round),
            }
        }
        self.alive_at_end = self
            .riders
            .iter()
            .map(|r| world.get::<Life>(r.entity).unwrap().alive)
            .collect();
        // The last round may wind down before the match is over.
        self.done |= world
            .get_resource::<MatchState>()
            .is_some_and(|state| state.phase() == MatchPhase::MatchOver);
    }

    fn round_over(&mut self, world: &World, reason: RoundEnd) {
        let state = world.resource::<MatchState>();
        let round = state.round();
        let winner = state
            .winner()
            .and_then(|name| self.riders.iter().position(|r| r.name == name));
        let end = self.tick;
        for rider in &mut self.riders {
            if let Some(start) = rider.life_start.take() {
                rider.stats.lifetimes.push(end + 1 - start);
            }
        }
        self.rounds.push(RoundResult {
            round,
            start: self.round_start,
            end,
            reason,
            winner,
        });
        self.push_match(
            EventKind::RoundEnd {
                round,
                winner: winner.map(|i| self.riders[i].name.clone()),
                reason,
            },
            end,
        );
    }

    /// Every rider was reset and placed; they ride after the countdown's tick.
    fn round_begun(&mut self, world: &World, round: u32) {
        let first = self.tick + 2;
        self.round_start = first;
        for rider in &mut self.riders {
            rider.respawn_at = None;
            rider.was_colliding = false;
            rider.was_sliding = false;
            rider.prev_nearest = None;
            rider.life_start = world
                .get::<Life>(rider.entity)
                .unwrap()
                .alive
                .then_some(first);
        }
        self.push_match(EventKind::RoundStart { round }, first);
    }

    /// Match-level event at `tick`, not tied to a rider.
    fn push_match(&mut self, kind: EventKind, tick: u32) {
        self.events.push(Event {
            tick,
            rider: String::new(),
            kind,
        });
    }

    fn push(&mut self, index: usize, kind: EventKind) {
        self.events.push(Event {
            tick: self.tick,
            rider: self.riders[index].name.clone(),
            kind,
        });
    }

    /// Turn this tick's deaths into rated eliminations, with the riders still
    /// alive at the end of the tick as the suicide field.
    fn resolve_eliminations(&mut self, world: &World, deaths: &[DeathRecord]) {
        if deaths.is_empty() {
            return;
        }
        let rated_id = |entity: Entity| {
            self.riders
                .iter()
                .find(|r| r.entity == entity)
                .map(|r| r.rated_id.clone())
        };
        let alive: Vec<String> = self
            .riders
            .iter()
            .filter(|r| world.get::<Life>(r.entity).is_some_and(|life| life.alive))
            .map(|r| r.rated_id.clone())
            .collect();
        let resolved = resolve_eliminations(deaths, rated_id, &alive);
        self.eliminations.extend(resolved);
    }

    /// Trace label for a death cause reported by the sim.
    fn cause_label(&self, cause: DeathCause) -> String {
        let name = |owner: Entity| {
            self.riders
                .iter()
                .find(|r| r.entity == owner)
                .map_or("?", |r| r.name.as_str())
        };
        match cause {
            DeathCause::Wall => "wall".into(),
            DeathCause::OwnTrail => "own_trail".into(),
            DeathCause::Trail(owner) => format!("trail:{}", name(owner)),
            DeathCause::Shot(owner) => format!("shot:{}", name(owner)),
            DeathCause::Splat(owner) => format!("splat:{}", name(owner)),
        }
    }
}

/// Fold one tick the rider ended alive into its stats.
fn track(rider: &mut LabRider, index: usize, after: &Sample, heads: &[Option<Vec2>]) {
    let nearest = heads
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != index)
        .filter_map(|(_, head)| head.map(|h| after.position.distance(h)))
        .min_by(f32::total_cmp);
    let near = nearest.is_some_and(|d| d <= IDLE_RANGE);
    let closing = matches!((nearest, rider.prev_nearest), (Some(d), Some(p)) if d < p);
    rider.prev_nearest = nearest;
    let stats = &mut rider.stats;
    stats.alive_ticks += 1;
    stats.rubber_ticks += u64::from(after.colliding);
    stats.idle_ticks += u64::from(!near && !closing);
    stats.speed_sum += f64::from(after.speed);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use scene::Rider;

    /// Six roster bots free for all, with respawns.
    fn scenario() -> Scenario {
        let roster = bots::roster::builtin().unwrap();
        let riders: Vec<Rider> = (0..6)
            .map(|i| Rider {
                name: format!("s{i}"),
                at: None,
                speed: 1.0,
                rubber: BASE_RUBBER,
                trail: Vec::new(),
                script: BTreeMap::new(),
                bot: Some(roster[i % roster.len()].clone()),
            })
            .collect();
        Scenario {
            until: 900,
            arena: None,
            physics: None,
            seed: 3,
            rules: Some(MatchRules {
                respawn: Respawn::After(240),
                ..MatchRules::default()
            }),
            tier: None,
            respawn_after: vec![None; riders.len()],
            scene: scene::Scene {
                walls: Vec::new(),
                riders,
            },
        }
    }

    #[test]
    fn the_bots_are_driven_by_games_system_and_its_valve_never_caps() {
        let scenario = scenario();
        let mut lab = Lab::new(&scenario);
        lab.run(scenario.until, 0);
        assert!(
            lab.looks_by_level().iter().sum::<u64>() > 0,
            "the bots looked"
        );
        assert!(lab.think_nanos().iter().all(|n| !n.is_empty()));
        let valve = lab.app.world().resource::<BotValve>();
        // The cap reads wall-clock cost: a capped lab would decide by the
        // machine's speed.
        assert!(!valve.enabled());
        assert_eq!(valve.capped_ticks(), 0);
    }

    #[test]
    fn a_pinned_tier_reaches_the_drive() {
        let mut pinned = scenario();
        pinned.tier = Some(TierPin::T2);
        let mut free = scenario();
        free.tier = Some(TierPin::Full);
        let hash = |scenario: &Scenario| {
            let mut lab = Lab::new(scenario);
            lab.run(scenario.until, 0);
            lab.decision_hash()
        };
        assert_ne!(hash(&pinned), hash(&free));
    }
}
