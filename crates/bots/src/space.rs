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
use shared::{ARENA_HEIGHT, ARENA_WIDTH, ArenaSize, TickParams};

use crate::zones::NEVER;

/// Cell side in world units.
pub const CELL: f32 = 20.0;
/// A cell that never frees up.
const FOREVER: u16 = u16::MAX;
/// Fine cells per coarse cell side.
pub const COARSE: usize = 2;
/// Most fine cells a grid holds. Past it the cell side grows until the grid
/// fits (about 750 MB for a room of 8 bots at `BYTES_PER_CELL`).
pub const GRID_CELLS_CEILING: usize = 1 << 24;
/// Bytes per fine cell a room of about 8 bots holds in one thread (walls grid
/// and memo, the room's `free_at`, the strategic map, and each bot's flood and
/// race tables): the peak working set of a one-thread lab run grew by 44-55 B
/// per fine cell from 6000 to 24000 units. The
/// estimate the runners tell the developer; nothing enforces it.
pub const BYTES_PER_CELL: u64 = 45;
/// Most cells a side of the grid has (keeps the arithmetic far from overflow).
const SIDE_MAX: usize = 1 << 30;
/// Fewest fine cells a grid has per axis: two coarse cells.
const MIN_SIDE: usize = 2 * COARSE;

/// The bots' grid over an arena: where the cells lie and how many.
///
/// `nx` x `ny` fine cells of side `cell`, from `origin` (the arena's corner:
/// minus half its size), both counts a multiple of [`COARSE`]. The coarse grid
/// is the same at `COARSE` times the side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub cell: f32,
    pub nx: usize,
    pub ny: usize,
    pub origin: Vec2,
    /// Multipliers that divide a cell index by `nx` and by `nx / COARSE`
    /// without a hardware divide (`Grid::xy`).
    row: u64,
    coarse_row: u64,
}

/// Something about a grid worth telling the runner (the bots do not log).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridNote {
    /// The arena size is not a number: the smallest grid stands in.
    NotFinite,
    /// The arena would need more than [`GRID_CELLS_CEILING`] cells: the cell
    /// side grew to `cell`, and the bots are coarser. `bytes` is the estimate
    /// of the memory one brain thread then holds.
    Coarsened { cell: f32, bytes: u64 },
}

impl Grid {
    /// The grid of the default 1500 x 1100 arena: 76 x 56 cells (each side
    /// rounded up to a multiple of `COARSE`, as `Grid::for_arena` does).
    pub const DEFAULT: Self = Self::new(
        CELL,
        ((ARENA_WIDTH / CELL).ceil() as usize).next_multiple_of(COARSE),
        ((ARENA_HEIGHT / CELL).ceil() as usize).next_multiple_of(COARSE),
        Vec2::new(-ARENA_WIDTH * 0.5, -ARENA_HEIGHT * 0.5),
    );

    /// A grid of `nx` x `ny` cells (each at least `2 * COARSE` and a multiple
    /// of `COARSE`).
    const fn new(cell: f32, nx: usize, ny: usize, origin: Vec2) -> Self {
        Self {
            cell,
            nx,
            ny,
            origin,
            row: u64::MAX / nx as u64 + 1,
            coarse_row: u64::MAX / (nx / COARSE) as u64 + 1,
        }
    }

    /// The grid of an arena of `size`, and a note when it is not the plain one:
    /// `ceil(side / CELL)` cells per axis rounded up to a multiple of `COARSE`
    /// (at least `MIN_SIDE`), centred on the origin. A side that is not finite
    /// gives the smallest grid; one too large for the ceiling grows the cell.
    pub fn for_arena(size: ArenaSize) -> (Self, Option<GridNote>) {
        if !(size.width.is_finite() && size.height.is_finite()) {
            let grid = Self::new(CELL, MIN_SIDE, MIN_SIDE, Vec2::ZERO);
            return (grid, Some(GridNote::NotFinite));
        }
        let (w, h) = (size.width.max(0.0), size.height.max(0.0));
        let origin = Vec2::new(-w * 0.5, -h * 0.5);
        let sides = |extent: f32, cell: f32| {
            let n = ((extent / cell).ceil() as usize).clamp(MIN_SIDE, SIDE_MAX);
            n.next_multiple_of(COARSE)
        };
        let mut cell = CELL;
        loop {
            let (nx, ny) = (sides(w, cell), sides(h, cell));
            if nx.checked_mul(ny).is_some_and(|n| n <= GRID_CELLS_CEILING) {
                let grid = Self::new(cell, nx, ny, origin);
                let note = (cell != CELL).then(|| GridNote::Coarsened {
                    cell,
                    bytes: grid.cells() as u64 * BYTES_PER_CELL,
                });
                return (grid, note);
            }
            cell *= 2.0;
        }
    }

    /// Fine cells.
    #[inline]
    pub fn cells(&self) -> usize {
        self.nx * self.ny
    }

    /// Coarse cells per row.
    #[inline]
    pub fn mx(&self) -> usize {
        self.nx / COARSE
    }

    /// Coarse cells per column.
    #[inline]
    pub fn my(&self) -> usize {
        self.ny / COARSE
    }

    /// Coarse cells.
    #[inline]
    pub fn coarse_cells(&self) -> usize {
        self.mx() * self.my()
    }

    /// Side of a coarse cell in world units.
    #[inline]
    pub fn coarse_side(&self) -> f32 {
        self.cell * COARSE as f32
    }

    /// Index along axis `k` (0 = x, 1 = y) of the fine cell holding the
    /// coordinate `v`, clamped into the grid.
    #[inline]
    pub fn line(&self, k: usize, v: f32) -> usize {
        let n = if k == 0 { self.nx } else { self.ny };
        (((v - self.origin[k]) / self.cell).max(0.0) as usize).min(n - 1)
    }

    /// The fine cell holding `p`.
    #[inline]
    pub fn cell_index(&self, p: Vec2) -> usize {
        self.line(1, p.y) * self.nx + self.line(0, p.x)
    }

    /// The coordinate of grid line `i` along axis `k`.
    #[inline]
    fn edge(&self, k: usize, i: usize) -> f32 {
        i as f32 * self.cell + self.origin[k]
    }

    /// The coarse cell holding `p`.
    #[inline]
    pub fn coarse_of(&self, p: Vec2) -> usize {
        let side = self.coarse_side();
        let x = (((p.x - self.origin.x) / side).max(0.0) as usize).min(self.mx() - 1);
        let y = (((p.y - self.origin.y) / side).max(0.0) as usize).min(self.my() - 1);
        y * self.mx() + x
    }

    /// The world position of the middle of a coarse cell.
    #[inline]
    pub fn coarse_pos(&self, cell: usize) -> Vec2 {
        let (x, y) = self.coarse_xy(cell);
        let (x, y) = (x as f32, y as f32);
        Vec2::new(x + 0.5, y + 0.5) * self.coarse_side() + self.origin
    }

    /// Column and row of a fine cell index (a multiply instead of a divide:
    /// `row` is `ceil(2^64 / nx)`, exact for every index below 2^32).
    #[inline]
    pub fn xy(&self, cell: usize) -> (usize, usize) {
        let y = ((cell as u128 * u128::from(self.row)) >> 64) as usize;
        (cell - y * self.nx, y)
    }

    /// Column and row of a coarse cell index.
    #[inline]
    pub fn coarse_xy(&self, cell: usize) -> (usize, usize) {
        let y = ((cell as u128 * u128::from(self.coarse_row)) >> 64) as usize;
        (cell - y * self.mx(), y)
    }

    /// The in-bounds 4-neighbours of a fine cell.
    #[inline]
    fn sides(&self, cell: usize) -> impl Iterator<Item = usize> + use<> {
        let (nx, ny) = (self.nx, self.ny);
        let (x, y) = self.xy(cell);
        [
            (x > 0).then(|| cell - 1),
            (x + 1 < nx).then(|| cell + 1),
            (y > 0).then(|| cell - nx),
            (y + 1 < ny).then(|| cell + nx),
        ]
        .into_iter()
        .flatten()
    }

    /// The in-bounds 4-neighbours of a coarse cell.
    #[inline]
    pub fn around(&self, cell: usize) -> impl Iterator<Item = usize> + use<> {
        let (mx, my) = (self.mx(), self.my());
        let (x, y) = self.coarse_xy(cell);
        [
            (x > 0).then(|| cell - 1),
            (x + 1 < mx).then(|| cell + 1),
            (y > 0).then(|| cell - mx),
            (y + 1 < my).then(|| cell + mx),
        ]
        .into_iter()
        .flatten()
    }

    /// Most samples one segment is given: past the grid's diagonal in half
    /// cells, a longer segment is outside the grid anyway.
    #[inline]
    fn samples_max(&self) -> usize {
        2 * (self.nx + self.ny)
    }
}

impl Default for Grid {
    fn default() -> Self {
        Self::DEFAULT
    }
}

const _: () =
    assert!(Grid::DEFAULT.nx.is_multiple_of(COARSE) && Grid::DEFAULT.ny.is_multiple_of(COARSE));

/// Blocked cells and the tick (from now) each one frees up.
#[derive(Clone, Debug)]
pub struct Space {
    grid: Grid,
    free_at: Vec<u16>,
    /// The same grid at `COARSE` times the cell size, a cell freeing up when
    /// the last of its fine cells does: the board of the territory race.
    coarse: Vec<u16>,
    /// Ticks to cross one cell at base speed (`cell / base_step`).
    cell_ticks: f32,
    /// Per fine and per coarse cell, the tick it leaves the lethal zones
    /// (`zones::dies_at`); both empty in a room without one.
    dies: Vec<u16>,
    coarse_dies: Vec<u16>,
}

/// Whether a cell that dies at `end` is still room `stay` ticks after `arrive`.
pub(crate) fn lasts(end: u16, arrive: u32, stay: u32) -> bool {
    end == NEVER || u32::from(end) > arrive + stay
}

/// Cells the segment `a..b` passes through, sampled twice per cell. A segment
/// with a non-finite end passes through none (a guard: an infinite length
/// would be an endless loop).
fn cells_along(grid: Grid, a: Vec2, b: Vec2) -> impl Iterator<Item = (usize, f32)> {
    let finite = a.is_finite() && b.is_finite();
    let length = if finite { a.distance(b) } else { 0.0 };
    let samples = ((length / (grid.cell * 0.5)).ceil() as usize).clamp(1, grid.samples_max());
    let samples = if finite { samples } else { 0 };
    // `samples` 0 (non-finite): an empty range.
    (0..=samples).filter(move |_| finite).map(move |i| {
        let t = i as f32 / samples.max(1) as f32;
        (grid.cell_index(a.lerp(b, t)), t)
    })
}

/// The last wall set rasterized on this thread, its grid, and the result.
type WallsMemo = (Vec<[f32; 4]>, Grid, Vec<u16>);

thread_local! {
    /// The last wall set rasterized on this thread and its grid. A memo only:
    /// a hit is the grid a rasterization of the same walls gives, so a build is
    /// the same with or without it. Walls change only between rounds.
    static WALLS: std::cell::RefCell<Option<WallsMemo>> =
        const { std::cell::RefCell::new(None) };
}

/// The grid with only `walls` blocked.
fn walls_grid(grid: &Grid, walls: &[[f32; 4]]) -> Vec<u16> {
    WALLS.with_borrow_mut(|memo| {
        if let Some((known, at, cells)) = memo
            && known.as_slice() == walls
            && at == grid
            && cells.len() == grid.cells()
        {
            return cells.clone();
        }
        let mut cells = vec![0; grid.cells()];
        for w in walls {
            let (a, b) = (Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3]));
            for (cell, _) in cells_along(*grid, a, b) {
                cells[cell] = FOREVER;
            }
        }
        *memo = Some((walls.to_vec(), *grid, cells.clone()));
        cells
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

/// Whether `p` lies on the axis-aligned leg `a..b`.
fn on_leg(p: Vec2, a: Vec2, b: Vec2) -> bool {
    let between = |v: f32, x: f32, y: f32| x.min(y) <= v && v <= x.max(y);
    (a.x == b.x && p.x == a.x && between(p.y, a.y, b.y))
        || (a.y == b.y && p.y == a.y && between(p.x, a.x, b.x))
}

impl Ring {
    fn new(grid: &Grid, id: u64, points: &[Vec2]) -> Self {
        let mut ring = Self {
            id,
            ..Self::default()
        };
        ring.lay(grid, points);
        ring
    }

    /// Lay a whole trail anew, tail first (odometer 0 at the tail).
    fn lay(&mut self, grid: &Grid, points: &[Vec2]) {
        self.visits.clear();
        let Some(&tail) = points.first() else {
            return;
        };
        self.head = tail;
        self.odo = 0.0;
        self.touch(grid.cell_index(tail), 0.0);
        for &to in &points[1..] {
            self.ride(grid, to);
        }
        self.length = self.odo;
    }

    /// Follow the trail to `points` (tail first) from where it was last seen:
    /// the path from the old head through the corners since to the new head.
    /// `false` when it does not continue this ring.
    fn follow(&mut self, grid: &Grid, points: &[Vec2], cap: f32) -> bool {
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
            self.ride(grid, to);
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
    fn ride(&mut self, grid: &Grid, to: Vec2) {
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
            let fixed = grid.line(1 - k, to[1 - k]);
            let cell = |i: usize| {
                if k == 0 {
                    fixed * grid.nx + i
                } else {
                    i * grid.nx + fixed
                }
            };
            let (a, b) = (grid.line(k, from[k]), grid.line(k, to[k]));
            let edge = |i: usize| grid.edge(k, i);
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
            for (c, t) in cells_along(*grid, from, to) {
                self.touch(c, odo + f64::from(from.distance(to) * t));
            }
        }
        self.odo = odo + f64::from(from.distance(to));
        self.head = to;
        self.touch(grid.cell_index(to), self.odo);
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
    grid: Grid,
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
        grid: &Grid,
        tick: u32,
        params: &TickParams,
        walls: &[[f32; 4]],
        riders: impl Iterator<Item = (u64, bool, &'a shared::Trail, glam::DVec2)> + Clone,
    ) -> Space {
        if self.grid != *grid {
            // A new geometry: nothing kept fits it.
            *self = Self {
                grid: *grid,
                ..Self::default()
            };
        }
        if self.base.is_empty() || self.walls != walls {
            self.walls = walls.to_vec();
            self.base = walls_grid(grid, walls);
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
            trail.points_f32_into(head, params.trail_max_length, &mut self.points);
            match self.rings.iter_mut().find(|ring| ring.id == id) {
                Some(ring) => {
                    if !ring.follow(grid, &self.points, params.trail_max_length) {
                        ring.lay(grid, &self.points);
                    }
                }
                None => self.rings.push(Ring::new(grid, id, &self.points)),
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
        Space::from_fine(self.grid, free_at, self.grid.cell / params.base_step)
    }
}

impl Space {
    /// Rasterize the arena `walls` and the live riders' trails. Each trail is
    /// the polyline of `Trail::points`, tail first. The same grid as
    /// [`Rooms::update`] gives for these trails.
    #[cfg_attr(feature = "profiling", inline(never))]
    pub fn build(
        grid: &Grid,
        params: &TickParams,
        walls: &[[f32; 4]],
        trails: &[Vec<Vec2>],
    ) -> Self {
        let rooms = Rooms {
            grid: *grid,
            walls: walls.to_vec(),
            base: walls_grid(grid, walls),
            rings: trails
                .iter()
                .enumerate()
                .map(|(i, points)| Ring::new(grid, i as u64, points))
                .collect(),
            points: Vec::new(),
            tick: None,
        };
        rooms.space(params)
    }

    /// The grid of the fine cells `free_at`, and its coarse grid.
    fn from_fine(grid: Grid, free_at: Vec<u16>, cell_ticks: f32) -> Self {
        // A coarse cell is the max of its `COARSE` x `COARSE` fine cells.
        let nx = grid.nx;
        let mut coarse = Vec::with_capacity(grid.coarse_cells());
        for row in free_at.chunks_exact(nx * COARSE) {
            let (top, rest) = row.split_at(nx);
            for x in 0..grid.mx() {
                let at = x * COARSE;
                let mut frees = 0;
                for line in [top, &rest[..nx]] {
                    for &cell in &line[at..at + COARSE] {
                        frees = frees.max(cell);
                    }
                }
                coarse.push(frees);
            }
        }
        Self {
            grid,
            free_at,
            coarse,
            cell_ticks,
            dies: Vec::new(),
            coarse_dies: Vec::new(),
        }
    }

    /// Date every cell by `dies` (of its middle): a coarse cell dies with the
    /// first of its fine cells.
    pub(crate) fn set_dies(&mut self, dies: impl Fn(Vec2) -> u16) {
        let grid = self.grid;
        self.dies = (0..grid.cells())
            .map(|cell| {
                let (x, y) = grid.xy(cell);
                dies(Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * grid.cell + grid.origin)
            })
            .collect();
        self.coarse_dies = vec![NEVER; grid.coarse_cells()];
        for (cell, &end) in self.dies.iter().enumerate() {
            let (x, y) = grid.xy(cell);
            let at = &mut self.coarse_dies[y / COARSE * grid.mx() + x / COARSE];
            *at = (*at).min(end);
        }
    }

    /// Steps (4-connected, fine cells) from every cell to the circle of `radius`
    /// around `center`, around whatever stays shut for more than `block`
    /// ticks; `u16::MAX` where there is no way. It stops `beyond` steps past
    /// reaching `from`, and past twice the straight steps to `from` (plus
    /// `beyond`) when it has not reached it: a bot shut off from the circle
    /// does not search the whole grid.
    pub(crate) fn distances(
        &self,
        center: Vec2,
        radius: f32,
        block: u16,
        from: Vec2,
        beyond: u16,
    ) -> Vec<u16> {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Field);
        let grid = self.grid;
        let open = |cell: usize| self.free_at[cell] <= block;
        let mut steps = vec![u16::MAX; grid.cells()];
        let low = grid.cell_index(center - Vec2::splat(radius));
        let high = grid.cell_index(center + Vec2::splat(radius));
        let ((x0, y0), (x1, y1)) = (grid.xy(low), grid.xy(high));
        let mut queue = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let cell = y * grid.nx + x;
                let middle = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * grid.cell + grid.origin;
                if middle.distance(center) <= radius && open(cell) {
                    steps[cell] = 0;
                    queue.push(cell as u32);
                }
            }
        }
        let start = grid.cell_index(from);
        let straight = ((from - center).abs().element_sum() - radius).max(0.0) / grid.cell;
        let mut last = (2.0 * straight + f32::from(beyond)).min(f32::from(u16::MAX - 1)) as u16;
        let mut head = 0;
        while head < queue.len() {
            let cell = queue[head] as usize;
            head += 1;
            let next_step = steps[cell].saturating_add(1);
            if next_step > last {
                break;
            }
            for next in grid.sides(cell) {
                if steps[next] != u16::MAX || !(open(next) || next == start) {
                    continue;
                }
                steps[next] = next_step;
                queue.push(next as u32);
                if next == start {
                    last = next_step.saturating_add(beyond).min(u16::MAX - 1);
                }
            }
        }
        steps
    }

    /// Per coarse cell, the tick it dies; empty in a room without a lethal zone.
    pub(crate) fn coarse_dies(&self) -> &[u16] {
        &self.coarse_dies
    }

    /// Per coarse cell, the tick it frees up (see `race`).
    pub fn coarse(&self) -> &[u16] {
        &self.coarse
    }

    /// The geometry of the grid.
    pub fn grid(&self) -> &Grid {
        &self.grid
    }
}

/// Reusable buffers for [`Space::measure`]; stamps avoid clearing them. The
/// per-cell tables are sized to the grid on first use (`fit`).
#[derive(Clone, Debug, Default)]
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
    /// The look's bot is inside a lethal zone, and counts as room only what
    /// stays inside this many ticks after it gets there.
    pub stay: Option<u32>,
    pub race: crate::race::RaceScratch,
    /// Obstacles gathered for one query of the planner.
    pub gather: Vec<shared::physics::Segment>,
    /// A line the bot would lay, as obstacles.
    pub line: Vec<shared::physics::Segment>,
    /// Lines laid for a flood, reused between candidates.
    pub laid_legs: Vec<(Vec2, Vec2)>,
    /// A candidate's legs with their ticks, reused between candidates.
    pub timed_legs: Vec<crate::race::Laid>,
}

impl Scratch {
    /// Size the per-cell tables for a grid of `cells` fine cells: a no-op while
    /// the geometry stays (allocation happens once per geometry, never per tick).
    fn fit(&mut self, cells: usize) {
        if self.seen.len() != cells {
            self.seen = vec![0; cells];
            self.laid = vec![0; cells];
            self.foe = vec![0; cells];
            self.path_cells.clear();
            self.foe_cells.clear();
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
    pub fn lay_foes(&self, scratch: &mut Scratch, lines: impl Iterator<Item = (Vec2, Vec2)>) {
        scratch.fit(self.grid.cells());
        scratch.foe_stamp += 1;
        let stamp = scratch.foe_stamp;
        scratch.foe_cells.clear();
        for (a, b) in lines {
            for (cell, _) in cells_along(self.grid, a, b) {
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
        let start = self.grid.cell_index(from);
        scratch.seen[start] = stamp;
        scratch.queue.clear();
        scratch.queue.push(start as u32);
        let (mut area, mut head) = (1, 0);
        // The queue holds the cells of one distance after the other; a cell
        // one step further is reached `cell_ticks` later.
        let (mut level_end, mut depth) = (1, 0u16);
        let cell_ticks = self.cell_ticks;
        let (grid, nx, ny) = (self.grid, self.grid.nx, self.grid.ny);
        let mut arrive = at + cell_ticks as u32;
        let dies: &[u16] = scratch.stay.map_or(&[], |_| &self.dies);
        let stay = scratch.stay.unwrap_or(0);
        'flood: while head < scratch.queue.len() && area < cap {
            if head == level_end {
                level_end = scratch.queue.len();
                depth += 1;
                arrive = at + ((f32::from(depth) + 1.0) * cell_ticks) as u32;
            }
            let cell = scratch.queue[head] as usize;
            head += 1;
            // The in-bounds side cells, left, right, up, down.
            let (x, y) = grid.xy(cell);
            let sides = [
                (x > 0, cell.wrapping_sub(1)),
                (x + 1 < nx, cell + 1),
                (y > 0, cell.wrapping_sub(nx)),
                (y + 1 < ny, cell + nx),
            ];
            for (inside, next) in sides {
                if !inside || scratch.seen[next] == stamp || u32::from(self.free_at[next]) > arrive
                {
                    continue;
                }
                // Dead by then: no way through. Dying soon: a way, not room.
                let end = dies.get(next).copied().unwrap_or(NEVER);
                if !lasts(end, arrive, 0) {
                    continue;
                }
                scratch.seen[next] = stamp;
                scratch.queue.push(next as u32);
                area += u32::from(lasts(end, arrive, stay));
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
        scratch.fit(self.grid.cells());
        scratch.stamp += 1;
        let stamp = scratch.stamp;
        scratch.path_cells.clear();
        for &(a, b) in laid {
            for (cell, _) in cells_along(self.grid, a, b) {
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
                self.grid.sides(cell as usize).any(|next| {
                    u32::from(self.free_at[next]) > at
                        && scratch.laid[next] != scratch.stamp
                        && Some(scratch.foe[next]) != foe_stamp
                })
            })
            .count();
        hugging as f32 / cells.len() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: TickParams = TickParams::DEFAULT;

    const G: Grid = Grid::DEFAULT;

    fn grid_of(width: f32, height: f32) -> Grid {
        Grid::for_arena(ArenaSize { width, height }).0
    }

    #[test]
    fn the_grid_follows_the_arena_and_the_default_is_the_default_arenas() {
        assert_eq!(
            grid_of(shared::ARENA_WIDTH, shared::ARENA_HEIGHT),
            Grid::DEFAULT
        );
        let wide = grid_of(3000.0, 1410.0);
        // 150 and ceil(70.5) = 71 -> 72, both multiples of the coarse side.
        assert_eq!((wide.nx, wide.ny), (150, 72));
        assert_eq!(wide.origin, Vec2::new(-1500.0, -705.0));
        let tiny = grid_of(1.0, 0.0);
        assert_eq!((tiny.nx, tiny.ny), (MIN_SIDE, MIN_SIDE));
    }

    #[test]
    fn the_cells_of_an_arena_lie_inside_its_grid() {
        let g = grid_of(800.0, 800.0);
        assert_eq!(g.cells(), 40 * 40);
        let walls = walls_grid(&g, &shared::arena_walls(800.0, 800.0));
        assert_eq!(walls[g.cell_index(Vec2::ZERO)], 0);
        assert_eq!(walls[g.cell_index(Vec2::new(399.9, 0.0))], FOREVER);
        assert_eq!(walls[g.cell_index(Vec2::new(300.0, -300.0))], 0);
        // The corners clamp into the grid.
        assert_eq!(g.cell_index(Vec2::splat(-5000.0)), 0);
        assert_eq!(g.cell_index(Vec2::splat(5000.0)), g.cells() - 1);
    }

    #[test]
    fn the_multiply_divides_exactly() {
        for g in [
            Grid::DEFAULT,
            grid_of(3000.0, 1410.0),
            grid_of(12_000.0, 6_000.0),
            grid_of(40.0, 7_000.0),
            grid_of(200_000.0, 200_000.0),
        ] {
            let cells = g.cells();
            for cell in (0..cells).step_by(1.max(cells / 20_000)).chain([cells - 1]) {
                assert_eq!(g.xy(cell), (cell % g.nx, cell / g.nx));
            }
            let coarse = g.coarse_cells();
            for cell in (0..coarse)
                .step_by(1.max(coarse / 20_000))
                .chain([coarse - 1])
            {
                assert_eq!(g.coarse_xy(cell), (cell % g.mx(), cell / g.mx()));
            }
        }
    }
    #[test]
    fn a_grid_past_the_ceiling_grows_its_cell_and_a_bad_size_gets_the_smallest() {
        let (grid, note) = Grid::for_arena(ArenaSize {
            width: 200_000.0,
            height: 200_000.0,
        });
        assert!(grid.cells() <= GRID_CELLS_CEILING);
        assert!(grid.cell > CELL && grid.nx.is_multiple_of(COARSE));
        assert!(matches!(note, Some(GridNote::Coarsened { .. })));
        // The grid still spans the arena.
        assert!(grid.nx as f32 * grid.cell >= 200_000.0);
        for size in [f32::NAN, f32::INFINITY] {
            let (grid, note) = Grid::for_arena(ArenaSize {
                width: size,
                height: 2000.0,
            });
            assert_eq!((grid.nx, grid.ny), (MIN_SIDE, MIN_SIDE));
            assert_eq!(note, Some(GridNote::NotFinite));
        }
        let (grid, _) = Grid::for_arena(ArenaSize {
            width: 3.0e38,
            height: 3.0e38,
        });
        assert!(grid.cells() <= GRID_CELLS_CEILING);
    }

    #[test]
    fn a_segment_with_a_non_finite_end_covers_no_cell() {
        assert_eq!(
            cells_along(G, Vec2::ZERO, Vec2::new(f32::INFINITY, 0.0)).count(),
            0
        );
        assert_eq!(cells_along(G, Vec2::NAN, Vec2::ZERO).count(), 0);
        assert!(cells_along(G, Vec2::ZERO, Vec2::new(300.0, 0.0)).count() > 10);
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
        let space = Space::build(
            &Grid::DEFAULT,
            &TICK,
            &walls([-100.0, -100.0, 100.0, 100.0]),
            &[],
        );
        let mut scratch = Scratch::default();
        let room = space.measure(&mut scratch, &[], Foes::Off, Vec2::ZERO, 0, 100_000);
        assert!((60..=100).contains(&room.area), "{}", room.area);
    }

    #[test]
    fn a_line_in_the_open_does_not_hug_itself_but_hugs_a_wall() {
        let space = Space::build(
            &Grid::DEFAULT,
            &TICK,
            &walls([-300.0, -300.0, 300.0, 300.0]),
            &[],
        );
        let mut scratch = Scratch::default();
        let open = [(Vec2::new(-100.0, 0.0), Vec2::new(100.0, 0.0))];
        let room = space.measure(&mut scratch, &open, Foes::Off, Vec2::new(0.0, 50.0), 0, 500);
        assert_eq!(room.hug, 0.0);
        let along = [(Vec2::new(-100.0, -280.0), Vec2::new(100.0, -280.0))];
        let room = space.measure(&mut scratch, &along, Foes::Off, Vec2::new(0.0, 0.0), 0, 500);
        assert!(room.hug > 0.8, "{}", room.hug);
    }

    #[test]
    fn the_laid_trail_splits_a_region() {
        let space = Space::build(
            &Grid::DEFAULT,
            &TICK,
            &walls([-100.0, -100.0, 100.0, 100.0]),
            &[],
        );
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
        let space = Space::build(&Grid::DEFAULT, &TICK, &box_walls, &[trail]);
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
            let mut dist = vec![0u16; self.grid.cells()];
            let mut seen = vec![false; self.grid.cells()];
            let start = self.grid.cell_index(from);
            seen[start] = true;
            let mut queue = vec![start];
            let (mut area, mut head) = (1, 0);
            'flood: while head < queue.len() && area < cap {
                let cell = queue[head];
                head += 1;
                let arrive = at + ((f32::from(dist[cell]) + 1.0) * self.cell_ticks) as u32;
                for next in self.grid.sides(cell) {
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
            let space = Space::build(&Grid::DEFAULT, &TICK, &arena, &trails);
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
            space.lay_foes(&mut scratch, foes.iter().copied());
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
    fn followed_grid_equals_fresh_grid(physics: TickParams, width: f32, height: f32) {
        use crate::plan::Action;
        use shared::physics::{RiderState, RiderStep, Segment, step_riders};
        use shared::{BASE_RUBBER, Trail, arena_walls};
        let walls = arena_walls(width, height);
        let grid = grid_of(width, height);
        let mut rng = Lcg(5);
        let spawn = |rng: &mut Lcg, owner: u64| {
            let (rx, ry) = (width * 0.8, height * 0.8);
            let pos = Vec2::new(rng.next(rx) - rx * 0.5, rng.next(ry) - ry * 0.5)
                .round()
                .as_dvec2();
            let dir = [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y][rng.next(4.0) as usize % 4];
            RiderStep {
                owner: Some(owner),
                state: RiderState {
                    position: pos,
                    direction: dir,
                    target_speed: 1.0,
                    rubber: BASE_RUBBER,
                    rubber_regen_cooldown: 0,
                    cooldown: 0,
                    interval: 1,
                    brake_tank: shared::Drive::FULL_TANK,
                },
                turn: Action::Hold.to_turn(),
                brake: false,
                trail: Trail::new(pos),
            }
        };
        // The lapper: counter-clockwise around a square of side 620, its
        // perimeter just longer than a trail.
        const LAP: f32 = 310.0;
        let lapper = |mut step: RiderStep| {
            step.state.position = Vec2::new(-LAP, -LAP).as_dvec2();
            step.state.direction = Vec2::X;
            step.trail = Trail::new(Vec2::new(-LAP, -LAP).as_dvec2());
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
                    let ahead = rider.state.position.dot(rider.state.direction.as_dvec2());
                    rider.turn = if ahead >= f64::from(LAP) {
                        Action::Left
                    } else {
                        Action::Hold
                    }
                    .to_turn();
                    continue;
                }
                rider.turn = match roll {
                    r if r < 0.02 => Action::Left,
                    r if r < 0.04 => Action::Right,
                    _ => Action::Hold,
                }
                .to_turn();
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
                &grid,
                tick,
                &physics,
                &walls,
                riders
                    .iter()
                    .map(|r| (r.owner.unwrap(), true, &r.trail, r.state.position)),
            );
            let trails: Vec<Vec<Vec2>> = riders
                .iter()
                .map(|r| {
                    r.trail
                        .points_f32(r.state.position, physics.trail_max_length)
                })
                .collect();
            let fresh = Space::build(&grid, &physics, &walls, &trails);
            for (cell, (&a, &b)) in followed.free_at.iter().zip(&fresh.free_at).enumerate() {
                assert!(a.abs_diff(b) <= 1, "tick {tick} cell {cell}: {a} vs {b}");
            }
            assert_eq!(followed.coarse.len(), fresh.coarse.len());
            checks += 1;
        }
        assert!(
            checks > 600 && lives > 3 && gaps > 10 && laps > 12,
            "{checks} checks, {lives} new lives, {gaps} gaps, {laps} corners"
        );
    }

    #[test]
    fn the_followed_grid_is_the_grid_built_from_nothing() {
        followed_grid_equals_fresh_grid(TICK, ARENA_WIDTH, ARENA_HEIGHT);
    }

    /// The same at a shorter trail cap.
    #[test]
    fn the_followed_grid_is_the_grid_built_from_nothing_at_other_physics() {
        let physics = shared::SimParams {
            trail_max_length: 1200.0,
            ..shared::SimParams::DEFAULT
        };
        followed_grid_equals_fresh_grid(
            TickParams::from(&physics, shared::TICK_SECS),
            ARENA_WIDTH,
            ARENA_HEIGHT,
        );
    }

    /// The same on a wide, non-square arena (a wrong row stride shows here).
    #[test]
    fn the_followed_grid_is_the_grid_built_from_nothing_on_a_wide_arena() {
        followed_grid_equals_fresh_grid(TICK, 3000.0, 1400.0);
    }

    /// And on a tall one whose sides are not multiples of the cell.
    #[test]
    fn the_followed_grid_is_the_grid_built_from_nothing_on_a_tall_arena() {
        followed_grid_equals_fresh_grid(TICK, 1210.0, 2990.0);
    }

    /// `Space::build` and `Rooms::update` give the same grid for the same
    /// trails on random non-square arenas, and the flood stays inside it.
    #[test]
    fn build_and_update_agree_on_random_arenas() {
        let mut rng = Lcg(23);
        for round in 0..60 {
            let width = 300.0 + rng.next(5000.0);
            let height = 300.0 + rng.next(5000.0);
            let grid = grid_of(width, height);
            let walls = shared::arena_walls(width, height);
            let riders = [1, 3, 8][round % 3];
            let trails: Vec<Vec<Vec2>> = (0..riders)
                .map(|_| {
                    let mut at = Vec2::new(
                        (rng.next(1.0) - 0.5) * (width - 100.0),
                        (rng.next(1.0) - 0.5) * (height - 100.0),
                    );
                    let mut points = vec![at];
                    for i in 0..2 + rng.next(8.0) as usize {
                        let length = 20.0 + rng.next(500.0);
                        let sign = if rng.next(1.0) < 0.5 { -1.0 } else { 1.0 };
                        at += if i % 2 == 0 {
                            Vec2::new(sign * length, 0.0)
                        } else {
                            Vec2::new(0.0, sign * length)
                        };
                        at = at.clamp(
                            Vec2::new(-width, -height) * 0.5 + 10.0,
                            Vec2::new(width, height) * 0.5 - 10.0,
                        );
                        points.push(at);
                    }
                    points
                })
                .collect();
            let mut trail_objects: Vec<shared::Trail> = Vec::new();
            for points in &trails {
                let mut trail = shared::Trail::new(points[0].as_dvec2());
                for &p in &points[1..points.len() - 1] {
                    trail.turn(p.as_dvec2());
                }
                trail_objects.push(trail);
            }
            let heads: Vec<Vec2> = trails.iter().map(|p| *p.last().unwrap()).collect();
            let capped: Vec<Vec<Vec2>> = trail_objects
                .iter()
                .zip(&heads)
                .map(|(t, &head)| t.points_f32(head.as_dvec2(), TICK.trail_max_length))
                .collect();
            let built = Space::build(&grid, &TICK, &walls, &capped);
            let mut rooms = Rooms::default();
            let updated = rooms.update(
                &grid,
                0,
                &TICK,
                &walls,
                trail_objects
                    .iter()
                    .zip(&heads)
                    .enumerate()
                    .map(|(i, (trail, &head))| (i as u64, true, trail, head.as_dvec2())),
            );
            assert_eq!(built.free_at.len(), grid.cells());
            assert_eq!(built.coarse.len(), grid.coarse_cells());
            assert_eq!(updated.free_at.len(), grid.cells());
            for (cell, (&a, &b)) in built.free_at.iter().zip(&updated.free_at).enumerate() {
                assert!(
                    a.abs_diff(b) <= 1,
                    "{width}x{height} cell {cell}: {a} vs {b}"
                );
            }
            // The arena's own walls close the grid: a flood from its middle
            // never reaches more cells than the arena has.
            let mut scratch = Scratch::default();
            let room = built.measure(&mut scratch, &[], Foes::Off, Vec2::ZERO, 0, u32::MAX);
            assert!(room.area as usize <= grid.cells());
        }
    }

    #[test]
    fn the_cap_is_strict() {
        let space = Space::build(
            &Grid::DEFAULT,
            &TICK,
            &walls([-300.0, -300.0, 300.0, 300.0]),
            &[],
        );
        let mut scratch = Scratch::default();
        for cap in [2, 3, 50, 99] {
            let room = space.measure(&mut scratch, &[], Foes::Off, Vec2::ZERO, 0, cap);
            assert_eq!(room.area, cap);
        }
    }
}
