//! Seeded server matches: with `[session] seed` in the config, every draw the
//! server makes alone (bot brains, bot and human spawn spots, round-start
//! spots) is one function of the seed, what is drawn, the round or life, and
//! the rider's index, so a match with the same config and seed replays.
//! Without a seed every draw is `rand` (production does not change).
//!
//! The rider index is the bot's seat or the human's admission order, never
//! entity bits: those follow spawn order, which differs from run to run.
//! `LifeGeneration` stays random: it names a life on the wire, it decides
//! nothing. Network timing (when a human's packet lands) is outside: a seed
//! fixes what the server decides, not when people act. This is the server's
//! derivation; the lab keeps its own (`scene::{rider_seed, brain_seed}`), so
//! one seed does not give the same spots in both runners.

use bevy::prelude::*;

/// The session's seed (`[session] seed`); absent: `rand`.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionSeed(pub u64);

/// What a draw is for. The discriminant enters the hash: never reorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draw {
    /// A seated bot's first brain (`setup_bots`, a seat added by a roster swap).
    SeatBrain = 1,
    /// A bot's brain when it rides again in a round (`reborn`).
    RespawnBrain = 2,
    /// A bot's brain at a round start (`reborn_for_round`).
    RoundBrain = 3,
    /// A bot's spot when it rides again in a round.
    RespawnSpot = 4,
    /// Any rider's spot at a round start.
    RoundSpot = 5,
    /// A human's spot on a respawn (or a first placement outside a round start).
    HumanSpot = 6,
}

/// Who a draw is for: a bot by its seat, a human by its admission order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiderIndex {
    Seat(usize),
    Admitted(u64),
}

/// A human's place in the order of admissions (0 for the first admitted),
/// the index its seeded draws use.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionOrder(pub u64);

/// The draw `what` for `rider` in its `count`-th round or life, from `seed`:
/// a SplitMix64 finalizer over each input in turn.
pub fn draw(seed: u64, what: Draw, count: u64, rider: RiderIndex) -> u64 {
    let (kind, index) = match rider {
        RiderIndex::Seat(seat) => (1, seat as u64),
        RiderIndex::Admitted(order) => (2, order),
    };
    [what as u64, count, kind, index]
        .into_iter()
        .fold(mix(seed), |hash, part| mix(hash ^ mix(part)))
}

/// The seeded draw when the session has a seed, else a random one.
pub fn pick(seed: Option<SessionSeed>, what: Draw, count: u64, rider: RiderIndex) -> u64 {
    match seed {
        Some(SessionSeed(seed)) => draw(seed, what, count, rider),
        None => rand::random(),
    }
}

/// The session's seed in `world`, if it has one.
pub fn of(world: &World) -> Option<SessionSeed> {
    world.get_resource::<SessionSeed>().copied()
}

/// SplitMix64's finalizer: a bijection that spreads every input bit.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draw_depends_on_every_input_and_nothing_else() {
        let base = draw(7, Draw::RoundSpot, 3, RiderIndex::Seat(2));
        assert_eq!(base, draw(7, Draw::RoundSpot, 3, RiderIndex::Seat(2)));
        for other in [
            draw(8, Draw::RoundSpot, 3, RiderIndex::Seat(2)),
            draw(7, Draw::RoundBrain, 3, RiderIndex::Seat(2)),
            draw(7, Draw::RoundSpot, 4, RiderIndex::Seat(2)),
            draw(7, Draw::RoundSpot, 3, RiderIndex::Seat(3)),
            draw(7, Draw::RoundSpot, 3, RiderIndex::Admitted(2)),
        ] {
            assert_ne!(base, other);
        }
        assert_eq!(
            pick(
                Some(SessionSeed(7)),
                Draw::RoundSpot,
                3,
                RiderIndex::Seat(2)
            ),
            base
        );
    }
}

/// A server match replays: the real match systems in a bare world (no
/// network), the official config's rules and roster, a stub human.
#[cfg(test)]
mod replay {
    use bevy::ecs::system::RunSystemOnce;
    use shared::{
        ActionState, Arena, ArenaSize, DeathLog, Direction, DisplayName, IsAlive, LifeGeneration,
        MatchPhase, NetParams, Player, PlayerInput, Position, Score, SimParams, SimulationRole,
        WallSegments, arena_walls,
    };

    use super::*;
    use crate::bot::{BotBrain, BotDebugConfig, BotMemory, BotRoster, BotValve, DriveTick};
    use crate::game::{MatchState, Respawns};
    use crate::systems::Human;

    /// A bot's tick: seat, alive, pose, input.
    type Seen = (usize, bool, Vec2, Vec2, PlayerInput);

    /// More ticks than the official config's countdown and round.
    const MAX_TICKS: u32 = 12_000;

    fn stub_human(world: &mut World) {
        world.spawn((
            Player,
            Human,
            AdmissionOrder(0),
            // Random on purpose: the wire's life id decides nothing.
            LifeGeneration::for_session(rand::random()),
            IsAlive(false),
            Score::default(),
            DisplayName("stub".into()),
        ));
    }

    /// Play the official config until its first round is over; `shuffle`
    /// spawns the entities in another order, with other bits.
    fn play(seed: Option<u64>, shuffle: bool) -> Vec<Vec<Seen>> {
        let config = crate::config::ServerConfig::official().unwrap();
        let mut world = World::new();
        if shuffle {
            for _ in 0..5 {
                world.spawn_empty();
            }
            stub_human(&mut world);
        }
        if let Some(seed) = seed {
            world.insert_resource(SessionSeed(seed));
        }
        world.insert_resource(Respawns::ByMatch);
        world.insert_resource(MatchState::new(config.rules(shared::TICK_HZ).unwrap()));
        world.insert_resource(SimulationRole::Server);
        world.init_resource::<DeathLog>();
        world.init_resource::<crate::elimination::Eliminations>();
        world.init_resource::<crate::turns::TurnRules>();
        world.init_resource::<crate::bot::SchedulerConfig>();
        world.init_resource::<DriveTick>();
        world.init_resource::<BotMemory>();
        world.insert_resource(BotValve::off());
        world.insert_resource(BotDebugConfig::default());
        world.insert_resource(BotRoster(config.game.roster().unwrap()));
        let size = ArenaSize::default();
        world.spawn((
            Arena,
            size,
            SimParams::DEFAULT,
            NetParams::DEFAULT,
            WallSegments(arena_walls(size.width, size.height)),
        ));
        world.run_system_once(crate::bot::setup_bots).unwrap();
        if !shuffle {
            stub_human(&mut world);
        }
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                crate::bot::respawn_bots,
                crate::bot::bot_brain_input,
                shared::simulate_players,
                crate::game::count_scores,
                crate::elimination::resolve_deaths,
                crate::game::advance_match,
            )
                .chain(),
        );
        let mut trace = Vec::new();
        let mut played = false;
        for _ in 0..MAX_TICKS {
            schedule.run(&mut world);
            let playing = world.resource::<MatchState>().phase() == MatchPhase::Playing;
            if played && !playing {
                return trace;
            }
            played |= playing;
            let mut tick: Vec<Seen> = world
                .query::<(
                    &BotBrain,
                    &IsAlive,
                    Option<&Position>,
                    Option<&Direction>,
                    Option<&ActionState<PlayerInput>>,
                )>()
                .iter(&world)
                .map(|(bot, alive, at, heading, input)| {
                    (
                        bot.brain.slot(),
                        alive.0,
                        at.map_or(Vec2::NAN, |p| p.pos_f32()),
                        heading.map_or(Vec2::ZERO, |d| d.0),
                        input.map_or(PlayerInput::None, |i| i.0),
                    )
                })
                .collect();
            tick.sort_by_key(|seen| seen.0);
            trace.push(tick);
        }
        panic!("the first round never ended in {MAX_TICKS} ticks");
    }

    /// Where each bot started the round.
    fn starts(trace: &[Vec<Seen>]) -> Vec<Vec2> {
        let first = trace
            .iter()
            .find(|tick| tick.iter().all(|seen| seen.1))
            .expect("every bot rode");
        first.iter().map(|seen| seen.2).collect()
    }

    #[test]
    fn one_seed_replays_the_bots_decisions_and_spawns_tick_by_tick() {
        let one = play(Some(42), false);
        let two = play(Some(42), true);
        assert!(one.len() > 100, "a round of {} ticks", one.len());
        assert!(one.iter().flatten().any(|seen| seen.4 != PlayerInput::None));
        // Vec2 NaN never equals itself: compare the bits.
        let bits = |trace: &[Vec<Seen>]| -> Vec<Vec<(usize, bool, [u32; 4], PlayerInput)>> {
            trace
                .iter()
                .map(|tick| {
                    tick.iter()
                        .map(|&(slot, alive, at, heading, input)| {
                            let b = |v: f32| v.to_bits();
                            (
                                slot,
                                alive,
                                [b(at.x), b(at.y), b(heading.x), b(heading.y)],
                                input,
                            )
                        })
                        .collect()
                })
                .collect()
        };
        assert_eq!(bits(&one), bits(&two));
        // Another seed places the bots elsewhere.
        assert_ne!(starts(&one), starts(&play(Some(43), false)));
        // Without a seed the spots follow the entities, as before: the same
        // world spawned in another order places differently.
        assert_ne!(starts(&play(None, false)), starts(&play(None, true)));
    }
}
