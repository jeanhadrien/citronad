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

/// How much thinking one look gets (`Decision::level`, counted per level by the
/// lab): see `crate::attention` for how a look picks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// A cadence look in a world with no news: the plan is kept.
    Skip,
    /// Open space, nothing near: rays, one small flood, one rollout of the
    /// plan being followed.
    Reflex,
    /// Riders near but no fight: the usual candidates at reduced variety, no
    /// territory race.
    Tactical,
    /// Everything.
    Full,
}

impl Level {
    /// Every level, cheapest first.
    pub const ALL: [Level; 4] = [Level::Skip, Level::Reflex, Level::Tactical, Level::Full];

    /// Position in [`Level::ALL`], the slot of a per-level counter.
    pub fn index(self) -> usize {
        match self {
            Level::Skip => 0,
            Level::Reflex => 1,
            Level::Tactical => 2,
            Level::Full => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Skip => "skip",
            Level::Reflex => "reflex",
            Level::Tactical => "tactical",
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
