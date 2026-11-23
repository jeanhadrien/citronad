//! The lab world: the real `simulate_players` system in a bare ECS world, as
//! the server runs it, plus scripted or bot inputs, respawns and an event log.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemState;
use bots::Brain;
use bots::drive::{Fan, Job, Run, Seat, drive, drive_with};
use bots::schedule::{Level, SchedulerConfig, Tier};
use bots::world::WorldSnapshotBuilder;
use glam::Vec2;
use scene::brain_seed;
use serde::Serialize;
use shared::spawn::{SpawnField, placed_at};
use shared::*;

use crate::decisions::DecisionHash;
use crate::forced;
use crate::scenario::{Action, Heading, Scenario, TierPin};
use crate::stats::{IDLE_RANGE, RiderStats, RoundResult};

/// `LAB_SERVER_PATH=<threads>`: the bots decide through `drive_with`, as the
/// server's system does, and a tick's time is the whole call (snapshot, atlas
/// and looks). 0 or 1: looks in order; more: looks on a pool of that many
/// threads. Use `--threads 1` so games do not compete. Timing only; the
/// decisions do not depend on it.
struct ServerPath(Option<rayon::ThreadPool>);

impl ServerPath {
    fn new(threads: usize) -> Self {
        Self((threads > 1).then(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("a thread pool")
        }))
    }
}

impl Fan for ServerPath {
    fn each(&self, jobs: &mut [Job<'_>], work: &(dyn Fn(&mut Job<'_>) + Sync)) {
        use rayon::prelude::*;
        if let Some(pool) = &self.0 {
            pool.install(|| jobs.par_iter_mut().for_each(work));
        }
    }
}

fn env_server_path() -> Option<Arc<ServerPath>> {
    static PATH: std::sync::OnceLock<Option<Arc<ServerPath>>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let threads: usize = std::env::var("LAB_SERVER_PATH").ok()?.parse().ok()?;
        Some(Arc::new(ServerPath::new(threads)))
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
    entity: Entity,
    commands: BTreeMap<u32, Action>,
    /// Spawn seed; each placement adds `lives`, like the server's generation.
    seed: u64,
    lives: u64,
    deaths: Vec<Vec2>,
    was_colliding: bool,
    was_sliding: bool,
    bot: Option<Brain>,
    /// Identity in the rating pool: the bot build id, or the rider's name.
    rated_id: String,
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

pub struct Lab {
    world: World,
    schedule: Schedule,
    snapshot: SystemState<WorldSnapshotBuilder<'static, 'static>>,
    scheduler: SchedulerConfig,
    riders: Vec<LabRider>,
    size: ArenaSize,
    /// The bots' grid over the arena (the forced-kill measure floods it).
    grid: bots::space::Grid,
    /// The arena's physics, as spawned (the defaults until a scenario sets them).
    params: SimParams,
    walls: Vec<[f32; 4]>,
    tick: u32,
    events: Vec<Event>,
    forced: Vec<ForcedDeath>,
    eliminations: Vec<Elimination<String>>,
    /// The match, when the scenario has a `[match]` block. The lab chains the
    /// rounds with no break.
    flow: Option<MatchFlow>,
    tier: Option<Tier>,
    round_start: u32,
    done: bool,
    rounds: Vec<RoundResult>,
    /// Wall-clock nanoseconds the bots spent on each tick run so far: the sum
    /// of that tick's looks, 0 for a tick without any. Not deterministic.
    tick_nanos: Vec<u32>,
    /// Looks per detail level (`Level::index`).
    looks_by_level: [u64; Level::ALL.len()],
    /// What the bots' atlas keeps from tick to tick.
    memory: bots::atlas::Memory,
    /// Hash of every decision so far (see `decisions`).
    decisions: DecisionHash,
    /// Decide as the server does (see [`ServerPath`]).
    path: Option<Arc<ServerPath>>,
    /// Per rider: counts as a human for the match rules (see `with_humans`).
    humans: Vec<bool>,
    /// Wall-clock nanoseconds of each tick's `simulate_players`. Not
    /// deterministic: for cost reports only.
    sim_nanos: Vec<u32>,
}

impl Lab {
    pub fn new(scenario: &Scenario) -> Self {
        Self::with_seed(scenario, scenario.seed)
    }

    /// Like `new`, with `seed` in place of the scenario's own.
    pub fn with_seed(scenario: &Scenario, seed: u64) -> Self {
        let size = scenario
            .arena
            .map_or_else(ArenaSize::default, |[width, height]| ArenaSize {
                width,
                height,
            });
        let mut walls = arena_walls(size.width, size.height);
        walls.extend(scenario.scene.walls.iter().copied());

        let mut world = World::new();
        world.insert_resource(SimulationRole::Server);
        world.insert_resource(DeathLog::default());
        let params = scenario.physics.unwrap_or(SimParams::DEFAULT);
        world.spawn((Arena, size, params, WallSegments(walls.clone())));
        let mut schedule = Schedule::default();
        schedule.add_systems(simulate_players);

        let specs = &scenario.scene.riders;
        let mut riders: Vec<LabRider> = Vec::with_capacity(specs.len());
        let mut field = SpawnField::walls(&mut world).expect("the arena was just spawned");
        let placements = scenario
            .scene
            .place(&mut field, seed, shared::TICK_HZ)
            .unwrap_or_else(|e| panic!("{e}"));
        for ((spec, respawn_after), placement) in
            specs.iter().zip(&scenario.respawn_after).zip(placements)
        {
            let entity = world.spawn((Player, placed_at(&placement.start))).id();
            let bot = placement.brain;
            riders.push(LabRider {
                name: spec.name.clone(),
                entity,
                commands: spec.script.clone(),
                seed: placement.seed,
                lives: placement.lives,
                deaths: Vec::new(),
                was_colliding: false,
                was_sliding: false,
                rated_id: bot
                    .as_ref()
                    .map_or_else(|| spec.name.clone(), |b| b.build.rating_id()),
                bot,
                respawn_after: scenario
                    .rules
                    .map_or(*respawn_after, |rules| rules.respawn.delay()),
                respawn_at: None,
                life_start: Some(0),
                prev_nearest: None,
                stats: RiderStats::default(),
                think_nanos: Vec::new(),
                cadence_looks: 0,
                quiet_looks: 0,
            });
        }

        let snapshot = SystemState::new(&mut world);
        let mut lab = Self {
            world,
            schedule,
            snapshot,
            scheduler: SchedulerConfig::default(),
            riders,
            size,
            grid: bots::space::Grid::for_arena(size).0,
            params,
            walls,
            tick: 0,
            events: Vec::new(),
            forced: Vec::new(),
            eliminations: Vec::new(),
            flow: scenario.rules.map(|rules| {
                MatchFlow::in_round(MatchRules {
                    intermission: 0,
                    ..rules
                })
            }),
            tier: scenario.tier.map(TierPin::tier),
            round_start: 0,
            done: false,
            rounds: Vec::new(),
            tick_nanos: Vec::new(),
            looks_by_level: [0; Level::ALL.len()],
            memory: bots::atlas::Memory::default(),
            decisions: DecisionHash::default(),
            path: env_server_path(),
            humans: vec![false; specs.len()],
            sim_nanos: Vec::new(),
        };
        if let Some(round) = lab.flow.as_ref().map(MatchFlow::round) {
            lab.push_match(EventKind::RoundStart { round });
        }
        lab
    }

    /// Decide through `drive_with` as the server does: looks in order for
    /// `threads` < 2, else on a pool of that many threads. The decisions are
    /// the same; the time of a tick is the whole call, atlas included.
    #[must_use]
    pub fn with_server_path(mut self, threads: usize) -> Self {
        self.path = Some(Arc::new(ServerPath::new(threads)));
        self
    }

    /// The last `count` riders count as humans for the match rules (stand-ins
    /// a bot or a script plays): a round with `no_human_left` ends when the
    /// last of them is out, as on the server. Without it the lab has no
    /// humans.
    #[must_use]
    pub fn with_humans(mut self, count: usize) -> Self {
        let first = self.humans.len().saturating_sub(count);
        for (i, human) in self.humans.iter_mut().enumerate() {
            *human = i >= first;
        }
        self
    }

    /// True once a match has played all its rounds; always false without a
    /// `[match]` block.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Finished rounds, in order.
    pub fn rounds(&self) -> &[RoundResult] {
        &self.rounds
    }

    /// Measurements per rider, in `riders()` order.
    pub fn stats(&self) -> Vec<&RiderStats> {
        self.riders.iter().map(|r| &r.stats).collect()
    }

    /// Wall-clock nanoseconds of each bot decision per rider (empty for
    /// scripted riders). Not deterministic: for cost reports only.
    pub fn think_nanos(&self) -> Vec<&[u32]> {
        self.riders
            .iter()
            .map(|r| r.think_nanos.as_slice())
            .collect()
    }

    /// Per rider, in `riders()` order: looks on the reaction cadence, and the
    /// ones among them in a quiet world (no news, see `bots::news`).
    pub fn news_looks(&self) -> Vec<(u64, u64)> {
        self.riders
            .iter()
            .map(|r| (r.cadence_looks, r.quiet_looks))
            .collect()
    }

    /// Wall-clock nanoseconds the bots spent per tick (all looks of the tick
    /// summed; 0 for a tick nobody looked in), one entry per tick run. Not
    /// deterministic: for cost reports only.
    pub fn tick_nanos(&self) -> &[u32] {
        &self.tick_nanos
    }

    /// Wall-clock nanoseconds of `simulate_players`, one entry per tick run.
    /// Not deterministic: for cost reports only.
    pub fn sim_nanos(&self) -> &[u32] {
        &self.sim_nanos
    }

    /// Looks per detail level, indexed by `Level::index`.
    pub fn looks_by_level(&self) -> &[u64; Level::ALL.len()] {
        &self.looks_by_level
    }

    /// Hash of every bot decision so far: the oracle of `tests/decisions.rs`.
    pub fn decision_hash(&self) -> DecisionHash {
        self.decisions
    }

    pub fn tick(&self) -> u32 {
        self.tick
    }

    /// Rated eliminations so far, in tick order (see `shared::Elimination`).
    pub fn eliminations(&self) -> &[Elimination<String>] {
        &self.eliminations
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn size(&self) -> ArenaSize {
        self.size
    }

    /// The physics of the run: the arena's `SimParams` (the defaults unless the
    /// scenario has a `[physics]` table).
    pub fn params(&self) -> SimParams {
        self.params
    }

    /// The run's physics at the sim's tick length.
    fn tick_params(&self) -> TickParams {
        TickParams::from(&self.params, TICK_SECS)
    }

    /// Every death on a wall or a rider's own trail, with who forced it.
    pub fn forced(&self) -> &[ForcedDeath] {
        &self.forced
    }

    /// Arena boundary followed by scenario walls, as `[x1, y1, x2, y2]`.
    pub fn walls(&self) -> &[[f32; 4]] {
        &self.walls
    }

    pub fn riders(&self) -> Vec<RiderView> {
        (0..self.riders.len()).map(|i| self.view(i)).collect()
    }

    pub fn rider(&self, name: &str) -> Option<RiderView> {
        let index = self.riders.iter().position(|r| r.name == name)?;
        Some(self.view(index))
    }

    fn view(&self, index: usize) -> RiderView {
        let rider = &self.riders[index];
        let e = rider.entity;
        let w = &self.world;
        RiderView {
            name: rider.name.clone(),
            index,
            alive: w.get::<IsAlive>(e).unwrap().0,
            position: w.get::<Position>(e).unwrap().f32(),
            direction: w.get::<Direction>(e).unwrap().0,
            speed: w.get::<SpeedMult>(e).unwrap().0,
            target: w.get::<TargetSpeedMult>(e).unwrap().0,
            rubber: w.get::<Rubber>(e).unwrap().0,
            sliding: w.get::<Grinding>(e).unwrap().any(),
            colliding: w.get::<IsColliding>(e).unwrap().0,
            trail: {
                let mut points = Vec::new();
                w.get::<Trail>(e).unwrap().points_f32_into(
                    w.get::<Position>(e).unwrap().0,
                    self.params().trail_max_length,
                    &mut points,
                );
                points
            },
            deaths: rider.deaths.clone(),
            is_bot: rider.bot.is_some(),
        }
    }

    /// Each rider's deaths by cause, and kills: other riders' deaths on its
    /// trail. Rider order matches `riders()`.
    pub fn scores(&self) -> Vec<Score> {
        let mut scores: Vec<Score> = self
            .riders
            .iter()
            .map(|r| Score {
                name: r.name.clone(),
                ..Score::default()
            })
            .collect();
        for event in &self.events {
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
        while self.tick < until && !self.done {
            if sample > 0 && self.tick.is_multiple_of(sample) {
                self.sample();
            }
            self.step();
        }
    }

    /// Append a `sample` event for every living rider.
    pub fn sample(&mut self) {
        for view in self.riders() {
            if !view.alive {
                continue;
            }
            let trail = shared::polyline::length(&view.trail);
            self.push(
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

    /// One server tick, in the server's order: respawns, then bot decisions
    /// and scripted inputs, then `simulate_players`.
    pub fn step(&mut self) {
        let tick = self.tick;
        for index in 0..self.riders.len() {
            let rider = &self.riders[index];
            let scripted = rider.commands.get(&tick) == Some(&Action::Respawn);
            if scripted || rider.respawn_at == Some(tick) {
                self.riders[index].respawn_at = None;
                self.respawn(index);
            }
        }

        let decided = self.decide_bots();
        let pre = self.riders();
        for (rider, decided) in self.riders.iter().zip(decided) {
            // Inputs are one-shot: a tick without a command must hold, or a
            // lingering turn would spin the rider.
            let input = match (decided, rider.commands.get(&tick)) {
                (Some(input), _) => input,
                (None, Some(Action::Left)) => PlayerInput::TurnLeft,
                (None, Some(Action::Right)) => PlayerInput::TurnRight,
                _ => PlayerInput::None,
            };
            self.world
                .get_mut::<ActionState<PlayerInput>>(rider.entity)
                .unwrap()
                .0 = input;
        }

        let started = Instant::now();
        self.schedule.run(&mut self.world);
        self.sim_nanos
            .push(u32::try_from(started.elapsed().as_nanos()).unwrap_or(u32::MAX));
        // The sim reports what each dying rider was draining against.
        let deaths = std::mem::take(&mut self.world.resource_mut::<DeathLog>().0);
        self.resolve_eliminations(&deaths);

        let heads: Vec<Option<Vec2>> = (0..self.riders.len()).map(|i| self.head(i)).collect();
        for (index, before) in pre.iter().enumerate() {
            let after = self.view(index);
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
            track(rider, &after, &heads);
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
        let next_round = self.close_round();
        self.tick += 1;
        #[cfg(feature = "tracy")]
        tracy_client::frame_mark();
        if next_round {
            self.begin_round();
        }
    }

    /// Living rider's head, `None` when dead.
    fn head(&self, index: usize) -> Option<Vec2> {
        let e = self.riders[index].entity;
        self.world
            .get::<IsAlive>(e)
            .unwrap()
            .0
            .then(|| self.world.get::<Position>(e).unwrap().f32())
    }

    /// End the round if the match flow says so, after the tick's deaths.
    /// Returns whether the next round begins (the flow has no break here).
    fn close_round(&mut self) -> bool {
        if self.flow.is_none() {
            return false;
        }
        let alive: Vec<Entity> = self
            .riders
            .iter()
            .filter(|r| self.world.get::<IsAlive>(r.entity).unwrap().0)
            .map(|r| r.entity)
            .collect();
        let flow = self.flow.as_mut().expect("checked above");
        let humans = self.humans.iter().filter(|&&human| human).count();
        let humans_alive = self
            .riders
            .iter()
            .zip(&self.humans)
            .filter(|&(r, &human)| human && alive.contains(&r.entity))
            .count();
        let roster = Roster {
            riders: self.riders.len(),
            humans,
            alive: &alive,
            humans_alive,
        };
        let MatchStep::RoundOver { reason, winner } = flow.advance(&roster) else {
            return false;
        };
        let round = flow.round();
        let finished = flow.phase() == MatchPhase::MatchOver;
        if !finished {
            let next = flow.advance(&roster);
            assert_eq!(next, MatchStep::Begin { new_match: false });
        }
        let winner = winner.and_then(|entity| self.riders.iter().position(|r| r.entity == entity));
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
        self.push_match(EventKind::RoundEnd {
            round,
            winner: winner.map(|i| self.riders[i].name.clone()),
            reason,
        });
        self.done = finished;
        !finished
    }

    /// Reset every rider and place them again for the flow's round, one after
    /// the other with a new seed: only walls and the heads already placed count
    /// (every trail is gone).
    fn begin_round(&mut self) {
        let round = self.flow.as_ref().expect("a match").round();
        self.round_start = self.tick;
        let mut field = SpawnField::walls(&mut self.world).expect("the arena exists");
        for rider in &mut self.riders {
            let seed = rider.seed.wrapping_add(rider.lives);
            rider.lives += 1;
            let spawn = field
                .place(seed)
                .unwrap_or_else(|| panic!("{}: no safe spawn", rider.name));
            if let Some(brain) = &mut rider.bot {
                *brain = brain.reborn_for_round(brain_seed(rider.seed, rider.lives));
            }
            rider.respawn_at = None;
            rider.was_colliding = false;
            rider.was_sliding = false;
            rider.prev_nearest = None;
            rider.life_start = Some(self.tick);
            self.world
                .entity_mut(rider.entity)
                .insert(field.placed(&spawn));
        }
        self.push_match(EventKind::RoundStart { round });
    }

    /// The bots' decisions for this tick (see `bots::drive`), timed one by
    /// one. Returns each rider's input, `None` for scripted riders.
    fn decide_bots(&mut self) -> Vec<Option<PlayerInput>> {
        let alive: Vec<bool> = self
            .riders
            .iter()
            .map(|r| self.world.get::<IsAlive>(r.entity).unwrap().0)
            .collect();
        let mut at = Vec::new();
        let mut seats = Vec::new();
        for (i, (rider, alive)) in self.riders.iter_mut().zip(alive).enumerate() {
            if let Some(brain) = rider.bot.as_mut() {
                at.push(i);
                seats.push(Seat {
                    entity: rider.entity,
                    alive,
                    brain,
                });
            }
        }
        let builder = self
            .snapshot
            .get(&self.world)
            .expect("snapshot queries are infallible");
        let mut nanos: Vec<(Entity, u32)> = Vec::new();
        let mut cadence: Vec<(Entity, bool, bool)> = Vec::new();
        let seat_of: Vec<(Entity, usize)> = at
            .iter()
            .zip(&seats)
            .map(|(&i, seat)| (seat.entity, i))
            .collect();
        let tick = self.tick;
        let (decisions, looks) = (&mut self.decisions, &mut self.looks_by_level);
        if let Some(path) = self.path.clone() {
            let run = Run {
                pin: self.tier,
                cap: Level::Full,
                fan: path.0.is_some().then_some(&*path as &dyn Fan),
            };
            let started = Instant::now();
            let outcome = drive_with(
                &mut seats,
                &mut self.memory,
                &builder,
                tick,
                &self.scheduler,
                &run,
                |look, decision| {
                    let rider = seat_of
                        .iter()
                        .find(|(entity, _)| *entity == look.entity)
                        .map_or(usize::MAX, |&(_, i)| i);
                    decisions.look(tick, rider, decision);
                    looks[decision.level.index()] += 1;
                    cadence.push((look.entity, decision.cadence, decision.quiet));
                },
            );
            let spent = u32::try_from(started.elapsed().as_nanos()).unwrap_or(u32::MAX);
            self.tick_nanos
                .push(if outcome.looked > 0 { spent } else { 0 });
            let mut inputs: Vec<Option<PlayerInput>> = vec![None; self.riders.len()];
            for (&i, action) in at.iter().zip(outcome.actions) {
                inputs[i] = Some(action.to_input());
            }
            for (entity, on_cadence, quiet) in cadence {
                if let Some(rider) = self.riders.iter_mut().find(|r| r.entity == entity) {
                    rider.cadence_looks += u64::from(on_cadence);
                    rider.quiet_looks += u64::from(quiet);
                }
            }
            return inputs;
        }
        let actions = drive(
            &mut seats,
            &mut self.memory,
            &builder,
            tick,
            &self.scheduler,
            self.tier,
            |mut look| {
                let started = Instant::now();
                let decision = look.act();
                let spent = u32::try_from(started.elapsed().as_nanos()).unwrap_or(u32::MAX);
                nanos.push((look.entity, spent));
                let rider = seat_of
                    .iter()
                    .find(|(entity, _)| *entity == look.entity)
                    .map_or(usize::MAX, |&(_, i)| i);
                decisions.look(tick, rider, &decision);
                looks[decision.level.index()] += 1;
                cadence.push((look.entity, decision.cadence, decision.quiet));
                decision
            },
        );
        self.tick_nanos.push(
            nanos
                .iter()
                .fold(0u32, |sum, &(_, spent)| sum.saturating_add(spent)),
        );
        let mut inputs: Vec<Option<PlayerInput>> = vec![None; self.riders.len()];
        for (&i, action) in at.iter().zip(actions) {
            inputs[i] = Some(action.to_input());
        }
        for (entity, on_cadence, quiet) in cadence {
            if let Some(rider) = self.riders.iter_mut().find(|r| r.entity == entity) {
                rider.cadence_looks += u64::from(on_cadence);
                rider.quiet_looks += u64::from(quiet);
            }
        }
        for (entity, spent) in nanos {
            if let Some(rider) = self.riders.iter_mut().find(|r| r.entity == entity) {
                rider.think_nanos.push(spent);
            }
        }
        inputs
    }

    /// Match-level event, not tied to a rider.
    fn push_match(&mut self, kind: EventKind) {
        self.events.push(Event {
            tick: self.tick,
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
    fn resolve_eliminations(&mut self, deaths: &[DeathRecord]) {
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
            .filter(|r| self.world.get::<IsAlive>(r.entity).is_some_and(|a| a.0))
            .map(|r| r.rated_id.clone())
            .collect();
        let resolved = resolve_eliminations(deaths, rated_id, &alive);
        self.eliminations.extend(resolved);
    }

    /// Trace label for a death cause reported by the sim.
    fn cause_label(&self, cause: DeathCause) -> String {
        match cause {
            DeathCause::Wall => "wall".into(),
            DeathCause::OwnTrail => "own_trail".into(),
            DeathCause::Trail(owner) => {
                let name = self
                    .riders
                    .iter()
                    .find(|r| r.entity == owner)
                    .map_or("?", |r| r.name.as_str());
                format!("trail:{name}")
            }
        }
    }

    /// Put a dead rider back among the living, as the server's respawn does.
    fn respawn(&mut self, index: usize) {
        let entity = self.riders[index].entity;
        if self.world.get::<IsAlive>(entity).unwrap().0 {
            self.push(index, EventKind::RespawnFailed { reason: "alive" });
            return;
        }
        let mut field = SpawnField::with_living(&mut self.world).expect("the arena exists");
        // The server seeds with entity bits + life; the lab uses a stable
        // name hash (plus the scenario seed) so runs replay identically.
        let rider = &mut self.riders[index];
        let seed = rider.seed.wrapping_add(rider.lives);
        rider.lives += 1;
        // The server respawns a bot as a fresh entity with a fresh brain.
        if let Some(brain) = &mut rider.bot {
            *brain = brain.reborn(brain_seed(rider.seed, rider.lives));
        }
        let Some(spawn) = field.place(seed) else {
            self.push(
                index,
                EventKind::RespawnFailed {
                    reason: "no_safe_space",
                },
            );
            return;
        };
        self.riders[index].life_start = Some(self.tick);
        self.world.entity_mut(entity).insert(field.placed(&spawn));
        self.push(
            index,
            EventKind::Respawn {
                at: point(spawn.position),
                heading: Heading::label(spawn.direction),
            },
        );
    }
}

/// Fold one tick the rider ended alive into its stats.
fn track(rider: &mut LabRider, after: &RiderView, heads: &[Option<Vec2>]) {
    let nearest = heads
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != after.index)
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
