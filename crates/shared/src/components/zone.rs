//! Arena zones (`docs/specs/gameplay/zones.md`): the state clients see and
//! [`step_zone`], the pure rule that changes it. A zone never touches a
//! rider's movement; its events are what the match rules read.

use bevy_ecs::entity::{EntityMapper, MapEntities};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use glam::{DVec2, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Side, TeamId};

/// Ring segments of a circle zone drawn without a style of its own.
pub const ZONE_SEGMENTS: u8 = 12;
/// Ring spin of an empty zone, radians per second.
pub const ZONE_SPIN: f32 = 0.5;
/// Ring spin of a zone about to be conquered, radians per second.
pub const ZONE_FULL_SPIN: f32 = 4.0;
/// Progress this close to full is full: sums of per-tick steps fall short.
const PROGRESS_SLACK: f32 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Reflect)]
pub enum ZoneShape {
    Circle {
        center: Vec2,
        radius: f32,
    },
    /// Two opposite corners, in any order.
    Rect {
        a: Vec2,
        b: Vec2,
    },
}

impl ZoneShape {
    /// Whether `point` is inside or on the boundary.
    pub fn contains(&self, point: DVec2) -> bool {
        match *self {
            Self::Circle { center, radius } => {
                let radius = f64::from(radius);
                point.distance_squared(center.as_dvec2()) <= radius * radius
            }
            Self::Rect { a, b } => {
                let (min, max) = (a.min(b).as_dvec2(), a.max(b).as_dvec2());
                point.cmpge(min).all() && point.cmple(max).all()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ZoneOwner {
    #[default]
    Neutral,
    Team(TeamId),
    /// A rider on its own, named by its player entity (it outlives each pawn).
    Rider(Entity),
}

impl ZoneOwner {
    fn owns(self, rider: &ZoneRider) -> bool {
        match self {
            Self::Neutral => false,
            Self::Team(team) => rider.team == Some(team),
            Self::Rider(owner) => rider.entity == owner,
        }
    }

    pub fn side(self) -> Option<Side> {
        match self {
            Self::Neutral => None,
            Self::Team(team) => Some(Side::Team(team)),
            Self::Rider(rider) => Some(Side::Rider(rider)),
        }
    }
}

impl MapEntities for ZoneOwner {
    fn map_entities<M: EntityMapper>(&mut self, mapper: &mut M) {
        if let Self::Rider(rider) = self {
            *rider = mapper.get_mapped(*rider);
        }
    }
}

/// Where a zone is and whose it is, on the zone's own entity.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[require(ZoneMeter, ZoneStyle)]
pub struct Zone {
    pub shape: ZoneShape,
    #[entities]
    pub owner: ZoneOwner,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ZoneState {
    #[default]
    Idle,
    /// A conquest zone with attackers and no defender.
    Active,
    /// Attackers and defenders at once.
    Contested,
    /// Conquered: inert for the rest of the round.
    Collapsed,
}

/// A conquest zone's capture level; empty and idle on the other kinds.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct ZoneMeter {
    /// 0 empty to 1 full.
    pub progress: f32,
    pub state: ZoneState,
}

/// How a circle zone's ring is drawn.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Reflect)]
pub struct ZoneStyle {
    pub segments: u8,
    /// Radians per second at empty progress.
    pub spin: f32,
    /// Radians per second at full progress.
    pub full_spin: f32,
}

impl Default for ZoneStyle {
    fn default() -> Self {
        Self {
            segments: ZONE_SEGMENTS,
            spin: ZONE_SPIN,
            full_spin: ZONE_FULL_SPIN,
        }
    }
}

/// What a zone does. Server-side: clients only see its effects.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub enum ZoneBehavior {
    /// Rates are in progress per second (1 is a full capture).
    Conquest {
        attack_rate: f32,
        defend_rate: f32,
        idle_regen_rate: f32,
        max_rate: Option<f32>,
        shrink_with_progress: bool,
        min_radius: f32,
    },
    /// A circle losing `rate` units of radius per second.
    Shrink { rate: f32, min_radius: f32 },
    /// Entry and exit events only.
    #[default]
    Trigger,
}

/// What a zone remembers between ticks. A fresh one is the reset of ZONE-3
/// (with the zone's initial [`Zone`] and an empty [`ZoneMeter`]).
#[derive(Component, Clone, Debug, PartialEq)]
pub struct ZoneMemory {
    pub initial: ZoneShape,
    /// Occupants after the last step; `None` before the first, so the riders
    /// placed inside at the start do not "enter".
    occupants: Option<Vec<Entity>>,
}

impl ZoneMemory {
    pub fn new(initial: ZoneShape) -> Self {
        Self {
            initial,
            occupants: None,
        }
    }
}

/// A rider as a zone sees it.
#[derive(Clone, Copy, Debug)]
pub struct ZoneRider {
    /// Its player: what owns, scores and is reported.
    pub entity: Entity,
    pub team: Option<TeamId>,
    pub position: DVec2,
    pub alive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneEvent {
    /// `by` is the attacking side with the most occupants, `None` on a tie.
    Conquered {
        by: Option<Side>,
    },
    Entered(Entity),
    Exited(Entity),
}

/// One `Playing` tick of `dt` seconds. `riders` are given in a stable order,
/// which the entry and exit events keep.
pub fn step_zone(
    zone: &mut Zone,
    meter: &mut ZoneMeter,
    memory: &mut ZoneMemory,
    behavior: &ZoneBehavior,
    riders: &[ZoneRider],
    dt: f32,
) -> Vec<ZoneEvent> {
    let mut events = Vec::new();
    let inside = |shape: &ZoneShape| -> Vec<Entity> {
        riders
            .iter()
            .filter(|r| r.alive && shape.contains(r.position))
            .map(|r| r.entity)
            .collect()
    };
    let before = memory
        .occupants
        .take()
        .unwrap_or_else(|| inside(&zone.shape));

    match *behavior {
        ZoneBehavior::Conquest {
            attack_rate,
            defend_rate,
            idle_regen_rate,
            max_rate,
            shrink_with_progress,
            min_radius,
        } if meter.state != ZoneState::Collapsed && zone.owner != ZoneOwner::Neutral => {
            let (defenders, attackers): (Vec<&ZoneRider>, Vec<&ZoneRider>) = riders
                .iter()
                .filter(|r| r.alive && zone.shape.contains(r.position))
                .partition(|r| zone.owner.owns(r));
            let change = if attackers.is_empty() && defenders.is_empty() {
                -idle_regen_rate
            } else {
                let change =
                    attackers.len() as f32 * attack_rate - defenders.len() as f32 * defend_rate;
                max_rate.map_or(change, |max| change.min(max))
            };
            meter.progress = (meter.progress + change * dt).clamp(0.0, 1.0);
            meter.state = match (attackers.is_empty(), defenders.is_empty()) {
                (true, _) => ZoneState::Idle,
                (false, true) => ZoneState::Active,
                (false, false) => ZoneState::Contested,
            };
            if meter.progress >= 1.0 - PROGRESS_SLACK {
                meter.progress = 1.0;
                meter.state = ZoneState::Collapsed;
                events.push(ZoneEvent::Conquered {
                    by: majority(&attackers),
                });
            }
            if shrink_with_progress
                && let ZoneShape::Circle { radius, .. } = &mut zone.shape
                && let ZoneShape::Circle { radius: full, .. } = memory.initial
            {
                let floor = min_radius.clamp(0.0, full.max(0.0));
                *radius = full + (floor - full) * meter.progress;
            }
        }
        ZoneBehavior::Shrink { rate, min_radius } => {
            if let ZoneShape::Circle { radius, .. } = &mut zone.shape {
                // Never grows a circle that started under its minimum.
                *radius = (*radius - rate * dt).max(min_radius.min(*radius));
            }
        }
        _ => {}
    }

    let after = inside(&zone.shape);
    for rider in riders.iter().filter(|r| r.alive) {
        match (
            before.contains(&rider.entity),
            after.contains(&rider.entity),
        ) {
            (false, true) => events.push(ZoneEvent::Entered(rider.entity)),
            (true, false) => events.push(ZoneEvent::Exited(rider.entity)),
            _ => {}
        }
    }
    memory.occupants = Some(after);
    events
}

/// The side with the most riders in `attackers`, `None` on a tie.
fn majority(attackers: &[&ZoneRider]) -> Option<Side> {
    let mut counts: Vec<(Side, usize)> = Vec::new();
    for rider in attackers {
        let side = Side::of(rider.entity, rider.team);
        match counts.iter_mut().find(|(s, _)| *s == side) {
            Some((_, n)) => *n += 1,
            None => counts.push((side, 1)),
        }
    }
    let most = counts.iter().map(|(_, n)| *n).max()?;
    let mut top = counts.iter().filter(|(_, n)| *n == most);
    match (top.next(), top.next()) {
        (Some((side, _)), None) => Some(*side),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 120.0;
    const HOME: TeamId = TeamId(0);
    const AWAY: TeamId = TeamId(1);

    fn rider(n: u32, team: TeamId, x: f64) -> ZoneRider {
        ZoneRider {
            entity: Entity::from_raw_u32(n).unwrap(),
            team: Some(team),
            position: DVec2::new(x, 0.0),
            alive: true,
        }
    }

    struct Sim {
        zone: Zone,
        meter: ZoneMeter,
        memory: ZoneMemory,
        behavior: ZoneBehavior,
    }

    impl Sim {
        fn new(behavior: ZoneBehavior) -> Self {
            let shape = ZoneShape::Circle {
                center: Vec2::ZERO,
                radius: 100.0,
            };
            Self {
                zone: Zone {
                    shape,
                    owner: ZoneOwner::Team(HOME),
                },
                meter: ZoneMeter::default(),
                memory: ZoneMemory::new(shape),
                behavior,
            }
        }

        fn run(&mut self, ticks: u32, riders: &[ZoneRider]) -> Vec<ZoneEvent> {
            (0..ticks)
                .flat_map(|_| {
                    step_zone(
                        &mut self.zone,
                        &mut self.meter,
                        &mut self.memory,
                        &self.behavior,
                        riders,
                        DT,
                    )
                })
                .collect()
        }

        fn radius(&self) -> f32 {
            match self.zone.shape {
                ZoneShape::Circle { radius, .. } => radius,
                ZoneShape::Rect { .. } => unreachable!(),
            }
        }
    }

    fn conquest() -> ZoneBehavior {
        ZoneBehavior::Conquest {
            attack_rate: 0.5,
            defend_rate: 0.5,
            idle_regen_rate: 0.25,
            max_rate: None,
            shrink_with_progress: false,
            min_radius: 0.0,
        }
    }

    #[test]
    fn a_lone_attacker_conquers_once_and_the_zone_then_holds() {
        let mut sim = Sim::new(conquest());
        let attacker = [rider(1, AWAY, 0.0)];
        assert!(sim.run(239, &attacker).is_empty());
        assert_eq!(sim.meter.state, ZoneState::Active);
        assert_eq!(
            sim.run(1, &attacker),
            [ZoneEvent::Conquered {
                by: Some(Side::Team(AWAY))
            }]
        );
        assert!(sim.run(600, &[]).is_empty());
        assert_eq!(
            (sim.meter.progress, sim.meter.state),
            (1.0, ZoneState::Collapsed)
        );
    }

    #[test]
    fn matched_riders_stall_the_zone_and_an_empty_one_regains() {
        let mut sim = Sim::new(conquest());
        sim.run(120, &[rider(1, AWAY, 0.0)]);
        let half = sim.meter.progress;
        sim.run(240, &[rider(1, AWAY, 0.0), rider(2, HOME, 10.0)]);
        assert!((sim.meter.progress - half).abs() < 1e-4);
        assert_eq!(sim.meter.state, ZoneState::Contested);
        // A defender alone pushes it back at the defend rate.
        sim.run(60, &[rider(2, HOME, 10.0)]);
        assert!((half - sim.meter.progress - 0.25).abs() < 1e-3);
        // Nobody: the idle rate, never below empty.
        sim.run(1200, &[]);
        assert_eq!(sim.meter.progress, 0.0);
    }

    #[test]
    fn the_rate_cap_and_a_tie_of_attackers_apply() {
        let mut capped = conquest();
        if let ZoneBehavior::Conquest { max_rate, .. } = &mut capped {
            *max_rate = Some(0.5);
        }
        let mut sim = Sim::new(capped);
        let both = [rider(1, AWAY, 0.0), rider(2, TeamId(2), 0.0)];
        assert!(sim.run(239, &both).is_empty());
        assert_eq!(sim.run(1, &both), [ZoneEvent::Conquered { by: None }]);
    }

    #[test]
    fn a_zone_shrinking_with_progress_grows_back() {
        let mut behavior = conquest();
        if let ZoneBehavior::Conquest {
            shrink_with_progress,
            min_radius,
            ..
        } = &mut behavior
        {
            (*shrink_with_progress, *min_radius) = (true, 20.0);
        }
        let mut sim = Sim::new(behavior);
        sim.run(120, &[rider(1, AWAY, 0.0)]);
        assert!((sim.radius() - 60.0).abs() < 0.1);
        sim.run(480, &[]);
        assert_eq!(sim.radius(), 100.0);
    }

    #[test]
    fn a_shrinking_ring_stops_at_its_minimum_and_expels_who_it_passes() {
        let mut sim = Sim::new(ZoneBehavior::Shrink {
            rate: 60.0,
            min_radius: 30.0,
        });
        let at = [rider(1, AWAY, 50.0)];
        let events = sim.run(600, &at);
        assert_eq!(events, [ZoneEvent::Exited(at[0].entity)]);
        assert_eq!(sim.radius(), 30.0);
    }

    #[test]
    fn crossing_the_edge_enters_and_exits_but_dying_inside_does_not() {
        let mut sim = Sim::new(ZoneBehavior::Trigger);
        let mut one = rider(1, AWAY, 0.0);
        // Placed inside: no entry on the first tick.
        assert!(sim.run(1, &[one]).is_empty());
        one.position.x = 101.0;
        assert_eq!(sim.run(1, &[one]), [ZoneEvent::Exited(one.entity)]);
        one.position.x = 100.0;
        assert_eq!(sim.run(1, &[one]), [ZoneEvent::Entered(one.entity)]);
        one.alive = false;
        assert!(sim.run(1, &[one]).is_empty());
    }
}
