//! Seeded server matches: with `[session] seed` in the config, every draw the
//! server makes alone (bot brains, bot and human spawn spots, round-start
//! spots) is one function of the seed, what is drawn, the round or life, and
//! the rider's index, so a match with the same config and seed replays.
//! Without a seed every draw is `rand` (production does not change).
//!
//! The math (`Draw`, `RiderIndex`, `JoinOrder`, `draw`) and the `Draws`
//! resource live in `game::draws`; the server owns the config's seed
//! (`SessionSeed`) and the entropy (`rand`). Network timing (when a human's
//! packet lands) is outside: a seed fixes what the server decides, not when
//! people act. `LifeGeneration` stays random: it names a life on the wire.

use bevy::prelude::*;

use game::draws::Draws;

/// The session's seed (`[session] seed`); absent: `rand`.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionSeed(pub u64);

/// Put the game's [`Draws`] on the app: seeded when the config has a seed,
/// else `rand`. Also keeps the seed as [`SessionSeed`].
pub fn install(app: &mut App, seed: Option<u64>) {
    match seed {
        Some(seed) => {
            app.insert_resource(SessionSeed(seed));
            app.insert_resource(Draws::Seeded(seed));
        }
        None => {
            app.insert_resource(Draws::Entropy(rand::random));
        }
    }
}

/// A server match replays: the real match systems in a bare world (no
/// network), the official config's rules and roster, a stub human.
#[cfg(test)]
mod replay {
    use bevy::ecs::system::RunSystemOnce;
    use shared::{
        ActionState, Arena, ArenaSize, DeathLog, Life, LifeGeneration, MatchPhase, NetParams, Pawn,
        Player, PlayerInput, Profile, SimParams, SimulationRole, Standing, WallSegments,
        arena_walls,
    };

    use super::*;
    use game::bot::{BotBrain, BotDebugConfig, BotMemory, BotRoster, BotValve, DriveTick};
    use game::draws::JoinOrder;
    use game::player::{Human, Respawns};
    use game::round::MatchState;

    /// A bot's tick: seat, alive, pose, input.
    type Seen = (usize, bool, Vec2, Vec2, PlayerInput);

    /// More ticks than the official config's countdown and round.
    const MAX_TICKS: u32 = 12_000;

    fn stub_human(world: &mut World) {
        game::rider::spawn_player(
            world,
            (
                Player,
                Human,
                JoinOrder(0),
                Standing::default(),
                Profile::named("stub"),
            ),
            // Random on purpose: the wire's life id decides nothing.
            Some(LifeGeneration::for_session(rand::random())),
        );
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
        match seed {
            Some(seed) => {
                world.insert_resource(SessionSeed(seed));
                world.insert_resource(Draws::Seeded(seed));
            }
            None => {
                world.insert_resource(Draws::Entropy(rand::random));
            }
        }
        world.insert_resource(Respawns::ByMatch);
        let mode = config.load_mode(shared::TICK_HZ).unwrap();
        world.insert_resource(MatchState::new(*mode.setup.match_rules().unwrap()));
        world.insert_resource(SimulationRole::Server);
        world.init_resource::<DeathLog>();
        world.init_resource::<crate::elimination::Eliminations>();
        world.init_resource::<game::bot::SchedulerConfig>();
        world.init_resource::<DriveTick>();
        world.init_resource::<game::bot::BotTickCost>();
        world.init_resource::<BotMemory>();
        world.insert_resource(BotValve::off());
        world.insert_resource(BotDebugConfig::default());
        world.insert_resource(BotRoster(mode.roster));
        let size = ArenaSize::default();
        world.spawn((
            Arena,
            size,
            SimParams::DEFAULT,
            NetParams::DEFAULT,
            WallSegments(arena_walls(size.width, size.height)),
        ));
        world.run_system_once(game::bot::setup_bots).unwrap();
        if !shuffle {
            stub_human(&mut world);
        }
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                game::bot::respawn_bots,
                // Held during a countdown, as the app's sets hold them.
                game::bot::bot_brain_input.run_if(game::round::sim_running),
                shared::simulate_riders.run_if(game::round::sim_running),
                game::round::count_scores,
                crate::elimination::resolve_deaths,
                game::round::advance_match,
                game::round::publish_status,
                // `game` drains the log at the end of the tick.
                game::round::drain_deaths,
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
            let bots: Vec<(usize, Entity)> = world
                .query::<(&BotBrain, &Pawn)>()
                .iter(&world)
                .map(|(bot, pawn)| (bot.brain.slot(), pawn.get()))
                .collect();
            let mut tick: Vec<Seen> = bots
                .into_iter()
                .map(|(slot, rider)| {
                    let rider = world.entity(rider);
                    let life = rider.get::<Life>().unwrap();
                    let pose = rider.get::<shared::Pose>();
                    let input = rider.get::<ActionState<PlayerInput>>();
                    (
                        slot,
                        life.alive,
                        pose.map_or(Vec2::NAN, |p| p.pos_f32()),
                        pose.map_or(Vec2::ZERO, |p| p.heading),
                        input.map_or(PlayerInput::default(), |i| i.0),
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
        assert!(
            one.iter()
                .flatten()
                .any(|seen| seen.4 != PlayerInput::default())
        );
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
        // Without a seed the spots follow the entities: the same world spawned in
        // another order places differently.
        assert_ne!(starts(&play(None, false)), starts(&play(None, true)));
    }
}
