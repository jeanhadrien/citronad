//! How an opponent is drawn: one rule for the renderer, and for the replay
//! recorder, which notes what the screen showed.

use glam::{DVec2, Vec2};
use lightyear::prelude::{ConfirmedHistory, Tick, interpolation_fraction};

use crate::polyline::interpolate_trail;
use crate::{Pose, Trail};

/// An opponent's trail at the interpolation time `tick + overstep`: rebuilt
/// from the confirmed snapshots just before and after it (corners and head of
/// the same tick), the head sliding along the newer one. Mirrors Lightyear's
/// `InterpolationRegistry::sample` (crate-private): the same bracketing, no
/// extrapolation past the newest snapshot. `None` before the first snapshot.
pub fn interpolated_points(
    heads: &ConfirmedHistory<Pose>,
    trails: &ConfirmedHistory<Trail>,
    tick: Tick,
    overstep: f32,
    cap: f32,
) -> Option<Vec<Vec2>> {
    let points = |trail: &Trail, head: DVec2| trail.points_f32(head, cap);
    let before = (0..heads.len())
        .take_while(|&i| heads.get_nth_tick(i).is_some_and(|t| t <= tick))
        .last()?;
    let (start_tick, start_head) = heads.get_nth_present(before)?;
    let start = points(trails.get_present(start_tick)?, start_head.position);
    let end = heads
        .get_nth_present(before + 1)
        .and_then(|(end_tick, end_head)| {
            let end = points(trails.get_present(end_tick)?, end_head.position);
            Some((end_tick, end))
        });
    let Some((end_tick, end)) = end else {
        return Some(start);
    };
    let t = interpolation_fraction(start_tick, end_tick, tick, overstep).clamp(0.0, 1.0);
    Some(interpolate_trail(&start, &end, t))
}
