//! Shared fixed-tick mechanics with immutable start-of-tick obstacles.

use bevy_ecs::{prelude::*, query::QueryData};
use bevy_replicon::prelude::{EntityCommandsDiffExt, Replicated};
use lightyear::prelude::{ConfirmedHistory, LocalTimeline, Predicted};

use crate::physics::{RiderState, RiderStep, Segment, step_riders};
use crate::*;

#[derive(Resource, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimulationRole {
    #[default]
    Server,
    Client,
}

impl SimulationRole {
    fn simulates(self, predicted: bool) -> bool {
        self == Self::Server || predicted
    }
}

#[derive(QueryData)]
#[query_data(mutable)]
pub struct Cycle {
    entity: Entity,
    position: &'static mut Position,
    direction: &'static mut Direction,
    speed: &'static mut SpeedMult,
    target: &'static mut TargetSpeedMult,
    rubber: &'static mut Rubber,
    alive: &'static mut IsAlive,
    grinding: &'static mut Grinding,
    colliding: &'static mut IsColliding,
    brake_tank: &'static mut BrakeTank,
    braking: &'static mut Braking,
    death: &'static mut ShouldHandleDeath,
    trail: &'static mut Trail,
    cooldown: &'static mut TurnCooldown,
    interval: &'static TurnInterval,
    input: &'static ActionState<PlayerInput>,
    life: Option<&'static LifeGeneration>,
    predicted: Has<Predicted>,
    /// Only the authoritative server's riders: their trail goes out as diffs.
    replicated: Has<Replicated>,
}

#[derive(QueryData)]
pub struct ObstaclePlayer {
    entity: Entity,
    trail: &'static Trail,
    position: &'static Position,
    alive: &'static IsAlive,
    predicted: Has<Predicted>,
    trail_history: Option<&'static ConfirmedHistory<Trail>>,
    position_history: Option<&'static ConfirmedHistory<Position>>,
    alive_history: Option<&'static ConfirmedHistory<IsAlive>>,
}

type ObstacleQuery<'w, 's> = Query<'w, 's, ObstaclePlayer, With<Player>>;
type CycleQuery<'w, 's> = Query<'w, 's, Cycle, With<Player>>;

/// What a rider died against: the owner of the contact it was draining on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeathCause {
    Wall,
    OwnTrail,
    /// Another rider's trail; that rider gets the kill.
    Trail(Entity),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeathRecord {
    pub tick: Option<u32>,
    pub victim: Entity,
    pub cause: DeathCause,
}

/// Deaths in simulation order, filled by `simulate_players` when present.
/// Only the server inserts it: the system re-runs during client rollback, so
/// a client must never accumulate (or replicate) these. The consumer drains it
/// every tick.
#[derive(Resource, Default, Debug)]
pub struct DeathLog(pub Vec<DeathRecord>);

/// `front` is the contact ahead at the start of the tick. A rider stopped at a
/// crossing with nothing ahead has none and is counted as a wall death.
fn death_cause(victim: Entity, front: Option<Contact>) -> DeathCause {
    match front {
        None | Some(Contact::Wall) => DeathCause::Wall,
        Some(Contact::Trail(bits)) if bits == victim.to_bits() => DeathCause::OwnTrail,
        Some(Contact::Trail(bits)) => DeathCause::Trail(Entity::from_bits(bits)),
    }
}

/// Turns, sensing, rubber, speed and trails are one tick transaction.
/// On clients only Predicted players advance; interpolated opponents remain
/// obstacles. Lightyear 0.28 keeps confirmed histories on the same entity,
/// not separate confirmed/predicted copies.
pub fn simulate_players(
    role: Res<SimulationRole>,
    arena: Query<(&WallSegments, &SimParams), With<Arena>>,
    timeline: Option<Res<LocalTimeline>>,
    rate: Option<Res<TickRate>>,
    mut players: ParamSet<(ObstacleQuery, CycleQuery)>,
    mut deaths: Option<ResMut<DeathLog>>,
    mut commands: Commands,
) {
    let tick = timeline.map(|t| t.tick() - 1);
    let mut obstacles = Vec::new();
    for (walls, _) in &arena {
        obstacles.extend(Segment::walls(&walls.0));
    }
    let tick_params = TickParams::from(
        arena
            .iter()
            .map(|(_, params)| params)
            .next()
            .unwrap_or(&SimParams::DEFAULT),
        rate.map_or(TICK_SECS, |rate| rate.tick_secs()),
    );
    let mut points = Vec::new();
    for player in &players.p0() {
        let (trail, head, alive) = if *role == SimulationRole::Client && !player.predicted {
            // Never use an opponent's rendered (interpolated) state: read its
            // newest confirmed state at or before the tick being simulated.
            // Corners and head of one tick agree: replicon never splits an
            // entity's mutations, and resends every change since the last ack.
            if let Some(tick) = tick {
                let Some(trail) = player.trail_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                let Some(head) = player.position_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                let Some(alive) = player.alive_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                (trail, head, alive)
            } else {
                (player.trail, player.position, player.alive)
            }
        } else {
            (player.trail, player.position, player.alive)
        };
        if !alive.0 {
            continue;
        }
        trail.points_into(head.0, tick_params.trail_max_length, &mut points);
        obstacles.extend(Segment::trail_legs(&points, player.entity.to_bits()));
    }

    // Riders entering the tick alive; trails move into the transaction and
    // come back with its outcome. The move bypasses change detection: only a
    // real change may flag the trail, or it would be replicated every tick.
    // A replicated rider's trail is never written through the component: a
    // copy is stepped and the tick's change is queued as a diff, which
    // replicon records for the clients (any other write would force a
    // snapshot). The commands are applied before `Observe`, see `GameSet`.
    let mut entities = Vec::new();
    let mut steps = Vec::new();
    for mut player in &mut players.p1() {
        if !role.simulates(player.predicted) {
            continue;
        }
        if !player.alive.0 {
            if player.death.0 || !player.trail.0.is_empty() {
                disable(&mut player);
            }
            continue;
        }
        if player.rubber.0 <= 0.0 {
            disable(&mut player);
            continue;
        }
        player.death.set_if_neq(ShouldHandleDeath(true));
        entities.push((player.entity, player.trail.shape(), player.replicated));
        steps.push(RiderStep {
            owner: Some(player.entity.to_bits()),
            state: RiderState {
                position: player.position.0,
                direction: player.direction.0,
                target_speed: player.target.0,
                rubber: player.rubber.0,
                cooldown: player.cooldown.0,
                interval: player.interval.0,
                brake_tank: player.brake_tank.0,
            },
            turn: player.input.0.turn.eligible_turn(player.life),
            brake: player.input.0.brake,
            trail: if player.replicated {
                player.trail.clone()
            } else {
                std::mem::take(player.trail.bypass_change_detection())
            },
        });
    }

    // On clients only the own rider is stepped, so crossings with opponents
    // are not predicted; the server's resolution arrives as a correction.
    let outcomes = step_riders(&tick_params, &mut steps, &obstacles);
    let mut cycles = players.p1();
    for (((entity, before, replicated), step), outcome) in
        entities.into_iter().zip(steps).zip(outcomes)
    {
        let Ok(mut player) = cycles.get_mut(entity) else {
            continue;
        };
        // Every write is `set_if_neq` (or an explicit change check):
        // replication sends what change detection flags, so a value rewritten
        // unchanged would go out every tick.
        let diff = step.trail.diff_since(before);
        if replicated {
            // A rider that died gets none: `disable` below resets the trail.
            if !outcome.died
                && let Some(diff) = diff
            {
                commands.entity(entity).apply_diff::<Trail>(diff);
            }
        } else {
            *player.trail.bypass_change_detection() = step.trail;
            if diff.is_some() {
                player.trail.set_changed();
            }
        }
        player.direction.set_if_neq(Direction(outcome.direction));
        if outcome.died {
            if let Some(deaths) = deaths.as_mut() {
                deaths.0.push(DeathRecord {
                    tick: tick.map(|t| t.0),
                    victim: player.entity,
                    cause: death_cause(player.entity, outcome.front),
                });
            }
            disable(&mut player);
            continue;
        }
        player.colliding.set_if_neq(IsColliding(outcome.colliding));
        player.rubber.set_if_neq(Rubber(outcome.rubber));
        player.cooldown.set_if_neq(TurnCooldown(outcome.cooldown));
        player.brake_tank.set_if_neq(BrakeTank(outcome.brake_tank));
        player.braking.set_if_neq(Braking(outcome.braking));
        let [left, right] = outcome
            .grind
            .map(|side| side.map(|c| c.map(Entity::from_bits)));
        player.grinding.set_if_neq(Grinding { left, right });
        player
            .target
            .set_if_neq(TargetSpeedMult(outcome.target_speed));
        // JS inertia lives in TargetSpeedMult: collision changes actual speed,
        // but preserves accumulated boost for escape; boost affects next tick.
        player.speed.set_if_neq(SpeedMult(outcome.speed));
        player.position.set_if_neq(Position(outcome.position));
    }
}

fn disable(player: &mut CycleItem<'_, '_>) {
    player.alive.set_if_neq(IsAlive(false));
    player.death.set_if_neq(ShouldHandleDeath(false));
    player.speed.set_if_neq(SpeedMult(0.0));
    player.target.set_if_neq(TargetSpeedMult(0.0));
    player.rubber.set_if_neq(Rubber(0.0));
    player.grinding.set_if_neq(Grinding::default());
    player.colliding.set_if_neq(IsColliding(false));
    player.brake_tank.set_if_neq(BrakeTank::EMPTY);
    player.braking.set_if_neq(Braking(false));
    player.cooldown.set_if_neq(TurnCooldown(0));
    player.trail.set_if_neq(Trail::default());
}

#[cfg(test)]
#[path = "player_tests.rs"]
mod tests;
