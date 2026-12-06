//! Bounded authoritative spawn search against the current obstacle snapshot.

use bevy_ecs::prelude::*;
use glam::{DVec2, Vec2};

use crate::{
    Arena, ArenaSize, Braking, Drive, Grinding, IsColliding, Life, LifeGeneration, PlayerInput,
    Pose, ShouldHandleDeath, SimParams, SpeedMult, Trail, WallSegments,
};

/// A rider (radius 13) starts well outside rubber/sliding range.
pub const SPAWN_CLEARANCE: f32 = 80.0;
/// Seconds of forward space a spawn needs (`SimParams::spawn_forward_secs`).
/// Lives here, not in `constants.rs`, so `PROTOCOL_ID` does not move.
pub const SPAWN_FORWARD_SECS: f32 = 1.0;
/// One second of base-speed forward space, with clearance along the full path.
pub const SPAWN_FORWARD: f32 = crate::BASE_SPEED * SPAWN_FORWARD_SECS;
pub const SPAWN_WALL_MARGIN: f32 = 85.0;

/// Most clearance-spaced columns or rows the fallback grid tries. A clearance
/// of zero, a negative one or a huge arena would otherwise make the loop
/// billions of steps long; the spacing grows instead.
const FALLBACK_GRID_SIDE_MAX: u32 = 512;

/// The spawn inputs of a room (the spawn fields of [`SimParams`]): what a
/// spawn must clear, how far forward it must see, how far from the walls it
/// may stand and the rubber a life starts with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnRules {
    pub clearance: f32,
    pub forward: f32,
    pub wall_margin: f32,
    pub rubber: f32,
}

impl SpawnRules {
    /// The compiled defaults.
    pub const DEFAULT: Self = Self {
        clearance: SPAWN_CLEARANCE,
        forward: SPAWN_FORWARD,
        wall_margin: SPAWN_WALL_MARGIN,
        rubber: crate::BASE_RUBBER,
    };

    pub fn from_sim(p: &SimParams) -> Self {
        Self {
            clearance: p.spawn_clearance,
            forward: p.base_speed * p.spawn_forward_secs,
            wall_margin: p.spawn_wall_margin,
            rubber: p.base_rubber,
        }
    }
}

impl Default for SpawnRules {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SafeSpawn {
    pub position: Vec2,
    pub direction: Vec2,
}

fn point_distance_squared(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let edge = b - a;
    let t = if edge.length_squared() > 0.0 {
        ((p - a).dot(edge) / edge.length_squared()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance_squared(a + edge * t)
}

fn segment_distance_squared(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32 {
    let ab = b - a;
    let cd = d - c;
    let cross = ab.perp_dot(cd);
    if cross.abs() > f32::EPSILON {
        let t = (c - a).perp_dot(cd) / cross;
        let u = (c - a).perp_dot(ab) / cross;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
            return 0.0;
        }
    }
    point_distance_squared(a, c, d)
        .min(point_distance_squared(b, c, d))
        .min(point_distance_squared(c, a, b))
        .min(point_distance_squared(d, a, b))
}

pub fn spawn_is_safe(
    rules: &SpawnRules,
    spawn: SafeSpawn,
    size: ArenaSize,
    segments: &[[Vec2; 2]],
    riders: &[Vec2],
) -> bool {
    let end = spawn.position + spawn.direction * rules.forward;
    let half = Vec2::new(size.width, size.height) * 0.5;
    if !half.is_finite()
        || !spawn.position.is_finite()
        || !spawn.direction.is_finite()
        || ![Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y].contains(&spawn.direction)
        || spawn
            .position
            .abs()
            .cmpgt(half - Vec2::splat(rules.wall_margin))
            .any()
        || end.abs().cmpgt(half - Vec2::splat(rules.clearance)).any()
    {
        return false;
    }
    let clearance_squared = rules.clearance * rules.clearance;
    segments.iter().all(|[a, b]| {
        a.is_finite()
            && b.is_finite()
            && segment_distance_squared(spawn.position, end, *a, *b) >= clearance_squared
    }) && riders.iter().all(|p| {
        p.is_finite() && point_distance_squared(*p, spawn.position, end) >= clearance_squared
    })
}

/// Try seeded candidates, then a deterministic clearance-spaced grid. Failure
/// means no safe candidate was found, never permission to use an unsafe fallback.
pub fn find_safe_spawn(
    rules: &SpawnRules,
    size: ArenaSize,
    segments: &[[Vec2; 2]],
    riders: &[Vec2],
    mut seed: u64,
) -> Option<SafeSpawn> {
    let extent = Vec2::new(size.width, size.height) - Vec2::splat(2.0 * rules.wall_margin);
    if !extent.is_finite() || extent.min_element() < 0.0 {
        return None;
    }
    let directions = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];
    let mut random = || {
        seed = seed.wrapping_add(0x9e3779b97f4a7c15);
        let mut value = seed;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((value ^ (value >> 31)) >> 40) as f32 / 16_777_216.0
    };
    for _ in 0..128 {
        let position = Vec2::new(random() - 0.5, random() - 0.5) * extent;
        let first = (random() * 4.0) as usize;
        for offset in 0..4 {
            let spawn = SafeSpawn {
                position,
                direction: directions[(first + offset) % 4],
            };
            if spawn_is_safe(rules, spawn, size, segments, riders) {
                return Some(spawn);
            }
        }
    }
    // Guard: a clearance of zero (or below, or NaN) must not make the grid
    // endless. The spacing is at least the side over `FALLBACK_GRID_SIDE_MAX`.
    let side_max = FALLBACK_GRID_SIDE_MAX as f32;
    let spacing = Vec2::new(
        rules.clearance.max(extent.x / side_max),
        rules.clearance.max(extent.y / side_max),
    );
    let spacing = Vec2::select(spacing.cmpgt(Vec2::ZERO), spacing, Vec2::ONE);
    let columns = ((extent.x / spacing.x).ceil() as u32).min(FALLBACK_GRID_SIDE_MAX);
    let rows = ((extent.y / spacing.y).ceil() as u32).min(FALLBACK_GRID_SIDE_MAX);
    for y in 0..=rows {
        for x in 0..=columns {
            let position = -extent * 0.5
                + Vec2::new(
                    (x as f32 * spacing.x).min(extent.x),
                    (y as f32 * spacing.y).min(extent.y),
                );
            for direction in directions {
                let spawn = SafeSpawn {
                    position,
                    direction,
                };
                if spawn_is_safe(rules, spawn, size, segments, riders) {
                    return Some(spawn);
                }
            }
        }
    }
    None
}

/// How a rider begins a life: a pose, a cruise speed, a rubber level and the
/// corners of a trail already laid behind it (oldest first; the last leg runs
/// to the head). [`Start::fresh`] is the ordinary start.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub spawn: SafeSpawn,
    pub speed: f32,
    pub rubber: f32,
    /// Corners in sim precision, like Trail.
    pub trail: Vec<DVec2>,
}

impl Start {
    /// Base speed, full rubber (`rubber`, the room's `base_rubber`), no trail yet.
    pub fn fresh(spawn: SafeSpawn, rubber: f32) -> Self {
        Self {
            spawn,
            speed: SpeedMult::base().0,
            rubber,
            trail: Vec::new(),
        }
    }
}

/// Components of a rider placed at `start`: alive on `generation` (the life it
/// is on: a human's, `None` for a rider with no manual respawn), no pending
/// input, a full brake tank, speed, rubber and trail as `start` says.
pub fn placed_at(start: &Start, generation: Option<LifeGeneration>) -> impl Bundle + use<> {
    let head = start.spawn.position.as_dvec2();
    let trail = if start.trail.is_empty() {
        Trail::new(head)
    } else {
        Trail(start.trail.clone())
    };
    (
        Pose::new(head, start.spawn.direction),
        SpeedMult(start.speed),
        // A new life has a full brake tank and may turn at once.
        Drive {
            target_speed: start.speed,
            rubber: start.rubber,
            brake_tank: Drive::FULL_TANK,
            cooldown: 0,
            rubber_regen_cooldown: 0,
        },
        Life::living(generation),
        trail,
        ShouldHandleDeath(true),
        Grinding::default(),
        IsColliding(false),
        Braking(false),
        crate::ActionState(PlayerInput::default()),
    )
}

/// Components of a rider placed at `spawn` for a fresh life with the default
/// rubber and no generation. Production code places through
/// [`SpawnField::placed`], which uses the room's rubber.
pub fn placed(spawn: &SafeSpawn) -> impl Bundle + use<> {
    placed_at(&Start::fresh(*spawn, SpawnRules::DEFAULT.rubber), None)
}

/// What a new spawn must stay clear of, gathered from the world.
pub struct SpawnField {
    rules: SpawnRules,
    trail_cap: f32,
    size: ArenaSize,
    segments: Vec<[Vec2; 2]>,
    heads: Vec<Vec2>,
}

impl SpawnField {
    /// The arena walls only: for placing every rider on a cleared arena. `None`
    /// without an arena.
    pub fn walls(world: &mut World) -> Option<Self> {
        let (size, walls, params) = world
            .query_filtered::<(&ArenaSize, &WallSegments, &SimParams), With<Arena>>()
            .single(world)
            .ok()?;
        Some(Self {
            rules: SpawnRules::from_sim(params),
            trail_cap: params.trail_max_length,
            size: *size,
            segments: walls
                .0
                .iter()
                .map(|w| [Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])])
                .collect(),
            heads: Vec::new(),
        })
    }

    /// The walls plus the trail and head of every living rider: for putting
    /// one rider back among the others.
    pub fn with_living(world: &mut World) -> Option<Self> {
        let mut field = Self::walls(world)?;
        for (life, pose, trail) in world
            .query_filtered::<(&Life, &Pose, &Trail), With<crate::Player>>()
            .iter(world)
        {
            if life.alive {
                field.heads.push(pose.pos_f32());
                field.occupy_trail(&trail.points(pose.position, field.trail_cap));
            }
        }
        Some(field)
    }

    /// Keep later spawns clear of a rider already standing at `head`.
    pub fn occupy(&mut self, head: Vec2) {
        self.heads.push(head);
    }

    /// Keep later spawns clear of a trail laid through `points`, in order.
    pub fn occupy_trail(&mut self, points: &[DVec2]) {
        self.segments
            .extend(points.windows(2).map(|p| [p[0].as_vec2(), p[1].as_vec2()]));
    }

    /// A safe spawn for `seed`. The spot is kept: the next one stays clear of it.
    pub fn place(&mut self, seed: u64) -> Option<SafeSpawn> {
        let spawn = find_safe_spawn(&self.rules, self.size, &self.segments, &self.heads, seed)?;
        self.heads.push(spawn.position);
        Some(spawn)
    }

    /// The room's spawn inputs this field was gathered with.
    pub fn rules(&self) -> &SpawnRules {
        &self.rules
    }

    /// Components of a rider placed at `spawn` for a fresh life on
    /// `generation`, with the room's rubber.
    pub fn placed(
        &self,
        spawn: &SafeSpawn,
        generation: Option<LifeGeneration>,
    ) -> impl Bundle + use<> {
        placed_at(&Start::fresh(*spawn, self.rules.rubber), generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: SpawnRules = SpawnRules::DEFAULT;

    #[test]
    fn forward_corridor_rejects_walls_trails_and_riders() {
        let size = ArenaSize::default();
        let spawn = SafeSpawn {
            position: Vec2::ZERO,
            direction: Vec2::X,
        };
        assert!(spawn_is_safe(&R, spawn, size, &[], &[]));
        for segment in [
            [Vec2::new(200.0, -10.0), Vec2::new(200.0, 10.0)],
            [Vec2::new(100.0, 79.0), Vec2::new(300.0, 79.0)],
            [Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)],
        ] {
            assert!(!spawn_is_safe(&R, spawn, size, &[segment], &[]));
        }
        assert!(!spawn_is_safe(
            &R,
            spawn,
            size,
            &[],
            &[Vec2::new(200.0, 0.0)]
        ));
        assert!(!spawn_is_safe(
            &R,
            SafeSpawn {
                position: Vec2::new(1000.0, 0.0),
                ..spawn
            },
            size,
            &[],
            &[]
        ));
        assert!(spawn_is_safe(
            &R,
            spawn,
            size,
            &[],
            &[Vec2::new(200.0, 81.0)]
        ));
    }

    #[test]
    fn search_is_deterministic_and_has_no_unsafe_fallback() {
        let size = ArenaSize::default();
        let walls: Vec<_> = crate::arena_walls(size.width, size.height)
            .into_iter()
            .map(|w| [Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])])
            .collect();
        let spawn = find_safe_spawn(&R, size, &walls, &[Vec2::ZERO], 17).unwrap();
        assert_eq!(
            Some(spawn),
            find_safe_spawn(&R, size, &walls, &[Vec2::ZERO], 17)
        );
        assert!(spawn_is_safe(&R, spawn, size, &walls, &[Vec2::ZERO]));
        assert_eq!(
            find_safe_spawn(
                &R,
                ArenaSize {
                    width: 150.0,
                    height: 150.0
                },
                &[],
                &[],
                1
            ),
            None
        );
        let blocked: Vec<_> = (-1200..=1200)
            .step_by(40)
            .map(|x| [Vec2::new(x as f32, -1200.0), Vec2::new(x as f32, 1200.0)])
            .collect();
        assert_eq!(find_safe_spawn(&R, size, &blocked, &[], 1), None);
    }

    #[test]
    fn a_field_keeps_clear_of_living_riders_and_of_what_it_placed() {
        let mut world = World::new();
        world.spawn((
            Arena,
            ArenaSize::default(),
            WallSegments(crate::arena_walls(2000.0, 2000.0)),
        ));
        let alive = world
            .spawn((
                crate::Player,
                Life::living(None),
                Pose::new(DVec2::ZERO, Vec2::X),
                Trail::new(DVec2::ZERO),
            ))
            .id();
        world.spawn((
            crate::Player,
            Life::unplaced(None),
            Pose::new(DVec2::new(500.0, 0.0), Vec2::X),
            Trail(vec![DVec2::new(500.0, -300.0), DVec2::new(500.0, 0.0)]),
        ));
        let mut field = SpawnField::with_living(&mut world).unwrap();
        assert_eq!(field.heads, [Vec2::ZERO]);
        let first = field.place(3).unwrap();
        let second = field.place(3).unwrap();
        assert_ne!(first, second);
        assert_eq!(field.heads.len(), 3);
        world.entity_mut(alive).insert(placed(&first));
        assert!(world.get::<Life>(alive).unwrap().alive);
        // Walls only: living riders do not count.
        assert!(SpawnField::walls(&mut world).unwrap().heads.is_empty());
    }

    /// A clearance of zero or below must not make the fallback grid endless.
    #[test]
    fn a_zero_clearance_still_ends() {
        let size = ArenaSize::default();
        for clearance in [0.0, -5.0, f32::NAN] {
            let rules = SpawnRules {
                clearance,
                ..SpawnRules::DEFAULT
            };
            // Nothing is safe with a forward corridor this long, so the whole
            // fallback grid runs; the point is that it ends.
            let rules = SpawnRules {
                forward: 1.0e9,
                ..rules
            };
            let _ = find_safe_spawn(&rules, size, &[], &[], 1);
        }
    }

    #[test]
    fn rules_follow_the_room_params() {
        let params = SimParams {
            base_rubber: 50.0,
            base_speed: 100.0,
            spawn_forward_secs: 2.0,
            spawn_clearance: 10.0,
            spawn_wall_margin: 20.0,
            ..SimParams::DEFAULT
        };
        let rules = SpawnRules::from_sim(&params);
        assert_eq!(
            rules,
            SpawnRules {
                clearance: 10.0,
                forward: 200.0,
                wall_margin: 20.0,
                rubber: 50.0
            }
        );
        assert_eq!(
            SpawnRules::from_sim(&SimParams::DEFAULT),
            SpawnRules::DEFAULT
        );
    }
}
