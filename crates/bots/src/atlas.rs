//! The tick atlas: what every bot of one tick reads, built once in `drive`
//! before any look. Read-only, so looks may run in parallel.
//!
//! - A **segment index**: the cardinal segments (walls and trail legs) in
//!   per-row and per-column buckets, plus an always-scan list for anything else
//!   (the any-shape escape hatch). A ray along an axis reads one bucket and the
//!   list, and calls the unchanged `shared::physics::nearest` on them. That is
//!   exact: `nearest` is a `min` over what a ray touches, so the order of the
//!   slice does not matter, and a bucket holds every segment the ray could touch.
//! - **Per-rider facts** that are the same for every bot that looks.
//! - The room grid (`Space`), followed from tick to tick through the runner's
//!   [`Memory`]: a tick lays only what the heads rode since.
//!
//! The sim keeps its linear scan: its front ray feeds death attribution.

use std::sync::Arc;

use glam::{DVec2, Vec2};
use shared::ArenaSize;
use shared::physics::{Segment, nearest};

use crate::space::{Grid, GridNote, Rooms, Space};
use crate::strategy::Map;
use crate::world::WorldSnapshot;

/// Bucket side in world units.
const BUCKET: f32 = 32.0;
/// Slack in world units around a segment's extent when it is bucketed, against
/// the rounding of the bucket arithmetic (contact tests themselves are exact).
const MARGIN: f32 = 1.0;
/// Segments shorter than this go to the always-scan list. A relic of contact
/// tests with a tolerance, which a leg this short could defeat: tests are
/// exact now (`ray_hit`) and a short leg would be found in its buckets like
/// any other, so this only sends a few hair-length legs (and points) through
/// the scan, with the same results.
const MIN_LEG: f32 = 1.0;
/// How far from a unit vector a ray direction may be to use the index.
const UNIT_SLACK: f32 = 0.01;

/// What is the same for every look of the tick, per rider.
#[derive(Clone, Copy, Debug)]
pub struct RiderFacts {
    /// How far the rider rides straight on before an obstacle (infinite when a
    /// dead rider, or nothing in the way).
    pub clear: f32,
    /// The larger of its current and its target speed multiplier: its speed band.
    pub speed: f32,
    /// Its newest trail corner, if it has turned.
    pub corner: Option<DVec2>,
}

/// One axis' buckets: segments by the range of the coordinate along which the
/// bucket's line runs, in CSR form.
#[derive(Clone, Debug, Default)]
struct Family {
    /// `start[b]..start[b + 1]` are the items of bucket `b`.
    start: Vec<u32>,
    items: Vec<Segment>,
}

/// Where the buckets lie: the grid's extent in bucket sides, per axis.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    origin: Vec2,
    /// Buckets per axis (the arena, plus one for what lies on its edge).
    n: [usize; 2],
}

impl Bounds {
    fn of(grid: &Grid) -> Self {
        let count = |cells: usize| (cells as f32 * grid.cell / BUCKET) as usize + 1;
        Self {
            origin: grid.origin,
            n: [count(grid.nx), count(grid.ny)],
        }
    }

    /// The bucket along axis `k` holding the coordinate `v`.
    fn of_coordinate(&self, k: usize, v: f64) -> usize {
        let v = v as f32;
        (((v - self.origin[k]) / BUCKET).max(0.0) as usize).min(self.n[k] - 1)
    }

    /// The buckets a segment is registered in along coordinate `k`.
    fn span(&self, s: &Segment, k: usize) -> (usize, usize) {
        let (lo, hi) = (s.a[k].min(s.b[k]), s.a[k].max(s.b[k]));
        (
            self.of_coordinate(k, lo - f64::from(MARGIN)),
            self.of_coordinate(k, hi + f64::from(MARGIN)),
        )
    }
}

impl Family {
    fn build(segments: &[Segment], k: usize, bounds: &Bounds) -> Self {
        let count = bounds.n[k];
        let mut start = vec![0u32; count + 1];
        for s in segments {
            let (lo, hi) = bounds.span(s, k);
            for b in lo..=hi {
                start[b + 1] += 1;
            }
        }
        for b in 0..count {
            start[b + 1] += start[b];
        }
        let mut cursor = start.clone();
        let mut items = vec![segments[0]; start[count] as usize];
        for s in segments {
            let (lo, hi) = bounds.span(s, k);
            for b in lo..=hi {
                items[cursor[b] as usize] = *s;
                cursor[b] += 1;
            }
        }
        Self { start, items }
    }

    fn bucket(&self, b: usize) -> &[Segment] {
        &self.items[self.start[b] as usize..self.start[b + 1] as usize]
    }
}

/// The segment index.
#[derive(Clone, Debug)]
struct Index {
    bounds: Bounds,
    /// By coordinate: `[x, y]`. A ray along X reads the bucket of its `y`.
    family: [Family; 2],
    /// Everything that is not a cardinal segment of some length.
    always: Vec<Segment>,
}

fn cardinal(s: &Segment) -> bool {
    (s.a.x == s.b.x || s.a.y == s.b.y) && s.a.distance(s.b) >= f64::from(MIN_LEG)
}

impl Index {
    fn build(obstacles: &[Segment], grid: &Grid) -> Self {
        let bounds = Bounds::of(grid);
        let (lined, always): (Vec<Segment>, Vec<Segment>) =
            obstacles.iter().copied().partition(cardinal);
        if lined.is_empty() {
            return Self {
                bounds,
                family: [Family::default(), Family::default()],
                always,
            };
        }
        Self {
            bounds,
            family: [
                Family::build(&lined, 0, &bounds),
                Family::build(&lined, 1, &bounds),
            ],
            always,
        }
    }

    /// The coordinate a ray along `dir` is bucketed by, if it runs along an axis
    /// at about unit length; any other ray scans every segment.
    fn lane(dir: Vec2) -> Option<usize> {
        let unit = |v: f32| (v.abs() - 1.0).abs() < UNIT_SLACK;
        if dir.y == 0.0 && unit(dir.x) {
            Some(1)
        } else if dir.x == 0.0 && unit(dir.y) {
            Some(0)
        } else {
            None
        }
    }

    fn bucket(&self, k: usize, v: f64) -> &[Segment] {
        let family = &self.family[k];
        if family.start.is_empty() {
            &[]
        } else {
            family.bucket(self.bounds.of_coordinate(k, v))
        }
    }
}

/// Everything the bots of one tick read.
#[derive(Clone, Debug)]
pub struct Atlas {
    pub world: WorldSnapshot,
    space: Space,
    index: Index,
    facts: Vec<RiderFacts>,
    /// The strategic map of the room, when the runner built one (`drive`).
    strategy: Option<Arc<Map>>,
}

/// What the atlas keeps from one tick to the next: the room grid's trails, so
/// a tick lays only what the heads rode since, and the grid of the arena the
/// trails lie on. Owned by the runner (one per room) and handed to `drive`; a
/// fresh one gives the same grid up to the rounding of the odometers
/// (`space::Rooms`), so it is a saving, not a source of decisions. When the
/// arena's size changes the grid is made again and the trails laid anew.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    rooms: Rooms,
    grid: Grid,
    /// The bits of the arena size `grid` was made for.
    arena: Option<[u32; 2]>,
    note: Option<GridNote>,
}

impl Memory {
    /// The grid of an arena of `size`, made again only when the size changes.
    fn grid_for(&mut self, size: ArenaSize) -> Grid {
        let key = [size.width.to_bits(), size.height.to_bits()];
        if self.arena != Some(key) {
            (self.grid, self.note) = Grid::for_arena(size);
            self.arena = Some(key);
        }
        self.grid
    }

    /// What is worth telling about the grid just made (`GridNote`), once. The
    /// bots do not log: the runner does.
    pub fn take_note(&mut self) -> Option<GridNote> {
        self.note.take()
    }
}

impl Atlas {
    /// Build the atlas of `world` from nothing: obstacles, index, facts, room
    /// grid.
    pub fn new(world: WorldSnapshot) -> Self {
        Self::remember(world, &mut Memory::default())
    }

    /// Build the atlas of `world`, the room grid from what `memory` kept of
    /// earlier ticks (and kept for the next).
    pub fn remember(world: WorldSnapshot, memory: &mut Memory) -> Self {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Atlas);
        let grid = memory.grid_for(world.arena);
        let index = {
            let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Index);
            Index::build(world.obstacles(), &grid)
        };
        let mut atlas = Self {
            space: Self::space_of(&world, &grid, &mut memory.rooms),
            index,
            facts: Vec::new(),
            strategy: None,
            world,
        };
        if atlas.world.zones.iter().any(|zone| zone.role.lethal_edge) {
            let zones = &atlas.world.zones;
            atlas.space.set_dies(|p| crate::zones::dies_at(zones, p));
        }
        atlas.facts = atlas
            .world
            .riders
            .iter()
            .enumerate()
            .map(|(i, r)| RiderFacts {
                clear: if r.alive {
                    let speed = r.speed_mult.max(r.target_speed_mult);
                    let pace = atlas.world.physics.base_step * speed;
                    atlas
                        .nearest(Some(i as u64), r.pos, r.dir, false)
                        .min(atlas.edge(r.pos, r.dir, 0.0, pace, 0.0))
                } else {
                    f32::INFINITY
                },
                speed: r.speed_mult.max(r.target_speed_mult),
                corner: r.trail.0.last().copied(),
            })
            .collect();
        atlas
    }

    /// [`crate::zones::ZoneBrief::exit`] over the zones: how far to the
    /// nearest lethal edge. Infinite in a room without one.
    pub fn edge(&self, origin: DVec2, dir: Vec2, delay: f32, pace: f32, margin: f32) -> f32 {
        self.world
            .zones
            .iter()
            .map(|zone| zone.exit(origin, dir, delay, pace, margin))
            .fold(f32::INFINITY, f32::min)
    }

    /// Whether a lethal edge binds a rider at `pos`.
    pub fn fenced(&self, pos: DVec2) -> bool {
        self.world
            .zones
            .iter()
            .any(|zone| zone.role.lethal_edge && zone.shape.contains(pos))
    }

    /// The room grid: every wall and every live trail.
    fn space_of(world: &WorldSnapshot, grid: &Grid, rooms: &mut Rooms) -> Space {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Room);
        rooms.update(
            grid,
            world.tick,
            &world.physics,
            &world.walls,
            world
                .riders
                .iter()
                .map(|r| (r.id, r.alive, &r.trail, r.pos)),
        )
    }

    pub fn space(&self) -> &Space {
        &self.space
    }

    /// The strategic map, if the room has one.
    pub fn strategy(&self) -> Option<&Map> {
        self.strategy.as_deref()
    }

    pub(crate) fn set_strategy(&mut self, map: Arc<Map>) {
        self.strategy = Some(map);
    }

    /// The riders alive as the map sees them, with the pace of each.
    pub(crate) fn sources(&self, min_cruise: f32) -> Vec<crate::strategy::Source> {
        self.world
            .riders
            .iter()
            .filter(|r| r.alive)
            .map(|r| crate::strategy::Source {
                id: r.id,
                team: r.team,
                pos: r.pos_f32(),
                cost: crate::planner::cell_cost(
                    self.world.physics.base_step,
                    self.space.grid().coarse_side(),
                    r.speed_mult.max(r.target_speed_mult),
                    min_cruise,
                ),
            })
            .collect()
    }

    /// Every obstacle, in the form `shared::physics` expects.
    pub fn obstacles(&self) -> &[Segment] {
        self.world.obstacles()
    }

    /// The facts of the rider at snapshot index `i`.
    pub fn facts(&self, i: usize) -> &RiderFacts {
        &self.facts[i]
    }

    /// Every obstacle a ray from `origin` along `dir` may touch, as two slices
    /// (the bucket and the always-scan list; the whole set when the ray does not
    /// run along an axis).
    pub fn gather(&self, origin: DVec2, dir: Vec2) -> (&[Segment], &[Segment]) {
        match Index::lane(dir) {
            Some(k) => (self.index.bucket(k, origin[k]), &self.index.always),
            None => (self.world.obstacles(), &[]),
        }
    }

    /// `shared::physics::nearest` over the gathered obstacles, with `extra`
    /// segments (a line the rider would lay) counted as obstacles too. The ray
    /// starts at sim precision (a head pinned a hair from a trail); the
    /// distance comes back at planning precision.
    pub fn nearest_with(
        &self,
        extra: &[Segment],
        owner: Option<u64>,
        origin: DVec2,
        dir: Vec2,
        side: bool,
    ) -> f32 {
        let (bucket, always) = self.gather(origin, dir);
        let tick = &self.world.physics;
        nearest(tick, bucket, owner, origin, dir, side)
            .min(nearest(tick, always, owner, origin, dir, side))
            .min(nearest(tick, extra, owner, origin, dir, side)) as f32
    }

    /// `shared::physics::nearest` over the gathered obstacles.
    pub fn nearest(&self, owner: Option<u64>, origin: DVec2, dir: Vec2, side: bool) -> f32 {
        self.nearest_with(&[], owner, origin, dir, side)
    }

    /// Push into `out` every obstacle for which `keep` holds whose extent
    /// touches the box `lo..=hi`, each once.
    pub fn gather_box(
        &self,
        lo: DVec2,
        hi: DVec2,
        keep: impl Fn(&Segment) -> bool,
        out: &mut Vec<Segment>,
    ) {
        let touches =
            |s: &Segment| s.a.min(s.b).cmple(hi).all() && s.a.max(s.b).cmpge(lo).all() && keep(s);
        // Walk the axis along which the box is the shorter.
        let k = usize::from(hi.y - lo.y <= hi.x - lo.x);
        let bounds = &self.index.bounds;
        let (first, last) = (
            bounds.of_coordinate(k, lo[k]),
            bounds.of_coordinate(k, hi[k]),
        );
        if !self.index.family[k].start.is_empty() {
            for b in first..=last {
                for s in self.index.family[k].bucket(b) {
                    // A segment sits in several buckets: take it in the first
                    // one of them the walk reaches.
                    if bounds.span(s, k).0.max(first) == b && touches(s) {
                        out.push(*s);
                    }
                }
            }
        }
        out.extend(self.index.always.iter().filter(|s| touches(s)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::RiderSnapshot;
    use shared::{ARENA_HEIGHT, ARENA_WIDTH, Trail, arena_walls};
    use std::sync::Arc;

    fn rider(pos: Vec2, dir: Vec2, trail: Vec<Vec2>) -> RiderSnapshot {
        RiderSnapshot {
            id: 1,
            team: None,
            pos: pos.as_dvec2(),
            dir,
            trail: Trail(trail.iter().map(|p| p.as_dvec2()).collect()),
            alive: true,
            rubber: shared::BASE_RUBBER,
            speed_mult: 1.0,
            target_speed_mult: 1.0,
            cooldown: 0,
            interval: shared::TurnInterval::default().0,
        }
    }

    /// A busy world: every ray from a grid of origins, in every direction and
    /// both modes, equals the linear scan, bit for bit.
    #[test]
    fn gathered_rays_equal_the_linear_scan() {
        let mut walls = arena_walls(ARENA_WIDTH, ARENA_HEIGHT);
        // Something off the axes, and a degenerate segment: the always list.
        walls.push([-300.0, -300.0, -100.0, -250.0]);
        walls.push([50.0, 50.0, 50.0, 50.0]);
        let riders = vec![
            rider(
                Vec2::new(200.0, 100.0),
                Vec2::X,
                vec![
                    Vec2::new(-400.0, 100.0),
                    Vec2::new(-400.0, 700.0),
                    Vec2::new(0.0, 700.0),
                    Vec2::new(0.0, 100.0),
                ],
            ),
            rider(
                Vec2::new(-700.0, -600.0),
                Vec2::Y,
                vec![Vec2::new(-700.0, -900.0), Vec2::new(300.0, -900.0)],
            ),
            rider(
                Vec2::new(10.0, 10.0),
                Vec2::NEG_Y,
                vec![Vec2::new(10.0, 400.0)],
            ),
        ];
        let atlas = Atlas::new(WorldSnapshot::new(Arc::new(walls), riders, 0));
        let dirs = [
            Vec2::X,
            Vec2::NEG_X,
            Vec2::Y,
            Vec2::NEG_Y,
            // Cardinal but far from unit: not a lane, so it scans everything.
            Vec2::new(0.0, 0.5),
        ];
        for owner in [None, Some(0), Some(2)] {
            for side in [false, true] {
                for x in (-1000..=1000).step_by(100) {
                    for y in (-1000..=1000).step_by(100) {
                        // On a grid line, off it, and right on a segment.
                        for (dx, dy) in [(0.0, 0.0), (0.4, 0.7), (-400.0 - x as f32, 0.0)] {
                            let origin = Vec2::new(x as f32 + dx, y as f32 + dy);
                            for dir in dirs {
                                let want = nearest(
                                    &atlas.world.physics,
                                    atlas.obstacles(),
                                    owner,
                                    origin.as_dvec2(),
                                    dir,
                                    side,
                                ) as f32;
                                let got = atlas.nearest(owner, origin.as_dvec2(), dir, side);
                                assert_eq!(want.to_bits(), got.to_bits(), "{origin} {dir}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_box_gathers_what_touches_it_once() {
        let walls = arena_walls(ARENA_WIDTH, ARENA_HEIGHT);
        let riders = vec![rider(
            Vec2::new(200.0, 100.0),
            Vec2::X,
            vec![
                Vec2::new(-400.0, 100.0),
                Vec2::new(-400.0, 700.0),
                Vec2::new(0.0, 700.0),
            ],
        )];
        let atlas = Atlas::new(WorldSnapshot::new(Arc::new(walls), riders, 0));
        for (lo, hi) in [
            (Vec2::new(-500.0, 0.0), Vec2::new(100.0, 800.0)),
            (Vec2::new(-450.0, 300.0), Vec2::new(-350.0, 320.0)),
            (Vec2::new(900.0, 900.0), Vec2::new(1200.0, 1200.0)),
        ] {
            let (lo, hi) = (lo.as_dvec2(), hi.as_dvec2());
            let mut got = Vec::new();
            atlas.gather_box(lo, hi, |_| true, &mut got);
            let want = atlas
                .obstacles()
                .iter()
                .filter(|s| s.a.min(s.b).cmple(hi).all() && s.a.max(s.b).cmpge(lo).all())
                .count();
            assert_eq!(got.len(), want, "{lo} {hi}");
        }
    }
}
