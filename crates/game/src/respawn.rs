//! Placing a human: the rules half of a respawn. The runner resolves who asks
//! (the server maps a link to its rider, checks the link is connected, logs and
//! replies); this module decides whether the rider may live again and where.

use bevy_ecs::prelude::*;
use shared::protocol::RespawnOutcome;
use shared::spawn::SpawnField;
use shared::{IsAlive, LifeGeneration, Player};

use crate::draws::{Draw, Draws, JoinOrder, RiderIndex};
use crate::rider::Human;
use crate::rider::InitialSpawn;

/// Humans waiting for their first placement, with their current life, in no
/// particular order. The runner decides whether the match lets them be placed
/// now ([`crate::round::may_spawn`]) and calls [`place_human`] for each.
pub fn waiting_for_first_spawn(world: &mut World) -> Vec<(Entity, u128)> {
    world
        .query_filtered::<(Entity, &LifeGeneration), (With<Human>, With<InitialSpawn>)>()
        .iter(world)
        .map(|(entity, generation)| (entity, generation.0))
        .collect()
}

/// Place the dead human `entity` again, if `generation` is its current life:
/// the same entity in its next life on a safe spot (the search every rider
/// uses, seeing the riders placed a moment ago). Exclusive access makes
/// simultaneous placements see each other.
///
/// The spot comes from the seeded draw (`Draw::HumanSpot`, the rider's
/// [`JoinOrder`]) when the game's [`Draws`] is seeded and the rider has a
/// join order, else from `fallback_base` plus the life counter (the runner's
/// own stable value, e.g. the owner link's bits).
pub fn place_human(
    world: &mut World,
    entity: Entity,
    generation: u128,
    fallback_base: u64,
) -> RespawnOutcome {
    let Some((alive, current, order)) = world
        .query_filtered::<(&IsAlive, &LifeGeneration, Option<&JoinOrder>), (
            With<Human>,
            With<Player>,
        )>()
        .get(world, entity)
        .ok()
        .map(|(alive, current, order)| (alive.0, current.0, order.copied()))
    else {
        return RespawnOutcome::NotEligible;
    };
    if alive || current != generation {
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
    let Some(spawn) = field.place(spot) else {
        return RespawnOutcome::NoSafeSpace;
    };
    world
        .entity_mut(entity)
        .insert((field.placed(&spawn), next_life));
    RespawnOutcome::Accepted
}
