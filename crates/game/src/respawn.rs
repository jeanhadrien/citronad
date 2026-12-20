//! Placing a human: the rules half of a respawn. The runner resolves who asks
//! (the server maps a link to its player, checks the link is connected, logs
//! and replies); this module decides whether the player's rider may live again
//! and where.
//!
//! A runner's loop, in `GameSet::Spawn` before the bots: [`allowed`] once,
//! [`place_waiting`] for the humans never placed, then [`request`] for each
//! respawn asked, passing the same `allowed` to both so one tick sees one
//! answer.

use bevy_ecs::prelude::*;
use shared::protocol::RespawnOutcome;
use shared::spawn::SpawnField;
use shared::{Life, LifeGeneration, Player};

use crate::draws::{Draw, Draws, JoinOrder, RiderIndex};
use crate::player::{Human, InitialSpawn, Players};
use crate::rider::rider_of;

/// Human players waiting for their first placement, with their rider's
/// current life, in no particular order ([`place_waiting`] sorts them and
/// places them).
pub fn waiting_for_first_spawn(world: &mut World) -> Vec<(Entity, u128)> {
    let waiting: Vec<Entity> = world
        .query_filtered::<Entity, (With<Human>, With<InitialSpawn>)>()
        .iter(world)
        .collect();
    waiting
        .into_iter()
        // A human always has a generation; one without cannot be asked for.
        .filter_map(|player| {
            let life = world.get::<Life>(rider_of(world, player)?)?;
            Some((player, life.generation?.0))
        })
        .collect()
}

/// Whether the match lets a human be placed now ([`crate::round::may_spawn`]
/// over the world's riders). The runner computes it once per tick, before
/// placing anyone, and passes it to [`place_waiting`] and [`request`].
pub fn allowed(world: &mut World) -> bool {
    let players = Players::of(world);
    crate::round::may_spawn(world, true, &players)
}

/// Place every human still waiting for its first spawn, when `allowed`
/// (nothing changes otherwise), in join order ([`JoinOrder`]). `place` is the runner's
/// attempt for one human (its player and current life): `None` when the
/// runner cannot resolve it yet (the human keeps `InitialSpawn` and waits),
/// `Some(outcome)` once attempted, whatever the outcome: `InitialSpawn` goes
/// and a refused human asks by itself later. Returns the attempts for the
/// runner to log.
pub fn place_waiting(
    world: &mut World,
    allowed: bool,
    mut place: impl FnMut(&mut World, Entity, u128) -> Option<RespawnOutcome>,
) -> Vec<(Entity, RespawnOutcome)> {
    if !allowed {
        return Vec::new();
    }
    let mut waiting = waiting_for_first_spawn(world);
    // Each placement sees the riders placed before it: the order is the join
    // order (entity bits as a tiebreak only), so a seeded match replays.
    waiting.sort_by_key(|&(entity, _)| (world.get::<JoinOrder>(entity).map(|o| o.0), entity));
    let mut attempts = Vec::new();
    for (entity, generation) in waiting {
        if let Some(outcome) = place(world, entity, generation) {
            world.entity_mut(entity).remove::<InitialSpawn>();
            attempts.push((entity, outcome));
        }
    }
    attempts
}

/// A respawn the runner resolved to the human player `entity`: [`place_human`] when
/// `allowed`, else `WaitForNextRound` with nothing changed.
pub fn request(
    world: &mut World,
    entity: Entity,
    generation: u128,
    fallback_base: u64,
    allowed: bool,
) -> RespawnOutcome {
    if allowed {
        place_human(world, entity, generation, fallback_base)
    } else {
        RespawnOutcome::WaitForNextRound
    }
}

/// Place the dead rider of the human player `entity` again, if `generation`
/// is its current life: the same rider in its next life on a safe spot (the search every rider
/// uses, seeing the riders placed a moment ago). Exclusive access makes
/// simultaneous placements see each other.
///
/// The spot comes from the seeded draw (`Draw::HumanSpot`, the rider's
/// [`JoinOrder`]) when the game's [`Draws`] is seeded and the player has a
/// join order, else from `fallback_base` plus the life counter (the runner's
/// own stable value, e.g. the owner link's bits).
pub fn place_human(
    world: &mut World,
    entity: Entity,
    generation: u128,
    fallback_base: u64,
) -> RespawnOutcome {
    let Some((rider, order)) = world
        .query_filtered::<(Option<&JoinOrder>, &shared::Pawn), (With<Human>, With<Player>)>()
        .get(world, entity)
        .ok()
        .map(|(order, pawn)| (pawn.get(), order.copied()))
    else {
        return RespawnOutcome::NotEligible;
    };
    let Some((alive, current)) = world
        .get::<Life>(rider)
        .and_then(|life| Some((life.alive, life.generation?.0)))
    else {
        return RespawnOutcome::NotEligible;
    };
    // On foot, the player is alive (SOL-11): its rider waits for the soldier
    // to fall or reach a wall.
    if alive || current != generation || crate::soldier::on_foot(world, entity) {
        return RespawnOutcome::NotEligible;
    }
    let Some(next_life) = LifeGeneration(generation).next() else {
        return RespawnOutcome::NotEligible;
    };
    let Some(mut field) = SpawnField::with_living(world) else {
        return RespawnOutcome::NoSafeSpace;
    };
    // The life counter is the generation's low half (`LifeGeneration`).
    let life = generation as u64;
    let seed = world.get_resource::<Draws>().and_then(Draws::seed);
    let spot = match (seed, order) {
        (Some(seed), Some(JoinOrder(order))) => {
            crate::draws::draw(seed, Draw::HumanSpot, life, RiderIndex::Admitted(order))
        }
        _ => fallback_base.wrapping_add(life),
    };
    let layout = world
        .get_resource::<crate::round::MatchState>()
        .map(|s| s.spawn_layout().clone())
        .unwrap_or_default();
    let team = world
        .get::<shared::Standing>(entity)
        .and_then(|standing| standing.team);
    let Some(spawn) = field.place_by(&layout, team, usize::MAX, spot) else {
        return RespawnOutcome::NoSafeSpace;
    };
    world
        .entity_mut(rider)
        .insert(field.placed(&spawn, Some(next_life)));
    RespawnOutcome::Accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::Respawns;
    use crate::round::MatchState;
    use shared::{EndRules, MatchRules, Respawn};

    /// Rules that let a dead rider back in during a round.
    fn rules() -> MatchRules {
        MatchRules {
            respawn: Respawn::After(60),
            end: EndRules {
                time_limit: None,
                last_standing: false,
                no_human_left: Some(2),
            },
            rounds: 2,
            intermission: 3,
            wind_down: 0,
            final_intermission: 5,
            needs_human: true,
        }
    }

    /// An arena, a round in progress (dead riders may come back) and `n`
    /// dead humans waiting for their first spawn, each in life 7.
    fn world_with_waiting(n: usize) -> (World, Vec<Entity>) {
        let mut world = World::new();
        world.insert_resource(Respawns::ByMatch);
        world.insert_resource(MatchState::in_round(rules()));
        world.spawn((
            shared::Arena,
            shared::ArenaSize::default(),
            shared::WallSegments(shared::arena_walls(
                shared::ARENA_WIDTH,
                shared::ARENA_HEIGHT,
            )),
        ));
        let humans = (0..n)
            .map(|_| {
                let (player, _) = crate::rider::spawn_player(
                    &mut world,
                    (Player, Human, InitialSpawn),
                    Some(LifeGeneration(7)),
                );
                player
            })
            .collect();
        (world, humans)
    }

    fn life(world: &World, player: Entity) -> u128 {
        let rider = rider_of(world, player).unwrap();
        world.get::<Life>(rider).unwrap().generation.unwrap().0
    }

    fn alive(world: &World, player: Entity) -> bool {
        let rider = rider_of(world, player).unwrap();
        world.get::<Life>(rider).unwrap().alive
    }

    fn pose(world: &World, player: Entity) -> Option<glam::Vec2> {
        world
            .get::<shared::Pose>(rider_of(world, player)?)
            .map(|position| position.pos_f32())
    }

    #[test]
    fn a_waiting_human_is_placed_when_the_match_allows_it() {
        let (mut world, humans) = world_with_waiting(2);
        let allowed = allowed(&mut world);
        assert!(allowed);
        let attempts = place_waiting(&mut world, allowed, |world, entity, generation| {
            Some(place_human(world, entity, generation, 0))
        });
        assert_eq!(attempts.len(), humans.len());
        let next = LifeGeneration(7).next().unwrap().0;
        for human in humans {
            assert!(alive(&world, human));
            assert_eq!(life(&world, human), next);
            assert!(!world.entity(human).contains::<InitialSpawn>());
        }
        assert!(attempts.iter().all(|(_, o)| *o == RespawnOutcome::Accepted));
    }

    #[test]
    fn waiting_humans_are_placed_in_join_order_whatever_the_spawn_order() {
        let (mut world, humans) = world_with_waiting(3);
        // Spawned first, joined last: entity bits must not decide.
        for (human, order) in humans.iter().zip([2, 0, 1]) {
            world.entity_mut(*human).insert(JoinOrder(order));
        }
        let attempts = place_waiting(&mut world, true, |world, entity, generation| {
            Some(place_human(world, entity, generation, 0))
        });
        let placed: Vec<Entity> = attempts.into_iter().map(|(entity, _)| entity).collect();
        assert_eq!(placed, [humans[1], humans[2], humans[0]]);
    }

    #[test]
    fn a_waiting_human_is_untouched_when_the_match_does_not_allow_it() {
        let (mut world, humans) = world_with_waiting(1);
        world.insert_resource(Respawns::Never);
        let allowed = allowed(&mut world);
        assert!(!allowed);
        let attempts = place_waiting(&mut world, allowed, |_, _, _| {
            panic!("nobody is placed while the match refuses")
        });
        assert!(attempts.is_empty());
        let human = humans[0];
        assert!(!alive(&world, human));
        assert_eq!(life(&world, human), 7);
        assert!(world.entity(human).contains::<InitialSpawn>());
    }

    #[test]
    fn a_human_the_runner_cannot_resolve_keeps_waiting() {
        let (mut world, humans) = world_with_waiting(1);
        let human = humans[0];
        let before = pose(&world, human);
        let attempts = place_waiting(&mut world, true, |_, _, _| None);
        assert!(attempts.is_empty());
        assert!(world.entity(human).contains::<InitialSpawn>());
        assert!(!alive(&world, human));
        assert_eq!(life(&world, human), 7);
        assert_eq!(pose(&world, human), before);
    }

    #[test]
    fn a_request_while_the_match_refuses_waits_and_changes_nothing() {
        let (mut world, humans) = world_with_waiting(1);
        let human = humans[0];
        let before = pose(&world, human);
        let outcome = request(&mut world, human, 7, 0, false);
        assert_eq!(outcome, RespawnOutcome::WaitForNextRound);
        assert!(!alive(&world, human));
        assert_eq!(life(&world, human), 7);
        assert_eq!(pose(&world, human), before);
    }

    #[test]
    fn a_request_while_the_match_allows_it_places_the_human() {
        let (mut world, humans) = world_with_waiting(1);
        let human = humans[0];
        let outcome = request(&mut world, human, 7, 0, true);
        assert_eq!(outcome, RespawnOutcome::Accepted);
        assert!(alive(&world, human));
        assert_eq!(life(&world, human), LifeGeneration(7).next().unwrap().0);
    }
}
