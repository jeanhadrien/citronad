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
    pub(crate) fn simulates(self, predicted: bool) -> bool {
        self == Self::Server || predicted
    }
}

#[derive(QueryData)]
#[query_data(mutable)]
pub struct Cycle {
    pub(crate) entity: Entity,
    pub(crate) pose: &'static mut Pose,
    pub(crate) speed: &'static mut SpeedMult,
    drive: &'static mut Drive,
    pub(crate) life: &'static mut Life,
    grinding: &'static mut Grinding,
    colliding: &'static mut IsColliding,
    braking: &'static mut Braking,
    death: &'static mut ShouldHandleDeath,
    trail: &'static mut Trail,
    input: &'static ActionState<PlayerInput>,
    predicted: Has<Predicted>,
    /// Only the authoritative server's riders: their trail goes out as diffs.
    replicated: Has<Replicated>,
}

#[derive(QueryData)]
pub struct ObstacleRider {
    entity: Entity,
    trail: &'static Trail,
    pose: &'static Pose,
    life: &'static Life,
    predicted: Has<Predicted>,
    trail_history: Option<&'static ConfirmedHistory<Trail>>,
    pose_history: Option<&'static ConfirmedHistory<Pose>>,
    life_history: Option<&'static ConfirmedHistory<Life>>,
}

pub(crate) type ObstacleQuery<'w, 's> = Query<'w, 's, ObstacleRider, With<Rider>>;
pub(crate) type CycleQuery<'w, 's> = Query<'w, 's, Cycle, With<Rider>>;

/// What a pawn died of: what a rider was draining on, or what a soldier did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeathCause {
    Wall,
    OwnTrail,
    /// Another rider's trail; that rider gets the kill.
    Trail(Entity),
    /// A soldier's shot (GUN-7, GUN-10); that soldier gets the kill.
    Shot(Entity),
    /// A rider's head (SOL-6, SOL-7); that rider gets the kill.
    Splat(Entity),
}

impl DeathCause {
    /// The pawn credited with the death, if another pawn caused it (it may be
    /// the victim itself only for a trail named by a test).
    pub fn killer(self) -> Option<Entity> {
        match self {
            Self::Wall | Self::OwnTrail => None,
            Self::Trail(killer) | Self::Shot(killer) | Self::Splat(killer) => Some(killer),
        }
    }

    /// The same cause with its killer mapped by `f`.
    pub fn map(self, f: impl FnOnce(Entity) -> Entity) -> Self {
        match self {
            Self::Wall => Self::Wall,
            Self::OwnTrail => Self::OwnTrail,
            Self::Trail(killer) => Self::Trail(f(killer)),
            Self::Shot(killer) => Self::Shot(f(killer)),
            Self::Splat(killer) => Self::Splat(f(killer)),
        }
    }
}

/// One pawn's death. `victim` and the killer are pawns (riders or soldiers);
/// whoever scores or names it maps them to their players ([`crate::PawnOf`],
/// [`crate::SoldierOf`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeathRecord {
    pub tick: Option<u32>,
    pub victim: Entity,
    pub cause: DeathCause,
}

/// Deaths in simulation order, filled by `simulate_riders` when present.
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

/// Append the trail legs of every living rider to `obstacles`, as this peer
/// knows them at `tick`: what the riders and the soldiers collide with.
pub(crate) fn living_trails(
    role: SimulationRole,
    tick: Option<lightyear::prelude::Tick>,
    riders: &ObstacleQuery,
    trail_cap: f32,
    obstacles: &mut Vec<Segment>,
) {
    let mut points = Vec::new();
    for rider in riders {
        let (trail, head, life) = if role == SimulationRole::Client && !rider.predicted {
            // Never use an opponent's rendered (interpolated) state: read its
            // newest confirmed state at or before the tick being simulated.
            // Corners and head of one tick agree: replicon never splits an
            // entity's mutations, and resends every change since the last ack.
            if let Some(tick) = tick {
                let Some(trail) = rider.trail_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                let Some(head) = rider.pose_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                let Some(life) = rider.life_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                (trail, head, life)
            } else {
                (rider.trail, rider.pose, rider.life)
            }
        } else {
            (rider.trail, rider.pose, rider.life)
        };
        if !life.alive {
            continue;
        }
        trail.points_into(head.position, trail_cap, &mut points);
        obstacles.extend(Segment::trail_legs(&points, rider.entity.to_bits()));
    }
}

/// Turns, sensing, rubber, speed and trails are one tick transaction.
/// On clients only Predicted riders advance; interpolated opponents remain
/// obstacles. Lightyear 0.28 keeps confirmed histories on the same entity,
/// not separate confirmed/predicted copies.
pub fn simulate_riders(
    role: Res<SimulationRole>,
    arena: Query<(&WallSegments, &SimParams, &TurnInterval), With<Arena>>,
    timeline: Option<Res<LocalTimeline>>,
    rate: Option<Res<TickRate>>,
    mut riders: ParamSet<(ObstacleQuery, CycleQuery)>,
    mut deaths: Option<ResMut<DeathLog>>,
    mut commands: Commands,
) {
    let tick = timeline.map(|t| t.tick() - 1);
    let mut obstacles = Vec::new();
    for (walls, ..) in &arena {
        obstacles.extend(Segment::walls(&walls.0));
    }
    let tick_params = TickParams::from(
        arena
            .iter()
            .map(|(_, params, _)| params)
            .next()
            .unwrap_or(&SimParams::DEFAULT),
        rate.map_or(TICK_SECS, |rate| rate.tick_secs()),
    );
    // The room's turn rule, in ticks of the session (set where the room is
    // made, from seconds at the session's rate).
    let interval = arena
        .iter()
        .map(|(.., interval)| interval.0)
        .next()
        .unwrap_or(TurnInterval::default().0);
    living_trails(
        *role,
        tick,
        &riders.p0(),
        tick_params.trail_max_length,
        &mut obstacles,
    );

    // Riders entering the tick alive; trails move into the transaction and
    // come back with its outcome. The move bypasses change detection: only a
    // real change may flag the trail, or it would be replicated every tick.
    // A replicated rider's trail is never written through the component: a
    // copy is stepped and the tick's change is queued as a diff, which
    // replicon records for the clients (any other write would force a
    // snapshot). The commands are applied before `Observe`, see `GameSet`.
    let mut entities = Vec::new();
    let mut steps = Vec::new();
    for mut rider in &mut riders.p1() {
        if !role.simulates(rider.predicted) {
            continue;
        }
        if !rider.life.alive {
            if rider.death.0 || !rider.trail.0.is_empty() {
                disable(&mut rider);
            }
            continue;
        }
        if rider.drive.rubber <= 0.0 {
            disable(&mut rider);
            continue;
        }
        rider.death.set_if_neq(ShouldHandleDeath(true));
        entities.push((rider.entity, rider.trail.shape(), rider.replicated));
        steps.push(RiderStep {
            owner: Some(rider.entity.to_bits()),
            state: RiderState {
                position: rider.pose.position,
                direction: rider.pose.heading,
                target_speed: rider.drive.target_speed,
                rubber: rider.drive.rubber,
                rubber_regen_cooldown: rider.drive.rubber_regen_cooldown,
                cooldown: rider.drive.cooldown,
                interval,
                brake_tank: rider.drive.brake_tank,
            },
            turn: rider.input.0.turn.eligible_turn(rider.life.generation),
            brake: rider.input.0.brake,
            trail: if rider.replicated {
                rider.trail.clone()
            } else {
                std::mem::take(rider.trail.bypass_change_detection())
            },
        });
    }

    // On clients only the own rider is stepped, so crossings with opponents
    // are not predicted; the server's resolution arrives as a correction.
    let outcomes = step_riders(&tick_params, &mut steps, &obstacles);
    let mut cycles = riders.p1();
    for (((entity, before, replicated), step), outcome) in
        entities.into_iter().zip(steps).zip(outcomes)
    {
        let Ok(mut rider) = cycles.get_mut(entity) else {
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
            *rider.trail.bypass_change_detection() = step.trail;
            if diff.is_some() {
                rider.trail.set_changed();
            }
        }
        // A rider that died turned on its last tick but never moved.
        let position = if outcome.died {
            rider.pose.position
        } else {
            outcome.position
        };
        rider
            .pose
            .set_if_neq(Pose::new(position, outcome.direction));
        if outcome.died {
            if let Some(deaths) = deaths.as_mut() {
                deaths.0.push(DeathRecord {
                    tick: tick.map(|t| t.0),
                    victim: rider.entity,
                    cause: death_cause(rider.entity, outcome.front),
                });
            }
            disable(&mut rider);
            continue;
        }
        rider.colliding.set_if_neq(IsColliding(outcome.colliding));
        rider.braking.set_if_neq(Braking(outcome.braking));
        let [left, right] = outcome
            .grind
            .map(|side| side.map(|c| c.map(Entity::from_bits)));
        rider.grinding.set_if_neq(Grinding { left, right });
        // JS inertia lives in `Drive::target_speed`: collision changes actual
        // speed, but preserves accumulated boost for escape; boost affects
        // next tick.
        rider.drive.set_if_neq(Drive {
            target_speed: outcome.target_speed,
            rubber: outcome.rubber,
            brake_tank: outcome.brake_tank,
            cooldown: outcome.cooldown,
            rubber_regen_cooldown: outcome.rubber_regen_cooldown,
        });
        rider.speed.set_if_neq(SpeedMult(outcome.speed));
    }
}

/// A rider dies: stopped, trail gone. Also the soldiers' shots (GUN-7).
pub(crate) fn disable(rider: &mut CycleItem<'_, '_>) {
    rider.life.set_if_neq(Life {
        alive: false,
        ..*rider.life
    });
    rider.death.set_if_neq(ShouldHandleDeath(false));
    rider.speed.set_if_neq(SpeedMult(0.0));
    rider.drive.set_if_neq(Drive::DEAD);
    rider.grinding.set_if_neq(Grinding::default());
    rider.colliding.set_if_neq(IsColliding(false));
    rider.braking.set_if_neq(Braking(false));
    rider.trail.set_if_neq(Trail::default());
}

#[cfg(test)]
#[path = "rider_tests.rs"]
mod tests;
