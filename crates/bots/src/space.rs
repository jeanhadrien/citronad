//! Room to ride: a fine occupancy grid and a capped flood fill over it.
//!
//! Cells are about three ticks of riding wide, so the corridors this game
//! produces (a few lanes of trail apart) are visible. Each cell remembers when
//! it stops being blocked: arena walls never, a trail when its tail has passed
//! (a trail is capped at `TRAIL_MAX_LENGTH`, so the tail retreats as fast as
//! the head advances). The flood is timed the same way: a rider reaching a cell
//! after the tail left it may use it, which is what makes a pocket closed by
//! one's own trail open again.

use glam::Vec2;
use shared::{ARENA_WIDTH, BASE_SPEED, TICK_SECS, TRAIL_MAX_LENGTH};

/// Cell side in world units.
pub const CELL: f32 = 20.0;
/// Cells per axis. The arena is square (bots assume it).
pub const N: usize = (ARENA_WIDTH / CELL) as usize;
const CELLS: usize = N * N;
/// Distance covered in one tick at base speed.
pub const STEP: f32 = BASE_SPEED * TICK_SECS;
/// Ticks to cross one cell at base speed.
const CELL_TICKS: f32 = CELL / STEP;
/// A cell that never frees up.
const FOREVER: u16 = u16::MAX;

/// Blocked cells and the tick (from now) each one frees up.
#[derive(Clone, Debug)]
pub struct Space {
    free_at: Vec<u16>,
    /// The same grid at `COARSE` times the cell size, a cell freeing up when
    /// the last of its fine cells does: the board of the territory race.
    coarse: Vec<u16>,
}

/// Fine cells per coarse cell side.
pub const COARSE: usize = 2;
/// Coarse cells per axis.
pub const M: usize = N / COARSE;
const _: () = assert!(N.is_multiple_of(COARSE));

fn cell_index(p: Vec2) -> usize {
    let local = (p + Vec2::splat(ARENA_WIDTH * 0.5)) / CELL;
    let x = (local.x.max(0.0) as usize).min(N - 1);
    let y = (local.y.max(0.0) as usize).min(N - 1);
    y * N + x
}

/// Cells the segment `a..b` passes through, sampled twice per cell.
fn cells_along(a: Vec2, b: Vec2) -> impl Iterator<Item = (usize, f32)> {
    let length = a.distance(b);
    let samples = ((length / (CELL * 0.5)).ceil() as usize).max(1);
    (0..=samples).map(move |i| {
        let t = i as f32 / samples as f32;
        (cell_index(a.lerp(b, t)), t)
    })
}

thread_local! {
    /// The last wall set rasterized on this thread and its grid. A memo only:
    /// a hit is the grid a rasterization of the same walls gives, so a build is
    /// the same with or without it. Walls change only between rounds.
    static WALLS: std::cell::RefCell<Option<(Vec<[f32; 4]>, Vec<u16>)>> =
        const { std::cell::RefCell::new(None) };
}

/// The grid with only `walls` blocked.
fn walls_grid(walls: &[[f32; 4]]) -> Vec<u16> {
    WALLS.with_borrow_mut(|memo| {
        if let Some((known, grid)) = memo
            && known.as_slice() == walls
        {
            return grid.clone();
        }
        let mut grid = vec![0; CELLS];
        for w in walls {
            let (a, b) = (Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3]));
            for (cell, _) in cells_along(a, b) {
                grid[cell] = FOREVER;
            }
        }
        *memo = Some((walls.to_vec(), grid.clone()));
        grid
    })
}

impl Space {
    /// Rasterize the arena `walls` and the live riders' trails. Each trail is
    /// the polyline of `Trail::points`, tail first.
    #[cfg_attr(feature = "profiling", inline(never))]
    pub fn build(walls: &[[f32; 4]], trails: &[Vec<Vec2>]) -> Self {
        let mut space = Self {
            free_at: walls_grid(walls),
            coarse: Vec::new(),
        };
        for points in trails {
            let total: f32 = points.windows(2).map(|p| p[0].distance(p[1])).sum();
            // A trail shorter than the cap does not shrink until it is full.
            let mut arc = (TRAIL_MAX_LENGTH - total).max(0.0);
            for pair in points.windows(2) {
                let length = pair[0].distance(pair[1]);
                for (cell, t) in cells_along(pair[0], pair[1]) {
                    let frees = ((arc + length * t) / STEP)
                        .ceil()
                        .min(f32::from(FOREVER - 1));
                    space.free_at[cell] = space.free_at[cell].max(frees as u16);
                    if space.free_at[cell] > 0 {}
                }
                arc += length;
            }
        }
        // A coarse cell is the max of its `COARSE` x `COARSE` fine cells.
        let fine = &space.free_at;
        let mut coarse = Vec::with_capacity(M * M);
        for row in fine.chunks_exact(N * COARSE) {
            let (top, rest) = row.split_at(N);
            for x in 0..M {
                let at = x * COARSE;
                let mut frees = 0;
                for line in [top, &rest[..N]] {
                    for &cell in &line[at..at + COARSE] {
                        frees = frees.max(cell);
                    }
                }
                coarse.push(frees);
            }
        }
        space.coarse = coarse;
        space
    }

    /// Per coarse cell, the tick it frees up (see `race`).
    pub fn coarse(&self) -> &[u16] {
        &self.coarse
    }
}

/// Reusable buffers for [`Space::measure`]; stamps avoid clearing them.
#[derive(Clone, Debug)]
pub struct Scratch {
    stamp: u32,
    seen: Vec<u32>,
    laid: Vec<u32>,
    queue: Vec<u32>,
    path_cells: Vec<u32>,
    pub race: crate::race::RaceScratch,
    /// Obstacles gathered for one query of the planner.
    pub gather: Vec<shared::physics::Segment>,
    /// A line the bot would lay, as obstacles.
    pub line: Vec<shared::physics::Segment>,
    /// Lines laid for a flood, reused between candidates.
    pub laid_legs: Vec<(Vec2, Vec2)>,
}

impl Default for Scratch {
    fn default() -> Self {
        Self {
            stamp: 0,
            seen: vec![0; CELLS],
            laid: vec![0; CELLS],
            queue: Vec::new(),
            path_cells: Vec::new(),
            race: crate::race::RaceScratch::default(),
            gather: Vec::new(),
            line: Vec::new(),
            laid_legs: Vec::new(),
        }
    }
}

/// Room found by a flood.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// Cells reached: at most `max(cap, 1)` (the start cell always counts).
    pub area: u32,
    /// Share of the laid path's cells that run along something closed other
    /// than the laid path itself (a wall, a trail), `0..=1`: riding tight
    /// leaves no gaps to waste.
    pub hug: f32,
}

impl Space {
    /// Flood from the cell of `from`, reached `at` ticks from now, over cells
    /// that are free by the time the rider gets there. `laid` is the rider's
    /// own new trail (blocked for good). Stops at `cap` cells. The start
    /// cell is always free: the head sits on its own trail.
    #[cfg_attr(feature = "profiling", inline(never))]
    pub fn measure(
        &self,
        scratch: &mut Scratch,
        laid: &[(Vec2, Vec2)],
        from: Vec2,
        at: u32,
        cap: u32,
    ) -> Room {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Flood);
        let hug = {
            let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Lay);
            self.lay(scratch, laid, at)
        };
        let stamp = scratch.stamp;

        // A laid cell is never entered: marking it seen says so in one test.
        for &cell in &scratch.path_cells {
            scratch.seen[cell as usize] = stamp;
        }
        let start = cell_index(from);
        scratch.seen[start] = stamp;
        scratch.queue.clear();
        scratch.queue.push(start as u32);
        let (mut area, mut head) = (1, 0);
        // The queue holds the cells of one distance after the other; a cell
        // one step further is reached `CELL_TICKS` later.
        let (mut level_end, mut depth) = (1, 0u16);
        let mut arrive = at + CELL_TICKS as u32;
        'flood: while head < scratch.queue.len() && area < cap {
            if head == level_end {
                level_end = scratch.queue.len();
                depth += 1;
                arrive = at + ((f32::from(depth) + 1.0) * CELL_TICKS) as u32;
            }
            let cell = scratch.queue[head] as usize;
            head += 1;
            // The in-bounds side cells, left, right, up, down.
            let (x, y) = (cell % N, cell / N);
            let sides = [
                (x > 0, cell.wrapping_sub(1)),
                (x + 1 < N, cell + 1),
                (y > 0, cell.wrapping_sub(N)),
                (y + 1 < N, cell + N),
            ];
            for (inside, next) in sides {
                if !inside || scratch.seen[next] == stamp || u32::from(self.free_at[next]) > arrive
                {
                    continue;
                }
                scratch.seen[next] = stamp;
                scratch.queue.push(next as u32);
                area += 1;
                // Strict: the count never passes the cap.
                if area >= cap {
                    break 'flood;
                }
            }
        }
        crate::kernel::count(crate::kernel::Kernel::Cells, u64::from(area));
        Room { area, hug }
    }

    /// Mark the cells of the laid path in `scratch` under a fresh stamp and
    /// return its `hug`.
    fn lay(&self, scratch: &mut Scratch, laid: &[(Vec2, Vec2)], at: u32) -> f32 {
        scratch.stamp += 1;
        let stamp = scratch.stamp;
        scratch.path_cells.clear();
        for &(a, b) in laid {
            for (cell, _) in cells_along(a, b) {
                if scratch.laid[cell] != stamp {
                    scratch.laid[cell] = stamp;
                    scratch.path_cells.push(cell as u32);
                }
            }
        }
        self.hug(scratch, at)
    }

    /// Share of the laid cells with a closed side neighbour at `at`: a wall or
    /// a trail. The laid path's own cells never count (a straight line of two
    /// cells would hug everywhere).
    fn hug(&self, scratch: &Scratch, at: u32) -> f32 {
        let cells = &scratch.path_cells;
        if cells.is_empty() {
            return 0.0;
        }
        let hugging = cells
            .iter()
            .filter(|&&cell| {
                side_cells(cell as usize).any(|next| {
                    u32::from(self.free_at[next]) > at && scratch.laid[next] != scratch.stamp
                })
            })
            .count();
        hugging as f32 / cells.len() as f32
    }
}

/// The in-bounds 4-neighbours of a cell.
fn side_cells(cell: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (cell % N, cell / N);
    [
        (x > 0).then(|| cell - 1),
        (x + 1 < N).then(|| cell + 1),
        (y > 0).then(|| cell - N),
        (y + 1 < N).then(|| cell + N),
    ]
    .into_iter()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walls(rect: [f32; 4]) -> Vec<[f32; 4]> {
        let [x0, y0, x1, y1] = rect;
        vec![
            [x0, y0, x1, y0],
            [x1, y0, x1, y1],
            [x1, y1, x0, y1],
            [x0, y1, x0, y0],
        ]
    }

    #[test]
    fn a_closed_box_holds_its_own_cells_and_nothing_more() {
        // A 200 x 200 box: 10 x 10 cells, minus the ring its walls occupy.
        let space = Space::build(&walls([-100.0, -100.0, 100.0, 100.0]), &[]);
        let mut scratch = Scratch::default();
        let room = space.measure(&mut scratch, &[], Vec2::ZERO, 0, 100_000);
        assert!((60..=100).contains(&room.area), "{}", room.area);
    }

    #[test]
    fn a_line_in_the_open_does_not_hug_itself_but_hugs_a_wall() {
        let space = Space::build(&walls([-300.0, -300.0, 300.0, 300.0]), &[]);
        let mut scratch = Scratch::default();
        let open = [(Vec2::new(-100.0, 0.0), Vec2::new(100.0, 0.0))];
        let room = space.measure(&mut scratch, &open, Vec2::new(0.0, 50.0), 0, 500);
        assert_eq!(room.hug, 0.0);
        let along = [(Vec2::new(-100.0, -270.0), Vec2::new(100.0, -270.0))];
        let room = space.measure(&mut scratch, &along, Vec2::new(0.0, 0.0), 0, 500);
        assert!(room.hug > 0.8, "{}", room.hug);
    }

    #[test]
    fn the_laid_trail_splits_a_region() {
        let space = Space::build(&walls([-100.0, -100.0, 100.0, 100.0]), &[]);
        let mut scratch = Scratch::default();
        let free = space.measure(&mut scratch, &[], Vec2::new(-60.0, 0.0), 0, 100_000);
        let wall = [(Vec2::new(0.0, -100.0), Vec2::new(0.0, 100.0))];
        let cut = space.measure(&mut scratch, &wall, Vec2::new(-60.0, 0.0), 0, 100_000);
        assert!(
            cut.area < free.area / 2 + 10,
            "{} vs {}",
            cut.area,
            free.area
        );
    }

    #[test]
    fn a_trail_blocks_until_its_tail_passes() {
        // A long straight trail walls off the left half of a box; its tail end
        // (the first point) frees up soonest, so a late arrival gets through
        // there while an immediate one does not.
        let box_walls = walls([-300.0, -300.0, 300.0, 300.0]);
        let trail = vec![Vec2::new(0.0, -290.0), Vec2::new(0.0, 290.0)];
        let space = Space::build(&box_walls, &[trail]);
        let mut scratch = Scratch::default();
        let now = space.measure(&mut scratch, &[], Vec2::new(-100.0, 0.0), 0, 100_000);
        let later = space.measure(&mut scratch, &[], Vec2::new(-100.0, 0.0), 700, 100_000);
        assert!(
            later.area > now.area * 3 / 2,
            "{} vs {}",
            later.area,
            now.area
        );
    }

    impl Space {
        /// The flood written the plain way: a distance per cell, a test of
        /// every neighbour for laid, free and seen.
        fn measure_reference(
            &self,
            scratch: &mut Scratch,
            laid: &[(Vec2, Vec2)],
            from: Vec2,
            at: u32,
            cap: u32,
        ) -> Room {
            let hug = self.lay(scratch, laid, at);
            let stamp = scratch.stamp;
            let mut dist = vec![0u16; CELLS];
            let mut seen = vec![false; CELLS];
            let start = cell_index(from);
            seen[start] = true;
            let mut queue = vec![start];
            let (mut area, mut head) = (1, 0);
            'flood: while head < queue.len() && area < cap {
                let cell = queue[head];
                head += 1;
                let arrive = at + ((f32::from(dist[cell]) + 1.0) * CELL_TICKS) as u32;
                for next in side_cells(cell) {
                    let open =
                        scratch.laid[next] != stamp && u32::from(self.free_at[next]) <= arrive;
                    if !open || seen[next] {
                        continue;
                    }
                    seen[next] = true;
                    dist[next] = dist[cell] + 1;
                    queue.push(next);
                    area += 1;
                    if area >= cap {
                        break 'flood;
                    }
                }
            }
            Room { area, hug }
        }
    }

    /// A pseudo-random world of walls, trails and a laid path.
    struct Lcg(u32);

    impl Lcg {
        fn next(&mut self, range: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 8) as f32 / (1u32 << 24) as f32 * range
        }
    }

    /// An axis-aligned polyline of `legs` legs from a random point.
    fn polyline(rng: &mut Lcg, legs: usize, reach: f32) -> Vec<Vec2> {
        let mut at = Vec2::new(rng.next(1800.0) - 900.0, rng.next(1800.0) - 900.0);
        let mut points = vec![at];
        for i in 0..legs {
            let length = rng.next(reach) + 20.0;
            let sign = if rng.next(1.0) < 0.5 { -1.0 } else { 1.0 };
            at += if i % 2 == 0 {
                Vec2::new(sign * length, 0.0)
            } else {
                Vec2::new(0.0, sign * length)
            };
            at = at.clamp(Vec2::splat(-990.0), Vec2::splat(990.0));
            points.push(at);
        }
        points
    }

    fn worlds() -> impl Iterator<Item = (Space, Vec<(Vec2, Vec2)>, Vec2, u32)> {
        let mut rng = Lcg(7);
        (0..300).map(move |round| {
            let arena = walls([-1000.0, -1000.0, 1000.0, 1000.0]);
            // Open rooms, crowded ones and corridors (many long parallel legs).
            let riders = [0, 2, 8, 24][round % 4];
            let trails: Vec<Vec<Vec2>> = (0..riders)
                .map(|_| {
                    let legs = 2 + (rng.next(10.0) as usize);
                    polyline(&mut rng, legs, 700.0)
                })
                .collect();
            let space = Space::build(&arena, &trails);
            let legs = 1 + (rng.next(3.0) as usize);
            let path = polyline(&mut rng, legs, 200.0);
            let laid: Vec<(Vec2, Vec2)> = path.windows(2).map(|p| (p[0], p[1])).collect();
            (space, laid, path[0], rng.next(300.0) as u32)
        })
    }

    #[test]
    fn the_flood_finds_the_room_of_the_plain_queue() {
        let mut scratch = Scratch::default();
        let mut capped = 0;
        for (space, laid, from, at) in worlds() {
            for cap in [0, 1, 7, 150, 400, 1500, 100_000] {
                let queue = space.measure(&mut scratch, &laid, from, at, cap);
                let waves = space.measure_reference(&mut scratch, &laid, from, at, cap);
                assert_eq!(queue, waves, "cap {cap} at {at} from {from}");
                assert!(queue.area <= cap.max(1));
                capped += usize::from(queue.area == cap);
            }
        }
        assert!(capped > 100, "{capped}");
    }

    #[test]
    fn the_cap_is_strict() {
        let space = Space::build(&walls([-300.0, -300.0, 300.0, 300.0]), &[]);
        let mut scratch = Scratch::default();
        for cap in [2, 3, 50, 99] {
            let room = space.measure(&mut scratch, &[], Vec2::ZERO, 0, cap);
            assert_eq!(room.area, cap);
        }
    }
}
