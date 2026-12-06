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
    pose: &'static mut Pose,
    speed: &'static mut SpeedMult,
    drive: &'static mut Drive,
    life: &'static mut Life,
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
pub struct ObstaclePlayer {
    entity: Entity,
    trail: &'static Trail,
    pose: &'static Pose,
    life: &'static Life,
    predicted: Has<Predicted>,
    trail_history: Option<&'static ConfirmedHistory<Trail>>,
    pose_history: Option<&'static ConfirmedHistory<Pose>>,
    life_history: Option<&'static ConfirmedHistory<Life>>,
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
    arena: Query<(&WallSegments, &SimParams, &TurnInterval), With<Arena>>,
    timeline: Option<Res<LocalTimeline>>,
    rate: Option<Res<TickRate>>,
    mut players: ParamSet<(ObstacleQuery, CycleQuery)>,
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
    let mut points = Vec::new();
    for player in &players.p0() {
        let (trail, head, life) = if *role == SimulationRole::Client && !player.predicted {
            // Never use an opponent's rendered (interpolated) state: read its
            // newest confirmed state at or before the tick being simulated.
            // Corners and head of one tick agree: replicon never splits an
            // entity's mutations, and resends every change since the last ack.
            if let Some(tick) = tick {
                let Some(trail) = player.trail_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                let Some(head) = player.pose_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                let Some(life) = player.life_history.and_then(|h| h.get_present(tick)) else {
                    continue;
                };
                (trail, head, life)
            } else {
                (player.trail, player.pose, player.life)
            }
        } else {
            (player.trail, player.pose, player.life)
        };
        if !life.alive {
            continue;
        }
        trail.points_into(head.position, tick_params.trail_max_length, &mut points);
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
        if !player.life.alive {
            if player.death.0 || !player.trail.0.is_empty() {
                disable(&mut player);
            }
            continue;
        }
        if player.drive.rubber <= 0.0 {
            disable(&mut player);
            continue;
        }
        player.death.set_if_neq(ShouldHandleDeath(true));
        entities.push((player.entity, player.trail.shape(), player.replicated));
        steps.push(RiderStep {
            owner: Some(player.entity.to_bits()),
            state: RiderState {
                position: player.pose.position,
                direction: player.pose.heading,
                target_speed: player.drive.target_speed,
                rubber: player.drive.rubber,
                rubber_regen_cooldown: player.drive.rubber_regen_cooldown,
                cooldown: player.drive.cooldown,
                interval,
                brake_tank: player.drive.brake_tank,
            },
            turn: player.input.0.turn.eligible_turn(player.life.generation),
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
        // A rider that died turned on its last tick but never moved.
        let position = if outcome.died {
            player.pose.position
        } else {
            outcome.position
        };
        player
            .pose
            .set_if_neq(Pose::new(position, outcome.direction));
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
        player.braking.set_if_neq(Braking(outcome.braking));
        let [left, right] = outcome
            .grind
            .map(|side| side.map(|c| c.map(Entity::from_bits)));
        player.grinding.set_if_neq(Grinding { left, right });
        // JS inertia lives in `Drive::target_speed`: collision changes actual
        // speed, but preserves accumulated boost for escape; boost affects
        // next tick.
        player.drive.set_if_neq(Drive {
            target_speed: outcome.target_speed,
            rubber: outcome.rubber,
            brake_tank: outcome.brake_tank,
            cooldown: outcome.cooldown,
            rubber_regen_cooldown: outcome.rubber_regen_cooldown,
        });
        player.speed.set_if_neq(SpeedMult(outcome.speed));
    }
}

fn disable(player: &mut CycleItem<'_, '_>) {
    player.life.set_if_neq(Life {
        alive: false,
        ..*player.life
    });
    player.death.set_if_neq(ShouldHandleDeath(false));
    player.speed.set_if_neq(SpeedMult(0.0));
    player.drive.set_if_neq(Drive::DEAD);
    player.grinding.set_if_neq(Grinding::default());
    player.colliding.set_if_neq(IsColliding(false));
    player.braking.set_if_neq(Braking(false));
    player.trail.set_if_neq(Trail::default());
}

#[cfg(test)]
#[path = "player_tests.rs"]
mod tests;
