//! A soldier: the on-foot pawn of a player whose rider died while on-foot is
//! on (`docs/specs/gameplay/soldier.md`), its state and its aim.

use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use glam::DVec2;
use serde::{Deserialize, Serialize};

use crate::{ActionState, PlayerInput};

/// Marker for a soldier: the on-foot pawn of a [`crate::Player`], named by its
/// [`SoldierOf`]. Lives from the rider's death (SOL-1) until it is a rider
/// again (SOL-8, GUN-11), is retired (SOL-12), or the player's rider is
/// placed again after the soldier died (SOL-10). Leaves no trail (SOL-3).
#[derive(Component, Default, Serialize, Deserialize, Reflect)]
#[require(Footing, SoldierState, ActionState<PlayerInput>)]
pub struct Soldier;

/// On a [`Soldier`]: the [`crate::Player`] it belongs to. Set at spawn and
/// never changed; replicated (mapped). Its other half, [`OnFoot`], is kept by
/// the ECS. A second relationship next to [`crate::PawnOf`], so a player's
/// [`crate::Pawn`] stays its rider.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[relationship(relationship_target = OnFoot)]
pub struct SoldierOf(pub Entity);

/// On a [`crate::Player`]: its soldier, while it has one. Local: derived from
/// the replicated [`SoldierOf`]. Despawning the player despawns its soldier.
#[derive(Component, Debug, PartialEq, Eq)]
#[relationship_target(relationship = SoldierOf, linked_spawn)]
pub struct OnFoot(Entity);

impl OnFoot {
    pub fn get(&self) -> Entity {
        self.0
    }
}

/// Where a soldier stands on the arena floor and where it looks. The sim
/// moves it every tick the soldier walks: predicted as one component.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Footing {
    /// On the floor plane, in sim precision like a rider's `Pose`.
    pub position: DVec2,
    pub aim: Aim,
}

/// Whether a soldier lives, its ammo and its reload. Decided by the server
/// alone (shots and splats are not predicted); changes on those events and
/// while a reload counts down.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct SoldierState {
    pub alive: bool,
    /// Shots held. Spent by a miss (GUN-6), never regained in one on-foot life.
    pub ammo: u8,
    /// Ticks before the soldier may fire again (GUN-9); 0 = ready.
    pub reload: u16,
}

impl SoldierState {
    /// A soldier entering the arena with `ammo` shots (GUN-1).
    pub const fn armed(ammo: u8) -> Self {
        Self {
            alive: true,
            ammo,
            reload: 0,
        }
    }

    /// Alive, ammo in hand, not reloading (GUN-3).
    pub const fn may_fire(&self) -> bool {
        self.alive && self.ammo > 0 && self.reload == 0
    }
}

/// Where a soldier looks and fires (a held input, copied to [`Footing`]).
/// Integers, so an input compares and travels exactly: `yaw` is a fraction
/// of a full turn counterclockwise from +X (`u16::MAX + 1` = one turn),
/// `pitch` the same units up from the floor plane (±[`Aim::QUARTER`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub struct Aim {
    pub yaw: u16,
    pub pitch: i16,
}

impl Aim {
    /// A quarter turn in aim units.
    pub const QUARTER: u16 = 1 << 14;
    const UNITS_PER_TURN: f64 = 65_536.0;

    /// The aim along a rider's cardinal `heading` (±X / ±Y), level. Exact: no
    /// trigonometry.
    pub fn along(heading: glam::Vec2) -> Self {
        let quarters = if heading.x.abs() >= heading.y.abs() {
            if heading.x >= 0.0 { 0 } else { 2 }
        } else if heading.y >= 0.0 {
            1
        } else {
            3
        };
        Self {
            yaw: quarters * Self::QUARTER,
            pitch: 0,
        }
    }

    /// The aim at `yaw` and `pitch` radians (a client's camera). Pitch is
    /// clamped to straight up and straight down.
    pub fn from_radians(yaw: f32, pitch: f32) -> Self {
        let turn = core::f64::consts::TAU;
        let yaw = (f64::from(yaw) / turn).rem_euclid(1.0) * Self::UNITS_PER_TURN;
        let quarter = f64::from(Self::QUARTER);
        let pitch = (f64::from(pitch) / turn * Self::UNITS_PER_TURN).clamp(-quarter, quarter);
        // A full turn rounds to 65 536, which wraps to 0 (the same yaw).
        Self {
            yaw: yaw.round() as u32 as u16,
            pitch: pitch.round() as i16,
        }
    }

    /// Yaw in radians, in `[0, 2π)`.
    pub fn yaw_radians(self) -> f64 {
        f64::from(self.yaw) / Self::UNITS_PER_TURN * core::f64::consts::TAU
    }

    /// Pitch in radians, in `[-π/2, π/2]`.
    pub fn pitch_radians(self) -> f64 {
        f64::from(self.pitch) / Self::UNITS_PER_TURN * core::f64::consts::TAU
    }

    /// The unit direction of the yaw on the floor plane. Uses trigonometry, so
    /// it is for what the server decides alone (shots), never for predicted
    /// state.
    pub fn floor_direction(self) -> DVec2 {
        let (sin, cos) = self.yaw_radians().sin_cos();
        DVec2::new(cos, sin)
    }

    /// The unit direction of the aim in space (Z up): the yaw on the floor
    /// plane, tilted by the pitch. Trigonometry: the server's shots only.
    pub fn direction(self) -> glam::DVec3 {
        let (sin, cos) = self.pitch_radians().sin_cos();
        (self.floor_direction() * cos).extend(sin)
    }
}

/// Where a soldier wants to walk this tick: a world-space direction on the
/// floor plane, each axis in `-127..=127` (127 = full speed along it). A
/// longer vector is cut to full speed (SOL-4). A client turns its camera's
/// frame into this, so the sim needs no trigonometry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub struct Walk {
    pub x: i8,
    pub y: i8,
}

impl Walk {
    /// Full speed on one axis.
    pub const FULL: f64 = 127.0;

    /// The displacement of one tick at most `step` long.
    pub fn displacement(self, step: f64) -> DVec2 {
        let wish = DVec2::new(f64::from(self.x), f64::from(self.y)) / Self::FULL;
        let length_squared = wish.length_squared();
        if length_squared == 0.0 {
            return DVec2::ZERO;
        }
        // `sqrt` is correctly rounded (IEEE 754): the same bits on every peer.
        let scale = if length_squared > 1.0 {
            step / length_squared.sqrt()
        } else {
            step
        };
        wish * scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    #[test]
    fn a_cardinal_heading_is_an_exact_aim() {
        for (heading, quarters) in [
            (Vec2::X, 0),
            (Vec2::Y, 1),
            (Vec2::NEG_X, 2),
            (Vec2::NEG_Y, 3),
        ] {
            let aim = Aim::along(heading);
            assert_eq!(aim.yaw, quarters * Aim::QUARTER);
            let direction = aim.floor_direction();
            assert!(
                (direction - heading.as_dvec2()).length() < 1e-9,
                "{heading}"
            );
        }
    }

    #[test]
    fn radians_round_trip_within_one_unit() {
        let aim = Aim::from_radians(-core::f32::consts::FRAC_PI_2, 0.3);
        assert_eq!(aim.yaw, 3 * Aim::QUARTER);
        assert!((aim.pitch_radians() - 0.3).abs() < 1e-3);
        let up = Aim::from_radians(0.0, 10.0);
        assert_eq!(up.pitch, Aim::QUARTER as i16);
    }

    #[test]
    fn a_walk_never_beats_the_step() {
        let step = 2.0;
        let diagonal = Walk { x: 127, y: 127 }.displacement(step);
        assert!((diagonal.length() - step).abs() < 1e-12);
        let slow = Walk { x: 0, y: -64 }.displacement(step);
        assert!(slow.length() < step && slow.y < 0.0);
        assert_eq!(Walk::default().displacement(step), DVec2::ZERO);
    }
}
