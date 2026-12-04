//! Ordered, rollbackable trail corners on the player itself.

use bevy_ecs::{error::Result, prelude::*};
use bevy_reflect::Reflect;
use bevy_replicon::prelude::Diffable;
use glam::{DVec2, Vec2};
use serde::{Deserialize, Serialize};

/// The corners of a rider's trail, oldest first: an anchor, then every turn
/// vertex still (at least partly) inside the trail. Empty for a dead rider.
///
/// Only what a client cannot infer is stored, so the component changes on a
/// turn or when its oldest corner falls out of the trail, not every tick (it
/// is replicated): the head is the rider's `Position`, and the tail is the
/// point `cap` (`TickParams::trail_max_length`) back from the head along the
/// corners. Use
/// [`Self::points`] for the drawn and collidable geometry.
///
/// Corners are `f64` like the head (`Position`), so a leg laid a hair from
/// another stays apart from it; drawing takes [`Self::points_f32`].
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Trail(pub Vec<DVec2>);

impl Trail {
    pub fn new(position: DVec2) -> Self {
        Self(vec![position])
    }

    /// Record a turn vertex at `position`. A second turn at the same spot (a
    /// stopped rider) adds nothing.
    pub fn turn(&mut self, position: DVec2) {
        if self.0.last().is_some_and(|&last| last != position) {
            self.0.push(position);
        }
    }

    /// What [`Self::diff_since`] needs to know of a trail before a tick.
    pub fn shape(&self) -> TrailShape {
        TrailShape {
            len: self.0.len(),
            last: self.0.last().copied(),
        }
    }

    /// The change one tick made to this trail, which looked like `before`
    /// ([`Self::shape`]) when the tick began; `None` when it did not change.
    ///
    /// Exact because a tick pushes at most one corner at the back (a turn,
    /// never twice at the same spot) and only drains the front (`prune`, never
    /// the last corner): a new last corner is the push, and the length tells
    /// what was drained.
    pub fn diff_since(&self, before: TrailShape) -> Option<TrailDiff> {
        let pushed = self.0.last().copied().filter(|&c| Some(c) != before.last);
        let pruned = (before.len + usize::from(pushed.is_some())).saturating_sub(self.0.len());
        (pushed.is_some() || pruned > 0).then_some(TrailDiff {
            pushed,
            pruned: pruned as u32,
        })
    }

    /// The full trail geometry with the rider at `head`: tail, live corners,
    /// head. Empty for an empty trail, at least two points otherwise. Leg `i`
    /// of the result is `len - 2 - i` legs back from the head.
    pub fn points(&self, head: DVec2, cap: f32) -> Vec<DVec2> {
        let mut out = Vec::with_capacity(self.0.len() + 1);
        self.points_into(head, cap, &mut out);
        out
    }

    /// [`Self::points`] into a reused buffer (cleared first).
    pub fn points_into(&self, head: DVec2, cap: f32, out: &mut Vec<DVec2>) {
        self.points_as(head, cap, out, |p| p);
    }

    /// [`Self::points`] at drawing precision.
    pub fn points_f32(&self, head: DVec2, cap: f32) -> Vec<Vec2> {
        let mut out = Vec::with_capacity(self.0.len() + 1);
        self.points_f32_into(head, cap, &mut out);
        out
    }

    /// [`Self::points_f32`] into a reused buffer (cleared first).
    pub fn points_f32_into(&self, head: DVec2, cap: f32, out: &mut Vec<Vec2>) {
        self.points_as(head, cap, out, DVec2::as_vec2);
    }

    /// The body of the `_into` functions: every point through `convert`.
    fn points_as<P>(&self, head: DVec2, cap: f32, out: &mut Vec<P>, convert: impl Fn(DVec2) -> P) {
        out.clear();
        let Some((first, tail)) = self.tail(head, cap) else {
            return;
        };
        out.push(convert(tail));
        out.extend(self.0[first + 1..].iter().map(|&c| convert(c)));
        out.push(convert(head));
    }

    /// Drop the corners that lie wholly behind the tail. Never changes
    /// [`Self::points`]; call it once per tick with the rider's final head.
    pub fn prune(&mut self, head: DVec2, cap: f32) {
        if let Some((first, _)) = self.tail(head, cap)
            && first > 0
        {
            self.0.drain(..first);
        }
    }

    /// The tail: the oldest corner index still in the trail and the point
    /// `cap` back from `head`, or the anchor when the trail is
    /// shorter. Walks back from the head so the result does not depend on the
    /// corners behind the tail: pruning them is exact. `+ - * /` only.
    fn tail(&self, head: DVec2, cap: f32) -> Option<(usize, DVec2)> {
        let mut left = f64::from(cap);
        let mut end = head;
        for (i, &corner) in self.0.iter().enumerate().rev() {
            let length = end.distance(corner);
            if length >= left {
                return Some((i, end.lerp(corner, left / length)));
            }
            left -= length;
            end = corner;
        }
        self.0.first().map(|&anchor| (0, anchor))
    }
}

/// Enough of a trail to tell, in O(1), what a tick did to it
/// ([`Trail::diff_since`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailShape {
    len: usize,
    last: Option<DVec2>,
}

/// One tick's change to a [`Trail`], as replicated: the corner pushed at the
/// back, then how many corners left the front.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrailDiff {
    pub pushed: Option<DVec2>,
    pub pruned: u32,
}

impl Diffable for Trail {
    type Diff = TrailDiff;
    /// A client behind by more than this (about a second) gets a snapshot.
    const HISTORY_LEN: usize = 128;

    /// Replays what the tick did, in its order. The push is unconditional: the
    /// diff records an actual push (the anchor of an empty trail included).
    fn apply_diff(&mut self, diff: &Self::Diff) -> Result<()> {
        self.0.extend(diff.pushed);
        let pruned = (diff.pruned as usize).min(self.0.len());
        self.0.drain(..pruned);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: f32 = crate::constants::TRAIL_MAX_LENGTH;
    const MAX64: f64 = MAX as f64;

    fn length(trail: &Trail, head: DVec2, cap: f32) -> f64 {
        trail
            .points(head, cap)
            .windows(2)
            .map(|w| w[0].distance(w[1]))
            .sum()
    }

    fn near(points: &[DVec2], expected: &[DVec2]) -> bool {
        points.len() == expected.len()
            && points
                .iter()
                .zip(expected)
                .all(|(a, b)| a.distance(*b) < 1e-3)
    }

    #[test]
    fn a_short_trail_runs_from_the_anchor_to_the_head() {
        let trail = Trail(vec![DVec2::ZERO, DVec2::new(100.0, 0.0)]);
        let head = DVec2::new(100.0, 50.0);
        assert_eq!(
            trail.points(head, MAX),
            vec![DVec2::ZERO, DVec2::new(100.0, 0.0), head]
        );
        assert_eq!(Trail::new(head).points(head, MAX), vec![head, head]);
        assert!(Trail::default().points(head, MAX).is_empty());
    }

    #[test]
    fn a_straight_trail_keeps_the_full_length_behind_the_head() {
        let trail = Trail::new(DVec2::ZERO);
        let head = DVec2::new(MAX64 + 500.0, 0.0);
        assert!(near(
            &trail.points(head, MAX),
            &[DVec2::new(500.0, 0.0), head]
        ));
        assert!((length(&trail, head, MAX) - MAX64).abs() < 1e-2);
    }

    #[test]
    fn the_tail_slides_along_the_oldest_leg_and_corners_behind_it_go() {
        // Anchor, a corner 100 up, then along x: while the tail is on the
        // first leg the anchor stays; once past the corner it goes.
        let mut trail = Trail(vec![DVec2::ZERO, DVec2::new(0.0, 100.0)]);
        let head = DVec2::new(MAX64 - 40.0, 100.0);
        let expected = [DVec2::new(0.0, 60.0), DVec2::new(0.0, 100.0), head];
        assert!(near(&trail.points(head, MAX), &expected));
        trail.prune(head, MAX);
        assert_eq!(trail.0, vec![DVec2::ZERO, DVec2::new(0.0, 100.0)]);

        let head = DVec2::new(MAX64 + 40.0, 100.0);
        let before = trail.points(head, MAX);
        trail.prune(head, MAX);
        assert_eq!(trail.0, vec![DVec2::new(0.0, 100.0)]);
        assert_eq!(trail.points(head, MAX), before);
        assert!(near(&before, &[DVec2::new(40.0, 100.0), head]));
    }

    #[test]
    fn pruning_never_changes_the_geometry() {
        // A zigzag far longer than the cap, at awkward float positions.
        let mut corners = vec![DVec2::new(0.3, 0.7)];
        for i in 1..200 {
            let last = corners[i - 1];
            let step = if i % 2 == 0 {
                DVec2::new(0.0, 37.1)
            } else {
                DVec2::new(23.9, 0.0)
            };
            corners.push(last + step);
        }
        let head = *corners.last().unwrap() + DVec2::new(0.0, 11.3);
        let mut trail = Trail(corners);
        let before = trail.points(head, MAX);
        trail.prune(head, MAX);
        assert!(trail.0.len() < 200);
        assert_eq!(trail.points(head, MAX), before);
        assert!((length(&trail, head, MAX) - MAX64).abs() < 0.1);
    }

    #[test]
    fn the_cap_is_a_parameter() {
        let trail = Trail::new(DVec2::ZERO);
        let head = DVec2::new(2000.0, 0.0);
        let capped = trail.points(head, 600.0);
        assert!(near(&capped, &[DVec2::new(1400.0, 0.0), head]));
        assert!((length(&trail, head, 600.0) - 600.0).abs() < 1e-2);
    }

    #[test]
    fn a_repeated_turn_spot_adds_one_corner() {
        let mut trail = Trail::new(DVec2::ZERO);
        trail.turn(DVec2::ZERO);
        assert_eq!(trail.0.len(), 1);
        trail.turn(DVec2::X);
        trail.turn(DVec2::X);
        assert_eq!(trail.0, vec![DVec2::ZERO, DVec2::X]);
        let mut empty = Trail::default();
        empty.turn(DVec2::X);
        assert!(empty.0.is_empty());
    }

    /// One tick as the sim plays it: an empty trail starts at `head`, a turn
    /// adds a corner, the trail is pruned at the final `head`.
    fn tick(trail: &mut Trail, turn: Option<DVec2>, head: DVec2) {
        if trail.0.is_empty() {
            *trail = Trail::new(head);
        }
        if let Some(at) = turn {
            trail.turn(at);
        }
        trail.prune(head, MAX);
    }

    /// The diff of `tick` replays to the same trail from the same start.
    fn replayed(before: Trail, turn: Option<DVec2>, head: DVec2) -> Option<TrailDiff> {
        let mut after = before.clone();
        tick(&mut after, turn, head);
        let diff = after.diff_since(before.shape());
        let mut replay = before;
        if let Some(diff) = &diff {
            replay.apply_diff(diff).unwrap();
        }
        assert_eq!(replay, after);
        diff
    }

    #[test]
    fn a_tick_diff_replays_to_the_trail_the_tick_made() {
        let old = Trail(vec![DVec2::ZERO, DVec2::new(0.0, 100.0)]);
        let corner = DVec2::new(500.0, 100.0);
        let far = DVec2::new(MAX64 + 40.0, 100.0);

        // A turn alone, a prune alone, both, and neither.
        let push = replayed(old.clone(), Some(corner), DVec2::new(600.0, 100.0));
        assert_eq!(
            push,
            Some(TrailDiff {
                pushed: Some(corner),
                pruned: 0
            })
        );
        let prune = replayed(old.clone(), None, far).unwrap();
        assert_eq!((prune.pushed, prune.pruned), (None, 1));
        let both = replayed(old.clone(), Some(corner), far).unwrap();
        assert_eq!((both.pushed, both.pruned), (Some(corner), 1));
        assert_eq!(replayed(old.clone(), None, DVec2::new(10.0, 100.0)), None);
        // A turn where the last corner already is changes nothing.
        assert_eq!(
            replayed(old, Some(DVec2::new(0.0, 100.0)), far)
                .unwrap()
                .pushed,
            None
        );
    }

    #[test]
    fn a_diff_from_an_empty_trail_pushes_the_anchor() {
        let head = DVec2::new(3.0, 4.0);
        let diff = replayed(Trail::default(), None, head).unwrap();
        assert_eq!(diff.pushed, Some(head));
        // A turn on the very first tick lands on the anchor: still one corner.
        let diff = replayed(Trail::default(), Some(head), head).unwrap();
        assert_eq!((diff.pushed, diff.pruned), (Some(head), 0));
    }

    #[test]
    fn pruning_more_than_the_trail_holds_empties_it() {
        let mut trail = Trail(vec![DVec2::ZERO, DVec2::X]);
        trail
            .apply_diff(&TrailDiff {
                pushed: None,
                pruned: u32::MAX,
            })
            .unwrap();
        assert!(trail.0.is_empty());
    }
}
