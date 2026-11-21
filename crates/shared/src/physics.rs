//! Pure lightcycle physics shared by the authoritative simulation and
//! server-side forecasting, so prediction cannot drift from the sim.
//!
//! `step_rider` is a transaction over plain data: it never touches ECS. The
//! sim reads the resulting state back into components; the forecaster applies
//! it to a `WorldSnapshot`.

use glam::Vec2;

use crate::*;

/// A ray blocker: an arena wall or a rider trail segment.
#[derive(Clone, Copy, Debug)]
pub struct Segment {
    pub a: Vec2,
    pub b: Vec2,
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
    /// tagged with how many legs back from the head it is.
    pub fn trail_legs(points: &[Vec2], owner: u64) -> impl Iterator<Item = Segment> + '_ {
        let n = points.len();
        points.windows(2).enumerate().map(move |(i, p)| Segment {
            a: p[0],
            b: p[1],
            owner: Some(owner),
            from_head: n - 2 - i,
        })
    }

    /// Wall segments (`WallSegments` rows, `x1, y1, x2, y2`) as obstacles.
    pub fn walls(walls: &[[f32; 4]]) -> impl Iterator<Item = Segment> + '_ {
        walls.iter().map(|w| Segment {
            a: Vec2::new(w[0], w[1]),
            b: Vec2::new(w[2], w[3]),
            owner: None,
            from_head: 0,
        })
    }
}

/// Nearest ray/segment contact, including collinear overlap and zero distance.
pub fn ray_hit(tick: &TickParams, origin: Vec2, direction: Vec2, a: Vec2, b: Vec2) -> Option<f32> {
    let epsilon = tick.contact_epsilon;
    let edge = b - a;
    let offset = a - origin;
    let cross = direction.perp_dot(edge);
    if cross.abs() <= epsilon {
        if offset.perp_dot(direction).abs() > epsilon {
            return None;
        }
        let t1 = offset.dot(direction);
        let t2 = (b - origin).dot(direction);
        let far = t1.max(t2);
        return (far >= -epsilon).then_some(t1.min(t2).max(0.0));
    }
    let distance = offset.perp_dot(edge) / cross;
    let along = offset.perp_dot(direction) / cross;
    // `along` is a fraction of the edge, so the endpoint slack is scaled back
    // to world units: a long straight must not reach past its corner.
    let slack = epsilon / edge.length();
    if distance >= -epsilon && (-slack..=1.0 + slack).contains(&along) {
        Some(distance.max(0.0))
    } else {
        None
    }
}

/// Every obstacle the ray touches (with its distance), honouring the
/// self-trail exclusions the sim uses at turn junctions so a rider is never
/// blocked by its own active edge.
fn contacts<'a>(
    tick: &'a TickParams,
    obstacles: &'a [Segment],
    owner: Option<u64>,
    origin: Vec2,
    direction: Vec2,
    side: bool,
) -> impl Iterator<Item = (f32, &'a Segment)> {
    let epsilon = tick.contact_epsilon;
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
        let hit = ray_hit(tick, origin, direction, segment.a, segment.b)?;
        if own
            && segment.from_head == 1
            && hit <= epsilon
            && (direction.perp_dot(segment.b - segment.a).abs() > epsilon
                || direction.dot(segment.b - segment.a) >= 0.0)
        {
            return None;
        }
        // Boundary walls wind counter-clockwise. At exact contact an
        // inward/tangential heading escapes; outward headings still drain.
        if segment.owner.is_none()
            && !side
            && hit <= epsilon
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
    origin: Vec2,
    direction: Vec2,
    side: bool,
) -> f32 {
    contacts(tick, obstacles, owner, origin, direction, side)
        .map(|(hit, _)| hit)
        .fold(f32::INFINITY, f32::min)
}

/// Nearest obstacle along a ray: its distance and what it is (`None` when the
/// ray meets nothing). The distance is the same `min` fold as `nearest`, so it
/// is bit-identical. Exact ties go by `Contact::rank`, which keeps the killer
/// deterministic on both sides.
fn nearest_contact(
    tick: &TickParams,
    obstacles: &[Segment],
    owner: Option<u64>,
    origin: Vec2,
    direction: Vec2,
) -> (f32, Option<Contact>) {
    let mut best: (f32, Option<Contact>) = (f32::INFINITY, None);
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

/// Grind strength in `0..=1` of an obstacle `hit` units to the side: 1 at
/// contact, 1/3 at `GRIND_OFFSET`, 0 from `GRIND_RANGE` on.
pub fn grind_strength(tick: &TickParams, hit: f32) -> f32 {
    if hit >= tick.grind_range {
        return 0.0;
    }
    (1.0 / (hit + tick.grind_offset) - tick.grind_far) * tick.grind_norm
}

/// Distance the rubber zone in front of a rider cruising at `cruise` reaches:
/// as wide as the step it would cancel, at least `SLOW_DOWN_DISTANCE`.
pub fn rubber_zone(tick: &TickParams, cruise: f32) -> f32 {
    tick.slow_down_distance
        .max(normal_step(tick, cruise) / tick.rubber_approach)
}

/// Distance a rider cruising at `cruise` covers in one unobstructed tick.
pub fn normal_step(tick: &TickParams, cruise: f32) -> f32 {
    tick.base_speed * cruise * tick.tick_secs
}

/// Grind strength in `0..=1` for one side ray: 1 touching an obstacle,
/// falling hyperbolically (`1/(d + GRIND_OFFSET)`, Armagetron's wall
/// acceleration profile) to 0 at `GRIND_RANGE`. The two sides are summed by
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
    origin: Vec2,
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
    pub position: Vec2,
    pub direction: Vec2,
    pub target_speed: f32,
    pub rubber: f32,
    /// Ticks before a turn may execute again (`TurnCooldown`); 0 = ready.
    pub cooldown: u16,
    /// Shortest gap between two executed turns, in ticks (`TurnInterval`).
    pub interval: u16,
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
    pub position: Vec2,
    pub direction: Vec2,
    pub target_speed: f32,
    pub speed: f32,
    pub rubber: f32,
    /// Ticks before the next turn may execute ([`RiderState::cooldown`]).
    pub cooldown: u16,
    pub step: f32,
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
}

/// Turn → sense → move → rubber for one rider against immutable start-of-tick
/// obstacles. Adds the turn vertex to `trail`; the moved head is the outcome's
/// position, and `step_riders` prunes the trail once every head is final.
pub(crate) fn step_rider(
    tick: &TickParams,
    owner: Option<u64>,
    state: RiderState,
    turn: PlayerInput,
    obstacles: &[Segment],
    trail: &mut Trail,
) -> StepOutcome {
    let RiderState {
        position,
        mut direction,
        mut target_speed,
        rubber,
        cooldown,
        ..
    } = state;
    if trail.0.is_empty() {
        *trail = Trail::new(position);
    }
    // A turn inside the cooldown is not executed (minimum turn interval).
    let turn = if cooldown > 0 {
        PlayerInput::None
    } else {
        turn
    };
    let cooldown = state.cooldown_after(turn != PlayerInput::None);
    match turn {
        PlayerInput::None => {}
        PlayerInput::TurnLeft | PlayerInput::TurnLeftFor(_) => {
            trail.turn(position);
            direction = rotate_left(direction);
            target_speed = turn_penalty(tick, target_speed);
        }
        PlayerInput::TurnRight | PlayerInput::TurnRightFor(_) => {
            trail.turn(position);
            direction = rotate_right(direction);
            target_speed = turn_penalty(tick, target_speed);
        }
    }
    let origin = position;
    let heading = direction;
    let (front, front_contact) = nearest_contact(tick, obstacles, owner, origin, heading);
    let cruise = target_speed;
    let normal = normal_step(tick, cruise);
    // In the rubber zone the rider closes a fixed fraction of the gap per tick
    // (exponential approach) and pays rubber for the distance it loses.
    let colliding = front < rubber_zone(tick, cruise);
    let reach = (front - tick.contact_epsilon).max(0.0);
    // Swept sensing: even arbitrarily high speeds cannot tunnel.
    let (step, lost) = if colliding {
        let step = normal.min(front * tick.rubber_approach).min(reach);
        (step, normal - step)
    } else {
        (normal.min(reach), 0.0)
    };
    let Some(rubber) = settle_rubber(tick, rubber, cruise, lost) else {
        return StepOutcome {
            position,
            direction,
            target_speed: 0.0,
            speed: 0.0,
            rubber: 0.0,
            cooldown,
            step: 0.0,
            grind: [None; 2],
            colliding: false,
            died: true,
            front: front_contact,
            cruise,
        };
    };
    // Inertia: both sides' grind accelerates the cruise speed, which fades
    // exponentially toward 1.0. Everything here is + - * / only, so it is
    // bit-identical across platforms.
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
    target_speed =
        (cruise + tick.grind_accel * grind + (1.0 - cruise) * rate).min(tick.max_speed_mult);
    let speed = step / tick.base_step;
    let position = position + heading * step;
    StepOutcome {
        position,
        direction,
        target_speed,
        speed,
        rubber,
        cooldown,
        step,
        grind: [left_contact, right_contact],
        colliding,
        died: false,
        front: front_contact,
        cruise,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: TickParams = TickParams::DEFAULT;

    fn segment(a: Vec2, b: Vec2, owner: Option<u64>) -> Segment {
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
            segment(Vec2::new(50.0, -100.0), Vec2::new(50.0, 100.0), Some(7)),
            segment(Vec2::new(30.0, -100.0), Vec2::new(30.0, 100.0), None),
            segment(Vec2::new(90.0, -100.0), Vec2::new(90.0, 100.0), Some(9)),
        ];
        let (distance, contact) = nearest_contact(&TICK, &obstacles, Some(1), Vec2::ZERO, Vec2::X);
        assert_eq!(
            distance.to_bits(),
            nearest(&TICK, &obstacles, Some(1), Vec2::ZERO, Vec2::X, false).to_bits()
        );
        assert_eq!(contact, Some(Contact::Wall));
        let nothing = nearest_contact(&TICK, &obstacles, Some(1), Vec2::ZERO, -Vec2::X);
        assert_eq!(nothing, (f32::INFINITY, None));
    }

    /// At an exact distance tie a foreign trail beats a wall and the rider's
    /// own trail; between foreign trails the lowest owner bits win.
    #[test]
    fn nearest_contact_breaks_ties_toward_foreign_trails() {
        let wall = segment(Vec2::new(40.0, -100.0), Vec2::new(40.0, 100.0), None);
        let own = segment(Vec2::new(40.0, -100.0), Vec2::new(40.0, 100.0), Some(1));
        let foreign_high = segment(Vec2::new(40.0, -100.0), Vec2::new(40.0, 100.0), Some(9));
        let foreign_low = segment(Vec2::new(40.0, -100.0), Vec2::new(40.0, 100.0), Some(3));
        let obstacles = [wall, own, foreign_high, foreign_low];
        let (_, contact) = nearest_contact(&TICK, &obstacles, Some(1), Vec2::ZERO, Vec2::X);
        assert_eq!(contact, Some(Contact::Trail(3)));
    }

    /// Strength and contact of the grind on the +Y side of a rider at the
    /// origin heading +X.
    fn grind_left(obstacles: &[Segment]) -> (f32, Option<Contact>) {
        grind_proximity(&TICK, obstacles, Some(1), Vec2::ZERO, Vec2::Y)
    }

    #[test]
    fn grind_names_what_pays_it() {
        let at =
            |y: f32, owner: Option<u64>| segment(Vec2::new(-100.0, y), Vec2::new(100.0, y), owner);
        assert_eq!(grind_left(&[at(20.0, Some(1))]).1, Some(Contact::Trail(1)));
        assert_eq!(grind_left(&[at(20.0, Some(4))]).1, Some(Contact::Trail(4)));
        assert_eq!(grind_left(&[at(20.0, None)]).1, Some(Contact::Wall));
        // The nearest pays most, whatever it is.
        let own_nearer = [at(40.0, Some(4)), at(20.0, Some(1))];
        assert_eq!(grind_left(&own_nearer).1, Some(Contact::Trail(1)));
        // Out of reach: no strength and no contact.
        assert_eq!(
            grind_left(&[at(TICK.grind_range + 1.0, Some(4))]),
            (0.0, None)
        );
    }

    /// Peers build obstacles in different orders: an exact tie must not
    /// depend on it.
    #[test]
    fn grind_ties_do_not_depend_on_obstacle_order() {
        let at =
            |owner: Option<u64>| segment(Vec2::new(-100.0, 20.0), Vec2::new(100.0, 20.0), owner);
        let mut obstacles = [at(Some(1)), at(Some(9)), at(Some(3))];
        let first = grind_left(&obstacles);
        assert_eq!(first.1, Some(Contact::Trail(3)));
        obstacles.reverse();
        assert_eq!(grind_left(&obstacles), first);
    }
}

/// One rider entering a tick: who it is (for self-trail exclusions), its
/// state, the turn it executes and its trail, which the tick updates in place.
pub struct RiderStep {
    pub owner: Option<u64>,
    pub state: RiderState,
    pub turn: PlayerInput,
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
    stops: Vec<Option<f32>>,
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
    outcomes.extend(
        riders
            .iter_mut()
            .enumerate()
            .map(|(i, r)| step_rider(tick, r.owner, r.state, r.turn, sensed(i), &mut r.trail)),
    );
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
    resolve_crossings_into(tick, moves, meetings, stops);
    for (i, &length) in stops.iter().enumerate() {
        let Some(length) = length else {
            continue;
        };
        // Being stopped is a collision: it costs rubber like facing a wall,
        // or two riders tied at a crossing would wait there forever. The cost
        // is recomputed from the start-of-tick rubber so it is charged once.
        let (rider, outcome, m) = (&mut riders[i], &mut outcomes[i], moves[i]);
        let lost = normal_step(tick, outcome.cruise) - length;
        let Some(rubber) = settle_rubber(tick, rider.state.rubber, outcome.cruise, lost) else {
            outcome.died = true;
            continue;
        };
        outcome.position = m.from + m.direction * length;
        outcome.step = length;
        outcome.speed = length / tick.base_step;
        outcome.rubber = rubber;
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

/// Rubber after one tick that lost `lost` units of distance, or `None` when it
/// runs out. Regen runs every tick, grinding included, before the drain: it is
/// proportional to what is left (plus a floor), so heavily spent rubber
/// recovers slowly.
fn settle_rubber(tick: &TickParams, rubber: f32, cruise: f32, lost: f32) -> Option<f32> {
    let regen = rubber + (rubber + tick.rubber_regen_floor) * tick.rubber_regen;
    let left = regen - rubber_cost(tick, cruise, lost);
    (left > 0.0).then_some(left.min(tick.base_rubber))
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
    pub from: Vec2,
    pub direction: Vec2,
    pub length: f32,
}

/// Two moves meeting at `time` (fraction of the tick): `arrive[k]` is when
/// `riders[k]` reaches the meeting point, and `blocks[k]` whether it is the
/// one stopped there.
struct Meeting {
    time: f32,
    riders: [usize; 2],
    arrive: [f32; 2],
    blocks: [bool; 2],
}

/// [`resolve_crossings_into`] with fresh buffers.
#[cfg(test)]
pub(crate) fn resolve_crossings(tick: &TickParams, moves: &[Move]) -> Vec<Option<f32>> {
    let (mut meetings, mut stops) = (Vec::new(), Vec::new());
    resolve_crossings_into(tick, moves, &mut meetings, &mut stops);
    stops
}

/// Sweeps this tick's moves against each other: geometry grown during the tick
/// is invisible to the start-of-tick snapshot `step_rider` senses against.
///
/// Whoever reaches a crossing first keeps going and the later rider stops just
/// short of the new trail; equal arrivals and head-on meetings stop both. A
/// rider that was itself stopped before a crossing never lays trail there.
/// Returns each move's new length when it was shortened. Order-independent,
/// and `+ - * /` only like the rest of the sim.
/// Into `stops` (replaced), with `meetings` as working memory.
fn resolve_crossings_into(
    tick: &TickParams,
    moves: &[Move],
    meetings: &mut Vec<Meeting>,
    stops: &mut Vec<Option<f32>>,
) {
    meetings.clear();
    for i in 0..moves.len() {
        for j in i + 1..moves.len() {
            meetings.extend(meeting(tick, moves, i, j));
        }
    }
    // Stops happen in time order, so each meeting sees every earlier stop.
    // Meetings at the same time commute (a stop at `t` only matters for
    // arrivals after `t`), so their relative order is irrelevant. An unstable
    // sort allocates nothing.
    meetings.sort_unstable_by(|a, b| a.time.total_cmp(&b.time));
    stops.clear();
    stops.resize(moves.len(), None);
    let reaches = |stops: &[Option<f32>], rider: usize, time: f32| {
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
        *stop = stop.map(|t| (m.length * t - tick.stop_margin).max(0.0));
    }
}

/// Where and when moves `i` and `j` meet, if their new segments touch.
fn meeting(tick: &TickParams, moves: &[Move], i: usize, j: usize) -> Option<Meeting> {
    let epsilon = tick.contact_epsilon;
    let (a, b) = (moves[i], moves[j]);
    if a.length <= 0.0 || b.length <= 0.0 {
        // A rider that did not move is a point already in the snapshot.
        return None;
    }
    let offset = b.from - a.from;
    let cross = a.direction.perp_dot(b.direction);
    if cross.abs() <= epsilon {
        // Head-on along one line: they close the gap together.
        let gap = offset.dot(a.direction);
        let closing = a.length + b.length;
        let collinear = offset.perp_dot(a.direction).abs() <= epsilon;
        if !collinear || a.direction.dot(b.direction) >= 0.0 || gap <= 0.0 || closing < gap {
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
    let along_a = offset.perp_dot(b.direction) / cross;
    let along_b = offset.perp_dot(a.direction) / cross;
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
