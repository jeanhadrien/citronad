//! What the server does about the bots' CPU: parallel looks on the dedicated
//! server ([`BotThreads`]; never on the embedded host) and a load valve
//! ([`BotValve`]) that caps the bots' detail level when planning runs long.
//! Both are runner inputs to `bots::drive::drive_with`; the planner knows
//! neither the threads nor a clock.

use bevy::prelude::*;
use bots::drive::{Fan, Job};
use bots::schedule::Level;

/// Moving average of a tick's bot time (ms) above which the cap steps down.
pub const VALVE_HIGH_MS: f32 = 3.0;
/// ... and below which it steps back up. Well under the high mark: hysteresis.
pub const VALVE_LOW_MS: f32 = 1.2;
/// Weight of a new sample in the moving average (about 32 looking ticks).
pub const VALVE_ALPHA: f32 = 1.0 / 32.0;
/// Fewest ticks between two changes of the cap, so the average can settle.
pub const VALVE_HOLD_TICKS: u32 = 240;
/// The lowest level the valve allows: Reflex still sees walls and trails.
pub const VALVE_FLOOR: Level = Level::Reflex;
/// Env var that turns the valve off (`off`; unset, empty or `on`: on). A
/// deployment setting: a benchmark turns it off so the bots' work does not
/// follow the machine's speed.
pub const VALVE_ENV: &str = "BOT_VALVE";

/// Threads the bots' looks run on (rayon). Absent on the embedded host: the
/// looks then run in the system, in order.
#[derive(Resource)]
pub struct BotThreads(rayon::ThreadPool);

impl BotThreads {
    /// A pool of `BOT_THREADS` threads (default: the cores, at most
    /// [`Self::MAX_DEFAULT`]); none when that is below 2 or the pool fails.
    pub fn from_env() -> Option<Self> {
        let threads = std::env::var("BOT_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map_or(1, usize::from)
                    .min(Self::MAX_DEFAULT)
            });
        if threads < 2 {
            return None;
        }
        match rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("bot-look-{i}"))
            .build()
        {
            Ok(pool) => {
                info!(threads, "Bot looks run in parallel");
                Some(Self(pool))
            }
            Err(error) => {
                warn!(%error, "Bot look threads unavailable; looks run in order");
                None
            }
        }
    }

    /// Default cap of the pool: the server's other threads need cores too.
    pub const MAX_DEFAULT: usize = 4;
}

impl Fan for BotThreads {
    fn each(&self, jobs: &mut [Job<'_>], work: &(dyn Fn(&mut Job<'_>) + Sync)) {
        use rayon::prelude::*;
        self.0.install(|| jobs.par_iter_mut().for_each(work));
    }
}

/// Caps the detail level of every bot from the measured cost of a tick's
/// looks (snapshot, atlas and looks): a moving average with hysteresis.
#[derive(Resource, Debug)]
pub struct BotValve {
    cap: Level,
    average_ms: f32,
    since_change: u32,
    /// Off: the cap stays `Full`, the bots keep their own level.
    enabled: bool,
    /// Looking ticks planned under a cap below `Full`.
    capped_ticks: u64,
}

impl Default for BotValve {
    fn default() -> Self {
        Self {
            cap: Level::Full,
            average_ms: 0.0,
            since_change: VALVE_HOLD_TICKS,
            enabled: true,
            capped_ticks: 0,
        }
    }
}

impl BotValve {
    /// A valve that never caps (the average is still kept).
    pub fn off() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// The valve [`VALVE_ENV`] asks for: `Ok(Some(off))` for `off`,
    /// `Ok(None)` (keep the default, on) when unset, empty or `on`; any other
    /// value is an error naming the variable.
    pub fn from_env() -> Result<Option<Self>, String> {
        let value = std::env::var(VALVE_ENV).unwrap_or_default();
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "on" => Ok(None),
            "off" => Ok(Some(Self::off())),
            other => Err(format!("{VALVE_ENV}={other:?}: expected on or off")),
        }
    }

    /// Whether the valve may cap at all.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Looking ticks planned under a cap (below `Full`) so far: a run that
    /// was capped says so.
    pub fn capped_ticks(&self) -> u64 {
        self.capped_ticks
    }

    /// The highest level a look may plan at now.
    pub fn cap(&self) -> Level {
        self.cap
    }

    /// The moving average of a looking tick's bot time, in ms.
    pub fn average_ms(&self) -> f32 {
        self.average_ms
    }

    /// A tick with looks took `ms`. Returns the new cap when it changed.
    pub fn observe(&mut self, ms: f32) -> Option<Level> {
        if self.cap < Level::Full {
            self.capped_ticks += 1;
        }
        self.average_ms += VALVE_ALPHA * (ms - self.average_ms);
        if !self.enabled {
            return None;
        }
        self.since_change = self.since_change.saturating_add(1);
        if self.since_change < VALVE_HOLD_TICKS {
            return None;
        }
        let next = if self.average_ms > VALVE_HIGH_MS && self.cap > VALVE_FLOOR {
            lower(self.cap)
        } else if self.average_ms < VALVE_LOW_MS && self.cap < Level::Full {
            higher(self.cap)
        } else {
            return None;
        };
        self.cap = next;
        self.since_change = 0;
        Some(next)
    }
}

fn lower(level: Level) -> Level {
    match level {
        Level::Full => Level::Tactical,
        _ => Level::Reflex,
    }
}

fn higher(level: Level) -> Level {
    match level {
        Level::Reflex => Level::Tactical,
        _ => Level::Full,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_valve_steps_down_when_slow_and_up_when_quiet_with_hysteresis() {
        let mut valve = BotValve::default();
        let mut changes = Vec::new();
        for _ in 0..2000 {
            if let Some(cap) = valve.observe(5.0) {
                changes.push(cap);
            }
        }
        // One step per hold, never below the floor.
        assert_eq!(changes, [Level::Tactical, Level::Reflex]);
        // Between the marks nothing moves.
        for _ in 0..2000 {
            assert_eq!(valve.observe(2.0), None);
        }
        assert_eq!(valve.cap(), Level::Reflex);
        let mut changes = Vec::new();
        for _ in 0..2000 {
            if let Some(cap) = valve.observe(0.5) {
                changes.push(cap);
            }
        }
        assert_eq!(changes, [Level::Tactical, Level::Full]);
    }

    #[test]
    fn a_valve_turned_off_never_caps_and_counts_no_capped_tick() {
        let mut valve = BotValve::off();
        for _ in 0..5000 {
            assert_eq!(valve.observe(50.0), None);
        }
        assert_eq!((valve.cap(), valve.capped_ticks()), (Level::Full, 0));
        let mut on = BotValve::default();
        for _ in 0..5000 {
            on.observe(50.0);
        }
        assert!(on.capped_ticks() > 0);
    }

    #[test]
    fn an_idle_valve_never_caps() {
        let mut valve = BotValve::default();
        for _ in 0..5000 {
            assert_eq!(valve.observe(0.4), None);
        }
        assert_eq!(valve.cap(), Level::Full);
    }
}
