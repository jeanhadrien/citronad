//! Per-kernel cost counters, for measuring only. Without the `timing`
//! feature every item here is empty and optimises away, so the planner stays
//! free of any clock. With it, a [`Timer`] adds the time of its scope to a
//! global counter; the lab prints them (`report`) after a run. Times are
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
const KERNELS: usize = 22;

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

    /// Times its scope.
    pub struct Timer(Kernel, Instant);

    impl Timer {
        pub fn start(kernel: Kernel) -> Self {
            Self(kernel, Instant::now())
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            let at = self.0 as usize;
            NANOS[at].fetch_add(self.1.elapsed().as_nanos() as u64, Relaxed);
            CALLS[at].fetch_add(1, Relaxed);
        }
    }

    /// Adds `n` to a work counter.
    pub fn count(kernel: Kernel, n: u64) {
        CALLS[kernel as usize].fetch_add(1, Relaxed);
        NANOS[kernel as usize].fetch_add(n, Relaxed);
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
pub use on::{Timer, count, report};

#[cfg(not(feature = "timing"))]
mod off {
    use super::Kernel;

    /// Times nothing.
    pub struct Timer;

    impl Timer {
        #[inline(always)]
        pub fn start(_: Kernel) -> Self {
            Self
        }
    }

    #[inline(always)]
    pub fn count(_: Kernel, _: u64) {}
}

#[cfg(not(feature = "timing"))]
pub use off::{Timer, count};
