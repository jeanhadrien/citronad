//! The soldiers' tick: walking, then (decided by the server alone) shots and
//! splats. Runs right after `simulate_riders`, against the riders' end-of-tick
//! trails and heads. Spec: `docs/specs/gameplay/soldier.md`.

use bevy_ecs::{prelude::*, query::QueryData};
use glam::{DVec2, DVec3};
use lightyear::prelude::{LocalTimeline, Predicted};

use super::rider::{
    CycleQuery, DeathCause, DeathLog, DeathRecord, ObstacleQuery, disable, living_trails,
};
use crate::physics::Segment;
use crate::soldier::{Body, ShotField, ShotHit, cast_shot, splatted, walk};
use crate::*;

/// Shots asked this tick, as (soldier, aim). Filled by whoever runs the game
/// from its players' one-shot messages; [`simulate_soldiers`] takes them all
/// every tick it runs. Never on a predicting client: shots are the server's.
#[derive(Resource, Default, Debug)]
pub struct ShotOrders(pub Vec<(Entity, Aim)>);

/// One fired shot: who fired, from where (its eye) to where it stopped, in
/// space (Z up), and what it met.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotRecord {
    pub tick: Option<u32>,
    pub shooter: Entity,
    pub origin: DVec3,
    pub end: DVec3,
    pub hit: ShotHit<Entity>,
}

/// Shots in simulation order, filled by [`simulate_soldiers`] when present.
/// Like the `DeathLog`: only an authoritative runner holds one, and it is
/// drained at the end of every tick.
#[derive(Resource, Default, Debug)]
pub struct ShotLog(pub Vec<ShotRecord>);

#[derive(QueryData)]
#[query_data(mutable)]
pub struct Trooper {
    entity: Entity,
    footing: &'static mut Footing,
    state: &'static mut SoldierState,
    input: &'static ActionState<PlayerInput>,
    predicted: Has<Predicted>,
}

/// Every soldier's tick, after `simulate_riders` (the trails and heads it
/// reads are the riders' new ones):
///
/// 1. Walk (SOL-4, SOL-5) and take the aim of the input. On a client, only
///    its own predicted soldier walks.
/// 2. The rest is the server's: the reload counts down, the tick's shots are
///    fired against the obstacles and bodies of the walk's result (GUN-2 to
///    GUN-10), then every living rider's head splats the soldiers its path
///    met (SOL-6, SOL-7).
///
/// Deaths go to the `DeathLog`, shots to the [`ShotLog`], when present.
/// Leaving the soldier state (SOL-8, GUN-11) and the match's part are the
/// game's rules, not this system's.
#[allow(clippy::too_many_arguments)]
pub fn simulate_soldiers(
    role: Res<SimulationRole>,
    arena: Query<(&WallSegments, &ArenaSize, &SimParams), With<Arena>>,
    timeline: Option<Res<LocalTimeline>>,
    rate: Option<Res<TickRate>>,
    mut riders: ParamSet<(ObstacleQuery, CycleQuery)>,
    mut soldiers: Query<Trooper, With<Soldier>>,
    mut orders: Option<ResMut<ShotOrders>>,
    mut shots: Option<ResMut<ShotLog>>,
    mut deaths: Option<ResMut<DeathLog>>,
) {
    let orders: Vec<(Entity, Aim)> = orders
        .as_mut()
        .map(|orders| std::mem::take(&mut orders.0))
        .unwrap_or_default();
    if soldiers.is_empty() {
        return;
    }
    let tick = timeline.map(|t| t.tick() - 1);
    let (walls, size, params) = arena.iter().next().map_or(
        (&[][..], ArenaSize::default(), SimParams::DEFAULT),
        |(w, s, p)| (&w.0[..], *s, *p),
    );
    let params = TickParams::from(&params, rate.map_or(TICK_SECS, |rate| rate.tick_secs()));
    let radius = f64::from(params.soldier_radius);
    let mut obstacles: Vec<Segment> = Segment::walls(walls).collect();
    living_trails(
        *role,
        tick,
        &riders.p0(),
        params.trail_max_length,
        &mut obstacles,
    );

    // 1. Walk.
    let step = f64::from(params.walk_step);
    for mut soldier in &mut soldiers {
        if !role.simulates(soldier.predicted) || !soldier.state.alive {
            continue;
        }
        let input = soldier.input.0;
        let from = soldier.footing.position;
        let position = walk(from, input.walk.displacement(step), radius, &obstacles);
        soldier.footing.set_if_neq(Footing {
            position,
            aim: input.aim,
        });
    }
    if *role != SimulationRole::Server {
        return;
    }

    // 2. The server's part, against the walk's result.
    let rider_radius = f64::from(params.rider_radius);
    let mut heads: Vec<(Entity, DVec2, glam::Vec2, f64)> = riders
        .p1()
        .iter()
        .filter(|rider| rider.life.alive)
        .map(|rider| {
            let step = f64::from(rider.speed.0 * params.base_step);
            (rider.entity, rider.pose.position, rider.pose.heading, step)
        })
        .collect();
    let mut bodies: Vec<Body<Entity>> = heads
        .iter()
        .map(|&(id, center, ..)| Body {
            id,
            center,
            radius: rider_radius,
            height: f64::from(params.rider_height),
            soldier: false,
        })
        .collect();
    bodies.extend(
        soldiers
            .iter()
            .filter(|soldier| soldier.state.alive)
            .map(|soldier| Body {
                id: soldier.entity,
                center: soldier.footing.position,
                radius,
                height: f64::from(params.soldier_height),
                soldier: true,
            }),
    );
    let reach = f64::from(size.width.hypot(size.height)).max(1.0);
    let tick_number = tick.map(|t| t.0);
    let mut died = |victim: Entity, cause: DeathCause| {
        if let Some(deaths) = deaths.as_mut() {
            deaths.0.push(DeathRecord {
                tick: tick_number,
                victim,
                cause,
            });
        }
    };

    for mut soldier in &mut soldiers {
        if soldier.state.alive && soldier.state.reload > 0 {
            soldier.state.reload -= 1;
        }
    }

    // Shots: at most one per soldier per tick (GUN-4), each against the
    // bodies still standing when it is fired.
    let mut fired: Vec<Entity> = Vec::new();
    for (shooter, aim) in orders {
        if !params.raygun || fired.contains(&shooter) {
            continue;
        }
        let Ok(mut soldier) = soldiers.get_mut(shooter) else {
            continue;
        };
        if !soldier.state.may_fire() {
            continue;
        }
        fired.push(shooter);
        // From the eye, along the aim's yaw and pitch (GUN-5).
        let origin = soldier
            .footing
            .position
            .extend(f64::from(params.eye_height));
        let targets: Vec<Body<Entity>> = bodies
            .iter()
            .copied()
            .filter(|body| body.id != shooter)
            .collect();
        let field = ShotField {
            obstacles: &obstacles,
            wall_height: f64::from(params.trail_height),
            bodies: &targets,
        };
        let (end, hit) = cast_shot(origin, aim.direction(), reach, &field, Entity::from_bits);
        let state = *soldier.state;
        let after = match hit {
            // GUN-8, GUN-9: a rider hit keeps the ammo and reloads.
            ShotHit::Rider(_) => SoldierState {
                reload: params.reload_ticks,
                ..state
            },
            // GUN-11 places the shooter as a rider: nothing to reload.
            ShotHit::Soldier(_) => state,
            // GUN-6: a miss spends the ammo.
            ShotHit::Nothing | ShotHit::Floor | ShotHit::Wall | ShotHit::Trail(_) => SoldierState {
                ammo: state.ammo - 1,
                ..state
            },
        };
        soldier.state.set_if_neq(after);
        match hit {
            ShotHit::Rider(victim) => {
                if let Ok(mut rider) = riders.p1().get_mut(victim) {
                    disable(&mut rider);
                }
                heads.retain(|(id, ..)| *id != victim);
                bodies.retain(|body| body.id != victim);
                died(victim, DeathCause::Shot(shooter));
            }
            ShotHit::Soldier(victim) => {
                if let Ok(mut target) = soldiers.get_mut(victim) {
                    target.state.set_if_neq(SoldierState {
                        alive: false,
                        ..*target.state
                    });
                }
                bodies.retain(|body| body.id != victim);
                died(victim, DeathCause::Shot(shooter));
            }
            ShotHit::Nothing | ShotHit::Floor | ShotHit::Wall | ShotHit::Trail(_) => {}
        }
        if let Some(shots) = shots.as_mut() {
            shots.0.push(ShotRecord {
                tick: tick_number,
                shooter,
                origin,
                end,
                hit,
            });
        }
    }

    // Splats: the rider is neither slowed nor killed (SOL-7). Heads in entity
    // order, so the killer of a soldier two heads reach is the same on every
    // run.
    heads.sort_by_key(|(id, ..)| *id);
    for mut soldier in &mut soldiers {
        if !soldier.state.alive {
            continue;
        }
        let at = soldier.footing.position;
        let Some(&(rider, ..)) = heads
            .iter()
            .find(|&&(_, head, heading, step)| splatted(at, radius, head, heading, step))
        else {
            continue;
        };
        soldier.state.set_if_neq(SoldierState {
            alive: false,
            ..*soldier.state
        });
        died(soldier.entity, DeathCause::Splat(rider));
    }
}

#[cfg(test)]
#[path = "soldier_tests.rs"]
mod tests;
