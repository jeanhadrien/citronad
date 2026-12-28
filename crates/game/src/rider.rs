//! Riders as the ECS runners see them: the pawn each player plays with,
//! spawning it next to its player, finding one from the other, stopping it.

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use shared::protocol::KillLine;
use shared::{
    Arena, Braking, DeathRecord, Drive, Grinding, IsColliding, Life, LifeGeneration, Pawn, PawnOf,
    Profile, Rider, ShouldHandleDeath, SimParams, SoldierOf, SpeedMult, Trail,
};

/// What a new rider of `player` carries: the pawn, not placed yet, on
/// `generation` (a human's; `None` for a bot or a scripted rider). The runner
/// adds whatever the network needs.
pub fn rider(player: Entity, generation: Option<LifeGeneration>) -> impl Bundle {
    (Rider, PawnOf(player), Life::unplaced(generation))
}

/// Spawn `player` (a bundle with `shared::Player`) and its rider, not placed
/// yet: (player, rider).
pub fn spawn_player(
    world: &mut World,
    player: impl Bundle,
    generation: Option<LifeGeneration>,
) -> (Entity, Entity) {
    let player = world.spawn(player).id();
    let rider = world.spawn(rider(player, generation)).id();
    (player, rider)
}

/// The rider `player` plays with, if it has one.
pub fn rider_of(world: &World, player: Entity) -> Option<Entity> {
    world.get::<Pawn>(player).map(Pawn::get)
}

/// The player `pawn` (a rider or a soldier) belongs to, if it has one.
pub fn player_of(world: &World, pawn: Entity) -> Option<Entity> {
    world
        .get::<PawnOf>(pawn)
        .map(|of| of.0)
        .or_else(|| world.get::<SoldierOf>(pawn).map(|of| of.0))
}

/// [`player_of`] for systems: the player of a rider or a soldier.
#[derive(SystemParam)]
pub struct PawnOwners<'w, 's> {
    riders: Query<'w, 's, &'static PawnOf>,
    soldiers: Query<'w, 's, &'static SoldierOf>,
}

impl PawnOwners<'_, '_> {
    pub fn player_of(&self, pawn: Entity) -> Option<Entity> {
        self.riders
            .get(pawn)
            .map(|of| of.0)
            .or_else(|_| self.soldiers.get(pawn).map(|of| of.0))
            .ok()
    }
}

/// The pawns that left the world this tick, each with its player: a soldier
/// that rode again (SOL-8, GUN-11) is gone before the director names the
/// tick's killers. Kept by a match (`round::begin_match`), filled by
/// `soldier::step_soldiers`, emptied with the tick's logs
/// (`round::drain_deaths`).
#[derive(Resource, Default, Debug)]
pub struct LeftPawns(Vec<(Entity, Entity)>);

impl LeftPawns {
    pub fn record(&mut self, pawn: Entity, player: Entity) {
        self.0.push((pawn, player));
    }

    pub fn player_of(&self, pawn: Entity) -> Option<Entity> {
        self.0
            .iter()
            .find(|(left, _)| *left == pawn)
            .map(|&(_, player)| player)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The tick's deaths with their victims and killers named by their players
/// (`player_of` a pawn), what the match scores and judges. A pawn with no
/// player (a bare test world's) keeps its own entity.
pub fn deaths_by_player(
    deaths: &[DeathRecord],
    player_of: impl Fn(Entity) -> Option<Entity>,
) -> Vec<DeathRecord> {
    let player = |pawn| player_of(pawn).unwrap_or(pawn);
    deaths
        .iter()
        .map(|death| DeathRecord {
            victim: player(death.victim),
            cause: death.cause.map(player),
            ..*death
        })
        .collect()
}

/// The kill-feed lines of `deaths`, each pawn named by its player's
/// profile: what the server sends and what a local game logs.
pub fn kill_lines<'a>(
    deaths: &'a [DeathRecord],
    owners: &'a PawnOwners,
    names: &'a Query<&Profile>,
) -> impl Iterator<Item = KillLine> + 'a {
    let name = move |pawn: Entity| {
        let profile = names.get(owners.player_of(pawn)?).ok()?;
        Some((profile.name.clone(), profile.color.0))
    };
    deaths
        .iter()
        .filter_map(move |record| KillLine::of(record, name))
}

/// The arena's physics, the defaults without an arena.
fn physics(world: &mut World) -> SimParams {
    world
        .query_filtered::<&SimParams, With<Arena>>()
        .iter(world)
        .next()
        .copied()
        .unwrap_or_default()
}

/// Set the cruise speed of a living rider, held to the arena's speed range.
/// The sim goes on fading it towards 1.
pub(crate) fn set_speed_mult(world: &mut World, rider: Entity, mult: f32) {
    let params = physics(world);
    if !mult.is_finite() || !world.get::<Life>(rider).is_some_and(|life| life.alive) {
        return;
    }
    // Not `clamp`: it panics on a room with its bounds crossed.
    let mult = mult.max(params.min_speed_mult).min(params.max_speed_mult);
    let mut rider = world.entity_mut(rider);
    if let Some(mut drive) = rider.get_mut::<Drive>() {
        drive.target_speed = mult;
    }
    if let Some(mut speed) = rider.get_mut::<SpeedMult>() {
        speed.set_if_neq(SpeedMult(mult));
    }
}

/// Set the rubber of a living rider, from 0 (it dies on the next tick) to the
/// arena's full rubber.
pub(crate) fn set_rubber(world: &mut World, rider: Entity, rubber: f32) {
    let params = physics(world);
    if !rubber.is_finite() || !world.get::<Life>(rider).is_some_and(|life| life.alive) {
        return;
    }
    if let Some(mut drive) = world.get_mut::<Drive>(rider) {
        drive.rubber = rubber.min(params.base_rubber).max(0.0);
    }
}

/// Stop riders where they are: dead, trail gone, as after a crash.
pub fn stop(world: &mut World, riders: &[Entity]) {
    for &entity in riders {
        let mut rider = world.entity_mut(entity);
        if let Some(mut life) = rider.get_mut::<Life>() {
            life.alive = false;
        }
        rider.insert((
            ShouldHandleDeath(false),
            SpeedMult(0.0),
            Drive::DEAD,
            Grinding::default(),
            IsColliding(false),
            Braking(false),
            Trail::default(),
        ));
    }
}
