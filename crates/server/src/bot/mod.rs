//! Server-only bot management and the look → plan → emit AI loop.
//!
//! The brain itself lives in the `bots` crate; this module owns the ECS side:
//! driving (`add_drive`: `bot_brain_input` before `simulate_players` writes
//! every alive bot's `ActionState` each tick, whoever seated the bot), and the
//! match's roster (`add_bots`: spawning, respawns), plus the `BotDebug`
//! writer. A roster bot is one entity for the life of the server: it dies,
//! waits, and is placed again on a safe spot by `respawn_bots`, like a human.
//! The tutorial seats its own bots per attempt (`crate::tutorial`).

pub(crate) mod debug;
pub mod load;

use bevy::prelude::*;
use bots::Brain;
use bots::config::BotBuild;
use bots::drive::{Run, Seat, drive_with};
use bots::schedule::Level;
use bots::world::WorldSnapshotBuilder;
use lightyear::prelude::*;
use shared::TickRate;
use shared::match_rules::{RESPAWN_DELAY_SECS, RESPAWN_DELAY_TICKS};
use shared::spawn::SpawnField;
use shared::{ActionState, DisplayName, IsAlive, Player, PlayerColor, PlayerInput};

pub use bots::schedule::SchedulerConfig;
pub use debug::BotDebugConfig;
pub use load::{BotThreads, BotValve};

use crate::seed::{Draw, RiderIndex, SessionSeed};

const BOT_COLORS: [u32; 8] = [
    0xFF4444, 0x44FF44, 0x4488FF, 0xFFCC00, 0xFF44FF, 0x44FFFF, 0xFF8800, 0x8844FF,
];

/// Per-bot AI state. A respawn recreates it from the same `BotBuild`.
#[derive(Component)]
pub struct BotBrain {
    pub brain: Brain,
}

/// Ticks left before a dead bot is placed again.
#[derive(Component)]
struct RespawnIn(u32);

/// Times a roster bot was placed by [`respawn_bots`]: the life its seeded
/// draws use (absent: none yet).
#[derive(Component, Clone, Copy, Debug, Default)]
struct BotLives(u64);

/// The builds the server seats, one bot each.
#[derive(Resource)]
pub struct BotRoster(pub Vec<BotBuild>);

/// The tick the bots decide on: counts fixed ticks from server start, or from
/// the moment a director resets it (a tutorial attempt starts at 0, as a lab
/// run does). `bot_brain_input` reads it, then moves it on.
#[derive(Resource, Default)]
pub struct DriveTick(pub u32);

/// What the bots' atlas keeps from tick to tick (the room grid's trails).
#[derive(Resource, Default)]
pub struct BotMemory(pub bots::atlas::Memory);

/// Seat `roster` (may be empty) and drive it ([`add_drive`]). Dead bots are
/// placed after the humans' respawns, so both see each other. Call after
/// `add_core`.
pub fn add_bots(app: &mut App, roster: Vec<BotBuild>, debug: BotDebugConfig) {
    add_drive(app, debug);
    app.insert_resource(BotRoster(roster));
    app.add_systems(
        FixedUpdate,
        respawn_bots
            .after(crate::systems::handle_respawns)
            .before(bot_brain_input),
    );
    app.add_systems(Startup, setup_bots);
}

/// Drive every rider with a `BotBrain`, whoever seated it: staggered
/// decisions (one epoch per reaction period), input written before the shared
/// simulation.
pub fn add_drive(app: &mut App, debug: BotDebugConfig) {
    app.init_resource::<SchedulerConfig>();
    app.init_resource::<DriveTick>();
    app.init_resource::<BotMemory>();
    app.init_resource::<BotValve>();
    app.insert_resource(debug);
    app.add_systems(
        FixedUpdate,
        bot_brain_input
            .after(crate::systems::handle_respawns)
            .before(shared::simulate_players),
    );
}

/// What every server-seated rider carries (a bot, or a tutorial's scripted
/// rider): replicated identity, color and score; seat `slot` picks the color.
/// The rider starts dead until someone places it.
pub(crate) fn seat(id: String, name: String, slot: usize) -> impl Bundle {
    (
        Player,
        shared::PlayerId(id),
        DisplayName(name),
        PlayerColor(BOT_COLORS[slot % BOT_COLORS.len()]),
        shared::Score::default(),
        IsAlive(false),
        Replicate::to_clients(NetworkTarget::All),
        InterpolationTarget::to_clients(NetworkTarget::All),
    )
}

/// Spawn one bot per build of the roster, dead and due at once: `respawn_bots`
/// places them on the first fixed tick, like any later respawn.
pub fn setup_bots(
    mut commands: Commands,
    roster: Res<BotRoster>,
    debug_cfg: Res<BotDebugConfig>,
    rate: Option<Res<TickRate>>,
    seed: Option<Res<SessionSeed>>,
) {
    let hz = rate.map_or(shared::TICK_HZ, |rate| rate.hz());
    let seed = seed.as_deref().copied();
    for (slot, build) in roster.0.iter().enumerate() {
        let brain_seed = crate::seed::pick(seed, Draw::SeatBrain, 0, RiderIndex::Seat(slot));
        let entity = commands
            .spawn((
                seat(format!("bot-{}", slot + 1), build.name.clone(), slot),
                BotBrain {
                    brain: Brain::new(build.clone(), brain_seed, slot, hz),
                },
                RespawnIn(1),
            ))
            .id();
        // Inserts a default `shared::BotDebug` only when the debug gate is on;
        // the writer overwrites it on the next planning round.
        if debug_cfg.enabled {
            commands.entity(entity).insert(shared::BotDebug::default());
        }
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
/// seed its brain had (a rebuilt bot is the same rider with new knobs), a
/// longer roster seats new bots the way [`setup_bots`] does, a shorter one
/// removes the last seats. `BotMemory` starts over.
pub(crate) fn swap_roster(world: &mut World, builds: Vec<BotBuild>) -> Reseated {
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
    let session_seed = crate::seed::of(world);
    let mut done = Reseated::default();
    for (slot, build) in builds.iter().enumerate() {
        if let Some((entity, seed)) = seats.remove(&slot) {
            let mut rider = world.entity_mut(entity);
            if let Some(mut bot) = rider.get_mut::<BotBrain>() {
                bot.brain = Brain::new(build.clone(), seed, slot, hz);
            }
            rider.insert(DisplayName(build.name.clone()));
            done.rebuilt += 1;
        } else {
            let seed = crate::seed::pick(session_seed, Draw::SeatBrain, 0, RiderIndex::Seat(slot));
            let mut rider = world.spawn((
                seat(format!("bot-{}", slot + 1), build.name.clone(), slot),
                BotBrain {
                    brain: Brain::new(build.clone(), seed, slot, hz),
                },
                RespawnIn(1),
            ));
            if debug {
                rider.insert(shared::BotDebug::default());
            }
            done.added += 1;
        }
    }
    // Seats past the new roster's end.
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
    mut brains: Query<(Entity, &mut BotBrain, &IsAlive), With<Player>>,
    mut inputs: Query<&mut ActionState<PlayerInput>, With<BotBrain>>,
    samples: Option<ResMut<crate::stats::Samples>>,
    threads: Option<Res<BotThreads>>,
    mut valve: Option<ResMut<BotValve>>,
) {
    let tick = ticks.0;
    ticks.0 = tick.wrapping_add(1);

    let mut bots: Vec<_> = brains
        .iter_mut()
        .map(|(entity, brain, alive)| (entity, alive.0, brain))
        .collect();
    let mut seats: Vec<Seat> = bots
        .iter_mut()
        .map(|(entity, alive, brain)| Seat {
            entity: *entity,
            alive: *alive,
            brain: &mut brain.brain,
        })
        .collect();
    // Runner timing only (`stats`); the decisions never see it.
    let started = std::time::Instant::now();
    let run = Run {
        pin: None,
        cap: valve.as_deref().map_or(Level::Full, BotValve::cap),
        fan: threads
            .as_deref()
            .map(|threads| threads as &dyn bots::drive::Fan),
    };
    let outcome = drive_with(
        &mut seats,
        &mut memory.0,
        &builder,
        tick,
        &scheduler,
        &run,
        |look, decision| {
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
    if let Some(mut samples) = samples
        && !seats.is_empty()
    {
        samples.bot_plan(ms);
    }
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
        if let Ok(mut input) = inputs.get_mut(seat.entity) {
            input.0 = action.to_input();
        }
    }
}

/// Place dead bots again when the match allows it: the rules' respawn delay
/// after the death, the same entity gets a safe spawn (the search humans use)
/// and a fresh brain. Otherwise the round start places them. Exclusive: a
/// spawn must see the riders placed a moment ago, humans' included.
pub fn respawn_bots(world: &mut World) {
    let riders = crate::game::Riders::of(world);
    let allowed = crate::game::may_spawn(world, false, &riders);
    // The rule's own delay, else two seconds of the session's ticks.
    let default_delay = world
        .get_resource::<TickRate>()
        .map_or(RESPAWN_DELAY_TICKS, |rate| rate.ticks(RESPAWN_DELAY_SECS));
    let delay = world
        .get_resource::<crate::game::MatchState>()
        .and_then(|state| state.rules().respawn.delay())
        .unwrap_or(default_delay);
    let seed = crate::seed::of(world);
    // In seat order, so seeded respawns of one tick place in the same order
    // whatever the entities' order.
    let mut bots: Vec<(usize, Entity, bool, Option<u32>, u64)> = world
        .query_filtered::<(
            Entity,
            &BotBrain,
            &IsAlive,
            Option<&RespawnIn>,
            Option<&BotLives>,
        ), With<Player>>()
        .iter(world)
        .map(|(entity, bot, alive, timer, lives)| {
            let lives = lives.map_or(0, |lives| lives.0);
            (bot.brain.slot(), entity, alive.0, timer.map(|t| t.0), lives)
        })
        .collect();
    if seed.is_some() {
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
        let (life, rider) = (lives + 1, RiderIndex::Seat(slot));
        let spot = crate::seed::pick(seed, Draw::RespawnSpot, life, rider);
        let spawn = SpawnField::with_living(world).and_then(|mut field| {
            let spawn = field.place(spot)?;
            Some(field.placed(&spawn))
        });
        let mut bot = world.entity_mut(entity);
        let Some(spawn) = spawn else {
            warn!(?entity, "Bot respawn: no safe spawn, trying again later");
            bot.insert(RespawnIn(default_delay));
            continue;
        };
        bot.insert((spawn, BotLives(life)));
        bot.remove::<RespawnIn>();
        if let Some(mut bot) = bot.get_mut::<BotBrain>() {
            bot.brain = bot
                .brain
                .reborn(crate::seed::pick(seed, Draw::RespawnBrain, life, rider));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An arena and one dead bot due at once, in a round with respawns.
    fn arena_with_bot() -> (World, Entity) {
        let mut world = World::new();
        world.insert_resource(crate::game::Respawns::ByMatch);
        world.insert_resource(crate::game::MatchState::in_round(shared::MatchRules {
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
        let bot = world
            .spawn((
                Player,
                BotBrain {
                    brain: Brain::new(build, 1, 0, shared::TICK_HZ),
                },
                IsAlive(false),
                RespawnIn(1),
            ))
            .id();
        (world, bot)
    }

    #[test]
    fn a_dead_bot_is_placed_again_as_the_same_entity_on_a_safe_spot() {
        let (mut world, bot) = arena_with_bot();
        let rival = world
            .spawn((
                Player,
                IsAlive(true),
                shared::Position(bevy::math::DVec2::new(200.0, 0.0)),
                shared::Trail::new(bevy::math::DVec2::new(200.0, 0.0)),
            ))
            .id();
        respawn_bots(&mut world);
        assert!(world.get::<IsAlive>(bot).unwrap().0);
        assert!(world.get::<RespawnIn>(bot).is_none());
        let at = world.get::<shared::Position>(bot).unwrap().pos_f32();
        let heading = world.get::<shared::Direction>(bot).unwrap().0;
        let rival_at = world.get::<shared::Position>(rival).unwrap().pos_f32();
        let spawn = shared::spawn::SafeSpawn {
            position: at,
            direction: heading,
        };
        let walls: Vec<_> = shared::arena_walls(shared::ARENA_WIDTH, shared::ARENA_HEIGHT)
            .iter()
            .map(|w| [Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])])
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
        let (mut world, bot) = arena_with_bot();
        respawn_bots(&mut world);
        // Alive for far longer than the old auto-cycle: same entity, same place.
        let at = world.get::<shared::Position>(bot).unwrap().pos_f32();
        for _ in 0..4000 {
            respawn_bots(&mut world);
        }
        assert_eq!(world.get::<shared::Position>(bot).unwrap().pos_f32(), at);
        // It dies: it stays dead for the delay, then comes back.
        world.entity_mut(bot).insert(IsAlive(false));
        for _ in 0..RESPAWN_DELAY_TICKS - 1 {
            respawn_bots(&mut world);
            assert!(!world.get::<IsAlive>(bot).unwrap().0);
        }
        respawn_bots(&mut world);
        assert!(world.get::<IsAlive>(bot).unwrap().0);
        assert_eq!(
            world
                .query_filtered::<Entity, With<BotBrain>>()
                .iter(&world)
                .count(),
            1
        );
    }
}
