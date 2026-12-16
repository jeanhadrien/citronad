//! The strategic map: what the whole arena looks like to a rider that does not
//! think in lines but in rooms, built on the coarse grid on a slower cadence
//! (`[tuning.strategy] cadence`, and whenever the set of riders alive changes).
//!
//! - An **arrival field** for all riders at once: who reaches each cell first
//!   (everyone treated alike, at its own pace), and how many cells that gives
//!   each rider (its territory).
//! - **Chokepoints**: the articulation points of the cells that stay closed or
//!   open for good (the walls and the trails that will not fade within
//!   `block_ticks`), found with one depth-first search per connected region.
//!   Closing one splits the region; the part each rider is left with is known
//!   from the search's entry times.
//! - **Chambers**: the regions left once the chokepoints are taken out.
//! - Per rider its **seals**: the chokepoints that would leave it with at most
//!   `seal_max` cells, smallest first.
//!
//! Deterministic (no hashing, riders ordered by id, ties by the lower index)
//! and cheap enough to be rebuilt every few dozen ticks; the planner reads it
//! through `Atlas::strategy` for the far-field terms (`waypoint`, `domain`).

use std::cell::RefCell;

use glam::Vec2;
use shared::TeamId;

use crate::space::{Grid, lasts};
use crate::tuning::Strategic;

/// Owner of a cell nobody reaches.
const NOBODY: u8 = u8::MAX;
/// "None" of the `u32` tables.
const NO: u32 = u32::MAX;
/// Bits of a queue entry that hold the cell; the rider sits above them.
const CELL_BITS: u32 = 24;
const CELL_MASK: u32 = (1 << CELL_BITS) - 1;
/// Most ticks the arrival field may spread over (arrival ticks are `u16`).
const TICKS_CEILING: usize = u16::MAX as usize;
/// Most riders a map holds (the owner table is a byte).
pub const MAX_RIDERS: usize = 200;

/// A rider as the map needs it.
#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub id: u64,
    /// Teammates' cells count as each other's.
    pub team: Option<TeamId>,
    pub pos: Vec2,
    /// Ticks it needs to cross one coarse cell.
    pub cost: u16,
}

/// The part of a region a chokepoint cuts off: the cells whose search entry
/// time lies in `lo..=hi` (a subtree of the search).
#[derive(Clone, Copy, Debug)]
struct Part {
    lo: u32,
    hi: u32,
    size: u32,
}

/// A chokepoint: a cell whose closing splits its region.
#[derive(Clone, Copy, Debug)]
struct Ap {
    cell: u32,
    comp: u32,
    first: u32,
    count: u8,
    /// Cells left on the side of the search's root.
    rest: u32,
}

/// A chokepoint that would leave a rider with `left` cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seal {
    pub cell: u32,
    ap: u32,
    pub left: u32,
}

/// Where to cut a foe off, from a bot's side of a chokepoint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waypoint {
    pub pos: Vec2,
    /// Cells the foe keeps once it is closed.
    pub left: u32,
    /// Tick (from the map's build) the bot reaches it first.
    pub arrive: u16,
}

/// The map. Immutable once built; shared between the brains by `Arc`.
#[derive(Clone, Debug)]
pub struct Map {
    /// The tick of the snapshot it was built from.
    pub tick: u32,
    grid: Grid,
    /// Riders alive, ascending: a rider's index in the map is its place here.
    ids: Vec<u64>,
    teams: Vec<Option<TeamId>>,
    at: Vec<u32>,
    owner: Vec<u8>,
    arrive: Vec<u16>,
    territory: Vec<u32>,
    comp: Vec<u32>,
    tin: Vec<u32>,
    chamber: Vec<u32>,
    chamber_size: Vec<u32>,
    aps: Vec<Ap>,
    parts: Vec<Part>,
    seals: Vec<Seal>,
    seal_start: Vec<u32>,
}

/// Buffers a build reuses (the tables a map keeps, `owner`, `arrive`, `comp`
/// and `chamber`, are allocated per build: the map owns them).
struct Work {
    buckets: Vec<Vec<u32>>,
    pass: Vec<bool>,
    tin: Vec<u32>,
    low: Vec<u32>,
    size: Vec<u32>,
    parent: Vec<u32>,
    order: Vec<u32>,
    stack: Vec<(u32, u8)>,
    log: Vec<(u32, Part)>,
    is_ap: Vec<bool>,
}

impl Work {
    fn new() -> Self {
        Self {
            buckets: Vec::new(),
            pass: Vec::new(),
            tin: Vec::new(),
            low: Vec::new(),
            size: Vec::new(),
            parent: Vec::new(),
            order: Vec::new(),
            stack: Vec::new(),
            log: Vec::new(),
            is_ap: Vec::new(),
        }
    }

    /// Size the tables for a grid of `cells` coarse cells and a field of
    /// `ticks` ticks: a no-op while both stay (a resize allocates, once per
    /// geometry on each thread, never per build in a steady round).
    fn fit(&mut self, cells: usize, ticks: usize) {
        if self.pass.len() != cells {
            self.pass = vec![false; cells];
            self.tin = vec![NO; cells];
            self.low = vec![0; cells];
            self.size = vec![0; cells];
            self.parent = vec![NO; cells];
            self.is_ap = vec![false; cells];
        }
        if self.buckets.len() != ticks {
            self.buckets = vec![Vec::new(); ticks];
        }
    }
}

thread_local! {
    static WORK: RefCell<Work> = RefCell::new(Work::new());
}

impl Map {
    /// Build the map of `free_at` (per coarse cell of `grid`, the tick it
    /// frees up, see `Space::coarse`) for `sources`, at `tick`.
    pub fn build(
        tick: u32,
        grid: &Grid,
        free_at: &[u16],
        sources: &[Source],
        tuning: &Strategic,
    ) -> Self {
        Self::build_mortal(tick, grid, free_at, (&[], 0), sources, tuning)
    }

    /// [`Map::build`] where cells die: `mortal` is each coarse cell's last tick
    /// inside the lethal zones (empty without one) and how long a cell must
    /// stay inside to be worth holding.
    pub fn build_mortal(
        tick: u32,
        grid: &Grid,
        free_at: &[u16],
        mortal: (&[u16], u32),
        sources: &[Source],
        tuning: &Strategic,
    ) -> Self {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Strategy);
        debug_assert_eq!(free_at.len(), grid.coarse_cells());
        let ticks = (tuning.max_ticks as usize).clamp(1, TICKS_CEILING);
        WORK.with_borrow_mut(|work| {
            work.fit(grid.coarse_cells(), ticks);
            Self::build_with(work, tick, grid, free_at, mortal, sources, tuning)
        })
    }

    fn build_with(
        work: &mut Work,
        tick: u32,
        grid: &Grid,
        free_at: &[u16],
        (dies, stay): (&[u16], u32),
        sources: &[Source],
        tuning: &Strategic,
    ) -> Self {
        let cells = grid.coarse_cells();
        let mut sorted: Vec<Source> = sources.iter().copied().take(MAX_RIDERS).collect();
        sorted.sort_by_key(|s| s.id);
        let ids: Vec<u64> = sorted.iter().map(|s| s.id).collect();
        let at: Vec<u32> = sorted
            .iter()
            .map(|s| grid.coarse_of(s.pos) as u32)
            .collect();
        // What stays shut for good counts as wall; a rider's own cell is open.
        let block = tuning.block_ticks.min(u32::from(u16::MAX - 1)) as u16;
        for (pass, &frees) in work.pass.iter_mut().zip(free_at) {
            *pass = frees <= block;
        }
        for (pass, &end) in work.pass.iter_mut().zip(dies) {
            *pass &= lasts(end, 0, stay);
        }
        for &cell in &at {
            work.pass[cell as usize] = true;
        }

        let (mut owner, arrive, mut territory) =
            Self::arrival(work, grid, free_at, dies, &sorted, &at);
        // What dies soon was a way through, not territory.
        for (cell, &end) in dies.iter().enumerate() {
            if owner[cell] != NOBODY && !lasts(end, u32::from(arrive[cell]), stay) {
                territory[usize::from(owner[cell])] -= 1;
                owner[cell] = NOBODY;
            }
        }

        // One search per region: entry times, low points, subtree sizes.
        work.tin.fill(NO);
        work.is_ap.fill(false);
        work.order.clear();
        work.log.clear();
        let mut comp = vec![NO; cells];
        let mut comp_size: Vec<u32> = Vec::new();
        let mut comp_root: Vec<u32> = Vec::new();
        let mut timer: u32 = 0;
        for root in 0..cells {
            if !work.pass[root] || work.tin[root] != NO {
                continue;
            }
            let start = timer;
            let id = comp_size.len() as u32;
            Self::search(work, grid, root, &mut timer);
            for &cell in &work.order[start as usize..timer as usize] {
                comp[cell as usize] = id;
            }
            comp_size.push(timer - start);
            comp_root.push(root as u32);
        }

        // Group the cut-off parts by their chokepoint.
        work.log.sort_by_key(|&(cell, part)| (cell, part.lo));
        let mut aps = Vec::new();
        let mut parts = Vec::new();
        let mut i = 0;
        while i < work.log.len() {
            let cell = work.log[i].0;
            let mut j = i;
            while j < work.log.len() && work.log[j].0 == cell {
                j += 1;
            }
            let group = &work.log[i..j];
            let c = comp[cell as usize];
            let root = comp_root[c as usize] == cell;
            // The root is a chokepoint only with two parts or more.
            if !root || group.len() >= 2 {
                let cut: u32 = group.iter().map(|(_, p)| p.size).sum();
                aps.push(Ap {
                    cell,
                    comp: c,
                    first: parts.len() as u32,
                    count: group.len() as u8,
                    rest: comp_size[c as usize] - 1 - cut,
                });
                parts.extend(group.iter().map(|&(_, p)| p));
                work.is_ap[cell as usize] = true;
            }
            i = j;
        }

        // Chambers: the regions between the chokepoints.
        let mut chamber = vec![NO; cells];
        let mut chamber_size: Vec<u32> = Vec::new();
        for start in 0..cells {
            if !work.pass[start] || work.is_ap[start] || chamber[start] != NO {
                continue;
            }
            let id = chamber_size.len() as u32;
            chamber[start] = id;
            let mut size = 0;
            work.stack.clear();
            work.stack.push((start as u32, 0));
            while let Some((cell, _)) = work.stack.pop() {
                size += 1;
                for next in grid.around(cell as usize) {
                    if work.pass[next] && !work.is_ap[next] && chamber[next] == NO {
                        chamber[next] = id;
                        work.stack.push((next as u32, 0));
                    }
                }
            }
            chamber_size.push(size);
        }

        let mut map = Self {
            tick,
            grid: *grid,
            ids,
            teams: sorted.iter().map(|s| s.team).collect(),
            at,
            owner,
            arrive,
            territory,
            comp,
            tin: work.tin.clone(),
            chamber,
            chamber_size,
            aps,
            parts,
            seals: Vec::new(),
            seal_start: Vec::new(),
        };
        map.find_seals(tuning);
        map
    }

    /// Who reaches each cell first, when, and how many cells each rider wins.
    fn arrival(
        work: &mut Work,
        grid: &Grid,
        free_at: &[u16],
        dies: &[u16],
        sources: &[Source],
        at: &[u32],
    ) -> (Vec<u8>, Vec<u16>, Vec<u32>) {
        let cells = grid.coarse_cells();
        let max_ticks = work.buckets.len();
        let mut owner = vec![NOBODY; cells];
        let mut arrive = vec![u16::MAX; cells];
        let mut territory = vec![0u32; sources.len()];
        let mut pending = 0usize;
        for (r, &cell) in at.iter().enumerate() {
            work.buckets[0].push(cell | (r as u32) << CELL_BITS);
            pending += 1;
        }
        let mut tick = 0;
        while pending > 0 && tick < max_ticks {
            let mut batch = std::mem::take(&mut work.buckets[tick]);
            pending -= batch.len();
            for &entry in &batch {
                let cell = (entry & CELL_MASK) as usize;
                let r = (entry >> CELL_BITS) as usize;
                if owner[cell] != NOBODY {
                    continue;
                }
                owner[cell] = r as u8;
                arrive[cell] = tick as u16;
                territory[r] += 1;
                let next_tick = tick + usize::from(sources[r].cost.max(1));
                if next_tick >= max_ticks {
                    continue;
                }
                for next in grid.around(cell) {
                    let alive = dies
                        .get(next)
                        .is_none_or(|&end| lasts(end, next_tick as u32, 0));
                    if owner[next] == NOBODY && usize::from(free_at[next]) <= next_tick && alive {
                        work.buckets[next_tick].push(next as u32 | (r as u32) << CELL_BITS);
                        pending += 1;
                    }
                }
            }
            batch.clear();
            work.buckets[tick] = batch;
            tick += 1;
        }
        // A run that stopped at the limit leaves entries behind.
        if pending > 0 {
            for bucket in &mut work.buckets {
                bucket.clear();
            }
        }
        (owner, arrive, territory)
    }

    /// Depth-first search of the region of `root`: entry times, low points,
    /// subtree sizes, and the parts cut off from each cell (`work.log`).
    fn search(work: &mut Work, grid: &Grid, root: usize, timer: &mut u32) {
        let Work {
            pass,
            tin,
            low,
            size,
            parent,
            order,
            stack,
            log,
            ..
        } = work;
        let (mx, my) = (grid.mx(), grid.my());
        macro_rules! enter {
            ($cell:expr, $from:expr) => {{
                let c: usize = $cell;
                tin[c] = *timer;
                low[c] = *timer;
                size[c] = 1;
                parent[c] = $from;
                order.push(c as u32);
                *timer += 1;
            }};
        }
        stack.clear();
        enter!(root, NO);
        stack.push((root as u32, 0));
        while let Some(&(cell, side)) = stack.last() {
            let v = cell as usize;
            let (x, y) = grid.coarse_xy(v);
            let neighbour = |k: u8| match k {
                0 => (x > 0).then(|| v - 1),
                1 => (x + 1 < mx).then(|| v + 1),
                2 => (y > 0).then(|| v - mx),
                _ => (y + 1 < my).then(|| v + mx),
            };
            if side < 4 {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
                let Some(w) = neighbour(side).filter(|&w| pass[w]) else {
                    continue;
                };
                if tin[w] == NO {
                    enter!(w, cell);
                    stack.push((w as u32, 0));
                } else if parent[v] != w as u32 {
                    low[v] = low[v].min(tin[w]);
                }
            } else {
                stack.pop();
                let p = parent[v];
                if p == NO {
                    continue;
                }
                let u = p as usize;
                low[u] = low[u].min(low[v]);
                size[u] += size[v];
                // The child's subtree is cut off when it cannot climb past `u`;
                // the root's children always are (it counts only with two).
                if parent[u] == NO || low[v] >= tin[u] {
                    log.push((
                        p,
                        Part {
                            lo: tin[v],
                            hi: tin[v] + size[v] - 1,
                            size: size[v],
                        },
                    ));
                }
            }
        }
    }

    /// The cells each rider keeps if a chokepoint closes, for those that would
    /// leave it at most `seal_max`.
    fn find_seals(&mut self, tuning: &Strategic) {
        self.seal_start.push(0);
        for r in 0..self.ids.len() {
            let from = self.seals.len();
            for (k, ap) in self.aps.iter().enumerate() {
                if ap.comp != self.comp[self.at[r] as usize] || ap.cell == self.at[r] {
                    continue;
                }
                let (_, left) = self.part_of(ap, self.at[r]);
                if left <= tuning.seal_max {
                    self.seals.push(Seal {
                        cell: ap.cell,
                        ap: k as u32,
                        left,
                    });
                }
            }
            self.seals[from..].sort_by_key(|s| (s.left, s.cell));
            self.seals.truncate(from + tuning.seals_kept);
            self.seal_start.push(self.seals.len() as u32);
        }
    }

    /// Which part of its region `cell` lies in once `ap` is closed (`count`
    /// for the side of the search's root) and how many cells that part holds.
    fn part_of(&self, ap: &Ap, cell: u32) -> (u8, u32) {
        let t = self.tin[cell as usize];
        let parts = &self.parts[ap.first as usize..ap.first as usize + usize::from(ap.count)];
        parts
            .iter()
            .position(|p| (p.lo..=p.hi).contains(&t))
            .map_or((ap.count, ap.rest), |i| (i as u8, parts[i].size))
    }

    /// Whether this map still describes a world at `tick` with these riders
    /// alive (ascending ids), at most `cadence` ticks later.
    pub fn fresh(&self, tick: u32, alive: &[u64], cadence: u32) -> bool {
        tick >= self.tick && tick - self.tick < cadence && self.ids == alive
    }

    /// The map index of the rider `id`.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.ids.binary_search(&id).ok()
    }

    /// Cells the arrival field gives rider `r`.
    pub fn territory(&self, r: usize) -> u32 {
        self.territory[r]
    }

    /// Size of the chamber rider `r` is in (the largest next to it when it sits
    /// on a chokepoint).
    pub fn chamber_size(&self, r: usize) -> u32 {
        let cell = self.at[r] as usize;
        let size = |c: usize| match self.chamber[c] {
            NO => 0,
            id => self.chamber_size[id as usize],
        };
        self.grid.around(cell).map(size).fold(size(cell), u32::max)
    }

    /// The chokepoints that would seal rider `r`, the tightest first.
    pub fn seals(&self, r: usize) -> &[Seal] {
        &self.seals[self.seal_start[r] as usize..self.seal_start[r + 1] as usize]
    }

    /// Chokepoints in the arena.
    pub fn chokepoints(&self) -> usize {
        self.aps.len()
    }

    /// Whether `other` is a teammate of rider `r` (never itself).
    fn teammate(&self, r: usize, other: usize) -> bool {
        r != other && self.teams[r].is_some() && self.teams[r] == self.teams[other]
    }

    /// The share of the cells around `pos` (the cell and its eight neighbours
    /// that are open) that rider `r` or a teammate reaches first, `0..=1`; `1`
    /// when none is open.
    pub fn claim(&self, r: usize, pos: Vec2) -> f32 {
        let (mx, my) = (self.grid.mx(), self.grid.my());
        let cell = self.grid.coarse_of(pos);
        let (x, y) = self.grid.coarse_xy(cell);
        let (x, y) = (x as i32, y as i32);
        let (mut mine, mut open) = (0u32, 0u32);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (nx, ny) = (x + dx, y + dy);
                if !(0..mx as i32).contains(&nx) || !(0..my as i32).contains(&ny) {
                    continue;
                }
                match self.owner[ny as usize * mx + nx as usize] {
                    NOBODY => {}
                    o => {
                        open += 1;
                        let o = usize::from(o);
                        mine += u32::from(o == r || self.teammate(r, o));
                    }
                }
            }
        }
        if open == 0 {
            1.0
        } else {
            mine as f32 / open as f32
        }
    }

    /// Where bot `me` can cut `foe` off: a chokepoint that would leave the foe
    /// few cells, that the bot reaches before anyone, and that lies between
    /// them (closing it keeps the bot out of the foe's part). The tightest
    /// wins, then the earliest. A chokepoint that would seal a teammate too is
    /// no cut.
    pub fn waypoint(&self, me: usize, foe: usize) -> Option<Waypoint> {
        let mine = self.at[me];
        let seals_a_teammate = |cell: u32| {
            (0..self.ids.len())
                .filter(|&r| self.teammate(me, r))
                .any(|r| self.seals(r).iter().any(|seal| seal.cell == cell))
        };
        self.seals(foe)
            .iter()
            .filter(|seal| usize::from(self.owner[seal.cell as usize]) == me)
            .filter(|seal| !seals_a_teammate(seal.cell))
            .filter(|seal| {
                let ap = &self.aps[seal.ap as usize];
                self.comp[mine as usize] == ap.comp
                    && mine != ap.cell
                    && self.part_of(ap, mine).0 != self.part_of(ap, self.at[foe]).0
            })
            .min_by_key(|seal| (seal.left, self.arrive[seal.cell as usize], seal.cell))
            .map(|seal| Waypoint {
                pos: self.grid.coarse_pos(seal.cell as usize),
                left: seal.left,
                arrive: self.arrive[seal.cell as usize],
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::ArenaSize;

    const FOREVER: u16 = u16::MAX;
    const M: usize = 50;
    const CELLS: usize = M * M;

    /// The square 2000 x 2000 arena these tests speak the cell coordinates
    /// of: 50 x 50 coarse cells.
    fn g() -> Grid {
        let (grid, note) = Grid::for_arena(ArenaSize {
            width: 2000.0,
            height: 2000.0,
        });
        assert!(note.is_none());
        grid
    }

    fn tuning() -> Strategic {
        Strategic {
            cadence_secs: 0.25,
            block_secs: 1.25,
            seal_max: 300,
            seals_kept: 4,
            waypoint_range: 1500.0,
            max_secs: 8.533333333,
            arrive_cells: 2.0,
            cadence: 30,
            block_ticks: 150,
            max_ticks: 1024,
        }
    }

    /// The world position of the middle of cell `(x, y)`.
    fn at(x: usize, y: usize) -> Vec2 {
        g().coarse_pos(y * M + x)
    }

    fn open() -> Vec<u16> {
        vec![0; CELLS]
    }

    /// A wall down column `x`, with a door at row `door`.
    fn wall(grid: &mut [u16], x: usize, door: usize) {
        for y in 0..M {
            if y != door {
                grid[y * M + x] = FOREVER;
            }
        }
    }

    fn rider(id: u64, x: usize, y: usize) -> Source {
        Source {
            id,
            team: None,
            pos: at(x, y),
            cost: 3,
        }
    }

    #[test]
    fn open_ground_is_split_between_the_riders_and_has_no_chokepoint() {
        let map = Map::build(
            0,
            &g(),
            &open(),
            &[rider(1, 10, 25), rider(2, 39, 25)],
            &tuning(),
        );
        assert_eq!(map.territory(0) + map.territory(1), CELLS as u32);
        // The same pace, mirrored: an even split.
        assert_eq!(map.territory(0), map.territory(1));
        assert_eq!(map.chokepoints(), 0);
        assert!(map.seals(0).is_empty());
        assert_eq!(map.chamber_size(0), CELLS as u32);
        assert!(map.claim(0, at(5, 25)) > 0.99);
        assert!(map.claim(0, at(45, 25)) < 0.01);
    }

    #[test]
    fn a_door_in_a_wall_is_the_chokepoint_of_the_small_room() {
        // A room of 5 columns behind a door at (5, 25).
        let mut grid = open();
        wall(&mut grid, 5, 25);
        let map = Map::build(
            0,
            &g(),
            &grid,
            &[rider(1, 2, 10), rider(2, 30, 25)],
            &tuning(),
        );
        // The door and the two cells either side of it are all chokepoints of the
        // cell graph (a corridor of one cell).
        assert_eq!(map.chokepoints(), 3);
        let seals = map.seals(0);
        assert_eq!(seals.len(), 3);
        // The room has 5 columns of 50 rows; closing the cell inside it leaves 249.
        assert_eq!(seals[0].cell as usize, 25 * M + 4);
        assert_eq!(seals[0].left, 249);
        assert_eq!(seals[1].left, 250);
        // The rider outside keeps far more than the limit: nothing seals it.
        assert!(map.seals(1).is_empty());
        // Chambers: the room and the hall, the door in neither.
        assert_eq!(map.chamber_size(0), 249);
        assert_eq!(map.chamber_size(1), (CELLS - 250 - 49 - 2) as u32);
    }

    #[test]
    fn the_rider_that_reaches_the_door_first_can_cut_the_other_off() {
        let mut grid = open();
        wall(&mut grid, 5, 25);
        let sources = [rider(1, 2, 10), rider(2, 8, 25)];
        let map = Map::build(0, &g(), &grid, &sources, &tuning());
        let (small, big) = (map.index_of(1).unwrap(), map.index_of(2).unwrap());
        let cut = map.waypoint(big, small).expect("the door is ours");
        assert_eq!(cut.left, 249);
        assert_eq!(cut.pos, at(4, 25));
        // From inside the room there is nothing to cut: same side.
        assert_eq!(map.waypoint(small, big), None);
    }

    #[test]
    fn a_rider_in_the_small_room_that_owns_the_door_cuts_no_one_off() {
        let mut grid = open();
        wall(&mut grid, 5, 25);
        // Both in the room: closing the door cuts neither from the other.
        let map = Map::build(
            0,
            &g(),
            &grid,
            &[rider(1, 2, 24), rider(2, 3, 26)],
            &tuning(),
        );
        assert_eq!(map.waypoint(0, 1), None);
        assert_eq!(map.waypoint(1, 0), None);
    }

    #[test]
    fn seals_are_kept_tightest_first_and_capped() {
        // A corridor of rooms: doors at columns 5, 12 and 20 leave 250, 600 and
        // 1000 cells behind them.
        let mut grid = open();
        for x in [5, 12, 20] {
            wall(&mut grid, x, 25);
        }
        let t = Strategic {
            seal_max: 1000,
            seals_kept: 2,
            ..tuning()
        };
        let lefts = |x| {
            let map = Map::build(0, &g(), &grid, &[rider(1, x, 10)], &t);
            map.seals(0).iter().map(|s| s.left).collect::<Vec<u32>>()
        };
        // Every door seals the first room, the first one tightest: two are kept.
        assert_eq!(lefts(2), vec![249, 250]);
        // From the second room, the doors on either side cost it more.
        let second = lefts(8);
        assert_eq!(second.len(), 2);
        assert!(second[0] > 250 && second[0] <= second[1]);
    }

    #[test]
    fn a_timed_cell_is_open_to_the_field_only_once_it_has_freed() {
        // A trail across the middle that frees at tick 100: a rider crossing
        // earlier is stopped, one that arrives later passes; for the
        // chokepoints it counts as open (it frees within `block_ticks`).
        let mut grid = open();
        for y in 0..M {
            grid[y * M + 25] = 100;
        }
        let map = Map::build(0, &g(), &grid, &[rider(1, 10, 25)], &tuning());
        assert_eq!(map.chokepoints(), 0);
        // The line is 15 cells away: the field is there at tick 45, before it
        // frees, and does not wait. It crosses where it arrives after tick 100
        // (the far rows) and comes back along the line.
        assert_eq!(map.territory(0), CELLS as u32);
        assert!(map.arrive[25 * M + 25] >= 100);
    }

    #[test]
    fn a_build_is_the_same_every_time() {
        let mut grid = open();
        wall(&mut grid, 5, 25);
        wall(&mut grid, 30, 10);
        let sources = [rider(7, 2, 10), rider(3, 8, 25), rider(9, 40, 40)];
        let a = Map::build(5, &g(), &grid, &sources, &tuning());
        let b = Map::build(5, &g(), &grid, &sources, &tuning());
        assert_eq!(a.owner, b.owner);
        assert_eq!(a.arrive, b.arrive);
        assert_eq!(a.seals, b.seals);
        // The order the riders are given in does not matter.
        let rev = [sources[2], sources[0], sources[1]];
        let c = Map::build(5, &g(), &grid, &rev, &tuning());
        assert_eq!(a.owner, c.owner);
        assert_eq!(a.seals, c.seals);
        assert!(a.fresh(20, &[3, 7, 9], 30));
        assert!(!a.fresh(35, &[3, 7, 9], 30));
        assert!(!a.fresh(20, &[3, 7], 30));
    }
}
