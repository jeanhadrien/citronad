//! Zones as the bots see them: live geometry, and what the room's rules make of
//! each one. The game derives the meaning ([`ZoneRole`]); nothing here knows a
//! mode.
//!
//! A lethal edge is a wall standing where the edge will be: it bounds rays and
//! rollouts ([`ZoneBrief::exit`], [`ZoneBrief::leaves`]) and dates the room's
//! cells ([`dies_at`]). It binds only a rider that is inside it now: one
//! outside has no exit to make.

use bevy_ecs::prelude::*;
use glam::{DVec2, Vec2};
use shared::{ZoneOwner, ZoneShape};

/// A cell that is never outside a lethal zone.
pub(crate) const NEVER: u16 = u16::MAX;
/// The fastest an edge is taken to close, as a share of the rider's pace.
const EDGE_SHARE_MAX: f32 = 0.99;

/// What the room's rules make of a zone, on the zone's entity. A rule the
/// derivation does not understand sets nothing.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZoneRole {
    /// The zone's place in the room's list.
    pub index: u8,
    /// Leaving it retires the rider.
    pub lethal_edge: bool,
    /// A team-owned conquest zone.
    pub base: bool,
    /// Entering it scores for the rider, or ends the round in its favour.
    pub destination: bool,
}

/// One zone of a snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoneBrief {
    /// Where it is now.
    pub shape: ZoneShape,
    /// Radius a circle loses per tick, `0` for a still zone.
    pub shrink: f32,
    /// The radius it stops shrinking at.
    pub min_radius: f32,
    pub owner: ZoneOwner,
    pub role: ZoneRole,
}

impl ZoneBrief {
    /// Whether leaving it retires a rider now at `from`.
    fn binds(&self, from: DVec2) -> bool {
        self.role.lethal_edge && self.shape.contains(from)
    }

    /// The shape `ticks` ticks from now, drawn in by `margin`.
    fn after(&self, ticks: f32, margin: f32) -> ZoneShape {
        match self.shape {
            ZoneShape::Circle { center, radius } => {
                let floor = self.min_radius.min(radius);
                ZoneShape::Circle {
                    center,
                    radius: ((radius - self.shrink * ticks).max(floor) - margin).max(0.0),
                }
            }
            ZoneShape::Rect { a, b } => {
                let inset = Vec2::splat(margin);
                ZoneShape::Rect {
                    a: a.min(b) + inset,
                    b: a.max(b) - inset,
                }
            }
        }
    }

    /// `margin`, or none for a rider already within it (it still has to be told
    /// which way is in).
    fn margin_at(&self, from: DVec2, margin: f32) -> f32 {
        if self.after(0.0, margin).contains(from) {
            margin
        } else {
            0.0
        }
    }

    /// Whether a rider now at `from` has left it by being at `to`, `ticks`
    /// ticks from now.
    pub fn leaves(&self, from: DVec2, to: DVec2, ticks: u32, margin: f32) -> bool {
        self.binds(from)
            && !self
                .after(ticks as f32, self.margin_at(from, margin))
                .contains(to)
    }

    /// How far a rider can go along `dir` from `origin`, starting `delay` ticks
    /// from now at `pace` units a tick, before it is outside. Infinite when the
    /// edge does not bind `origin`.
    pub fn exit(&self, origin: DVec2, dir: Vec2, delay: f32, pace: f32, margin: f32) -> f32 {
        if !self.binds(origin) {
            return f32::INFINITY;
        }
        let margin = self.margin_at(origin, margin);
        let pos = origin.as_vec2();
        match self.after(delay, margin) {
            ZoneShape::Circle { center, radius } => {
                let q = pos - center;
                let floor = (self.min_radius.min(radius + margin) - margin).max(0.0);
                // Where the ray meets the circle of `floor`, if it does.
                let still = |r: f32| {
                    let half = q.dot(dir);
                    let under = half * half - (q.length_squared() - r * r);
                    (under >= 0.0).then(|| (-half - under.sqrt(), -half + under.sqrt()))
                };
                // The closing edge: `|q + d l| = radius - v l`.
                let v = (self.shrink / pace.max(f32::EPSILON)).min(EDGE_SHARE_MAX);
                let inside = q.length_squared() <= radius * radius;
                let closing = inside.then(|| {
                    let a = 1.0 - v * v;
                    let b = q.dot(dir) + radius * v;
                    let c = q.length_squared() - radius * radius;
                    (-b + (b * b - a * c).max(0.0).sqrt()) / a
                });
                match (closing, still(floor)) {
                    // Past where it stops closing, the floor carries on.
                    (Some(out), Some((enter, leave))) if enter <= out => out.max(leave),
                    (Some(out), _) => out.max(0.0),
                    (None, Some((enter, leave))) if enter <= 0.0 => leave.max(0.0),
                    (None, _) => 0.0,
                }
            }
            ZoneShape::Rect { a, b } => (0..2)
                .filter(|&k| dir[k] != 0.0)
                .map(|k| {
                    let wall = if dir[k] > 0.0 { b[k] } else { a[k] };
                    (wall - pos[k]) / dir[k]
                })
                .fold(f32::INFINITY, f32::min)
                .max(0.0),
        }
    }

    /// Ticks until `p` is outside it: `0` already, [`NEVER`] not at all.
    fn covers_until(&self, p: Vec2) -> u16 {
        if !self.shape.contains(p.as_dvec2()) {
            return 0;
        }
        match self.shape {
            ZoneShape::Circle { center, radius } if self.shrink > 0.0 => {
                let distance = center.distance(p);
                if distance <= self.min_radius {
                    NEVER
                } else {
                    ((radius - distance) / self.shrink)
                        .max(0.0)
                        .min(f32::from(NEVER - 1)) as u16
                }
            }
            _ => NEVER,
        }
    }
}

/// Ticks until `p` is outside every lethal zone. With several of them this is
/// the kindest reading; rays and rollouts stay exact.
pub(crate) fn dies_at(zones: &[ZoneBrief], p: Vec2) -> u16 {
    zones
        .iter()
        .filter(|zone| zone.role.lethal_edge)
        .map(|zone| zone.covers_until(p))
        .max()
        .unwrap_or(NEVER)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(radius: f32, shrink: f32, min_radius: f32) -> ZoneBrief {
        ZoneBrief {
            shape: ZoneShape::Circle {
                center: Vec2::ZERO,
                radius,
            },
            shrink,
            min_radius,
            owner: ZoneOwner::Neutral,
            role: ZoneRole {
                lethal_edge: true,
                ..ZoneRole::default()
            },
        }
    }

    #[test]
    fn a_closing_ring_is_met_where_it_will_be() {
        let zone = ring(500.0, 0.1, 100.0);
        let out = zone.exit(DVec2::ZERO, Vec2::X, 0.0, 1.0, 0.0);
        // Rider and edge meet: `l = 500 - 0.1 l`.
        assert!((out - 500.0 / 1.1).abs() < 0.01, "{out}");
        assert!(!zone.leaves(DVec2::ZERO, DVec2::new(450.0, 0.0), 450, 0.0));
        assert!(zone.leaves(DVec2::ZERO, DVec2::new(460.0, 0.0), 460, 0.0));
        // It stops at its floor, and a late start meets it sooner.
        let out = ring(500.0, 1.0, 400.0).exit(DVec2::ZERO, Vec2::X, 0.0, 1.0, 0.0);
        assert!((out - 400.0).abs() < 0.01, "{out}");
        let late = zone.exit(DVec2::ZERO, Vec2::X, 1000.0, 1.0, 0.0);
        assert!((late - 400.0 / 1.1).abs() < 0.01, "{late}");
    }

    #[test]
    fn an_edge_binds_only_a_rider_inside_it() {
        let zone = ring(100.0, 0.0, 0.0);
        let outside = DVec2::new(200.0, 0.0);
        assert_eq!(zone.exit(outside, Vec2::X, 0.0, 1.0, 0.0), f32::INFINITY);
        assert!(!zone.leaves(outside, outside, 10, 0.0));
        // Within the margin, the way in is still open.
        let edge = DVec2::new(98.0, 0.0);
        assert!(zone.exit(edge, Vec2::NEG_X, 0.0, 1.0, 5.0) > 190.0);
        assert!(zone.exit(edge, Vec2::X, 0.0, 1.0, 5.0) < 3.0);
    }

    #[test]
    fn a_cell_dies_when_the_ring_passes_it() {
        let zones = [ring(500.0, 0.5, 100.0)];
        assert_eq!(dies_at(&zones, Vec2::new(600.0, 0.0)), 0);
        assert_eq!(dies_at(&zones, Vec2::new(400.0, 0.0)), 200);
        assert_eq!(dies_at(&zones, Vec2::new(50.0, 0.0)), NEVER);
        assert_eq!(dies_at(&[], Vec2::ZERO), NEVER);
    }
}
