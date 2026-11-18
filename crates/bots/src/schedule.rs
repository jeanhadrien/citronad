//! Decision scheduling and graceful degradation.

use bevy_ecs::prelude::Resource;

#[derive(Resource, Clone, Copy, Debug)]
pub struct SchedulerConfig {
    /// `false` decides every tick (tests/tuning); `true` staggers by epoch.
    pub enabled: bool,
    /// Non-zero overrides every bot's reaction-based epoch.
    pub base_epoch_ticks: u32,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            base_epoch_ticks: 0,
        }
    }
}

/// Level-of-detail tier. Degradation may shrink planning work (flood size,
/// horizon, variety) but never physics. The thresholds and limits of each tier
/// are in the roster's tuning (`tuning::Tiers`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Full,
    T1,
    T2,
}

/// How much thinking one look gets, for the lab's per-level counters
/// (`Decision::level`). Today there are two; the attention levels of
/// `plans/bot-performance.md` (Reflex, Tactical) join it and the counters need
/// no other change: add a variant, `ALL`, `index` and `name`, and return it
/// from `Brain::act`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// A cadence look in a world with no news: the plan is kept.
    Skip,
    Full,
}

impl Level {
    /// Every level, cheapest first.
    pub const ALL: [Level; 2] = [Level::Skip, Level::Full];

    /// Position in [`Level::ALL`], the slot of a per-level counter.
    pub fn index(self) -> usize {
        match self {
            Level::Skip => 0,
            Level::Full => 1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Skip => "skip",
            Level::Full => "full",
        }
    }
}

/// The single redecide predicate. `enabled=false` decides every tick; otherwise
/// the global override wins, else each bot's reaction period phase-shifts by
/// its slot so expensive work is spread across ticks.
pub fn should_redecide(
    config: &SchedulerConfig,
    tick: u32,
    slot_index: usize,
    reaction_ticks: u32,
) -> bool {
    if !config.enabled {
        return true;
    }
    let epoch = period(config, reaction_ticks);
    tick % epoch == (slot_index as u32) % epoch
}

/// Ticks between two looks on the cadence.
pub fn period(config: &SchedulerConfig, reaction_ticks: u32) -> u32 {
    if !config.enabled {
        1
    } else if config.base_epoch_ticks > 0 {
        config.base_epoch_ticks
    } else {
        reaction_ticks.max(1)
    }
}
