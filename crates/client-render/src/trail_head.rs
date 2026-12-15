//! A trail's head as drawn: the last `trail_blend_length` of it bends into the
//! back of the body, lower, leaning with it and marked for the shader's fade
//! and glow (`UV_1`). Drawing only: the sim's trail and its hits are untouched.
//!
//! A point at arc length `s` behind the head has `r = 1 - s / blend` (0 to 1,
//! 1 on the head). It is pulled toward the tail target
//! `T = head - dir * trail_tail_offset` by `w = (0.2 r + r^2) / 2` times the
//! warp strength; its top drops by `trail_head_height_drop * r^2`; its top
//! shears sideways by the body's lean times `r^2 * trail_lean_shear`. The
//! window is cut finely, so a fresh corner curves into the body and turns
//! back into a sharp corner as the rider leaves it.

use bevy::prelude::*;

use super::player::RiderLookParams;
use super::wall::Section;

/// Pieces the blend window is cut into, at most, along the trail.
const BLEND_STEPS: f32 = 32.0;

/// How a rider's trail head is drawn this frame.
#[derive(Clone, Copy, Debug)]
pub struct Head {
    /// The drawn head (the trail's last point).
    pub at: Vec2,
    /// The unit direction the body is drawn facing.
    pub dir: Vec2,
    /// The body's lean, radians; positive leans left.
    pub lean: f32,
    /// How much of the warp, taper, shear and head marks apply, 0 to 1 (a dead
    /// rider's trail settles to 0: a plain trail).
    pub amount: f32,
}

/// `trail` (tail first, head last) as drawn sections, its head bent as `head`
/// says.
pub fn sections(trail: &[Vec2], head: Head, p: &RiderLookParams) -> Vec<Section> {
    let blend = p.trail_blend_length;
    let amount = head.amount.clamp(0.0, 1.0);
    if blend <= 0.0 || amount <= 0.0 {
        return trail
            .iter()
            .map(|&q| Section::plain(q, p.trail_height))
            .collect();
    }
    let tail = head.at - head.dir * p.trail_tail_offset;
    let lean = head.lean * p.trail_lean_shear;
    let side = head.dir.perp();
    let section = |q: Vec2, s: f32| {
        let r = (1.0 - s / blend).clamp(0.0, 1.0);
        let r2 = r * r;
        let w = (0.2 * r + r2) * 0.5 * p.trail_warp_strength * amount;
        let top = p.trail_height * (1.0 - p.trail_head_height_drop * r2 * amount);
        Section {
            at: q.lerp(tail, w),
            true_at: q,
            top,
            shear: side * top * (lean * r2 * amount).tan(),
            head: r * amount,
        }
    };

    // Arc length from each point to the head.
    let mut behind = vec![0.0; trail.len()];
    for i in (0..trail.len().saturating_sub(1)).rev() {
        behind[i] = behind[i + 1] + trail[i].distance(trail[i + 1]);
    }
    let step = blend / BLEND_STEPS;
    let mut out = Vec::with_capacity(trail.len() + BLEND_STEPS as usize + 2);
    for i in 0..trail.len() {
        if i > 0 {
            // Cut the leg from the point before where it is in the window.
            let (a, b) = (trail[i - 1], trail[i]);
            let (sa, sb) = (behind[i - 1], behind[i]);
            if sa > sb && sb < blend {
                let at = |s: f32| a.lerp(b, (sa - s) / (sa - sb));
                let start = sa.min(blend);
                if sa > blend {
                    out.push(section(at(blend), blend));
                }
                let mut k = (start / step).ceil() - 1.0;
                while k * step > sb {
                    if k * step < start {
                        out.push(section(at(k * step), k * step));
                    }
                    k -= 1.0;
                }
            }
        }
        out.push(section(trail[i], behind[i]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> RiderLookParams {
        RiderLookParams::default()
    }

    fn head(at: Vec2, dir: Vec2, lean: f32, amount: f32) -> Head {
        Head {
            at,
            dir,
            lean,
            amount,
        }
    }

    /// A rider riding +X to `x`, from `x - length`.
    fn straight(x: f32, length: f32) -> Vec<Vec2> {
        vec![Vec2::new(x - length, 0.0), Vec2::new(x, 0.0)]
    }

    #[test]
    fn the_head_bends_toward_the_tail_target_and_the_far_trail_stays_put() {
        let p = params();
        let trail = straight(0.0, p.trail_blend_length * 3.0);
        let out = sections(&trail, head(Vec2::ZERO, Vec2::X, 0.0, 1.0), &p);
        let first = out.first().unwrap();
        assert_eq!(
            (first.at, first.top, first.head),
            (trail[0], p.trail_height, 0.0)
        );
        let last = out.last().unwrap();
        // w = 0.6 at r = 1: 60 % of the way to the tail target.
        let tail = -p.trail_tail_offset * 0.6 * p.trail_warp_strength;
        assert!((last.at.x - tail).abs() < 1e-4, "{}", last.at.x);
        assert!((last.top - p.trail_height * (1.0 - p.trail_head_height_drop)).abs() < 1e-4);
        assert_eq!(last.true_at, Vec2::ZERO);
        assert_eq!(last.head, 1.0);
        // The window is cut finely; the rest is not.
        let window = out.iter().filter(|s| s.head > 0.0).count();
        assert!(window as f32 >= BLEND_STEPS - 1.0, "{window}");
        assert!(out.len() as f32 <= BLEND_STEPS + 3.0, "{}", out.len());
    }

    #[test]
    fn a_fresh_corner_is_curved_and_an_old_one_is_sharp() {
        let p = params();
        // Rode +X to the origin, then turned to +Y.
        let corner = |past: f32| {
            let trail = vec![
                Vec2::new(-p.trail_blend_length * 2.0, 0.0),
                Vec2::ZERO,
                Vec2::new(0.0, past),
            ];
            let out = sections(&trail, head(trail[2], Vec2::Y, 0.0, 1.0), &p);
            out.into_iter().find(|s| s.true_at == Vec2::ZERO).unwrap()
        };
        assert!(
            corner(5.0).at.distance(Vec2::ZERO) > 1.0,
            "pulled off the corner"
        );
        assert_eq!(corner(p.trail_blend_length + 1.0).at, Vec2::ZERO);
    }

    #[test]
    fn a_lean_shears_the_top_to_its_side_and_amount_zero_is_a_plain_trail() {
        let p = params();
        let trail = straight(0.0, 100.0);
        let out = sections(&trail, head(Vec2::ZERO, Vec2::X, 0.3, 1.0), &p);
        assert!(out.last().unwrap().shear.y > 0.0, "a left lean shears left");
        let plain = sections(&trail, head(Vec2::ZERO, Vec2::X, 0.3, 0.0), &p);
        assert_eq!(
            plain,
            trail
                .iter()
                .map(|&q| Section::plain(q, p.trail_height))
                .collect::<Vec<_>>()
        );
    }
}
