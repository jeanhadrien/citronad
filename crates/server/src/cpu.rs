//! CPU time used by the whole process, every thread, for the bench mode.
//!
//! Linux accounts it exactly. Windows' process times are charged by sampling at
//! the clock interrupt, which misses the short bursts of a ticking server (it
//! read a fifth of the main loop's own busy time at 120 Hz), so there the
//! processor's cycle count is read, at the rate measured over the meter's life.

#[cfg(all(windows, target_arch = "x86_64"))]
mod imp {
    use std::arch::x86_64::_rdtsc;
    use std::time::Instant;

    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    use windows_sys::Win32::System::WindowsProgramming::QueryProcessCycleTime;

    /// Turns cycle readings into seconds.
    pub struct CpuMeter {
        since: Instant,
        cycles: u64,
    }

    fn timestamp() -> u64 {
        // SAFETY: every x86_64 processor has the instruction; it reads a counter.
        unsafe { _rdtsc() }
    }

    impl Default for CpuMeter {
        fn default() -> Self {
            Self {
                since: Instant::now(),
                cycles: timestamp(),
            }
        }
    }

    impl CpuMeter {
        /// The process's CPU so far, in this meter's unit.
        pub fn read(&self) -> Option<u64> {
            let mut cycles = 0;
            // SAFETY: the current process's pseudo handle and a valid out pointer.
            let ok = unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut cycles) };
            (ok != 0).then_some(cycles)
        }

        /// Seconds of `units`, a difference of two readings.
        pub fn secs(&self, units: u64) -> f64 {
            let rate = (timestamp() - self.cycles) as f64 / self.since.elapsed().as_secs_f64();
            units as f64 / rate
        }
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
mod imp {
    use cpu_time::ProcessTime;

    /// Readings are nanoseconds.
    #[derive(Default)]
    pub struct CpuMeter;

    impl CpuMeter {
        /// The process's CPU so far, in this meter's unit.
        pub fn read(&self) -> Option<u64> {
            let spent = ProcessTime::try_now().ok()?.as_duration();
            u64::try_from(spent.as_nanos()).ok()
        }

        /// Seconds of `units`, a difference of two readings.
        pub fn secs(&self, units: u64) -> f64 {
            units as f64 / 1e9
        }
    }
}

pub(crate) use imp::CpuMeter;
