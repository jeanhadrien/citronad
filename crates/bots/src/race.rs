//! The territory race: who gets to each cell of the arena first.
//!
//! Every rider rides a predicted line (its maneuver, then straight on) and
//! spreads over the coarse grid sideways from each point of that line at the
//! tick it passes it, at its own pace. A cell goes to the first rider to reach
//! it. Spreading stops at what is closed to a rider when it arrives: walls,
//! trails that have not yet faded, and the lines of the riders (laid behind
//! them as they ride): a rider that reaches a cell before it was laid may
//! cross it, one that arrives after may not. Every rider is treated alike, so
//! speed, heading and head start all count, and the cell count per rider says
//! who owns the arena and how little room is left to one that is shut in.

use glam::Vec2;

use crate::space::lasts;
use crate::space::{Grid, Space};
use crate::zones::NEVER;

/// Most riders in one race; the rest of the field is ignored.
pub const MAX_RACERS: usize = 8;
/// Bits of a queue entry that hold the cell; the racer sits above them. A
/// coarse grid has at most `GRID_CELLS_CEILING / COARSE^2` cells, far below.
const CELL_BITS: u32 = 24;
const CELL_MASK: u32 = (1 << CELL_BITS) - 1;
/// Most ticks a race may be given (arrival ticks are `u16`).
const TICKS_CEILING: usize = u16::MAX as usize;

/// A stretch of a racer's line and the tick it is ridden at each end.
#[derive(Clone, Copy, Debug)]
pub struct Laid {
    /// Index of the racer that rides it: it is closed to the others from then
    /// on, never to the racer itself.
    pub owner: usize,
    pub from: Vec2,
    pub to: Vec2,
    pub tick_from: f32,
    pub tick_to: f32,
}

/// Cells won by each racer.
pub type Cells = [u32; MAX_RACERS];

/// Reusable buffers for [`run`], sized to the grid and the tick horizon of the
/// last run (allocation happens when either changes, never per tick).
#[derive(Clone, Debug, Default)]
pub struct RaceScratch {
    /// As `space::Scratch::stay`, set for the look.
    pub stay: Option<u32>,
    stamp: u32,
    claimed: Vec<u32>,
    laid: Vec<u32>,
    laid_at: Vec<u16>,
    laid_by: Vec<u8>,
    /// Cells to claim, by tick: `cell | racer << 24`.
    buckets: Vec<Vec<u32>>,
    /// The samples of the lines of one run: `cell | racer << 24`, and their tick.
    samples: Vec<(u32, u16)>,
}

impl RaceScratch {
    fn fit(&mut self, cells: usize, ticks: usize) {
        if self.claimed.len() != cells {
            self.claimed = vec![0; cells];
            self.laid = vec![0; cells];
            self.laid_at = vec![0; cells];
            self.laid_by = vec![0; cells];
        }
        if self.buckets.len() != ticks {
            self.buckets = vec![Vec::new(); ticks];
        }
    }
}

/// The cells a line passes through, with the tick (clamped to the race) it
/// passes each, sampled twice per cell.
fn samples(grid: &Grid, max_ticks: usize, leg: &Laid, mut each: impl FnMut(usize, u16)) {
    let length = leg.from.distance(leg.to);
    let count = ((length / (grid.coarse_side() * 0.5)).ceil() as usize).max(1);
    for i in 0..=count {
        let t = i as f32 / count as f32;
        let tick =
            (leg.tick_from + (leg.tick_to - leg.tick_from) * t).clamp(0.0, max_ticks as f32 - 1.0);
        each(grid.coarse_of(leg.from.lerp(leg.to, t)), tick as u16);
    }
}

/// Run the race over `space`: `costs[r]` is the ticks racer `r` needs to cross
/// a coarse cell, `lines` the lines ridden (each leg tagged with its racer).
/// Returns the cells each racer reached first, before tick `horizon` (and
/// `max_ticks`, `[tuning.search] race_max_ticks`); on a tie the lower index
/// wins.
#[cfg_attr(feature = "profiling", inline(never))]
pub fn run(
    space: &Space,
    scratch: &mut RaceScratch,
    costs: &[u16],
    lines: &[Laid],
    horizon: u32,
    max_ticks: usize,
) -> Cells {
    let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Race);
    debug_assert!(costs.len() <= MAX_RACERS);
    let grid = space.grid();
    let max_ticks = max_ticks.clamp(1, TICKS_CEILING);
    scratch.fit(grid.coarse_cells(), max_ticks);
    let horizon = (horizon as usize).min(max_ticks);
    scratch.stamp += 1;
    let stamp = scratch.stamp;
    let free_at = space.coarse();
    let dies: &[u16] = scratch.stay.map_or(&[], |_| space.coarse_dies());
    let stay = scratch.stay.unwrap_or(0);
    let end_of = |cell: usize| dies.get(cell).copied().unwrap_or(NEVER);
    let mut pending = 0usize;
    // Sample every line once.
    scratch.samples.clear();
    for leg in lines {
        samples(grid, max_ticks, leg, |cell, tick| {
            scratch
                .samples
                .push((cell as u32 | (leg.owner as u32) << CELL_BITS, tick));
        });
    }
    // Lay every line first (its cells close behind the rider), then seed the
    // claims, so the order of the lines never matters to the result.
    for &(entry, tick) in &scratch.samples {
        let cell = (entry & CELL_MASK) as usize;
        if scratch.laid[cell] != stamp || tick < scratch.laid_at[cell] {
            scratch.laid[cell] = stamp;
            scratch.laid_at[cell] = tick;
            scratch.laid_by[cell] = (entry >> CELL_BITS) as u8;
        }
    }
    // The buckets are empty here: a run ends only when every entry it pushed
    // has been taken out and its bucket cleared.
    debug_assert!(scratch.buckets.iter().all(Vec::is_empty));
    for &(entry, tick) in &scratch.samples {
        if usize::from(tick) < horizon {
            scratch.buckets[usize::from(tick)].push(entry);
            pending += 1;
        }
    }
    let mut cells = [0u32; MAX_RACERS];
    let mut tick = 0;
    while pending > 0 && tick < horizon {
        let batch = std::mem::take(&mut scratch.buckets[tick]);
        pending -= batch.len();
        for &entry in &batch {
            let cell = (entry & CELL_MASK) as usize;
            let r = (entry >> CELL_BITS) as usize;
            if scratch.claimed[cell] == stamp {
                continue;
            }
            scratch.claimed[cell] = stamp;
            cells[r] += u32::from(lasts(end_of(cell), tick as u32, stay));
            let arrive = tick + usize::from(costs[r]);
            if arrive >= horizon {
                continue;
            }
            for next in grid.around(cell) {
                if scratch.claimed[next] == stamp
                    || usize::from(free_at[next]) > arrive
                    || !lasts(end_of(next), arrive as u32, 0)
                {
                    continue;
                }
                let closed = scratch.laid[next] == stamp
                    && (usize::from(scratch.laid_by[next]) == r
                        || arrive >= usize::from(scratch.laid_at[next]));
                if !closed {
                    scratch.buckets[arrive].push(next as u32 | (r as u32) << CELL_BITS);
                    pending += 1;
                }
            }
        }
        let mut batch = batch;
        batch.clear();
        scratch.buckets[tick] = batch;
        tick += 1;
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walls(half: f32) -> Vec<[f32; 4]> {
        vec![
            [-half, -half, half, -half],
            [half, -half, half, half],
            [half, half, -half, half],
            [-half, half, -half, -half],
        ]
    }

    /// A rider standing still at `(x, y)`: a line of no length.
    fn stand(owner: usize, x: f32, y: f32) -> Laid {
        let at = Vec2::new(x, y);
        Laid {
            owner,
            from: at,
            to: at,
            tick_from: 0.0,
            tick_to: 0.0,
        }
    }

    #[test]
    fn the_nearer_rider_owns_more_of_the_room() {
        let space = Space::build(
            &crate::space::Grid::DEFAULT,
            &shared::TickParams::DEFAULT,
            &walls(400.0),
            &[],
        );
        let mut scratch = RaceScratch::default();
        let lines = [stand(0, -300.0, 0.0), stand(1, 100.0, 0.0)];
        let cells = run(&space, &mut scratch, &[13, 13], &lines, u32::MAX, 2048);
        assert!(cells[1] > cells[0], "{cells:?}");
        assert!(cells[0] > 0);
    }

    #[test]
    fn a_line_walls_off_riders_that_arrive_late() {
        let space = Space::build(
            &crate::space::Grid::DEFAULT,
            &shared::TickParams::DEFAULT,
            &walls(400.0),
            &[],
        );
        let mut scratch = RaceScratch::default();
        let foe = stand(1, 300.0, 0.0);
        let open = run(
            &space,
            &mut scratch,
            &[13, 13],
            &[stand(0, 0.0, -300.0), foe],
            u32::MAX,
            2048,
        );
        // A line from the bot's side across to the north wall, ridden at once,
        // seals the foe in the east half.
        let line = Laid {
            owner: 0,
            from: Vec2::new(0.0, -300.0),
            to: Vec2::new(0.0, 400.0),
            tick_from: 0.0,
            tick_to: 1.0,
        };
        let cut = run(
            &space,
            &mut scratch,
            &[13, 13],
            &[line, foe],
            u32::MAX,
            2048,
        );
        assert!(cut[1] < open[1], "{cut:?} vs {open:?}");
    }

    #[test]
    fn a_horizon_hands_out_only_what_is_reached_before_it() {
        let space = Space::build(
            &crate::space::Grid::DEFAULT,
            &shared::TickParams::DEFAULT,
            &walls(1000.0),
            &[],
        );
        let mut scratch = RaceScratch::default();
        let lines = [stand(0, -500.0, 0.0), stand(1, 500.0, 0.0)];
        let all = run(&space, &mut scratch, &[13, 13], &lines, u32::MAX, 2048);
        let near = run(&space, &mut scratch, &[13, 13], &lines, 130, 2048);
        assert!(near[0] < all[0] && near[1] < all[1], "{near:?} vs {all:?}");
        // About a diamond of ten cells' radius each.
        assert!((150..=250).contains(&near[0]), "{near:?}");
        // The buckets are left empty for the next run.
        assert_eq!(
            run(&space, &mut scratch, &[13, 13], &lines, u32::MAX, 2048),
            all
        );
    }
}
