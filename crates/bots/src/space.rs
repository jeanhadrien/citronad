//! Room to ride: a fine occupancy grid and a capped flood fill over it.
//!
//! Cells are about three ticks of riding wide, so the corridors this game
//! produces (a few lanes of trail apart) are visible. Each cell remembers when
//! it stops being blocked: arena walls never, a trail when its tail has passed
//! (a trail is capped at `trail_max_length`, so the tail retreats as fast as
//! the head advances). The flood is timed the same way: a rider reaching a cell
//! after the tail left it may use it, which is what makes a pocket closed by
//! one's own trail open again.

use glam::Vec2;
use shared::{ARENA_WIDTH, TickParams};

/// Cell side in world units.
pub const CELL: f32 = 20.0;
/// Cells per axis. The arena is square (bots assume it).
pub const N: usize = (ARENA_WIDTH / CELL) as usize;
const CELLS: usize = N * N;
/// A cell that never frees up.
const FOREVER: u16 = u16::MAX;

/// Blocked cells and the tick (from now) each one frees up.
#[derive(Clone, Debug)]
pub struct Space {
    free_at: Vec<u16>,
    /// The same grid at `COARSE` times the cell size, a cell freeing up when
    /// the last of its fine cells does: the board of the territory race.
    coarse: Vec<u16>,
    /// Ticks to cross one cell at base speed (`CELL / base_step`).
    cell_ticks: f32,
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

/// Most samples one segment is given: past the grid's diagonal in half cells,
/// a longer segment is outside the grid anyway.
const SAMPLES_MAX: usize = 4 * N;

/// Cells the segment `a..b` passes through, sampled twice per cell. A segment
/// with a non-finite end passes through none (a guard: an infinite length
/// would be an endless loop).
fn cells_along(a: Vec2, b: Vec2) -> impl Iterator<Item = (usize, f32)> {
    let finite = a.is_finite() && b.is_finite();
    let length = if finite { a.distance(b) } else { 0.0 };
    let samples = ((length / (CELL * 0.5)).ceil() as usize).clamp(1, SAMPLES_MAX);
    let samples = if finite { samples } else { 0 };
    // `samples` 0 (non-finite): an empty range.
    (0..=samples).filter(move |_| finite).map(move |i| {
        let t = i as f32 / samples.max(1) as f32;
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

/// Interim until the grid follows the arena: an arena smaller than the fixed
/// grid leaves cells outside its walls, which are not room to ride. The
/// outermost walls' bounding box is the arena (scene walls lie inside it), so
/// every cell whose middle is outside it never frees up. A no-op at the
/// default size, whose box is the whole grid, and without walls.
fn mark_outside(grid: &mut [u16], walls: &[[f32; 4]]) {
    let corners = walls
        .iter()
        .flat_map(|w| [Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])])
        .filter(|p| p.is_finite());
    let (lo, hi) = corners.fold((Vec2::MAX, Vec2::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));
    if lo.cmpgt(hi).any() {
        return;
    }
    for (index, cell) in grid.iter_mut().enumerate() {
        let (x, y) = (index % N, index / N);
        let middle =
            Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * CELL - Vec2::splat(ARENA_WIDTH * 0.5);
        if middle.cmplt(lo).any() || middle.cmpgt(hi).any() {
            *cell = FOREVER;
        }
    }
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
        mark_outside(&mut grid, walls);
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

/// Slack (units) between a trail's length and the length its ring expects:
/// beyond it the trail is not the one the ring followed (a new life).
const LENGTH_SLACK: f64 = 0.5;

/// Distance (units) off an axis that a trail leg may be and still be ridden
/// along it: the tail is interpolated between two corners.
const AXIS_NOISE: f32 = 1e-2;

/// Most ticks between two updates for which a ring is followed rather than
/// laid again. Within it no rider rides a trail's length, so its old head is
/// still under its trail and lies on no newer leg: the leg it is found on is
/// the one it rode on. Half that length at the speed cap, against a speed
/// above the cap.
fn max_follow_gap(tick: &TickParams) -> u32 {
    (tick.trail_max_length / (tick.base_step * tick.max_speed_mult * 2.0)) as u32
}

/// The cells one trail occupies, followed from tick to tick: each cell it
/// passes through (in order, oldest first) and the odometer reading at which
/// the trail leaves it, the head's for the cell the head is in. A cell frees
/// up once the tail passes that reading: the tail is `trail_max_length` behind
/// the head, and a trail shorter than that does not shrink until it is full.
#[derive(Clone, Debug, Default)]
struct Ring {
    id: u64,
    visits: std::collections::VecDeque<(u32, f64)>,
    /// The head when last followed, and the odometer there.
    head: Vec2,
    odo: f64,
    /// The trail's length then.
    length: f64,
}

/// Index along axis `k` of the cell coordinate `v`.
fn line_of(v: f32) -> usize {
    (((v + ARENA_WIDTH * 0.5) / CELL).max(0.0) as usize).min(N - 1)
}

/// Whether `p` lies on the axis-aligned leg `a..b`.
fn on_leg(p: Vec2, a: Vec2, b: Vec2) -> bool {
    let between = |v: f32, x: f32, y: f32| x.min(y) <= v && v <= x.max(y);
    (a.x == b.x && p.x == a.x && between(p.y, a.y, b.y))
        || (a.y == b.y && p.y == a.y && between(p.x, a.x, b.x))
}

impl Ring {
    fn new(id: u64, points: &[Vec2]) -> Self {
        let mut ring = Self {
            id,
            ..Self::default()
        };
        ring.lay(points);
        ring
    }

    /// Lay a whole trail anew, tail first (odometer 0 at the tail).
    fn lay(&mut self, points: &[Vec2]) {
        self.visits.clear();
        let Some(&tail) = points.first() else {
            return;
        };
        self.head = tail;
        self.odo = 0.0;
        self.touch(cell_index(tail), 0.0);
        for &to in &points[1..] {
            self.ride(to);
        }
        self.length = self.odo;
    }

    /// Follow the trail to `points` (tail first) from where it was last seen:
    /// the path from the old head through the corners since to the new head.
    /// `false` when it does not continue this ring.
    fn follow(&mut self, points: &[Vec2], cap: f32) -> bool {
        let Some(at) = (0..points.len().saturating_sub(1))
            .rev()
            .find(|&j| on_leg(self.head, points[j], points[j + 1]))
        else {
            return false;
        };
        let mut ridden = 0.0f64;
        let mut from = self.head;
        for &to in &points[at + 1..] {
            ridden += f64::from(from.distance(to));
            from = to;
        }
        let total: f64 = points
            .windows(2)
            .map(|p| f64::from(p[0].distance(p[1])))
            .sum();
        let expected = (self.length + ridden).min(f64::from(cap));
        if (total - expected).abs() > LENGTH_SLACK {
            return false;
        }
        for &to in &points[at + 1..] {
            self.ride(to);
        }
        self.length = total;
        let gone = f64::from(cap);
        while self
            .visits
            .front()
            .is_some_and(|&(_, leave)| leave + gone <= self.odo)
        {
            self.visits.pop_front();
        }
        true
    }

    /// Ride straight from the head to `to`, noting each cell left and entered.
    fn ride(&mut self, to: Vec2) {
        let from = self.head;
        let odo = self.odo;
        // The tail is a point between two corners, off the line by float
        // noise: still along the axis.
        let along = |a: f32, b: f32| (a - b).abs() <= AXIS_NOISE;
        if along(from.x, to.x) || along(from.y, to.y) {
            // Along an axis: the cells change at the grid lines crossed.
            let k = usize::from(along(from.x, to.x));
            // The row (or column) of `to`: a corner or the head, exact, where
            // `from` may be the interpolated tail.
            let fixed = line_of(to[1 - k]);
            let cell = |i: usize| if k == 0 { fixed * N + i } else { i * N + fixed };
            let (a, b) = (line_of(from[k]), line_of(to[k]));
            let edge = |i: usize| i as f32 * CELL - ARENA_WIDTH * 0.5;
            if b > a {
                for i in a..b {
                    let leave = odo + f64::from(edge(i + 1) - from[k]);
                    self.touch(cell(i), leave);
                    self.touch(cell(i + 1), leave);
                }
            } else {
                for i in (b + 1..=a).rev() {
                    let leave = odo + f64::from(from[k] - edge(i));
                    self.touch(cell(i), leave);
                    self.touch(cell(i - 1), leave);
                }
            }
        } else {
            // Not along an axis (never for a rider): sampled twice per cell.
            for (c, t) in cells_along(from, to) {
                self.touch(c, odo + f64::from(from.distance(to) * t));
            }
        }
        self.odo = odo + f64::from(from.distance(to));
        self.head = to;
        self.touch(cell_index(to), self.odo);
    }

    /// The trail is in `cell` up to odometer `leave`.
    fn touch(&mut self, cell: usize, leave: f64) {
        match self.visits.back_mut() {
            Some((last, at)) if *last as usize == cell => *at = at.max(leave),
            _ => self.visits.push_back((cell as u32, leave)),
        }
    }
}

/// The room grid kept from tick to tick: the walls' grid and one [`Ring`] per
/// living trail, so a tick only lays what the heads rode since. Owned by the
/// runner through `atlas::Memory`.
#[derive(Clone, Debug, Default)]
pub struct Rooms {
    walls: Vec<[f32; 4]>,
    base: Vec<u16>,
    rings: Vec<Ring>,
    points: Vec<Vec2>,
    /// The tick of the last update.
    tick: Option<u32>,
}

impl Rooms {
    /// Follow every living trail of `riders` (id, alive, trail, head) to
    /// `tick` and return the grid of this tick. After more than
    /// `max_follow_gap` ticks (or going back in time) every trail is laid anew.
    #[cfg_attr(feature = "profiling", inline(never))]
    pub fn update<'a>(
        &mut self,
        tick: u32,
        params: &TickParams,
        walls: &[[f32; 4]],
        riders: impl Iterator<Item = (u64, bool, &'a shared::Trail, Vec2)> + Clone,
    ) -> Space {
        if self.base.is_empty() || self.walls != walls {
            self.walls = walls.to_vec();
            self.base = walls_grid(walls);
        }
        if self
            .tick
            .is_none_or(|last| tick < last || tick - last > max_follow_gap(params))
        {
            self.rings.clear();
        }
        self.tick = Some(tick);
        self.rings.retain(|ring| {
            riders
                .clone()
                .any(|(id, alive, _, _)| alive && id == ring.id)
        });
        for (id, alive, trail, head) in riders {
            if !alive {
                continue;
            }
            trail.points_into(head, params.trail_max_length, &mut self.points);
            match self.rings.iter_mut().find(|ring| ring.id == id) {
                Some(ring) => {
                    if !ring.follow(&self.points, params.trail_max_length) {
                        ring.lay(&self.points);
                    }
                }
                None => self.rings.push(Ring::new(id, &self.points)),
            }
        }
        self.space(params)
    }

    /// The grid: walls, and each ring's cells by when the tail passes them.
    fn space(&self, params: &TickParams) -> Space {
        let mut free_at = self.base.clone();
        let gone = f64::from(params.trail_max_length);
        let most = f64::from(FOREVER - 1);
        for ring in &self.rings {
            for &(cell, leave) in &ring.visits {
                let frees = ((leave + gone - ring.odo) / f64::from(params.base_step))
                    .ceil()
                    .clamp(0.0, most) as u16;
                let at = &mut free_at[cell as usize];
                *at = (*at).max(frees);
            }
        }
        Space::from_fine(free_at, CELL / params.base_step)
    }
}

impl Space {
    /// Rasterize the arena `walls` and the live riders' trails. Each trail is
    /// the polyline of `Trail::points`, tail first. The same grid as
    /// [`Rooms::update`] gives for these trails.
    #[cfg_attr(feature = "profiling", inline(never))]
    pub fn build(params: &TickParams, walls: &[[f32; 4]], trails: &[Vec<Vec2>]) -> Self {
        let rooms = Rooms {
            walls: walls.to_vec(),
            base: walls_grid(walls),
            rings: trails
                .iter()
                .enumerate()
                .map(|(i, points)| Ring::new(i as u64, points))
                .collect(),
            points: Vec::new(),
            tick: None,
        };
        rooms.space(params)
    }

    /// The grid of the fine cells `free_at`, and its coarse grid.
    fn from_fine(free_at: Vec<u16>, cell_ticks: f32) -> Self {
        // A coarse cell is the max of its `COARSE` x `COARSE` fine cells.
        let mut coarse = Vec::with_capacity(M * M);
        for row in free_at.chunks_exact(N * COARSE) {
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
        Self {
            free_at,
            coarse,
            cell_ticks,
        }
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
    /// The foes' lines of one look (`Space::lay_foes`), laid once for all its
    /// floods: their cells, and the stamp `foe` marks them with.
    foe_stamp: u32,
    foe: Vec<u32>,
    foe_cells: Vec<u32>,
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
            foe_stamp: 0,
            foe: vec![0; CELLS],
            foe_cells: Vec::new(),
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
    /// Share of the rider's own laid path's cells that run along something
    /// closed other than a laid line (a wall, a trail), `0..=1`: riding tight
    /// leaves no gaps to waste.
    pub hug: f32,
}

/// Which foes' lines a flood lays besides the rider's own path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foes {
    /// None.
    Off,
    /// The lines of the last [`Space::lay_foes`].
    Laid,
}

impl Space {
    /// Lay the foes' lines of one look (blocked for good in every flood with
    /// [`Foes::Laid`]), once for all its floods.
    pub fn lay_foes(scratch: &mut Scratch, lines: impl Iterator<Item = (Vec2, Vec2)>) {
        scratch.foe_stamp += 1;
        let stamp = scratch.foe_stamp;
        scratch.foe_cells.clear();
        for (a, b) in lines {
            for (cell, _) in cells_along(a, b) {
                if scratch.foe[cell] != stamp {
                    scratch.foe[cell] = stamp;
                    scratch.foe_cells.push(cell as u32);
                }
            }
        }
    }

    /// Flood from the cell of `from`, reached `at` ticks from now, over cells
    /// that are free by the time the rider gets there. `laid` is the rider's
    /// own new trail and `foes` says whether the foes' lines are laid too (both
    /// blocked for good). Stops at `cap` cells. The start cell is always free:
    /// the head sits on its own trail.
    #[cfg_attr(feature = "profiling", inline(never))]
    pub fn measure(
        &self,
        scratch: &mut Scratch,
        laid: &[(Vec2, Vec2)],
        foes: Foes,
        from: Vec2,
        at: u32,
        cap: u32,
    ) -> Room {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Flood);
        let hug = {
            let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Lay);
            self.lay(scratch, laid, foes, at)
        };
        let stamp = scratch.stamp;

        // A laid cell is never entered: marking it seen says so in one test.
        for &cell in &scratch.path_cells {
            scratch.seen[cell as usize] = stamp;
        }
        if foes == Foes::Laid {
            for &cell in &scratch.foe_cells {
                scratch.seen[cell as usize] = stamp;
            }
        }
        let start = cell_index(from);
        scratch.seen[start] = stamp;
        scratch.queue.clear();
        scratch.queue.push(start as u32);
        let (mut area, mut head) = (1, 0);
        // The queue holds the cells of one distance after the other; a cell
        // one step further is reached `cell_ticks` later.
        let (mut level_end, mut depth) = (1, 0u16);
        let cell_ticks = self.cell_ticks;
        let mut arrive = at + cell_ticks as u32;
        'flood: while head < scratch.queue.len() && area < cap {
            if head == level_end {
                level_end = scratch.queue.len();
                depth += 1;
                arrive = at + ((f32::from(depth) + 1.0) * cell_ticks) as u32;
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
    fn lay(&self, scratch: &mut Scratch, laid: &[(Vec2, Vec2)], foes: Foes, at: u32) -> f32 {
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
        self.hug(scratch, foes, at)
    }

    /// Share of the rider's own laid cells with a closed side neighbour at
    /// `at`: a wall or a trail. Laid lines never count, its own (a straight
    /// line of two cells would hug everywhere) or the foes'.
    fn hug(&self, scratch: &Scratch, foes: Foes, at: u32) -> f32 {
        let cells = &scratch.path_cells;
        if cells.is_empty() {
            return 0.0;
        }
        let foe_stamp = (foes == Foes::Laid).then_some(scratch.foe_stamp);
        let hugging = cells
            .iter()
            .filter(|&&cell| {
                side_cells(cell as usize).any(|next| {
                    u32::from(self.free_at[next]) > at
                        && scratch.laid[next] != scratch.stamp
                        && Some(scratch.foe[next]) != foe_stamp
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

    const TICK: TickParams = TickParams::DEFAULT;

    /// A smaller arena than the fixed grid: what lies outside its walls is
    /// not room. At the default size the marking changes nothing.
    #[test]
    fn cells_outside_a_smaller_arena_never_free_up() {
        let small = walls_grid(&shared::arena_walls(800.0, 800.0));
        assert_eq!(small[cell_index(Vec2::new(900.0, 0.0))], FOREVER);
        assert_eq!(small[cell_index(Vec2::new(-500.0, 700.0))], FOREVER);
        assert_eq!(small[cell_index(Vec2::ZERO)], 0);
        assert_eq!(small[cell_index(Vec2::new(300.0, -300.0))], 0);
        let default = walls_grid(&shared::arena_walls(ARENA_WIDTH, ARENA_WIDTH));
        let mut plain = vec![0; CELLS];
        for w in shared::arena_walls(ARENA_WIDTH, ARENA_WIDTH) {
            for (cell, _) in cells_along(Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])) {
                plain[cell] = FOREVER;
            }
        }
        assert_eq!(default, plain);
    }

    #[test]
    fn a_segment_with_a_non_finite_end_covers_no_cell() {
        assert_eq!(
            cells_along(Vec2::ZERO, Vec2::new(f32::INFINITY, 0.0)).count(),
            0
        );
        assert_eq!(cells_along(Vec2::NAN, Vec2::ZERO).count(), 0);
        assert!(cells_along(Vec2::ZERO, Vec2::new(300.0, 0.0)).count() > 10);
    }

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
        let space = Space::build(&TICK, &walls([-100.0, -100.0, 100.0, 100.0]), &[]);
        let mut scratch = Scratch::default();
        let room = space.measure(&mut scratch, &[], Foes::Off, Vec2::ZERO, 0, 100_000);
        assert!((60..=100).contains(&room.area), "{}", room.area);
    }

    #[test]
    fn a_line_in_the_open_does_not_hug_itself_but_hugs_a_wall() {
        let space = Space::build(&TICK, &walls([-300.0, -300.0, 300.0, 300.0]), &[]);
        let mut scratch = Scratch::default();
        let open = [(Vec2::new(-100.0, 0.0), Vec2::new(100.0, 0.0))];
        let room = space.measure(&mut scratch, &open, Foes::Off, Vec2::new(0.0, 50.0), 0, 500);
        assert_eq!(room.hug, 0.0);
        let along = [(Vec2::new(-100.0, -270.0), Vec2::new(100.0, -270.0))];
        let room = space.measure(&mut scratch, &along, Foes::Off, Vec2::new(0.0, 0.0), 0, 500);
        assert!(room.hug > 0.8, "{}", room.hug);
    }

    #[test]
    fn the_laid_trail_splits_a_region() {
        let space = Space::build(&TICK, &walls([-100.0, -100.0, 100.0, 100.0]), &[]);
        let mut scratch = Scratch::default();
        let free = space.measure(
            &mut scratch,
            &[],
            Foes::Off,
            Vec2::new(-60.0, 0.0),
            0,
            100_000,
        );
        let wall = [(Vec2::new(0.0, -100.0), Vec2::new(0.0, 100.0))];
        let cut = space.measure(
            &mut scratch,
            &wall,
            Foes::Off,
            Vec2::new(-60.0, 0.0),
            0,
            100_000,
        );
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
        let space = Space::build(&TICK, &box_walls, &[trail]);
        let mut scratch = Scratch::default();
        let now = space.measure(
            &mut scratch,
            &[],
            Foes::Off,
            Vec2::new(-100.0, 0.0),
            0,
            100_000,
        );
        let later = space.measure(
            &mut scratch,
            &[],
            Foes::Off,
            Vec2::new(-100.0, 0.0),
            700,
            100_000,
        );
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
            let hug = self.lay(scratch, laid, Foes::Off, at);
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
                let arrive = at + ((f32::from(dist[cell]) + 1.0) * self.cell_ticks) as u32;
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
            let space = Space::build(&TICK, &arena, &trails);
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
                let queue = space.measure(&mut scratch, &laid, Foes::Off, from, at, cap);
                let waves = space.measure_reference(&mut scratch, &laid, from, at, cap);
                assert_eq!(queue, waves, "cap {cap} at {at} from {from}");
                assert!(queue.area <= cap.max(1));
                capped += usize::from(queue.area == cap);
            }
        }
        assert!(capped > 100, "{capped}");
    }

    #[test]
    fn foes_laid_once_close_the_same_room_as_foes_laid_with_the_path() {
        let mut scratch = Scratch::default();
        let mut rng = Lcg(11);
        for (space, laid, from, at) in worlds() {
            let foes: Vec<(Vec2, Vec2)> = (0..3)
                .map(|_| {
                    let p = polyline(&mut rng, 1, 400.0);
                    (p[0], p[1])
                })
                .collect();
            Space::lay_foes(&mut scratch, foes.iter().copied());
            let together: Vec<(Vec2, Vec2)> = laid.iter().chain(&foes).copied().collect();
            for cap in [7, 400, 100_000] {
                let once = space.measure(&mut scratch, &laid, Foes::Laid, from, at, cap);
                let with = space.measure(&mut scratch, &together, Foes::Off, from, at, cap);
                assert_eq!(once.area, with.area, "cap {cap} from {from}");
            }
        }
    }

    /// Riders through the real physics, turning now and then, some dying and
    /// coming back elsewhere, one riding laps of the same square (its new
    /// trail over where its old one was); the followed grid, updated at
    /// irregular ticks with long gaps now and then (a room where no bot looks),
    /// against a grid built from nothing at the same ticks.
    fn followed_grid_equals_fresh_grid(physics: TickParams) {
        use crate::plan::Action;
        use shared::physics::{RiderState, RiderStep, Segment, step_riders};
        use shared::{BASE_RUBBER, Trail, arena_walls};
        let walls = arena_walls(ARENA_WIDTH, ARENA_WIDTH);
        let mut rng = Lcg(5);
        let spawn = |rng: &mut Lcg, owner: u64| {
            let pos = Vec2::new(rng.next(1600.0) - 800.0, rng.next(1600.0) - 800.0).round();
            let dir = [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y][rng.next(4.0) as usize % 4];
            RiderStep {
                owner: Some(owner),
                state: RiderState {
                    position: pos,
                    direction: dir,
                    target_speed: 1.0,
                    rubber: BASE_RUBBER,
                    cooldown: 0,
                    interval: 1,
                },
                turn: Action::Hold.to_input(),
                trail: Trail::new(pos),
            }
        };
        // The lapper: counter-clockwise around a square of side 620, its
        // perimeter just longer than a trail.
        const LAP: f32 = 310.0;
        let lapper = |mut step: RiderStep| {
            step.state.position = Vec2::new(-LAP, -LAP);
            step.state.direction = Vec2::X;
            step.trail = Trail::new(Vec2::new(-LAP, -LAP));
            step
        };
        let mut riders: Vec<RiderStep> = (0..6).map(|i| spawn(&mut rng, i)).collect();
        riders[0] = lapper(spawn(&mut rng, 0));
        let mut rooms = Rooms::default();
        let (mut next, mut checks, mut lives) = (1u32, 0, 0);
        let (mut gaps, mut laps) = (0, 0);
        for tick in 0..12000u32 {
            for (i, rider) in riders.iter_mut().enumerate() {
                let roll = rng.next(1.0);
                if i == 0 {
                    let ahead = rider.state.position.dot(rider.state.direction);
                    rider.turn = if ahead >= LAP {
                        Action::Left
                    } else {
                        Action::Hold
                    }
                    .to_input();
                    continue;
                }
                rider.turn = match roll {
                    r if r < 0.02 => Action::Left,
                    r if r < 0.04 => Action::Right,
                    _ => Action::Hold,
                }
                .to_input();
            }
            let obstacles: Vec<Segment> = Segment::walls(&walls)
                .chain(riders.iter().flat_map(|r| {
                    Segment::trail_legs(
                        &r.trail.points(r.state.position, physics.trail_max_length),
                        r.owner.unwrap(),
                    )
                    .collect::<Vec<_>>()
                }))
                .collect();
            let outcomes = step_riders(&physics, &mut riders, &obstacles);
            for (i, outcome) in outcomes.iter().enumerate() {
                if outcome.died {
                    riders[i] = spawn(&mut rng, i as u64);
                    if i == 0 {
                        riders[0] = lapper(spawn(&mut rng, 0));
                    }
                    lives += 1;
                } else {
                    if i == 0 && outcome.direction != riders[0].state.direction {
                        laps += 1;
                    }
                    riders[i].state.position = outcome.position;
                    riders[i].state.direction = outcome.direction;
                    riders[i].state.target_speed = outcome.target_speed;
                    riders[i].state.rubber = outcome.rubber;
                }
            }
            if tick != next {
                continue;
            }
            let roll = rng.next(1.0);
            if roll < 0.005 {
                // Long enough for the lapper to come round again: its old
                // head lies on its new trail.
                next += 850 + rng.next(400.0) as u32;
                gaps += 1;
            } else if roll < 0.025 {
                next += 20 + rng.next(380.0) as u32;
                gaps += 1;
            } else {
                next += 1 + rng.next(5.0) as u32;
            }
            let followed = rooms.update(
                tick,
                &physics,
                &walls,
                riders
                    .iter()
                    .map(|r| (r.owner.unwrap(), true, &r.trail, r.state.position)),
            );
            let trails: Vec<Vec<Vec2>> = riders
                .iter()
                .map(|r| r.trail.points(r.state.position, physics.trail_max_length))
                .collect();
            let fresh = Space::build(&physics, &walls, &trails);
            for (cell, (&a, &b)) in followed.free_at.iter().zip(&fresh.free_at).enumerate() {
                assert!(a.abs_diff(b) <= 1, "tick {tick} cell {cell}: {a} vs {b}");
            }
            assert_eq!(followed.coarse.len(), fresh.coarse.len());
            checks += 1;
        }
        assert!(
            checks > 800 && lives > 3 && gaps > 10 && laps > 12,
            "{checks} checks, {lives} new lives, {gaps} gaps, {laps} corners"
        );
    }

    #[test]
    fn the_followed_grid_is_the_grid_built_from_nothing() {
        followed_grid_equals_fresh_grid(TICK);
    }

    /// The same at a shorter trail cap.
    #[test]
    fn the_followed_grid_is_the_grid_built_from_nothing_at_other_physics() {
        let physics = shared::SimParams {
            trail_max_length: 1200.0,
            ..shared::SimParams::DEFAULT
        };
        followed_grid_equals_fresh_grid(TickParams::from(&physics, shared::TICK_SECS));
    }

    #[test]
    fn the_cap_is_strict() {
        let space = Space::build(&TICK, &walls([-300.0, -300.0, 300.0, 300.0]), &[]);
        let mut scratch = Scratch::default();
        for cap in [2, 3, 50, 99] {
            let room = space.measure(&mut scratch, &[], Foes::Off, Vec2::ZERO, 0, cap);
            assert_eq!(room.area, cap);
        }
    }
}
