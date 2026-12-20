//! Pure soldier physics: walking among walls and trails, touching the arena's
//! edge, being splatted, firing. Plain data, no ECS; the sim
//! (`systems::soldier`) and the match rules call it. Spec:
//! `docs/specs/gameplay/soldier.md`.
//!
//! The floor is the sim plane. A soldier is a disc of `soldier_radius`; walls
//! and trails are segments it never comes nearer than its radius to, unless it
//! started nearer (a rider's death spot), and never crosses (SOL-5). Walking
//! is `+ - * /` only, so a predicting client agrees with the server. A shot is
//! decided by the server alone and may use trigonometry. It is the one thing
//! here in space: a ray from the soldier's eye along its aim, yaw and pitch,
//! against walls and trails standing up from the floor, upright cylinders for
//! the bodies, and the floor.

use glam::{DVec2, DVec3, Vec2};

use crate::ArenaSize;
use crate::physics::Segment;
use crate::spawn::SafeSpawn;

/// One axis of a move against the segments' bounding boxes: from `from` by
/// `delta` along axis `along`, stopped `radius` short of any box it would
/// cross or come nearer to from its side. A box it overlaps already on the
/// other axis (alongside a trail) does not stop it on this one, so a soldier
/// slides along what it touches.
fn walk_axis(position: DVec2, delta: f64, along: usize, radius: f64, obstacles: &[Segment]) -> f64 {
    let from = position[along];
    if delta == 0.0 {
        return from;
    }
    let across = 1 - along;
    let mut to = from + delta;
    for segment in obstacles {
        let (lo, hi) = (
            segment.a[across].min(segment.b[across]),
            segment.a[across].max(segment.b[across]),
        );
        // Not within reach on the other axis: this box is not in the way.
        if !(lo - radius < position[across] && position[across] < hi + radius) {
            continue;
        }
        let (near, far) = (
            segment.a[along].min(segment.b[along]),
            segment.a[along].max(segment.b[along]),
        );
        if delta > 0.0 && from <= near {
            to = to.min(from.max(near - radius));
        } else if delta < 0.0 && from >= far {
            to = to.max(from.min(far + radius));
        }
    }
    to
}

/// Where a soldier at `from` ends up after trying to move by `delta`: along X,
/// then along Y, each blocked by `obstacles` (walls and trails) at `radius`
/// (SOL-4, SOL-5).
pub fn walk(from: DVec2, delta: DVec2, radius: f64, obstacles: &[Segment]) -> DVec2 {
    let x = walk_axis(from, delta.x, 0, radius, obstacles);
    let moved = DVec2::new(x, from.y);
    let y = walk_axis(moved, delta.y, 1, radius, obstacles);
    DVec2::new(x, y)
}

/// One side of the arena's boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallSide {
    /// `x = -width / 2`.
    West,
    /// `x = width / 2`.
    East,
    /// `y = -height / 2`.
    South,
    /// `y = height / 2`.
    North,
}

impl WallSide {
    pub const ALL: [Self; 4] = [Self::West, Self::East, Self::South, Self::North];

    /// The heading perpendicular to this wall, into the arena (SOL-9).
    pub fn inward(self) -> Vec2 {
        match self {
            Self::West => Vec2::X,
            Self::East => Vec2::NEG_X,
            Self::South => Vec2::Y,
            Self::North => Vec2::NEG_Y,
        }
    }

    /// How far `position` is from this wall, inside the arena.
    pub fn distance(self, position: DVec2, size: ArenaSize) -> f64 {
        let (hw, hh) = half(size);
        match self {
            Self::West => position.x + hw,
            Self::East => hw - position.x,
            Self::South => position.y + hh,
            Self::North => hh - position.y,
        }
    }
}

/// Half the arena, at the precision its walls are laid with (`arena_walls`).
fn half(size: ArenaSize) -> (f64, f64) {
    (f64::from(size.width * 0.5), f64::from(size.height * 0.5))
}

/// The boundary wall a soldier at `position` touches: within `radius` of it
/// (where walking stops it). The nearest one at a corner, in
/// [`WallSide::ALL`] order on a tie.
pub fn touching_wall(position: DVec2, size: ArenaSize, radius: f64) -> Option<WallSide> {
    let side = nearest_wall(position, size);
    (side.distance(position, size) <= radius).then_some(side)
}

/// The boundary wall nearest to `position` (GUN-11), in [`WallSide::ALL`]
/// order on a tie.
pub fn nearest_wall(position: DVec2, size: ArenaSize) -> WallSide {
    let mut best = WallSide::West;
    for side in WallSide::ALL {
        if side.distance(position, size) < best.distance(position, size) {
            best = side;
        }
    }
    best
}

/// The spawn of a rider placed at `side` from a soldier at `position`: at the
/// soldier's place along the wall, `margin` in from it, heading into the arena
/// (SOL-9). Kept `margin` from the two other walls too, so the spawn rules can
/// accept it (SPAWN-7); whether it is safe is theirs to say.
pub fn wall_spawn(position: DVec2, side: WallSide, size: ArenaSize, margin: f32) -> SafeSpawn {
    let half = Vec2::new(size.width, size.height) * 0.5;
    let inner = (half - Vec2::splat(margin)).max(Vec2::ZERO);
    let along = position.as_vec2().clamp(-inner, inner);
    let position = match side {
        WallSide::West => Vec2::new(-inner.x, along.y),
        WallSide::East => Vec2::new(inner.x, along.y),
        WallSide::South => Vec2::new(along.x, -inner.y),
        WallSide::North => Vec2::new(along.x, inner.y),
    };
    SafeSpawn {
        position,
        direction: side.inward(),
    }
}

/// Squared distance from `point` to the segment `a`-`b`.
fn distance_squared_to_segment(point: DVec2, a: DVec2, b: DVec2) -> f64 {
    let edge = b - a;
    let length_squared = edge.length_squared();
    let t = if length_squared > 0.0 {
        ((point - a).dot(edge) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    point.distance_squared(a + edge * t)
}

/// Whether a rider whose head moved `step` along `heading` to `head` this tick
/// came within `radius` of a soldier at `soldier` (SOL-6): its head's path,
/// not only where it stopped, so a fast rider never jumps over one.
pub fn splatted(soldier: DVec2, radius: f64, head: DVec2, heading: Vec2, step: f64) -> bool {
    let tail = head - heading.as_dvec2() * step;
    distance_squared_to_segment(soldier, tail, head) <= radius * radius
}

/// What a shot met first (GUN-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShotHit<Id> {
    /// Nothing in reach: the sky, or over every wall.
    Nothing,
    /// The arena floor, short of anything standing on it.
    Floor,
    Wall,
    /// The trail of rider `Id`.
    Trail(Id),
    Rider(Id),
    Soldier(Id),
}

impl<Id> ShotHit<Id> {
    /// A rider or a soldier: a hit that keeps the shooter's ammo (GUN-6).
    pub fn is_body(&self) -> bool {
        matches!(self, Self::Rider(_) | Self::Soldier(_))
    }
}

/// A body a shot may hit: a rider's head or a soldier, as an upright cylinder
/// standing on the floor.
#[derive(Clone, Copy, Debug)]
pub struct Body<Id> {
    pub id: Id,
    pub center: DVec2,
    pub radius: f64,
    pub height: f64,
    pub soldier: bool,
}

/// Distance along the ray `origin + t * direction` (`direction` unit) to the
/// segment `a`-`b`, if it crosses it ahead.
fn ray_segment(origin: DVec2, direction: DVec2, a: DVec2, b: DVec2) -> Option<f64> {
    let edge = b - a;
    let cross = direction.perp_dot(edge);
    let offset = a - origin;
    if cross == 0.0 {
        // Parallel: met only when running along it, from its near end.
        if offset.perp_dot(direction) != 0.0 {
            return None;
        }
        let (ta, tb) = (offset.dot(direction), (b - origin).dot(direction));
        return (ta.max(tb) >= 0.0).then_some(ta.min(tb).max(0.0));
    }
    let t = offset.perp_dot(edge) / cross;
    let u = offset.perp_dot(direction) / cross;
    (t >= 0.0 && (0.0..=1.0).contains(&u)).then_some(t)
}

/// Where along the ray `origin + t * direction` it is inside the upright
/// cylinder at `center` from the floor to `height`: the `t` it enters at (0
/// from inside), if it meets it ahead.
fn ray_cylinder(
    origin: DVec3,
    direction: DVec3,
    center: DVec2,
    radius: f64,
    height: f64,
) -> Option<f64> {
    let (mut enter, mut exit) = (0.0_f64, f64::INFINITY);
    // Across: within `radius` of the axis.
    let flat = direction.truncate();
    let offset = origin.truncate() - center;
    let a = flat.length_squared();
    let c = offset.length_squared() - radius * radius;
    if a == 0.0 {
        if c > 0.0 {
            return None;
        }
    } else {
        let b = offset.dot(flat);
        let discriminant = b * b - a * c;
        if discriminant < 0.0 {
            return None;
        }
        let root = discriminant.sqrt();
        enter = enter.max((-b - root) / a);
        exit = exit.min((-b + root) / a);
    }
    // Up: between the floor and the top.
    if direction.z == 0.0 {
        if !(0.0..=height).contains(&origin.z) {
            return None;
        }
    } else {
        let (floor, top) = (-origin.z / direction.z, (height - origin.z) / direction.z);
        enter = enter.max(floor.min(top));
        exit = exit.min(floor.max(top));
    }
    (enter <= exit).then_some(enter)
}

/// What a shot can meet: the walls and trails standing `wall_height` high
/// from the floor, the bodies, and the floor itself.
pub struct ShotField<'a, Id> {
    pub obstacles: &'a [Segment],
    pub wall_height: f64,
    pub bodies: &'a [Body<Id>],
}

/// Fire from `origin` along the unit `direction` (Z up), at most `reach` far:
/// the first wall, trail, body or floor met (GUN-5) and where the shot
/// stopped. A ray over every wall and body meets nothing (GUN-6). A body wins
/// a tie against a wall or a trail, a nearer body wins over a farther, and
/// anything standing wins over the floor at its foot.
pub fn cast_shot<Id: Copy>(
    origin: DVec3,
    direction: DVec3,
    reach: f64,
    field: &ShotField<Id>,
    trail_owner: impl Fn(u64) -> Id,
) -> (DVec3, ShotHit<Id>) {
    let mut best = (reach, ShotHit::Nothing);
    // Walls and trails are vertical: met where the ray's floor track crosses
    // them, if it is under their top there.
    let flat = direction.truncate();
    let flat_length = flat.length();
    if flat_length > 0.0 {
        let track = flat / flat_length;
        for segment in field.obstacles {
            let Some(across) = ray_segment(origin.truncate(), track, segment.a, segment.b) else {
                continue;
            };
            let t = across / flat_length;
            let z = origin.z + direction.z * t;
            if t < best.0 && (0.0..=field.wall_height).contains(&z) {
                let hit = segment
                    .owner
                    .map_or(ShotHit::Wall, |owner| ShotHit::Trail(trail_owner(owner)));
                best = (t, hit);
            }
        }
    }
    for body in field.bodies {
        if let Some(t) = ray_cylinder(origin, direction, body.center, body.radius, body.height)
            && t <= best.0
            && !(t == best.0 && best.1.is_body())
        {
            let hit = if body.soldier {
                ShotHit::Soldier(body.id)
            } else {
                ShotHit::Rider(body.id)
            };
            best = (t, hit);
        }
    }
    if direction.z < 0.0 {
        let t = (-origin.z / direction.z).max(0.0);
        if t < best.0 {
            best = (t, ShotHit::Floor);
        }
    }
    (origin + direction * best.0, best.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena_walls;

    const R: f64 = crate::SOLDIER_RADIUS as f64;

    fn walls(size: ArenaSize) -> Vec<Segment> {
        Segment::walls(&arena_walls(size.width, size.height)).collect()
    }

    fn trail(points: &[DVec2]) -> Vec<Segment> {
        Segment::trail_legs(points, 7).collect()
    }

    #[test]
    fn a_soldier_walks_freely_in_the_open() {
        let to = walk(
            DVec2::ZERO,
            DVec2::new(1.0, -2.0),
            R,
            &walls(ArenaSize::default()),
        );
        assert_eq!(to, DVec2::new(1.0, -2.0));
    }

    #[test]
    fn a_trail_stops_a_soldier_at_its_radius_and_it_slides_along() {
        let line = trail(&[DVec2::new(10.0, -50.0), DVec2::new(10.0, 50.0)]);
        // Straight at it: stops `R` short, never through, however far it tries.
        let to = walk(DVec2::ZERO, DVec2::new(100.0, 0.0), R, &line);
        assert_eq!(to, DVec2::new(10.0 - R, 0.0));
        // Pressed against it, a diagonal still slides along it.
        let slid = walk(to, DVec2::new(1.0, 3.0), R, &line);
        assert_eq!(slid, DVec2::new(10.0 - R, 3.0));
        // Past its end it is free again.
        let around = walk(DVec2::new(0.0, 60.0), DVec2::new(30.0, 0.0), R, &line);
        assert_eq!(around, DVec2::new(30.0, 60.0));
    }

    #[test]
    fn a_soldier_closer_than_its_radius_still_never_crosses() {
        // A rider's death spot: right against the trail it died on.
        let line = trail(&[DVec2::new(10.0, -50.0), DVec2::new(10.0, 50.0)]);
        let start = DVec2::new(9.999, 0.0);
        assert_eq!(walk(start, DVec2::new(5.0, 0.0), R, &line), start);
        assert_eq!(
            walk(start, DVec2::new(-5.0, 0.0), R, &line),
            start - DVec2::new(5.0, 0.0)
        );
    }

    #[test]
    fn the_arena_edge_stops_a_soldier_and_counts_as_reached() {
        let size = ArenaSize::default();
        let east = f64::from(size.width * 0.5);
        let start = DVec2::new(east - 10.0, 0.0);
        let to = walk(start, DVec2::new(50.0, 0.0), R, &walls(size));
        assert_eq!(to.x, east - R);
        assert_eq!(touching_wall(to, size, R), Some(WallSide::East));
        assert_eq!(touching_wall(start, size, R), None);
    }

    #[test]
    fn a_wall_spawn_faces_into_the_arena_from_that_wall() {
        let size = ArenaSize::default();
        let margin = crate::spawn::SPAWN_WALL_MARGIN;
        let north = f64::from(size.height * 0.5) - 1.0;
        let spawn = wall_spawn(DVec2::new(120.0, north), WallSide::North, size, margin);
        assert_eq!(spawn.direction, Vec2::NEG_Y);
        assert_eq!(spawn.position, Vec2::new(120.0, size.height * 0.5 - margin));
        // In a corner, it stays clear of the other wall.
        let corner = DVec2::new(f64::from(size.width * 0.5) - 1.0, north);
        let spawn = wall_spawn(corner, WallSide::North, size, margin);
        assert_eq!(spawn.position.x, size.width * 0.5 - margin);
        let rules = crate::spawn::SpawnRules::DEFAULT;
        assert!(crate::spawn::spawn_is_safe(&rules, spawn, size, &[], &[]));
    }

    #[test]
    fn the_nearest_wall_is_the_closest_side() {
        let size = ArenaSize::default();
        let south = -f64::from(size.height * 0.5) + 20.0;
        assert_eq!(nearest_wall(DVec2::new(0.0, south), size), WallSide::South);
        assert_eq!(nearest_wall(DVec2::new(-700.0, 0.0), size), WallSide::West);
    }

    #[test]
    fn a_head_passing_through_a_soldier_splats_it() {
        let soldier = DVec2::new(0.0, 0.0);
        // A fast step that lands past it.
        assert!(splatted(soldier, R, DVec2::new(3.0, 1.0), Vec2::X, 6.0));
        assert!(!splatted(
            soldier,
            R,
            DVec2::new(3.0, R + 0.5),
            Vec2::X,
            6.0
        ));
        assert!(!splatted(soldier, R, DVec2::new(-10.0, 0.0), Vec2::X, 3.0));
    }

    const REACH: f64 = 10_000.0;
    const EYE: f64 = crate::EYE_HEIGHT as f64;

    /// A rider (`soldier` false) or a soldier on the X axis at `x`.
    fn body(id: u64, x: f64, soldier: bool) -> Body<u64> {
        let (radius, height) = if soldier {
            (R, f64::from(crate::SOLDIER_HEIGHT))
        } else {
            (
                f64::from(crate::RIDER_RADIUS),
                f64::from(crate::RIDER_HEIGHT),
            )
        };
        Body {
            id,
            center: DVec2::new(x, 0.0),
            radius,
            height,
            soldier,
        }
    }

    /// A shot from the eye of a soldier at the origin, looking along +X and
    /// `pitch_deg` up, among `obstacles` and `bodies`.
    fn shoot(pitch_deg: f32, obstacles: &[Segment], bodies: &[Body<u64>]) -> (DVec3, ShotHit<u64>) {
        let direction = crate::Aim::from_radians(0.0, pitch_deg.to_radians()).direction();
        let field = ShotField {
            obstacles,
            wall_height: f64::from(crate::TRAIL_HEIGHT),
            bodies,
        };
        cast_shot(DVec3::new(0.0, 0.0, EYE), direction, REACH, &field, |o| o)
    }

    #[test]
    fn a_shot_stops_at_the_first_thing_it_meets() {
        let line = trail(&[DVec2::new(50.0, -50.0), DVec2::new(50.0, 50.0)]);
        let rider_radius = f64::from(crate::RIDER_RADIUS);
        // A rider in front of the trail is hit, at eye height.
        let (end, hit) = shoot(0.0, &line, &[body(1, 20.0, false)]);
        assert_eq!(hit, ShotHit::Rider(1));
        assert_eq!(end, DVec3::new(20.0 - rider_radius, 0.0, EYE));
        // A soldier behind the trail is not: the trail takes the shot.
        let (end, hit) = shoot(0.0, &line, &[body(2, 80.0, true)]);
        assert_eq!(hit, ShotHit::Trail(7));
        assert_eq!(end, DVec3::new(50.0, 0.0, EYE));
        // The nearer body wins.
        assert_eq!(
            shoot(0.0, &line, &[body(3, 40.0, true), body(1, 20.0, false)]).1,
            ShotHit::Rider(1)
        );
        // Aimed away (level), nothing in reach.
        let field = ShotField {
            obstacles: &line,
            wall_height: f64::from(crate::TRAIL_HEIGHT),
            bodies: &[],
        };
        let back = DVec3::NEG_X;
        let (_, miss) = cast_shot(DVec3::new(0.0, 0.0, EYE), back, REACH, &field, |o| o);
        assert_eq!(miss, ShotHit::Nothing);
    }

    #[test]
    fn a_shot_aimed_over_a_rider_flies_on_into_the_sky() {
        let rider = [body(1, 20.0, false)];
        // Level and a little up: under the rider's top at its near side.
        assert_eq!(shoot(0.0, &[], &rider).1, ShotHit::Rider(1));
        assert_eq!(shoot(5.0, &[], &rider).1, ShotHit::Rider(1));
        // Steeply up: over its top, and over the trail behind it too.
        let line = trail(&[DVec2::new(50.0, -50.0), DVec2::new(50.0, 50.0)]);
        let (end, hit) = shoot(30.0, &line, &rider);
        assert_eq!(hit, ShotHit::Nothing, "a miss (GUN-6)");
        assert!(end.z > f64::from(crate::TRAIL_HEIGHT), "{end}");
        // Straight up meets nothing either.
        assert_eq!(shoot(90.0, &line, &rider).1, ShotHit::Nothing);
    }

    #[test]
    fn a_shot_aimed_down_meets_the_floor_short_of_what_stands_beyond() {
        let far = [body(1, 40.0, false)];
        let (end, hit) = shoot(-30.0, &[], &far);
        assert_eq!(hit, ShotHit::Floor);
        let landing = EYE / 30_f64.to_radians().tan();
        assert!(end.z.abs() < 1e-9, "{end}");
        assert!((end.x - landing).abs() < 1e-2, "{end} vs {landing}");
        // Straight down: at the soldier's feet.
        let (end, hit) = shoot(-90.0, &[], &far);
        assert_eq!(hit, ShotHit::Floor);
        assert!(
            end.truncate().length() < 1e-9 && end.z.abs() < 1e-9,
            "{end}"
        );
    }

    #[test]
    fn a_shot_aimed_down_at_a_near_rider_hits_it() {
        let near = [body(1, 20.0, false)];
        // Down at its body, before the floor.
        let (end, hit) = shoot(-10.0, &[], &near);
        assert_eq!(hit, ShotHit::Rider(1));
        assert!(end.z > 0.0 && end.z < EYE, "{end}");
        // A soldier is shorter than a rider: a shot over one may still meet
        // a rider standing there.
        let soldier = [body(2, 20.0, true)];
        let up = 10.0;
        assert_eq!(shoot(up, &[], &soldier).1, ShotHit::Nothing);
        assert_eq!(shoot(up, &[], &near).1, ShotHit::Rider(1));
    }
}
