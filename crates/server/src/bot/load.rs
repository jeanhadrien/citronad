//! What the server does about the bots' CPU: parallel looks on the dedicated
//! server ([`BotThreads`]; never on the embedded host, a `game::bot::BotFan`)
//! and the env switch of the load valve (`game::bot::BotValve`). Both are
//! runner inputs to `bots::drive::drive_with`; the planner knows neither the
//! threads nor a clock.

use bevy::prelude::*;
use bots::drive::{Fan, Job};
use game::bot::BotValve;

/// Env var that turns the valve off (`off`; unset, empty or `on`: on). A
/// deployment setting: a benchmark turns it off so the bots' work does not
/// follow the machine's speed.
pub const VALVE_ENV: &str = "BOT_VALVE";

/// The valve [`VALVE_ENV`] asks for: `Ok(Some(off))` for `off`, `Ok(None)`
/// (keep the default, on) when unset, empty or `on`; any other value is an
/// error naming the variable.
pub fn valve_from_env() -> Result<Option<BotValve>, String> {
    let value = std::env::var(VALVE_ENV).unwrap_or_default();
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "on" => Ok(None),
        "off" => Ok(Some(BotValve::off())),
        other => Err(format!("{VALVE_ENV}={other:?}: expected on or off")),
    }
}

/// Threads the bots' looks run on (rayon), inserted as a `game::bot::BotFan`.
/// Absent on the embedded host: the looks then run in the system, in order.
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
