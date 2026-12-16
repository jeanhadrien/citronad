//! Per-kernel cost counters, for measuring only. Without the `timing` and
//! `tracy` features every item here is empty and optimises away, so the
//! planner stays free of any clock. With `timing`, a [`Timer`] adds the time
//! of its scope to a global counter; the lab prints them (`report`) after a
//! run. With `tracy`, the same timer opens a Tracy zone named after its
//! kernel (the per-step kernels excepted: millions of zones a second), so one
//! instrumentation point feeds both the totals and the timeline. Times are
//! inclusive (a flood inside an evaluation counts in both) and never feed a
//! decision.

/// What a counter times.
#[derive(Clone, Copy, Debug)]
pub enum Kernel {
    /// `Atlas::new`: index, facts, room grid.
    Atlas,
    /// `planner::evaluate`: one candidate, flood and strip included.
    Evaluate,
    /// `Space::measure`: one flood.
    Flood,
    /// `race::run`.
    Race,
    /// `Rollout::new`: neighbours and the gathered box.
    RolloutNew,
    /// `planner::first_death`: a rollout from start to end.
    Rollout,
    /// `Space::measure`: laying the path and its hug, before the fill.
    Lay,
    /// `Atlas::new`: the segment index.
    Index,
    /// `Atlas::new`: the room grid.
    Room,
    /// `drive`: the world snapshot.
    Snapshot,
    /// `strategy::Map::build`: the strategic map.
    Strategy,
    /// `Space::distances`: the way to a zone goal's place.
    Field,
    /// One rollout step: the legs of the stepped trails.
    StepLegs,
    /// One rollout step: what each rider senses.
    StepSense,
    /// One rollout step: the physics.
    StepPhysics,
    /// A rollout splits its stepped trails into stable and changing legs.
    StepSplit,
    /// Work counts, not times: rollouts' stepped riders, culled statics, steps,
    /// dynamic legs (summed over steps), flood cells expanded.
    Riders,
    Statics,
    Steps,
    Dynamic,
    Cells,
    /// Looks of a bot with a strategic map, and those with a cut point to aim at.
    MapLooks,
    Cuts,
}

/// Number of counters.
#[cfg(feature = "timing")]
const KERNELS: usize = 23;

impl Kernel {
    #[cfg(feature = "timing")]
    const ALL: [Self; KERNELS] = [
        Self::Atlas,
        Self::Evaluate,
        Self::Flood,
        Self::Race,
        Self::RolloutNew,
        Self::Rollout,
        Self::Lay,
        Self::Index,
        Self::Room,
        Self::Snapshot,
        Self::Strategy,
        Self::Field,
        Self::StepLegs,
        Self::StepSense,
        Self::StepPhysics,
        Self::StepSplit,
        Self::Riders,
        Self::Statics,
        Self::Steps,
        Self::Dynamic,
        Self::Cells,
        Self::MapLooks,
        Self::Cuts,
    ];
}

#[cfg(feature = "timing")]
mod on {
    use super::Kernel;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    static NANOS: [AtomicU64; super::KERNELS] = [const { AtomicU64::new(0) }; super::KERNELS];
    static CALLS: [AtomicU64; super::KERNELS] = [const { AtomicU64::new(0) }; super::KERNELS];

    /// Adds the time since `started` to a timer.
    pub(super) fn add(kernel: Kernel, started: Instant) {
        let at = kernel as usize;
        NANOS[at].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        CALLS[at].fetch_add(1, Relaxed);
    }

    /// Adds `n` to a work counter.
    pub fn count(kernel: Kernel, n: u64) {
        CALLS[kernel as usize].fetch_add(1, Relaxed);
        NANOS[kernel as usize].fetch_add(n, Relaxed);
    }

    /// Every counter so far: its name (lower case), calls, and its total
    /// (nanoseconds for a timer, the work count for a work counter), and
    /// whether it is a work counter.
    pub fn totals() -> Vec<(String, u64, u64, bool)> {
        Kernel::ALL
            .iter()
            .map(|&kernel| {
                (
                    format!("{kernel:?}").to_lowercase(),
                    CALLS[kernel as usize].load(Relaxed),
                    NANOS[kernel as usize].load(Relaxed),
                    kernel as usize >= Kernel::Riders as usize,
                )
            })
            .collect()
    }

    /// One line per kernel: calls, total milliseconds, mean microseconds.
    pub fn report() -> String {
        let mut out = String::from("kernel | calls | total ms | mean us\n");
        for kernel in Kernel::ALL {
            let (nanos, calls) = (
                NANOS[kernel as usize].load(Relaxed),
                CALLS[kernel as usize].load(Relaxed),
            );
            let work = kernel as usize >= Kernel::Riders as usize;
            let (total, mean) = if work {
                (nanos as f64, nanos as f64 / calls.max(1) as f64)
            } else {
                (
                    nanos as f64 / 1e6,
                    nanos as f64 / calls.max(1) as f64 / 1000.0,
                )
            };
            out.push_str(&format!(
                "{kernel:?} | {calls} | {total:.0} | {mean:.2}
"
            ));
        }
        out
    }
}

#[cfg(feature = "timing")]
pub use on::{count, report, totals};

/// Times its scope (`timing`) and opens a Tracy zone for it (`tracy`);
/// without either, nothing.
pub struct Timer {
    #[cfg(feature = "timing")]
    timed: (Kernel, std::time::Instant),
    #[cfg(feature = "tracy")]
    _zone: Option<tracy_client::Span>,
}

impl Timer {
    #[inline(always)]
    pub fn start(kernel: Kernel) -> Self {
        let _ = kernel;
        Self {
            #[cfg(feature = "timing")]
            timed: (kernel, std::time::Instant::now()),
            #[cfg(feature = "tracy")]
            _zone: zone(kernel),
        }
    }
}

#[cfg(feature = "timing")]
impl Drop for Timer {
    fn drop(&mut self) {
        on::add(self.timed.0, self.timed.1);
    }
}

/// A Tracy zone for `kernel` while a Tracy client runs; none for the
/// per-step kernels and the work counters.
#[cfg(feature = "tracy")]
fn zone(kernel: Kernel) -> Option<tracy_client::Span> {
    let name = match kernel {
        Kernel::Atlas => "bots::atlas",
        Kernel::Evaluate => "bots::evaluate",
        Kernel::Flood => "bots::flood",
        Kernel::Race => "bots::race",
        Kernel::RolloutNew => "bots::rollout_new",
        Kernel::Rollout => "bots::rollout",
        Kernel::Index => "bots::index",
        Kernel::Room => "bots::room",
        Kernel::Snapshot => "bots::snapshot",
        Kernel::Strategy => "bots::strategy",
        Kernel::Field => "bots::field",
        _ => return None,
    };
    tracy_client::Client::running()
        .map(|client| client.span_alloc(Some(name), "", file!(), line!(), 0))
}

#[cfg(not(feature = "timing"))]
mod off {
    use super::Kernel;

    #[inline(always)]
    pub fn count(_: Kernel, _: u64) {}
}

#[cfg(not(feature = "timing"))]
pub use off::count;
