//! Riders as the ECS runners see them: who is a human, who is not placed yet,
//! the world's roster for the match flow, retiring riders, the room's turn
//! interval stamped on every new rider.

use bevy_ecs::prelude::*;
use shared::{
    Grinding, IsAlive, IsColliding, Player, Roster, Rubber, ShouldHandleDeath, SpeedMult,
    TargetSpeedMult, Trail, TurnInterval,
};

/// A rider a person drives (the others are bots or scripted riders).
#[derive(Component)]
#[require(shared::LifeGeneration)]
pub struct Human;

/// A rider that is not a human: a bot, or a tutorial's scripted rider. Added
/// by [`crate::bot::seat`], so every non-human rider carries it; a runner keys
/// non-human handling on it (the server replicates these to every client)
/// rather than on the absence of [`Human`].
#[derive(Component)]
pub struct Seated;

/// Debug guard: every new rider is a [`Human`] or [`Seated`], in the bundle it
/// is spawned with (observers on `Add` run once the whole bundle is in). A
/// rider that is neither would silently miss a runner's non-human handling.
/// Runners register it where they spawn riders themselves; a client that
/// receives replicated riders does not (they carry neither marker).
pub fn assert_rider_is_classified(
    add: On<Add, Player>,
    classified: Query<(), Or<(With<Human>, With<Seated>)>>,
) {
    debug_assert!(
        classified.contains(add.entity),
        "rider {:?} is neither Human nor Seated: spawn bots through `game::bot::seat`",
        add.entity
    );
}

/// A human rider that has not been placed yet (placed on the next fixed tick
/// when the match allows it, else when the next round starts).
#[derive(Component)]
pub struct InitialSpawn;

/// Whether respawns happen, set by the runner from its director: a match lets
/// riders respawn by its flow; the tutorial places riders itself.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Respawns {
    ByMatch,
    Never,
}

/// Every rider in the arena, sorted so placement is stable: what the flow
/// sees of the world.
#[derive(Debug, Default)]
pub struct Riders {
    /// (rider, alive, human).
    pub all: Vec<(Entity, bool, bool)>,
    pub alive: Vec<Entity>,
}

impl Riders {
    pub fn of(world: &mut World) -> Self {
        let mut all: Vec<(Entity, bool, bool)> = world
            .query_filtered::<(Entity, &IsAlive, Has<Human>), With<Player>>()
            .iter(world)
            .map(|(entity, alive, human)| (entity, alive.0, human))
            .collect();
        all.sort_by_key(|(entity, ..)| *entity);
        let alive = all
            .iter()
            .filter(|(_, alive, _)| *alive)
            .map(|(entity, ..)| *entity)
            .collect();
        Self { all, alive }
    }

    /// What `shared::MatchFlow` reads of the riders.
    pub fn roster(&self) -> Roster<'_> {
        let humans = |alive_only: bool| {
            self.all
                .iter()
                .filter(|(_, alive, human)| *human && (*alive || !alive_only))
                .count()
        };
        Roster {
            riders: self.all.len(),
            humans: humans(false),
            alive: &self.alive,
            humans_alive: humans(true),
        }
    }
}

/// Stop riders where they are: dead, trail gone, as after a crash. Used on the
/// round's survivors, who would otherwise keep riding through the break (and
/// could die in it, which would reach the ranked reports).
pub fn retire(world: &mut World, riders: &[Entity]) {
    for &entity in riders {
        world.entity_mut(entity).insert((
            IsAlive(false),
            ShouldHandleDeath(false),
            SpeedMult(0.0),
            TargetSpeedMult(0.0),
            Rubber(0.0),
            Grinding::default(),
            IsColliding(false),
            shared::BrakeTank::EMPTY,
            shared::Braking(false),
            Trail::default(),
        ));
    }
}

/// The room's minimum turn interval, stamped on every rider when it is
/// spawned ([`stamp_turn_interval`]). The runner sets it from its config;
/// worlds without one (tests, the tutorial) keep the shared default.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct TurnRules {
    pub interval: TurnInterval,
}

/// Give a new rider the room's turn interval. It replicates with the rider,
/// so the client predicts with the server's value from its first tick.
///
/// A world without [`TurnRules`] stamps nothing: an online client takes the
/// server's value from the replicated rider.
pub fn stamp_turn_interval(
    add: On<Add, Player>,
    rules: Option<Res<TurnRules>>,
    mut riders: Query<&mut TurnInterval>,
) {
    let Some(rules) = rules else {
        return;
    };
    if let Ok(mut interval) = riders.get_mut(add.entity) {
        interval.set_if_neq(rules.interval);
    }
}
