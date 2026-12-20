//! Bot seats and the look → plan → emit AI loop, as ECS systems.
//!
//! The brain itself lives in the `bots` crate; this module owns the ECS side:
//! driving (`add_drive`: `bot_brain_input` before `simulate_riders` writes
//! every alive bot's `ActionState` each tick, whoever seated the bot), the
//! seats (`seat`, `setup_bots`, `swap_roster`) and the `BotDebug` writer. A
//! roster bot is one player (its brain, its seat) and one rider for the life of
//! the game: the rider dies, waits, and is placed again on a safe spot, like a
//! human's (`RespawnIn`, `BotLives`; the runner's respawn system does it). A director may seat its own bots per
//! attempt (the tutorial).
//!
//! What a runner brings: the debug gate ([`BotDebugConfig`]), a [`BotFan`]
//! (parallel looks), a [`BotValve`] (load cap), a [`BotPin`] (fixed detail
//! level) and [`Draws`]. The cost of each tick is left in [`BotTickCost`] for the
//! runner's own figures; a runner that wants every look (its decision, its
//! cost) inserts [`BotLooks`].

pub mod debug;
pub mod valve;

use bevy_app::{App, FixedUpdate, Startup};
use bevy_ecs::prelude::*;
use bevy_platform::sync::OnceLock;
use bevy_platform::time::Instant;
use bots::config::BotBuild;
use bots::drive::{Fan, Run, Seat, drive_with};
use bots::schedule::{Level, Tier};
use bots::world::WorldSnapshotBuilder;
use bots::{Brain, Decision};
use shared::TickRate;
use shared::match_rules::{RESPAWN_DELAY_SECS, RESPAWN_DELAY_TICKS};
use shared::spawn::SpawnField;
use shared::{
    ActionState, Life, Pawn, Player, PlayerColor, PlayerInput, Profile, Rider, RiderShape, Standing,
};
use tracing::{debug, info, warn};

pub use bots::schedule::SchedulerConfig;
pub use debug::BotDebugConfig;
pub use valve::BotValve;

use crate::GameSet;
use crate::draws::{Draw, Draws, RiderIndex};
use crate::player::Players;
use crate::round::{MatchState, may_spawn};

pub const BOT_COLORS: [u32; 8] = [
    0xFF4444, 0x44FF44, 0x4488FF, 0xFFCC00, 0xFF44FF, 0x44FFFF, 0xFF8800, 0x8844FF,
];

/// Per-bot AI state, on the bot's player. A respawn recreates it from the
/// same `BotBuild`.
#[derive(Component)]
pub struct BotBrain {
    pub brain: Brain,
}

/// Ticks left before a dead bot is placed again. On the player.
#[derive(Component)]
pub struct RespawnIn(pub u32);

/// Times a roster bot was placed again: the life its seeded draws use
/// (absent: none yet). On the player.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct BotLives(pub u64);

/// The builds a game seats, one bot each.
#[derive(Resource)]
pub struct BotRoster(pub Vec<BotBuild>);

/// The tick the bots decide on: counts fixed ticks from the start, or from
/// the moment a director resets it (a tutorial attempt starts at 0, as a lab
/// run does). `bot_brain_input` reads it, then moves it on.
#[derive(Resource, Default)]
pub struct DriveTick(pub u32);

/// What the bots' atlas keeps from tick to tick (the room grid's trails).
#[derive(Resource, Default)]
pub struct BotMemory(pub bots::atlas::Memory);

/// The runner's way to run the bots' looks in parallel (the server's rayon
/// pool). Absent: the looks run in the system, in order. The decisions do not
/// depend on it.
#[derive(Resource)]
pub struct BotFan(Box<dyn Fan + Send + Sync>);

impl BotFan {
    pub fn new(fan: impl Fan + Send + 'static) -> Self {
        Self(Box::new(fan))
    }

    fn as_fan(&self) -> &dyn Fan {
        &*self.0
    }
}

/// What the last tick of [`bot_brain_input`] cost: the whole look-plan-emit
/// (snapshot, atlas and every look), in milliseconds, and the looks run.
/// Written every tick, read by the runner's figures.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct BotTickCost {
    pub ms: f32,
    pub looked: usize,
}

/// Opt-in record of the looks of the last tick of [`bot_brain_input`], for a
/// runner that measures or hashes the decisions (the lab). Insert it to turn
/// the record, and the per-look clock, on; without it the drive pays for
/// neither. Cleared and refilled every tick, in the order of the looks (seat
/// slot), whatever the threads did.
#[derive(Resource, Default)]
pub struct BotLooks {
    /// The tick the looks are of ([`DriveTick`] before it moved on).
    pub tick: u32,
    pub looks: Vec<BotLook>,
}

/// One look of a tick: who (the bot's rider), what it decided and what it
/// cost.
pub struct BotLook {
    pub entity: Entity,
    pub decision: Decision,
    /// Wall-clock nanoseconds of the look (the planner's `act`). Timing only.
    pub nanos: u32,
}

/// Fixes the detail level of every look (the planner's tier) instead of
/// letting it follow the number of riders alive. Absent: it follows them.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct BotPin(pub Option<Tier>);

/// Nanoseconds on a monotonic clock, for [`BotLook::nanos`]: cost figures
/// only, the decisions never read it.
fn clock_nanos() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    u64::try_from(ORIGIN.get_or_init(Instant::now).elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// Marks an app whose bots are driven, so [`add_drive`] runs once.
#[derive(Resource)]
struct DriveAdded;

/// The set of the system that writes the bots' input ([`add_drive`]): a runner
/// orders it after its own respawns.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BotDrive;

/// Drive the rider of every player with a `BotBrain`, whoever seated it: staggered
/// decisions (one epoch per reaction period), input written before the shared
/// simulation (`BotDrive`, in `GameSet::Input`, after the runner's human input
/// and the scripts it orders before the set).
///
/// Once per app: a second call (the tutorial's systems and the practice's
/// both ask for it) does nothing, and the first call's `debug` stays.
pub fn add_drive(app: &mut App, debug: BotDebugConfig) {
    if app.world().contains_resource::<DriveAdded>() {
        return;
    }
    app.insert_resource(DriveAdded);
    crate::configure_sets(app);
    app.configure_sets(FixedUpdate, BotDrive.in_set(GameSet::Input));
    app.init_resource::<SchedulerConfig>();
    app.init_resource::<DriveTick>();
    app.init_resource::<BotMemory>();
    app.init_resource::<BotValve>();
    app.init_resource::<BotTickCost>();
    app.insert_resource(debug);
    app.add_systems(
        FixedUpdate,
        bot_brain_input
            .in_set(BotDrive)
            .before(shared::simulate_riders)
            // Bots do not think while a countdown holds the sim.
            .run_if(crate::round::sim_running),
    );
}

/// Seat `roster` (may be empty) at startup and drive it ([`add_drive`]). Dead
/// bots are placed in `GameSet::Spawn` ([`respawn_bots`]); the runner orders its
/// human respawns before that system, so both see each other.
pub fn add_bots(app: &mut App, roster: Vec<BotBuild>, debug: BotDebugConfig) {
    add_drive(app, debug);
    add_bots_systems(app);
    app.insert_resource(BotRoster(roster));
    app.add_systems(Startup, setup_bots);
}

/// The roster's respawns, once at build: [`respawn_bots`] runs only while a
/// [`BotRoster`] exists, so a runner that seats a roster on demand (the
/// client's practice) calls [`seat_roster`] and [`unseat_roster`] at runtime.
/// The driving is [`add_drive`]'s (call it too, once).
pub fn add_bots_systems(app: &mut App) {
    crate::configure_sets(app);
    app.add_systems(
        FixedUpdate,
        respawn_bots
            .in_set(GameSet::Spawn)
            .run_if(resource_exists::<BotRoster>),
    );
}

/// What every seated player carries (a bot, or a tutorial's scripted rider):
/// identity, color and score; seat `slot` picks the color. Its rider
/// (`crate::rider::rider`, no generation) starts dead until someone places it.
/// The runner adds whatever the network needs.
pub fn seat(id: String, name: String, slot: usize) -> impl Bundle {
    (
        Player,
        crate::player::Seated,
        shared::PlayerId(id),
        Profile {
            name,
            color: PlayerColor(BOT_COLORS[slot % BOT_COLORS.len()]),
            shape: RiderShape::default(),
        },
        Standing::default(),
    )
}

/// Spawn one bot per build of the roster, dead and due at once: the runner's
/// respawn system places them on the first fixed tick, like any later respawn.
pub fn setup_bots(world: &mut World) {
    let roster = world.resource::<BotRoster>().0.clone();
    seat_roster(world, roster);
}

/// Seat `roster` (may be empty) now: the [`BotRoster`] resource, and one bot
/// per build, dead and due at once. Reads the world's [`Draws`], [`TickRate`]
/// (the brains convert seconds at it) and [`BotDebugConfig`] (a default
/// `shared::BotDebug` goes on each seat only when the gate is on; the writer
/// overwrites it on the next planning round), which [`add_drive`] inserted.
pub fn seat_roster(world: &mut World, roster: Vec<BotBuild>) {
    let hz = world
        .get_resource::<TickRate>()
        .map_or(shared::TICK_HZ, |rate| rate.hz());
    let draws = *world.resource::<Draws>();
    let debug = world
        .get_resource::<BotDebugConfig>()
        .is_some_and(|cfg| cfg.enabled);
    for (slot, build) in roster.iter().enumerate() {
        spawn_bot(world, build, slot, hz, draws, debug);
    }
    world.insert_resource(BotRoster(roster));
}

/// Take the roster away: the seats (players, with their riders) are the
/// runner's to despawn. The bots' clock
/// and memory start over for the next game.
pub fn unseat_roster(world: &mut World) {
    world.remove_resource::<BotRoster>();
    world.insert_resource(DriveTick::default());
    world.insert_resource(BotMemory::default());
    world.insert_resource(BotValve::default());
}

/// One seat: a dead bot due at once, brain seeded from the seat.
fn spawn_bot(world: &mut World, build: &BotBuild, slot: usize, hz: f64, draws: Draws, debug: bool) {
    let seed = draws.pick(Draw::SeatBrain, 0, RiderIndex::Seat(slot));
    let (_, rider) = crate::rider::spawn_player(
        world,
        (
            seat(format!("bot-{}", slot + 1), build.name.clone(), slot),
            BotBrain {
                brain: Brain::new(build.clone(), seed, slot, hz),
            },
            RespawnIn(1),
        ),
        None,
    );
    if debug {
        world.entity_mut(rider).insert(shared::BotDebug::default());
    }
}

/// What [`swap_roster`] did to the seats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reseated {
    /// Seats whose brain was rebuilt from the new build.
    pub rebuilt: usize,
    /// Seats added (the new roster is longer).
    pub added: usize,
    /// Seats removed (the new roster is shorter).
    pub removed: usize,
}

/// Replace the room's roster in the world, at a break (every rider is
/// retired): the bot in seat `i` gets a brain rebuilt from build `i`, with the
/// seed its brain had (a rebuilt bot is the same player with new knobs), a
/// longer roster seats new bots the way [`setup_bots`] does, a shorter one
/// removes the last seats. `BotMemory` starts over.
pub fn swap_roster(world: &mut World, builds: Vec<BotBuild>) -> Reseated {
    let mut seats: std::collections::BTreeMap<usize, (Entity, u64)> = world
        .query_filtered::<(Entity, &BotBrain), With<Player>>()
        .iter(world)
        .map(|(entity, bot)| (bot.brain.slot(), (entity, bot.brain.seed())))
        .collect();
    let debug = world
        .get_resource::<BotDebugConfig>()
        .is_some_and(|cfg| cfg.enabled);
    // The brains convert the roster's seconds at the session's rate.
    let hz = world
        .get_resource::<TickRate>()
        .map_or(shared::TICK_HZ, |rate| rate.hz());
    let draws = *world.resource::<Draws>();
    let mut done = Reseated::default();
    for (slot, build) in builds.iter().enumerate() {
        if let Some((entity, seed)) = seats.remove(&slot) {
            let mut player = world.entity_mut(entity);
            if let Some(mut bot) = player.get_mut::<BotBrain>() {
                bot.brain = Brain::new(build.clone(), seed, slot, hz);
            }
            if let Some(mut profile) = player.get_mut::<Profile>() {
                profile.name = build.name.clone();
            }
            done.rebuilt += 1;
        } else {
            spawn_bot(world, build, slot, hz, draws, debug);
            done.added += 1;
        }
    }
    // Seats past the new roster's end (their riders go with them).
    for (entity, _) in seats.into_values() {
        world.despawn(entity);
        done.removed += 1;
    }
    world.insert_resource(BotRoster(builds));
    world.insert_resource(BotMemory::default());
    done
}

/// Look → plan → emit for every alive bot, through `bots::drive`: the
/// decisions are the bots', this system adds the logs and the debug overlay.
pub fn bot_brain_input(
    mut commands: Commands,
    debug_cfg: Res<BotDebugConfig>,
    scheduler: Res<SchedulerConfig>,
    mut ticks: ResMut<DriveTick>,
    mut memory: ResMut<BotMemory>,
    builder: WorldSnapshotBuilder,
    mut brains: Query<(&mut BotBrain, &Pawn), With<Player>>,
    mut riders: Query<(&Life, &mut ActionState<PlayerInput>), With<Rider>>,
    mut cost: ResMut<BotTickCost>,
    fan: Option<Res<BotFan>>,
    mut valve: Option<ResMut<BotValve>>,
    pin: Option<Res<BotPin>>,
    mut record: Option<ResMut<BotLooks>>,
) {
    let tick = ticks.0;
    ticks.0 = tick.wrapping_add(1);

    // A bot looks as its rider: the snapshot names riders.
    let mut bots: Vec<_> = brains
        .iter_mut()
        .filter_map(|(brain, pawn)| {
            let (life, _) = riders.get(pawn.get()).ok()?;
            Some((pawn.get(), life.alive, brain))
        })
        .collect();
    // In seat order, not the query's: a respawn moves a bot to another
    // archetype and so within the query, and the planner's room-wide choices
    // (the strategic map, the budget) read the seats in the order given.
    bots.sort_by_key(|(entity, _, brain)| (brain.brain.slot(), *entity));
    let mut seats: Vec<Seat> = bots
        .iter_mut()
        .map(|(entity, alive, brain)| Seat {
            entity: *entity,
            alive: *alive,
            brain: &mut brain.brain,
        })
        .collect();
    // Runner timing only (`BotTickCost`); the decisions never see it.
    let started = Instant::now();
    if let Some(record) = record.as_deref_mut() {
        record.tick = tick;
        record.looks.clear();
    }
    let run = Run {
        pin: pin.as_deref().and_then(|pin| pin.0),
        cap: valve.as_deref().map_or(Level::Full, BotValve::cap),
        fan: fan.as_deref().map(BotFan::as_fan),
        clock: record.is_some().then_some(clock_nanos as fn() -> u64),
    };
    let outcome = drive_with(
        &mut seats,
        &mut memory.0,
        &builder,
        tick,
        &scheduler,
        &run,
        |look, decision| {
            if let Some(record) = record.as_deref_mut() {
                record.looks.push(BotLook {
                    entity: look.entity,
                    decision: decision.clone(),
                    nanos: look.nanos,
                });
            }
            let Some(report) = &decision.report else {
                return;
            };
            debug!(
                bot = %look.brain.build.name,
                kind = ?report.kind,
                mode = ?report.mode,
                action = ?decision.action,
                area = report.area,
                open = report.open,
                scores = ?report.scores,
                "bot plan"
            );
            if debug_cfg.enabled {
                let snapshot = debug::build_debug(
                    report,
                    look.world,
                    look.index,
                    decision.action,
                    &look.brain.build.knobs,
                );
                debug::insert_if_enabled(&mut commands, &debug_cfg, look.entity, snapshot);
            }
        },
    );
    // The grid the bots made for the arena (once per arena size).
    match memory.0.take_note() {
        Some(bots::space::GridNote::Coarsened { cell, bytes }) => warn!(
            cell,
            estimated_bytes = bytes,
            "Bots: the arena is too large for the bot grid ceiling, the cell side grew"
        ),
        Some(bots::space::GridNote::NotFinite) => {
            warn!("Bots: the arena size is not a number, the bots see the smallest grid");
        }
        None => {}
    }
    // The whole look-plan-emit of the tick: snapshot, atlas and every look.
    let ms = started.elapsed().as_secs_f32() * 1000.0;
    *cost = BotTickCost {
        ms,
        looked: outcome.looked,
    };
    if outcome.looked > 0
        && let Some(valve) = valve.as_deref_mut()
        && let Some(cap) = valve.observe(ms)
    {
        info!(
            cap = cap.name(),
            average_ms = valve.average_ms(),
            "Bot detail level cap changed"
        );
    }
    let actions = outcome.actions;
    for (seat, action) in seats.iter().zip(actions) {
        if let Ok((_, mut input)) = riders.get_mut(seat.entity) {
            input.0 = action.to_input();
        }
    }
}

/// Place dead bots again when the match allows it: the rules' respawn delay
/// after the death, the same rider gets a safe spawn (the search humans use)
/// and the player a fresh brain. Otherwise the round start places them. Exclusive: a
/// spawn must see the riders placed a moment ago, humans' included.
pub fn respawn_bots(world: &mut World) {
    let draws = *world.resource::<Draws>();
    // In seat order, so seeded respawns of one tick place in the same order
    // whatever the entities' order.
    let seats: Vec<(usize, Entity, Entity, Option<u32>, u64)> = world
        .query_filtered::<(
            Entity,
            &BotBrain,
            &Pawn,
            Option<&RespawnIn>,
            Option<&BotLives>,
        ), With<Player>>()
        .iter(world)
        .map(|(entity, bot, pawn, timer, lives)| {
            let lives = lives.map_or(0, |lives| lives.0);
            (
                bot.brain.slot(),
                entity,
                pawn.get(),
                timer.map(|t| t.0),
                lives,
            )
        })
        .collect();
    let mut bots: Vec<(usize, Entity, bool, Option<u32>, u64)> = seats
        .into_iter()
        .map(|(slot, entity, rider, timer, lives)| {
            let alive = world.get::<Life>(rider).is_some_and(|life| life.alive);
            (slot, entity, alive, timer, lives)
        })
        .collect();
    // Every bot rides and none waits: nothing to place or to cancel (most
    // ticks of a round), so the roster and the rules are not read.
    if bots
        .iter()
        .all(|&(_, _, alive, timer, _)| alive && timer.is_none())
    {
        return;
    }
    let players = Players::of(world);
    let allowed = may_spawn(world, false, &players);
    // The rule's own delay, else two seconds of the session's ticks.
    let default_delay = world
        .get_resource::<TickRate>()
        .map_or(RESPAWN_DELAY_TICKS, |rate| rate.ticks(RESPAWN_DELAY_SECS));
    let delay = world
        .get_resource::<MatchState>()
        .and_then(|state| state.rules().respawn.delay())
        .unwrap_or(default_delay);
    if draws.is_seeded() {
        bots.sort_by_key(|&(slot, entity, ..)| (slot, entity));
    }
    for (slot, entity, alive, timer, lives) in bots {
        if alive || !allowed {
            if timer.is_some() {
                world.entity_mut(entity).remove::<RespawnIn>();
            }
            continue;
        }
        let left = timer.unwrap_or(delay).saturating_sub(1);
        if left > 0 {
            world.entity_mut(entity).insert(RespawnIn(left));
            continue;
        }
        if !place_bot(world, entity, slot, lives, draws) {
            warn!(?entity, "Bot respawn: no safe spawn, trying again later");
            world.entity_mut(entity).insert(RespawnIn(default_delay));
        }
    }
}

/// Place the rider of the dead bot `entity` (a player in seat `slot`, placed
/// again `lives` times so far) on a safe spawn, the search humans use, with a
/// fresh brain: the spot and the
/// brain come from `draws` for its next life. The rules' delay and whether the
/// match allows it are the caller's ([`respawn_bots`]; a runner that brings a
/// bot back by its own schedule calls this). `false`, with nothing changed,
/// when there is no safe spot.
pub fn place_bot(world: &mut World, entity: Entity, slot: usize, lives: u64, draws: Draws) -> bool {
    let (life, rider) = (lives + 1, RiderIndex::Seat(slot));
    let spot = draws.pick(Draw::RespawnSpot, life, rider);
    let layout = world
        .get_resource::<crate::round::MatchState>()
        .map(|s| s.spawn_layout().clone())
        .unwrap_or_default();
    let team = world
        .get::<shared::Standing>(entity)
        .and_then(|standing| standing.team);
    let spawn = SpawnField::with_living(world).and_then(|mut field| {
        let spawn = field.place_by(&layout, team, usize::MAX, spot)?;
        Some(field.placed(&spawn, None))
    });
    let (Some(spawn), Some(pawn)) = (spawn, crate::rider::rider_of(world, entity)) else {
        return false;
    };
    world.entity_mut(pawn).insert(spawn);
    let mut bot = world.entity_mut(entity);
    bot.insert(BotLives(life));
    bot.remove::<RespawnIn>();
    if let Some(mut bot) = bot.get_mut::<BotBrain>() {
        bot.brain = bot
            .brain
            .reborn(draws.pick(Draw::RespawnBrain, life, rider));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::Respawns;
    use crate::rider::rider_of;

    /// An arena and one dead bot due at once, in a round with respawns:
    /// (world, the bot's rider).
    fn arena_with_bot() -> (World, Entity) {
        let mut world = World::new();
        world.insert_resource(Respawns::ByMatch);
        world.insert_resource(Draws::Entropy(|| 7));
        world.insert_resource(MatchState::in_round(shared::MatchRules {
            respawn: shared::Respawn::After(RESPAWN_DELAY_TICKS),
            ..shared::MatchRules::default()
        }));
        world.spawn((
            shared::Arena,
            shared::ArenaSize::default(),
            shared::WallSegments(shared::arena_walls(
                shared::ARENA_WIDTH,
                shared::ARENA_HEIGHT,
            )),
        ));
        let build = bots::roster::builtin().unwrap().remove(0);
        let (bot, _) = crate::rider::spawn_player(
            &mut world,
            (
                Player,
                BotBrain {
                    brain: Brain::new(build, 1, 0, shared::TICK_HZ),
                },
                RespawnIn(1),
            ),
            None,
        );
        (world, bot)
    }

    #[test]
    fn a_dead_bot_is_placed_again_as_the_same_entity_on_a_safe_spot() {
        let (mut world, player) = arena_with_bot();
        let bot = rider_of(&world, player).unwrap();
        let rival = world
            .spawn((
                Rider,
                Life::living(None),
                shared::Pose::new(glam::DVec2::new(200.0, 0.0), glam::Vec2::X),
                shared::Trail::new(glam::DVec2::new(200.0, 0.0)),
            ))
            .id();
        respawn_bots(&mut world);
        assert!(world.get::<Life>(bot).unwrap().alive);
        assert!(world.get::<RespawnIn>(player).is_none());
        let at = world.get::<shared::Pose>(bot).unwrap().pos_f32();
        let heading = world.get::<shared::Pose>(bot).unwrap().heading;
        let rival_at = world.get::<shared::Pose>(rival).unwrap().pos_f32();
        let spawn = shared::spawn::SafeSpawn {
            position: at,
            direction: heading,
        };
        let walls: Vec<_> = shared::arena_walls(shared::ARENA_WIDTH, shared::ARENA_HEIGHT)
            .iter()
            .map(|w| [glam::Vec2::new(w[0], w[1]), glam::Vec2::new(w[2], w[3])])
            .collect();
        assert!(shared::spawn::spawn_is_safe(
            &shared::spawn::SpawnRules::DEFAULT,
            spawn,
            shared::ArenaSize::default(),
            &walls,
            &[rival_at]
        ));
        assert_eq!(
            world
                .query_filtered::<Entity, With<BotBrain>>()
                .iter(&world)
                .count(),
            1
        );
    }

    #[test]
    fn a_bot_waits_after_its_death_and_is_never_replaced_while_alive() {
        let (mut world, player) = arena_with_bot();
        let bot = rider_of(&world, player).unwrap();
        respawn_bots(&mut world);
        // Alive for far longer than a death delay: same entity, same place.
        let at = world.get::<shared::Pose>(bot).unwrap().pos_f32();
        for _ in 0..4000 {
            respawn_bots(&mut world);
        }
        assert_eq!(world.get::<shared::Pose>(bot).unwrap().pos_f32(), at);
        // It dies: it stays dead for the delay, then comes back.
        world.get_mut::<Life>(bot).unwrap().alive = false;
        for _ in 0..RESPAWN_DELAY_TICKS - 1 {
            respawn_bots(&mut world);
            assert!(!world.get::<Life>(bot).unwrap().alive);
        }
        respawn_bots(&mut world);
        assert!(world.get::<Life>(bot).unwrap().alive);
        assert_eq!(
            world
                .query_filtered::<Entity, With<BotBrain>>()
                .iter(&world)
                .count(),
            1
        );
    }
}
