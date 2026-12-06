//! Pure lightcycle physics shared by the authoritative simulation and
//! server-side forecasting, so prediction cannot drift from the sim.
//!
//! `step_rider` is a transaction over plain data: it never touches ECS. The
//! sim reads the resulting state back into components; the forecaster applies
//! it to a `WorldSnapshot`.

use glam::{DVec2, Vec2};

use crate::*;

/// A ray blocker: an arena wall or a rider trail segment. In `f64` like
/// positions: geometry (positions, distances, steps) is `f64` in the sim,
/// speeds, rates and rubber stay `f32`.
#[derive(Clone, Copy, Debug)]
pub struct Segment {
    pub a: DVec2,
    pub b: DVec2,
    /// Owning rider's entity bits, or `None` for arena walls.
    pub owner: Option<u64>,
    /// Distance in segments from the moving head (0 = active).
    pub from_head: usize,
}

impl Contact {
    /// Which of two equally near contacts counts, lowest first: another
    /// rider's trail (lowest id first), then rider `me`'s own, then a wall.
    /// Obstacle order differs between peers, so a tie must never fall to it.
    fn rank(self, me: Option<u64>) -> (u8, u64) {
        match self {
            Self::Trail(id) if Some(id) != me => (0, id),
            Self::Trail(id) => (1, id),
            Self::Wall => (2, 0),
        }
    }
}

impl Segment {
    pub fn contact(&self) -> Contact {
        self.owner.map_or(Contact::Wall, Contact::Trail)
    }

    /// The legs of a trail polyline (`Trail::points`) owned by `owner`, each
    /// tagged with how many legs back from the head it is. Points may be at
    /// planning precision (`Vec2`, a line a bot would lay).
    pub fn trail_legs<P: Copy + Into<DVec2>>(
        points: &[P],
        owner: u64,
    ) -> impl Iterator<Item = Segment> + '_ {
        let n = points.len();
        points.windows(2).enumerate().map(move |(i, p)| Segment {
            a: p[0].into(),
            b: p[1].into(),
            owner: Some(owner),
            from_head: n - 2 - i,
        })
    }

    /// Wall segments (`WallSegments` rows, `x1, y1, x2, y2`) as obstacles.
    pub fn walls(walls: &[[f32; 4]]) -> impl Iterator<Item = Segment> + '_ {
        walls.iter().map(|w| Segment {
            a: DVec2::new(w[0].into(), w[1].into()),
            b: DVec2::new(w[2].into(), w[3].into()),
            owner: None,
            from_head: 0,
        })
    }
}

/// Distance along a cardinal ray (`direction` is ±X or ±Y) to the segment
/// `a`-`b`, including collinear overlap and zero distance; `None` when the ray
/// misses it.
///
/// Exact: riders, trails and walls are axis-aligned, so every test is a
/// subtraction of two coordinates and a comparison, and a float subtraction
/// has an exact sign and is zero only for equal values. A rider any
/// representable distance off a trail is off it: there is no tolerance band
/// for a rider to be caught in. A segment that is not axis-aligned (scenes
/// refuse them) is met by the general intersection, still without slack.
pub fn ray_hit(origin: DVec2, direction: Vec2, a: DVec2, b: DVec2) -> Option<f64> {
    // Along an axis; its length need not be exactly 1 (a normalized `f32`
    // leg may be 0.99999994 long): distances are in multiples of it.
    debug_assert!(
        (direction.x == 0.0) != (direction.y == 0.0),
        "ray direction {direction} is not cardinal"
    );
    // Along: the index of the ray's axis, signed so the ray runs towards
    // +along. Across: the other axis. A product by ±1 is exact.
    let (along, across) = if direction.y == 0.0 { (0, 1) } else { (1, 0) };
    let direction = direction.as_dvec2();
    let sign = direction.x + direction.y;
    let ahead = |p: DVec2| sign * (p[along] - origin[along]);
    let side = |p: DVec2| p[across] - origin[across];
    let (sa, sb) = (side(a), side(b));
    if a[along] == b[along] {
        // Across the ray (or a point): met where it crosses the ray's line.
        let (lo, hi) = (sa.min(sb), sa.max(sb));
        let distance = ahead(a);
        return (lo <= 0.0 && 0.0 <= hi && distance >= 0.0).then_some(distance);
    }
    if sa == sb {
        // Along the ray: met only on the ray's own line, from its near end.
        if sa != 0.0 {
            return None;
        }
        let (ta, tb) = (ahead(a), ahead(b));
        return (ta.max(tb) >= 0.0).then_some(ta.min(tb).max(0.0));
    }
    // Neither: the general intersection.
    let edge = b - a;
    let offset = a - origin;
    let cross = direction.perp_dot(edge);
    let distance = offset.perp_dot(edge) / cross;
    let t = offset.perp_dot(direction) / cross;
    (distance >= 0.0 && (0.0..=1.0).contains(&t)).then_some(distance)
}

/// Every obstacle the ray touches (with its distance), honouring the
/// self-trail exclusions the sim uses at turn junctions so a rider is never
/// blocked by its own active edge.
fn contacts<'a>(
    tick: &'a TickParams,
    obstacles: &'a [Segment],
    owner: Option<u64>,
    origin: DVec2,
    heading: Vec2,
    side: bool,
) -> impl Iterator<Item = (f64, &'a Segment)> {
    let direction = heading.as_dvec2();
    obstacles.iter().filter_map(move |segment| {
        let own = owner.is_some() && segment.owner == owner;
        if own && segment.from_head == 0 && (side || direction.dot(segment.b - segment.a) >= 0.0) {
            return None;
        }
        // The newest legs are a departure junction and a U-turn's outbound
        // leg, not sliding walls: only older own legs may be ground.
        if own && side && segment.from_head < tick.own_grind_min_from_head {
            return None;
        }
        let hit = ray_hit(origin, heading, segment.a, segment.b)?;
        // The leg the rider just left, met at its end corner: the junction,
        // unless the new heading runs back along it.
        if own
            && segment.from_head == 1
            && hit == 0.0
            && (direction.perp_dot(segment.b - segment.a) != 0.0
                || direction.dot(segment.b - segment.a) >= 0.0)
        {
            return None;
        }
        // Boundary walls wind counter-clockwise. At exact contact an
        // inward/tangential heading escapes; outward headings still drain.
        if segment.owner.is_none()
            && !side
            && hit == 0.0
            && (segment.b - segment.a).perp_dot(direction) >= 0.0
        {
            return None;
        }
        Some((hit, segment))
    })
}

/// Distance to the nearest obstacle along a ray.
pub fn nearest(
    tick: &TickParams,
    obstacles: &[Segment],
    owner: Option<u64>,
    origin: DVec2,
    direction: Vec2,
    side: bool,
) -> f64 {
    contacts(tick, obstacles, owner, origin, direction, side)
        .map(|(hit, _)| hit)
        .fold(f64::INFINITY, f64::min)
}

/// Nearest obstacle along a ray: its distance and what it is (`None` when the
/// ray meets nothing). The distance is the same `min` fold as `nearest`, so it
/// is bit-identical. Exact ties go by `Contact::rank`, which keeps the killer
/// deterministic on both sides.
fn nearest_contact(
    tick: &TickParams,
    obstacles: &[Segment],
    owner: Option<u64>,
    origin: DVec2,
    direction: Vec2,
) -> (f64, Option<Contact>) {
    let mut best: (f64, Option<Contact>) = (f64::INFINITY, None);
    for (hit, segment) in contacts(tick, obstacles, owner, origin, direction, false) {
        let contact = segment.contact();
        if hit < best.0
            || (hit == best.0 && best.1.is_none_or(|b| contact.rank(owner) < b.rank(owner)))
        {
            best = (hit, Some(contact));
        }
    }
    best
}

/// Grind strength of an obstacle `hit` units to the side: 1 nearer than
/// `grind_range`, 0 from it on. Flat: hovering pays as much as touching.
pub fn grind_strength(tick: &TickParams, hit: f64) -> f32 {
    if hit < f64::from(tick.grind_range) {
        1.0
    } else {
        0.0
    }
}

/// Distance the rubber zone in front of a rider cruising at `cruise` reaches:
/// at least where the approach starts braking ([`braking_gap`]), at least
/// `SLOW_DOWN_DISTANCE`.
pub fn rubber_zone(tick: &TickParams, cruise: f32) -> f32 {
    tick.slow_down_distance
        .max(braking_gap(tick, normal_step(tick, cruise)) as f32)
}

/// The approach's `c`: how much `1 / gap` grows in one braking tick of a
/// rider whose normal step is `normal`, `(k dt)² / normal` (see
/// [`approach_step`]).
pub fn approach_rate(tick: &TickParams, normal: f32) -> f64 {
    let k_dt = f64::from(tick.rubber_approach);
    k_dt * k_dt / f64::from(normal)
}

/// The gap below which [`approach_step`] brakes a rider whose normal step is
/// `normal`: it rides at full speed while `c g² / (1 + c g) >= normal`, so
/// from `g = normal (1 + sqrt(1 + 4 / (k dt)²)) / 2` down. About `v / k`
/// (`normal / (k dt)`), and more the coarser the tick: the continuous law
/// brakes from `v / k`, a tick only once the step would overshoot it
/// (3.5 steps where `v / k` is 3 at the defaults). Infinite with no approach
/// rate (`k = 0`: every finite gap brakes).
pub fn braking_gap(tick: &TickParams, normal: f32) -> f64 {
    let k_dt = f64::from(tick.rubber_approach);
    if k_dt <= 0.0 {
        return f64::INFINITY;
    }
    f64::from(normal) * (1.0 + (1.0 + 4.0 / (k_dt * k_dt)).sqrt()) / 2.0
}

/// Ticks [`approach_step`] takes to brake a rider whose normal step is
/// `normal` from a gap `from` down to `to` (both below [`braking_gap`]):
/// `1 / gap` grows by [`approach_rate`] a tick, exactly. Fractional.
pub fn approach_ticks(tick: &TickParams, normal: f32, from: f64, to: f64) -> f64 {
    (1.0 / to - 1.0 / from) / approach_rate(tick, normal)
}

/// How far a rider whose normal step is `normal` moves this tick towards an
/// obstacle `gap` ahead: never more than `normal`, never all of `gap`.
///
/// The approach closes the gap at `k² g² / v` (`k` the approach rate per
/// second, `v` the cruise speed): full speed down to a gap of about `v / k`
/// ([`braking_gap`]), then `g(t) = (v / k) / (1 + k t)`, which tends to the
/// obstacle and never reaches it. One tick is the exact solution,
/// `1/g' = 1/g + c` with `c = (k dt)² / normal` ([`approach_rate`]), so the
/// gap after a given time is the same at every tick rate (up to where
/// braking begins). Written as `g * cg / (1 + cg)`: no division by the gap,
/// `+ - * /` only.
///
/// In `f64`, like the positions it moves: with `k = 40`, the step stays above
/// an `f64` position's resolution for hours, where `f32` freezes the rider
/// within seconds.
pub fn approach_step(tick: &TickParams, gap: f64, normal: f32) -> f64 {
    debug_assert!(
        !gap.is_nan() && !normal.is_nan(),
        "approach of {normal} to a gap of {gap}"
    );
    let rate = approach_rate(tick, normal);
    let normal = f64::from(normal);
    if normal.is_nan() || gap.is_nan() || normal <= 0.0 || gap <= 0.0 {
        return 0.0;
    }
    if gap == f64::INFINITY {
        return normal;
    }
    let cg = rate * gap;
    normal.min(gap * cg / (1.0 + cg))
}

/// One tick of approach and its rubber: a rider cruising at `cruise` with
/// `rubber` moves towards an obstacle `gap` ahead (at most `limit`) and pays
/// for the distance it lost. The move and the rubber left, `None` once it
/// runs out.
fn approach(
    tick: &TickParams,
    gap: f64,
    limit: f64,
    cruise: f32,
    rubber: f32,
    regen_cooldown: u16,
) -> (f64, Option<(f32, u16)>) {
    let normal = normal_step(tick, cruise);
    let step = approach_step(tick, gap, normal).min(limit);
    let lost = (f64::from(normal) - step) as f32;
    (
        step,
        settle_rubber(tick, rubber, regen_cooldown, cruise, lost),
    )
}

/// Distance a rider cruising at `cruise` covers in one unobstructed tick.
pub fn normal_step(tick: &TickParams, cruise: f32) -> f32 {
    tick.base_speed * cruise * tick.tick_secs
}

/// Grind strength in `0..=1` for one side ray: 1 for an obstacle nearer than
/// `GRIND_RANGE`, 0 otherwise (`grind_strength`). The two sides are summed by
/// the caller. Rules:
/// - the rider's own trail counts, but only from `OWN_GRIND_MIN_FROM_HEAD`
///   segments behind the head (see `contacts`), so a U-turn's outbound leg is
///   not a free farm while a spiral's previous loop still pays;
/// - arena walls pay `ARENA_WALL_GRIND` of the full strength.
///
/// Also returns the contact that pays it, `None` exactly when the strength is
/// 0. Equal strengths go by `Contact::rank`, never by obstacle order.
fn grind_proximity(
    tick: &TickParams,
    obstacles: &[Segment],
    owner: Option<u64>,
    origin: DVec2,
    direction: Vec2,
) -> (f32, Option<Contact>) {
    let mut best: (f32, Option<Contact>) = (0.0, None);
    for (hit, segment) in contacts(tick, obstacles, owner, origin, direction, true) {
        let contact = segment.contact();
        let strength = match contact {
            Contact::Trail(_) => grind_strength(tick, hit),
            Contact::Wall => grind_strength(tick, hit) * tick.arena_wall_grind,
        };
        if strength > best.0
            || (strength > 0.0
                && strength == best.0
                && best.1.is_none_or(|b| contact.rank(owner) < b.rank(owner)))
        {
            best = (strength, Some(contact));
        }
    }
    best
}

/// The mutable kinematic state of one rider entering a tick.
#[derive(Clone, Copy, Debug)]
pub struct RiderState {
    pub position: DVec2,
    pub direction: Vec2,
    pub target_speed: f32,
    pub rubber: f32,
    /// Ticks before rubber may regenerate again (`Drive::rubber_regen_cooldown`); 0 = ready.
    pub rubber_regen_cooldown: u16,
    /// Ticks before a turn may execute again (`Drive::cooldown`); 0 = ready.
    pub cooldown: u16,
    /// Shortest gap between two executed turns, in ticks (`TurnInterval`).
    pub interval: u16,
    /// The brake tank (`Drive::brake_tank`), 0 to 1.
    pub brake_tank: f32,
}

impl RiderState {
    /// The cooldown after a tick: a new one when the tick executed a turn,
    /// one tick less otherwise. A turn on tick `t` allows the next on
    /// `t + interval` at the earliest; an interval of 1 means one per tick.
    pub fn cooldown_after(&self, turned: bool) -> u16 {
        if turned {
            self.interval.saturating_sub(1)
        } else {
            self.cooldown.saturating_sub(1)
        }
    }
}

/// The resulting state and collision flags after one tick.
pub struct StepOutcome {
    pub position: DVec2,
    pub direction: Vec2,
    pub target_speed: f32,
    pub speed: f32,
    pub rubber: f32,
    /// Ticks before rubber may regenerate again ([`RiderState::rubber_regen_cooldown`]).
    pub rubber_regen_cooldown: u16,
    /// Ticks before the next turn may execute ([`RiderState::cooldown`]).
    pub cooldown: u16,
    pub step: f64,
    /// What each side sensor grinds, `[left, right]`; `None` on a side
    /// that earns nothing.
    pub grind: [Option<Contact>; 2],
    pub colliding: bool,
    pub died: bool,
    /// The nearest obstacle ahead this tick, `None` when nothing is ahead.
    /// Rubber only drains against this contact, so on a death it is the cause.
    pub front: Option<Contact>,
    /// Cruise multiplier the tick was driven at (after the turn penalty): what
    /// a crossing stop needs to price the distance it takes away.
    pub cruise: f32,
    /// The brake tank after the tick.
    pub brake_tank: f32,
    /// The brake acted this tick (`Braking`).
    pub braking: bool,
}

/// Turn → sense → move → rubber for one rider against immutable start-of-tick
/// obstacles. Adds the turn vertex to `trail`; the moved head is the outcome's
/// position, and `step_riders` prunes the trail once every head is final.
/// `brake` is the brake held this tick.
pub(crate) fn step_rider(
    tick: &TickParams,
    owner: Option<u64>,
    state: RiderState,
    turn: Turn,
    brake: bool,
    obstacles: &[Segment],
    trail: &mut Trail,
) -> StepOutcome {
    let RiderState {
        position,
        mut direction,
        mut target_speed,
        rubber,
        rubber_regen_cooldown,
        cooldown,
        brake_tank,
        ..
    } = state;
    if trail.0.is_empty() {
        *trail = Trail::new(position);
    }
    // Braking is decided at the start of the tick: a tank emptied by this
    // tick still brakes it.
    let (braking, brake_tank) = brake_tank_after(tick, brake, brake_tank);
    // A turn inside the cooldown is not executed (minimum turn interval).
    let turn = if cooldown > 0 { Turn::None } else { turn };
    let cooldown = state.cooldown_after(turn != Turn::None);
    match turn {
        Turn::None => {}
        Turn::Left | Turn::LeftFor(_) => {
            trail.turn(position);
            direction = rotate_left(direction);
            target_speed = turn_penalty(tick, target_speed);
        }
        Turn::Right | Turn::RightFor(_) => {
            trail.turn(position);
            direction = rotate_right(direction);
            target_speed = turn_penalty(tick, target_speed);
        }
    }
    let origin = position;
    let heading = direction;
    let (front, front_contact) = nearest_contact(tick, obstacles, owner, origin, heading);
    let cruise = target_speed;
    // Near an obstacle the approach slows the rider, which keeps moving
    // towards it and never arrives (`approach_step`), and pays rubber for
    // the distance it loses. Swept sensing: even arbitrarily high speeds
    // cannot tunnel. The zone only flags the contact (HUD, the judge).
    let colliding = front < f64::from(rubber_zone(tick, cruise));
    let (step, settled) = approach(
        tick,
        front,
        f64::INFINITY,
        cruise,
        rubber,
        rubber_regen_cooldown,
    );
    let Some((rubber, rubber_regen_cooldown)) = settled else {
        return StepOutcome {
            position,
            direction,
            target_speed: 0.0,
            speed: 0.0,
            rubber: 0.0,
            rubber_regen_cooldown: 0,
            cooldown,
            step: 0.0,
            grind: [None; 2],
            colliding: false,
            died: true,
            front: front_contact,
            cruise,
            brake_tank: Drive::EMPTY_TANK,
            braking: false,
        };
    };
    // Inertia: both sides' grind accelerates the cruise speed, which fades
    // exponentially toward 1.0, and the brake takes a constant amount off it.
    // No slowdown takes it below the minimum speed (one already below stays).
    // Everything here is + - * / only, so it is bit-identical across
    // platforms.
    let (left, left_contact) =
        grind_proximity(tick, obstacles, owner, origin, rotate_left(heading));
    let (right, right_contact) =
        grind_proximity(tick, obstacles, owner, origin, rotate_right(heading));
    let grind = left + right;
    let rate = if cruise < 1.0 {
        tick.speed_recover
    } else {
        tick.speed_decay
    };
    let brake = if braking { tick.brake_decel } else { 0.0 };
    target_speed = (cruise + tick.grind_accel * grind + (1.0 - cruise) * rate - brake)
        .max(cruise.min(tick.min_speed_mult))
        .min(tick.max_speed_mult);
    let speed = (step / f64::from(tick.base_step)) as f32;
    let position = position + heading.as_dvec2() * step;
    StepOutcome {
        position,
        direction,
        target_speed,
        speed,
        rubber,
        rubber_regen_cooldown,
        cooldown,
        step,
        grind: [left_contact, right_contact],
        colliding,
        died: false,
        front: front_contact,
        cruise,
        brake_tank,
        braking,
    }
}

/// Whether a living rider with `tank` brakes this tick with the brake `held`,
/// and its tank after the tick: braking drains it, a released brake refills
/// it, a brake held on an empty tank leaves it empty. A room with no brake
/// strength has no brake: nothing drains and no brake light shows.
fn brake_tank_after(tick: &TickParams, held: bool, tank: f32) -> (bool, f32) {
    let held = held && tick.brake_decel > 0.0;
    let braking = held && tank > Drive::EMPTY_TANK;
    let tank = if braking {
        (tank - tick.brake_drain).max(Drive::EMPTY_TANK)
    } else if held {
        tank
    } else {
        (tank + tick.brake_refill).min(Drive::FULL_TANK)
    };
    (braking, tank)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: TickParams = TickParams::DEFAULT;

    fn segment(a: DVec2, b: DVec2, owner: Option<u64>) -> Segment {
        Segment {
            a,
            b,
            owner,
            from_head: 5,
        }
    }

    /// The owner-aware search must report exactly the distance `nearest` does.
    #[test]
    fn nearest_contact_distance_matches_nearest() {
        let obstacles = [
            segment(DVec2::new(50.0, -100.0), DVec2::new(50.0, 100.0), Some(7)),
            segment(DVec2::new(30.0, -100.0), DVec2::new(30.0, 100.0), None),
            segment(DVec2::new(90.0, -100.0), DVec2::new(90.0, 100.0), Some(9)),
        ];
        let (distance, contact) = nearest_contact(&TICK, &obstacles, Some(1), DVec2::ZERO, Vec2::X);
        assert_eq!(
            distance.to_bits(),
            nearest(&TICK, &obstacles, Some(1), DVec2::ZERO, Vec2::X, false).to_bits()
        );
        assert_eq!(contact, Some(Contact::Wall));
        let nothing = nearest_contact(&TICK, &obstacles, Some(1), DVec2::ZERO, -Vec2::X);
        assert_eq!(nothing, (f64::INFINITY, None));
    }

    /// At an exact distance tie a foreign trail beats a wall and the rider's
    /// own trail; between foreign trails the lowest owner bits win.
    #[test]
    fn nearest_contact_breaks_ties_toward_foreign_trails() {
        let wall = segment(DVec2::new(40.0, -100.0), DVec2::new(40.0, 100.0), None);
        let own = segment(DVec2::new(40.0, -100.0), DVec2::new(40.0, 100.0), Some(1));
        let foreign_high = segment(DVec2::new(40.0, -100.0), DVec2::new(40.0, 100.0), Some(9));
        let foreign_low = segment(DVec2::new(40.0, -100.0), DVec2::new(40.0, 100.0), Some(3));
        let obstacles = [wall, own, foreign_high, foreign_low];
        let (_, contact) = nearest_contact(&TICK, &obstacles, Some(1), DVec2::ZERO, Vec2::X);
        assert_eq!(contact, Some(Contact::Trail(3)));
    }

    /// Strength and contact of the grind on the +Y side of a rider at the
    /// origin heading +X.
    fn grind_left(obstacles: &[Segment]) -> (f32, Option<Contact>) {
        grind_proximity(&TICK, obstacles, Some(1), DVec2::ZERO, Vec2::Y)
    }

    #[test]
    fn grind_names_what_pays_it() {
        let at = |y: f64, owner: Option<u64>| {
            segment(DVec2::new(-100.0, y), DVec2::new(100.0, y), owner)
        };
        // Distances as shares of the range, whatever its value.
        let range = f64::from(TICK.grind_range);
        assert_eq!(
            grind_left(&[at(0.5 * range, Some(1))]).1,
            Some(Contact::Trail(1))
        );
        assert_eq!(
            grind_left(&[at(0.5 * range, Some(4))]).1,
            Some(Contact::Trail(4))
        );
        assert_eq!(grind_left(&[at(0.5 * range, None)]).1, Some(Contact::Wall));
        // Flat strength: anything in range pays the same, so the contact goes
        // by `Contact::rank` (a foreign trail first), not by distance.
        let own_nearer = [at(0.8 * range, Some(4)), at(0.4 * range, Some(1))];
        assert_eq!(grind_left(&own_nearer), (1.0, Some(Contact::Trail(4))));
        // Out of reach: no strength and no contact.
        assert_eq!(
            grind_left(&[at(f64::from(TICK.grind_range) + 1.0, Some(4))]),
            (0.0, None)
        );
    }

    /// Peers build obstacles in different orders: an exact tie must not
    /// depend on it.
    #[test]
    fn grind_ties_do_not_depend_on_obstacle_order() {
        let at = |owner: Option<u64>| {
            let y = 0.5 * f64::from(TICK.grind_range);
            segment(DVec2::new(-100.0, y), DVec2::new(100.0, y), owner)
        };
        let mut obstacles = [at(Some(1)), at(Some(9)), at(Some(3))];
        let first = grind_left(&obstacles);
        assert_eq!(first.1, Some(Contact::Trail(3)));
        obstacles.reverse();
        assert_eq!(grind_left(&obstacles), first);
    }

    /// A rider pinned against a trail for long never touches it and can
    /// always turn away along it at full speed, at any rate and wherever the
    /// trail lies (the float rounding of the head differs with the position).
    #[test]
    fn a_rider_pinned_for_long_still_turns_away() {
        // Long past the approach's end; with no rubber cost the rider would
        // otherwise have died long before.
        let secs = 1.2;
        for hz in [60.0f64, 120.0, 410.0, 480.0] {
            // Trails at uneven spots, so the heads round differently.
            for k in 0..200u16 {
                let wall_x = 40.0 + f64::from(k) * 3.731;
                let mut r = Pinned::new(hz, wall_x, Some(9));
                r.ride(secs, Turn::None);
                let gap = wall_x - r.state.position.x;
                // Braking from at most the braking gap, `1 / gap` grows by
                // `c` a tick (`approach_rate`): after `n` braking ticks the
                // gap is below `1 / (n c)`. Braking starts on the first tick
                // that begins inside the braking gap: one tick of slack.
                let speed = f64::from(r.tick.base_speed);
                let braking = secs - (START_GAP - braking_gap(&r.tick, r.tick.base_step)) / speed;
                let n = (braking / f64::from(r.tick.tick_secs)).floor() - 1.0;
                let bound = 1.0 / (n * approach_rate(&r.tick, r.tick.base_step));
                assert!(
                    gap > 0.0 && gap < bound,
                    "{hz} Hz, trail at {wall_x}: gap {gap}, bound {bound}"
                );
                let o = r.ride(0.0, Turn::Left);
                assert_eq!(o.direction, Vec2::Y);
                assert_eq!(
                    o.step,
                    f64::from(normal_step(&r.tick, o.cruise)),
                    "{hz} Hz, trail at {wall_x}: blocked after the turn (gap {gap})"
                );
            }
        }
    }

    /// How far from the obstacle a [`Pinned`] rider starts.
    const START_GAP: f64 = 50.0;

    /// One rider alone, heading `+X` at an obstacle across its way at
    /// `wall_x` (the arena's east wall for `owner` `None`, another rider's
    /// trail otherwise), its own trail sensed as the sim senses it, at `hz`
    /// with no rubber cost.
    struct Pinned {
        tick: TickParams,
        wall: Segment,
        state: RiderState,
        trail: Trail,
    }

    impl Pinned {
        fn new(hz: f64, wall_x: f64, owner: Option<u64>) -> Self {
            let params = crate::params::SimParams {
                rubber_cost: 0.0,
                ..crate::params::SimParams::DEFAULT
            };
            let state = RiderState {
                // Off the axis, so the head is not on round coordinates.
                position: DVec2::new(wall_x - START_GAP, 13.7),
                direction: Vec2::X,
                target_speed: 1.0,
                rubber: params.base_rubber,
                rubber_regen_cooldown: 0,
                cooldown: 0,
                interval: 1,
                brake_tank: Drive::FULL_TANK,
            };
            Self {
                tick: TickParams::from(&params, (1.0 / hz) as f32),
                // Counter-clockwise, as the arena's east wall.
                wall: segment(DVec2::new(wall_x, -500.0), DVec2::new(wall_x, 500.0), owner),
                state,
                trail: Trail::new(state.position),
            }
        }

        fn ride(&mut self, secs: f64, turn: Turn) -> StepOutcome {
            let ticks = (secs / f64::from(self.tick.tick_secs)).round().max(1.0) as u32;
            let mut last = None;
            for i in 0..ticks {
                let mut obstacles = vec![self.wall];
                let points = self
                    .trail
                    .points(self.state.position, self.tick.trail_max_length);
                obstacles.extend(Segment::trail_legs(&points, 1));
                let input = if i == 0 { turn } else { Turn::None };
                let o = step_rider(
                    &self.tick,
                    Some(1),
                    self.state,
                    input,
                    false,
                    &obstacles,
                    &mut self.trail,
                );
                assert!(!o.died);
                self.trail.prune(o.position, self.tick.trail_max_length);
                self.state = RiderState {
                    position: o.position,
                    direction: o.direction,
                    target_speed: o.target_speed,
                    rubber: o.rubber,
                    rubber_regen_cooldown: o.rubber_regen_cooldown,
                    cooldown: o.cooldown,
                    ..self.state
                };
                last = Some(o);
            }
            last.unwrap()
        }
    }

    /// Pinned on a wall for 5 s, slide along it, face it again, then turn
    /// back along the first slide: the rider has kept closing in on the wall,
    /// so it rides the corridor between the wall and its own slide, and the
    /// next turn pins it against that slide.
    #[test]
    fn a_rider_pinned_twice_rides_the_corridor_inside_its_own_trail() {
        for hz in [120.0, 400.0] {
            let mut r = Pinned::new(hz, 600.0, None);
            r.ride(5.25, Turn::None);
            let slide = r.ride(0.25, Turn::Right);
            assert_eq!(slide.direction, Vec2::NEG_Y);
            let slide_x = slide.position.x;
            let pinned = r.ride(0.25, Turn::Left);
            assert!(
                pinned.position.x > slide_x,
                "{hz} Hz: no closer than the slide"
            );
            // 0.1 s: back along half the slide, which it grinds on both sides.
            let corridor = r.ride(0.1, Turn::Left);
            assert_eq!(corridor.direction, Vec2::Y);
            assert!(
                corridor.step > f64::from(0.9 * corridor.cruise * r.tick.base_step),
                "{hz} Hz: the corridor is blocked"
            );
            let out = r.ride(0.25, Turn::Left);
            assert_eq!(out.direction, Vec2::NEG_X);
            assert!(out.colliding, "{hz} Hz: through its own slide");
            assert!(out.position.x > slide_x, "{hz} Hz: crossed its slide");
        }
    }

    /// The approach never stops: after a long time against a wall the rider
    /// still moves towards it.
    #[test]
    fn a_pinned_rider_keeps_closing_in() {
        let mut r = Pinned::new(400.0, 600.0, None);
        r.ride(60.0, Turn::None);
        let before = r.state.position.x;
        r.ride(1.0, Turn::None);
        assert!(r.state.position.x > before, "frozen at {before}");
        assert!(r.state.position.x < 600.0);
    }

    /// The approach closes the same share of the gap per second at every
    /// rate: the gap follows the closed form, full speed down to `v / k`, then
    /// `(v / k) / (1 + k t)`, to the discretization of where braking begins.
    #[test]
    fn the_approach_is_the_same_in_seconds_at_every_rate() {
        let secs = 0.5;
        for hz in [60.0, 120.0, 410.0, 1200.0] {
            let mut r = Pinned::new(hz, 600.0, Some(9));
            r.ride(secs, Turn::None);
            let gap = 600.0 - r.state.position.x;
            let v = f64::from(r.tick.base_speed);
            let k = f64::from(crate::params::SimParams::DEFAULT.rubber_approach_per_sec);
            let braking = secs - (START_GAP - v / k) / v;
            assert!(braking > 0.0, "the ride must reach the approach");
            let closed = (v / k) / (1.0 + k * braking);
            assert!(
                (gap - closed).abs() < 0.01 * closed,
                "{hz} Hz: gap {gap} vs {closed}"
            );
        }
    }
}

/// One rider entering a tick: who it is (for self-trail exclusions), its
/// state, the turn it executes, whether it holds the brake, and its trail,
/// which the tick updates in place.
pub struct RiderStep {
    pub owner: Option<u64>,
    pub state: RiderState,
    pub turn: Turn,
    pub brake: bool,
    pub trail: Trail,
}

/// The whole tick for every live rider: `step_rider` each one against the
/// start-of-tick `obstacles`, then `resolve_crossings` between this tick's
/// moves. The authoritative sim and the bot forecaster both call this, so a
/// projected world cannot drift from the real one. Returns one outcome per
/// rider, in order; a `died` rider's trail is the caller's to clear.
pub fn step_riders(
    tick: &TickParams,
    riders: &mut [RiderStep],
    obstacles: &[Segment],
) -> Vec<StepOutcome> {
    let mut outcomes = Vec::new();
    step_riders_into(
        tick,
        riders,
        obstacles,
        &mut outcomes,
        &mut StepBuffers::default(),
    );
    outcomes
}

/// The working memory of [`step_riders_into`], kept between calls.
#[derive(Default)]
pub struct StepBuffers {
    moves: Vec<Move>,
    meetings: Vec<Meeting>,
    stops: Vec<Option<f64>>,
}

/// [`step_riders`] into `outcomes` (cleared first) without allocating once the
/// buffers have grown: same steps, same results.
pub fn step_riders_into(
    tick: &TickParams,
    riders: &mut [RiderStep],
    obstacles: &[Segment],
    outcomes: &mut Vec<StepOutcome>,
    buffers: &mut StepBuffers,
) {
    step_riders_sensing(tick, riders, |_| obstacles, outcomes, buffers);
}

/// [`step_riders_into`] where rider `i` senses only `sensed(i)`: for a caller
/// that knows which obstacles a rider can reach during the tick (a forecaster
/// culling per rider). The result equals the full set's whenever every
/// obstacle left out is out of that rider's sensing range, since a contact
/// outside it changes no outcome (and ties never go by obstacle order).
pub fn step_riders_sensing<'a>(
    tick: &TickParams,
    riders: &mut [RiderStep],
    sensed: impl Fn(usize) -> &'a [Segment],
    outcomes: &mut Vec<StepOutcome>,
    buffers: &mut StepBuffers,
) {
    outcomes.clear();
    outcomes.extend(riders.iter_mut().enumerate().map(|(i, r)| {
        step_rider(
            tick,
            r.owner,
            r.state,
            r.turn,
            r.brake,
            sensed(i),
            &mut r.trail,
        )
    }));
    buffers.moves.clear();
    buffers
        .moves
        .extend(riders.iter().zip(outcomes.iter()).map(|(r, o)| Move {
            from: r.state.position,
            direction: o.direction,
            // A dead rider does not move; a zero move never meets anything.
            length: if o.died { 0.0 } else { o.step },
        }));
    let StepBuffers {
        moves,
        meetings,
        stops,
    } = buffers;
    resolve_crossings_into(moves, meetings, stops);
    for (i, &meet) in stops.iter().enumerate() {
        let Some(meet) = meet else {
            continue;
        };
        // The later rider meets a trail laid during this tick `meet` along
        // its move: it approaches it like any obstacle, never reaching it.
        // Being stopped is a collision: it costs rubber like facing a wall,
        // or two riders tied at a crossing would wait there forever. The cost
        // is recomputed from the start-of-tick rubber so it is charged once.
        let (rider, outcome, m) = (&mut riders[i], &mut outcomes[i], moves[i]);
        let (length, settled) = approach(
            tick,
            meet,
            m.length,
            outcome.cruise,
            rider.state.rubber,
            rider.state.rubber_regen_cooldown,
        );
        let Some((rubber, rubber_regen_cooldown)) = settled else {
            outcome.died = true;
            continue;
        };
        outcome.position = m.from + m.direction.as_dvec2() * length;
        outcome.step = length;
        outcome.speed = (length / f64::from(tick.base_step)) as f32;
        outcome.rubber = rubber;
        outcome.rubber_regen_cooldown = rubber_regen_cooldown;
        outcome.grind = [None; 2];
        outcome.colliding = true;
    }
    // Only now is each head final: a crossing stop shortens the move, and a
    // corner pruned against the longer move could still be needed.
    for (rider, outcome) in riders.iter_mut().zip(outcomes.iter()) {
        if !outcome.died {
            rider.trail.prune(outcome.position, tick.trail_max_length);
        }
    }
}

/// Rubber and regen cooldown after one tick that lost `lost` units of distance,
/// or `None` when rubber runs out.
///
/// Any lost distance pauses regeneration for `rubber_regen_delay_ticks` and
/// drains without regenerating on that tick. Once the cooldown reaches zero,
/// regen runs (grinding included) proportional to what is missing (plus a
/// floor), so heavily spent rubber bounces back faster and small scrapes top
/// off slowly.
fn settle_rubber(
    tick: &TickParams,
    rubber: f32,
    regen_cooldown: u16,
    cruise: f32,
    lost: f32,
) -> Option<(f32, u16)> {
    if lost > 0.0 {
        let left = rubber - rubber_cost(tick, cruise, lost);
        return (left > 0.0).then_some((left, tick.rubber_regen_delay_ticks));
    }
    if regen_cooldown > 0 {
        return Some((rubber, regen_cooldown - 1));
    }
    let missing = (tick.base_rubber - rubber).max(0.0);
    let regen = rubber + (missing + tick.rubber_regen_floor) * tick.rubber_regen;
    Some((regen.min(tick.base_rubber), 0))
}

/// Rubber lost for `lost` units of distance not travelled at cruise
/// multiplier `cruise`. Faster riders pay less per unit (`2 / (1 + cruise)`)
/// but lose more units, so they still die sooner.
pub fn rubber_cost(tick: &TickParams, cruise: f32, lost: f32) -> f32 {
    lost * tick.rubber_cost * 2.0 / (1.0 + cruise)
}

/// Cruise multiplier after an executed turn: x`turn_speed_factor`, but never
/// pushed below `min_speed_mult` (a speed already lower stays as it is).
pub fn turn_penalty(tick: &TickParams, cruise: f32) -> f32 {
    (cruise * tick.turn_speed_factor).max(cruise.min(tick.min_speed_mult))
}

/// One rider's straight movement during a tick: `length` units along
/// `direction` (unit, cardinal) from `from`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Move {
    pub from: DVec2,
    pub direction: Vec2,
    pub length: f64,
}

/// Two moves meeting at `time` (fraction of the tick): `arrive[k]` is when
/// `riders[k]` reaches the meeting point, and `blocks[k]` whether it is the
/// one stopped there.
struct Meeting {
    time: f64,
    riders: [usize; 2],
    arrive: [f64; 2],
    blocks: [bool; 2],
}

/// [`resolve_crossings_into`] with fresh buffers.
#[cfg(test)]
pub(crate) fn resolve_crossings(moves: &[Move]) -> Vec<Option<f64>> {
    let (mut meetings, mut stops) = (Vec::new(), Vec::new());
    resolve_crossings_into(moves, &mut meetings, &mut stops);
    stops
}

/// Sweeps this tick's moves against each other: geometry grown during the tick
/// is invisible to the start-of-tick snapshot `step_rider` senses against.
///
/// Whoever reaches a crossing first keeps going and the later rider is
/// stopped short of the new trail; equal arrivals and head-on meetings stop
/// both. A rider that was itself stopped before a crossing never lays trail
/// there. Returns, for each stopped move, the distance along it to the
/// meeting point (the caller approaches it like any obstacle).
/// Order-independent, and `+ - * /` only like the rest of the sim.
/// Into `stops` (replaced), with `meetings` as working memory.
fn resolve_crossings_into(
    moves: &[Move],
    meetings: &mut Vec<Meeting>,
    stops: &mut Vec<Option<f64>>,
) {
    meetings.clear();
    for i in 0..moves.len() {
        for j in i + 1..moves.len() {
            meetings.extend(meeting(moves, i, j));
        }
    }
    // Stops happen in time order, so each meeting sees every earlier stop.
    // Meetings at the same time commute (a stop at `t` only matters for
    // arrivals after `t`), so their relative order is irrelevant. An unstable
    // sort allocates nothing.
    meetings.sort_unstable_by(|a, b| a.time.total_cmp(&b.time));
    stops.clear();
    stops.resize(moves.len(), None);
    let reaches = |stops: &[Option<f64>], rider: usize, time: f64| {
        stops[rider].is_none_or(|stop| stop > time)
    };
    for m in meetings.iter() {
        if !(0..2).all(|k| reaches(stops, m.riders[k], m.arrive[k])) {
            continue;
        }
        for k in (0..2).filter(|&k| m.blocks[k]) {
            stops[m.riders[k]] = Some(m.time);
        }
    }
    for (stop, m) in stops.iter_mut().zip(moves) {
        *stop = stop.map(|t| m.length * t);
    }
}

/// Where and when moves `i` and `j` meet, if their new segments touch.
/// Exact like `ray_hit`: headings are cardinal, so `cross` is 0 or ±1 and the
/// products by a heading are exact.
fn meeting(moves: &[Move], i: usize, j: usize) -> Option<Meeting> {
    let (a, b) = (moves[i], moves[j]);
    if a.length <= 0.0 || b.length <= 0.0 {
        // A rider that did not move is a point already in the snapshot.
        return None;
    }
    let offset = b.from - a.from;
    let (da, db) = (a.direction.as_dvec2(), b.direction.as_dvec2());
    let cross = da.perp_dot(db);
    if cross == 0.0 {
        // Head-on along one line: they close the gap together.
        let gap = offset.dot(da);
        let closing = a.length + b.length;
        let collinear = offset.perp_dot(da) == 0.0;
        if !collinear || da.dot(db) >= 0.0 || gap <= 0.0 || closing < gap {
            return None;
        }
        let time = gap / closing;
        return Some(Meeting {
            time,
            riders: [i, j],
            arrive: [time, time],
            blocks: [true, true],
        });
    }
    // Perpendicular: each rider's distance to the crossing point.
    let along_a = offset.perp_dot(db) / cross;
    let along_b = offset.perp_dot(da) / cross;
    if !(0.0..=a.length).contains(&along_a) || !(0.0..=b.length).contains(&along_b) {
        return None;
    }
    let arrive = [along_a / a.length, along_b / b.length];
    Some(Meeting {
        time: arrive[0].max(arrive[1]),
        riders: [i, j],
        arrive,
        blocks: [arrive[0] >= arrive[1], arrive[1] >= arrive[0]],
    })
}
