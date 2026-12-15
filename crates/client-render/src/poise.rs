//! How a lightcycle body sits, drawing only: a visual yaw that trails the
//! sim's snapped heading and a lean (roll) into turns. The sim turns in one
//! tick; the body sweeps after it and tilts, then rights itself.
//!
//! Yaw: at most `turn_max_lag_deg` behind the sim heading (the rest of a turn
//! is taken at once), then eased in by `turn_yaw_rate` per world unit the
//! head travels, so a faster rider turns faster. Lean: a damped spring on the
//! roll angle, kicked by each change of the sim heading, capped at
//! `lean_max_deg`. Positive lean is to the left (into a left turn).

use bevy::prelude::*;
use std::f32::consts::{PI, TAU};

use super::player::RiderLookParams;

/// The longest step the lean spring integrates in one go, in seconds: a long
/// frame is split so a stiff spring stays stable.
const MAX_SPRING_STEP: f32 = 1.0 / 240.0;

/// `a` wrapped into `(-PI, PI]`.
fn wrap(a: f32) -> f32 {
    let a = (a + PI).rem_euclid(TAU) - PI;
    if a <= -PI { a + TAU } else { a }
}

/// A body's drawn yaw and lean, and what they follow.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Poise {
    /// Drawn heading angle, radians from +X.
    pub yaw: f32,
    /// Roll, radians; positive leans left.
    pub lean: f32,
    lean_speed: f32,
    /// The sim heading angle seen last frame.
    target: f32,
    /// The drawn head last frame.
    head: Vec2,
    /// Whether the next step starts over (spawn, respawn, teleport).
    fresh: bool,
}

impl Poise {
    /// A poise that takes the first pose it is given as it is.
    pub fn new() -> Self {
        Poise {
            fresh: true,
            ..default()
        }
    }

    /// Start over on the next step: no sweep, no lean.
    pub fn reset(&mut self) {
        self.fresh = true;
    }

    /// The unit direction the body is drawn facing.
    pub fn dir(&self) -> Vec2 {
        Vec2::from_angle(self.yaw)
    }

    /// Follow the sim heading `heading` (unit) at the drawn `head` over `dt`
    /// seconds.
    pub fn step(&mut self, head: Vec2, heading: Vec2, dt: f32, p: &RiderLookParams) {
        let target = heading.to_angle();
        let travelled = head.distance(self.head);
        if self.fresh || !travelled.is_finite() || travelled > p.snap_distance {
            *self = Poise {
                yaw: target,
                target,
                head,
                ..default()
            };
            return;
        }
        // A turn of the sim kicks the lean toward its inside.
        let turn = wrap(target - self.target);
        self.lean_speed += p.lean_kick * turn;
        self.target = target;
        self.head = head;

        // The sweep: never further behind than the lag, then eased in.
        let max_lag = p.turn_max_lag_deg.to_radians().max(0.0);
        let behind = wrap(target - self.yaw).clamp(-max_lag, max_lag);
        let eased = behind * (-p.turn_yaw_rate.max(0.0) * travelled).exp();
        self.yaw = wrap(target - eased);

        // The lean spring, split into short steps.
        let max_lean = p.lean_max_deg.to_radians().max(0.0);
        let steps = (dt.max(0.0) / MAX_SPRING_STEP).ceil().max(1.0);
        let h = dt.max(0.0) / steps;
        for _ in 0..steps as u32 {
            let accel = -p.lean_stiffness * self.lean - p.lean_damping * self.lean_speed;
            self.lean_speed += accel * h;
            self.lean += self.lean_speed * h;
            if self.lean.abs() > max_lean {
                self.lean = self.lean.clamp(-max_lean, max_lean);
                if self.lean * self.lean_speed > 0.0 {
                    self.lean_speed = 0.0;
                }
            }
        }
    }

    /// The body's transform: nose `anchor_offset` lengths ahead of `head`
    /// along the drawn yaw, turned and leaned, scaled to the rider length.
    pub fn placed(&self, head: Vec2, p: &RiderLookParams) -> Transform {
        let ahead = self.dir() * p.anchor_offset * p.rider_length;
        Transform {
            translation: (head + ahead).extend(0.0),
            // Roll about the body's own +X; a positive angle there tips the
            // top to the right, so the left lean is its negative.
            rotation: Quat::from_rotation_z(self.yaw) * Quat::from_rotation_x(-self.lean),
            scale: Vec3::splat(p.rider_length),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 120.0;

    fn params() -> RiderLookParams {
        RiderLookParams::default()
    }

    /// A poise riding +X, settled, at `head`.
    fn riding(head: Vec2) -> Poise {
        let mut poise = Poise::new();
        poise.step(head, Vec2::X, DT, &params());
        poise
    }

    #[test]
    fn a_turn_jumps_to_the_lag_then_sweeps_in_as_the_rider_moves() {
        let p = params();
        let mut poise = riding(Vec2::ZERO);
        // Turn left without moving: only the jump.
        poise.step(Vec2::ZERO, Vec2::Y, DT, &p);
        let lag = p.turn_max_lag_deg.to_radians();
        assert!((poise.yaw - (PI / 2.0 - lag)).abs() < 1e-4, "{}", poise.yaw);
        // Riding on along +Y closes the rest.
        let mut head = Vec2::ZERO;
        for _ in 0..240 {
            head += Vec2::Y * 2.0;
            poise.step(head, Vec2::Y, DT, &p);
        }
        assert!((poise.yaw - PI / 2.0).abs() < 1e-3, "{}", poise.yaw);
    }

    #[test]
    fn a_turn_leans_inside_within_the_cap_and_rights_itself() {
        let p = params();
        let mut poise = riding(Vec2::ZERO);
        let mut head = Vec2::ZERO;
        let mut most = 0.0_f32;
        poise.step(head, Vec2::Y, DT, &p);
        for _ in 0..600 {
            head += Vec2::Y;
            poise.step(head, Vec2::Y, DT, &p);
            most = most.max(poise.lean);
            assert!(poise.lean <= p.lean_max_deg.to_radians() + 1e-6);
        }
        assert!(most > 0.0, "a left turn leans left");
        assert!(poise.lean.abs() < 1e-3, "upright again: {}", poise.lean);
    }

    #[test]
    fn a_teleport_or_a_reset_snaps_without_a_sweep_or_a_lean() {
        let p = params();
        let mut poise = riding(Vec2::ZERO);
        let far = Vec2::splat(p.snap_distance * 2.0);
        poise.step(far, -Vec2::X, DT, &p);
        assert_eq!((poise.yaw.abs(), poise.lean), (PI, 0.0));
        poise.step(far, Vec2::Y, DT, &p);
        assert!(poise.lean != 0.0);
        poise.reset();
        poise.step(far, Vec2::X, DT, &p);
        assert_eq!((poise.yaw, poise.lean), (0.0, 0.0));
    }

    #[test]
    fn the_nose_sits_the_anchor_ahead_of_the_head() {
        let p = params();
        let poise = riding(Vec2::new(5.0, 7.0));
        let nose = poise
            .placed(Vec2::new(5.0, 7.0), &p)
            .transform_point(Vec3::ZERO);
        let ahead = p.anchor_offset * p.rider_length;
        assert!(nose.truncate().distance(Vec2::new(5.0 + ahead, 7.0)) < 1e-4);
    }
}
