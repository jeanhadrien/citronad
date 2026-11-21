//! The planner's global constants: one `[tuning]` table per roster file,
//! shared by every build of the file and part of each build's rating id.
//!
//! Every key is required: the file is the source of truth, there are no
//! defaults in code. Values are read as written (no range checks).

use serde::{Deserialize, Serialize};

use crate::schedule::Tier;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tuning {
    pub room: Room,
    pub search: Search,
    pub engage: Engage,
    pub target: Target,
    pub bold: Bold,
    pub cut: Cut,
    pub lanes: Lanes,
    pub heat: Heat,
    pub artist: Artist,
    pub tiers: Tiers,
    pub replan: Replan,
    pub levels: Levels,
    pub budget: Budget,
    pub strategy: Strategic,
}

/// The strategic map (`crate::strategy`): built on a slower cadence for all
/// the riders, read by the far-field terms of the planner.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strategic {
    /// Ticks between two builds of the map (it is also rebuilt whenever the set
    /// of riders alive changes); 0 = no map, the strategic terms read nothing.
    pub cadence: u32,
    /// A coarse cell still shut after this many ticks counts as wall for the
    /// chokepoints and chambers.
    pub block_ticks: u32,
    /// A chokepoint is a seal of a rider when closing it leaves the rider at
    /// most this many coarse cells; `seals_kept` tightest ones are kept.
    pub seal_max: u32,
    pub seals_kept: usize,
    /// A cut point further than this from the bot (units) is not a waypoint.
    pub waypoint_range: f32,
    /// A bot closer than this many coarse cells to its cut point has arrived:
    /// the waypoint term reads nothing.
    pub arrive_cells: f32,
    /// Ticks the arrival field spreads over (the map's horizon). A large arena
    /// may need more; a cell nobody reaches in time is nobody's.
    pub max_ticks: u32,
}

/// Work budget of one tick (`crate::drive`), a last resort: when the looks a
/// tick admits would cost more than `units`, cadence looks wait (at most
/// `max_defer` ticks each); a look with a turn due never waits. A look
/// costs the units of the level its bot last planned at.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    /// Units per tick; 0 = no budget (every look is admitted).
    pub units: u32,
    /// Cost of a look at Reflex, Tactical and Full.
    pub reflex: u32,
    pub tactical: u32,
    pub full: u32,
    /// Ticks the budget may hold a cadence look back, at most.
    pub max_defer: u32,
}

impl Budget {
    /// Whether a budget is set.
    pub fn on(&self) -> bool {
        self.units > 0
    }

    /// What a look at `level` costs.
    pub fn cost(&self, level: crate::schedule::Level) -> u32 {
        use crate::schedule::Level;
        match level {
            Level::Skip => 0,
            Level::Reflex => self.reflex,
            Level::Tactical => self.tactical,
            Level::Full => self.full,
        }
    }
}

/// Detail levels (`crate::attention`): how much a look that plans anew thinks,
/// picked from what the atlas shows, cheapest first.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Levels {
    /// A bot that fights, with a rider within this many units, looks Full.
    pub fight_range: f32,
    /// A rider the bot can meet (distance over the two paces) no sooner than
    /// this many ticks is far enough for a Reflex look.
    pub reflex_contact: f32,
    /// The same for a bot that does not fight (an artist): only a rider this
    /// close takes it out of Reflex.
    pub reflex_contact_calm: f32,
    /// Cells the one flood of a Reflex look may cover.
    pub reflex_flood_cap: u32,
    /// Richest variety of a Tactical look.
    pub tactical_variety: u32,
    /// A build needs at least this much variety to reach Full; below it,
    /// Tactical is the highest level (difficulty caps the level).
    pub full_variety: u32,
}

/// Replan on news (`crate::news`): at a cadence look a bot whose world shows
/// nothing new keeps its plan. A build whose `reaction_ticks` reaches
/// `max_stale` never skips.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replan {
    /// Riders within this many units of the bot (when it planned) are watched
    /// for news: a turn, a death, a spawn, a change of speed band.
    pub radius: f32,
    /// The same radius for an artist: it looks every few ticks to keep its
    /// figure, so a smaller watch keeps most of those looks cheap.
    pub artist_radius: f32,
    /// A plan this many ticks old (or older) is replaced at the next look.
    pub max_stale: u32,
    /// The look after the next must still fall within this share of the plan's
    /// horizon: a plan only vouches for the ticks it was verified over, so
    /// skipping a look is allowed while `age + period <= horizon_share * horizon`.
    pub horizon_share: f32,
    /// Obstacles closer than this many ticks straight ahead are never a quiet
    /// world: close quarters need every look.
    pub calm_ticks: f32,
    /// An artist looks every time while its next planned turn is at most this
    /// many ticks away: the plan times the turn from the speed it assumed, and
    /// the figure wants the leg to the unit.
    pub turn_watch: u32,
    /// The bot's own position (units) and target speed (multiplier) may be this
    /// far off what its plan's rollout predicted.
    pub drift: f32,
    pub drift_speed: f32,
    /// Width of a speed band, in speed multiplier.
    pub speed_step: f32,
    /// Round heat bands per unit of heat: crossing one is news.
    pub heat_bands: f32,
}

/// Room and safety.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Room {
    /// Cells of room a bot wants around it; smaller regions are pockets. An
    /// opponent is sealed under a quarter of it (in coarse cells).
    pub need_cells: f32,
    /// Free ticks ahead of the end pose that count as fully clear.
    pub clear_ticks: f32,
    /// Slowest cruise assumed when tracing a line (a rider that just turned).
    pub min_cruise: f32,
    /// Rubber kept in reserve when the burn is judged against what is left.
    pub rubber_slack: f32,
    /// Riders further than `rollout_reach` units per tick of the window, plus
    /// `rollout_margin`, are left out of a physics check.
    pub rollout_reach: f32,
    pub rollout_margin: f32,
    /// Neighbours within that radius stepped through the physics, nearest
    /// first; the others ride straight on as ghosts (their trails grow, they
    /// stop where their road ends, never grind, turn or die). A number at
    /// least the riders in reach steps every one of them.
    pub rollout_stepped: usize,
}

/// How many candidates get the costly checks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// Candidates the physics may check, best first, before giving up.
    pub verify_top: usize,
    /// Candidates (best first, plus riding straight) that get the territory race.
    pub race_top: usize,
    /// Ticks ahead the race looks.
    pub race_ticks: f32,
    /// Best lines whose effect on the target's replies is checked, and how
    /// close the target must be for it.
    pub reply_top: usize,
    pub reply_range: f32,
    /// Perception: a bot reasons only about riders within `perception_range`
    /// units, the `perception_foes` nearest of them (at most `MAX_RACERS - 1`).
    /// Trails are always all considered; this limits riders, not collision.
    pub perception_range: f32,
    pub perception_foes: usize,
    /// The territory race is the local fight: only the `race_foes` nearest
    /// foes run in it (the far field is the strategic map's).
    pub race_foes: usize,
    /// Latest tick at which the race still hands out a cell: what nobody
    /// reaches sooner is left to the strategic map's far field. Cheaper the
    /// smaller; the whole arena takes about 1000.
    pub race_horizon: u32,
    /// Ticks the race's buckets cover: arrivals past it are dropped and
    /// `race_horizon` is cut to it. A large arena may need more.
    pub race_max_ticks: u32,
}

/// Engagement: heading towards the nearest opponent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engage {
    /// Opponents closer than this need no engagement.
    pub range: f32,
    /// Further than `range` by this much, engagement is at its worst.
    pub span: f32,
    /// Headings are told apart in steps of `1 / steps` of cosine.
    pub steps: f32,
    /// Ticks of a bot's life for engagement to count one more time over.
    pub ramp: f32,
    /// Engagement never counts more than this many times its weight.
    pub max: f32,
    /// How much an opponent's speed against the bot's scales engagement.
    pub pace_min: f32,
    pub pace_max: f32,
    /// Territory only matters with an opponent this close (units); it fades
    /// out over `contact_span` further.
    pub contact_near: f32,
    pub contact_span: f32,
}

/// The choice of whom to pressure.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// A target counts as this many logs of cells closer per 1000 units away.
    pub distance: f32,
    /// Logs of cells a target with all its rubber burned is worth.
    pub rubber: f32,
    /// A new target must beat the current one by this much (logs of cells).
    pub stick: f32,
    /// Pressure at which a line counts as an attack (reported mode only).
    pub attack_pressure: f32,
}

/// Lines below the calm risk window, taken only for a kill chance.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bold {
    /// Pressure such a line needs to stay eligible.
    pub pressure: f32,
    /// Heat at which it needs no kill chance at all.
    pub fade: f32,
}

/// Cutting across the target's line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cut {
    /// Ticks to spare at least; full value up to `best_margin`, fading out
    /// over `fade` more.
    pub min_margin: f32,
    pub best_margin: f32,
    pub fade: f32,
    /// How far ahead (ticks) the bot's line is followed when looking for a cut.
    pub ticks: f32,
}

/// Grinding and the lanes beside obstacles.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lanes {
    /// Speed (x base) beyond which more is not worth a detour.
    pub grind_cap: f32,
    /// How close beside an obstacle a grind line is aimed (units).
    pub grind_gap: f32,
    /// Farthest side obstacle (units) a lane towards it is worth planning.
    pub lane_reach: f32,
    /// Margins (units) a late turn ahead of an obstacle is aimed at.
    pub late_gaps: [f32; 2],
}

/// Round heat: bots grow bolder as a round of last rider standing ages.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Heat {
    /// Heat is full `span` ticks after the round began, and rises to `max`.
    pub span: f32,
    pub max: f32,
    /// What a full heat adds to the fight weights and the risk.
    pub pressure: f32,
    pub control: f32,
    pub engage: f32,
    pub risk: f32,
    /// Share of room, margin (`wear`) and rubber's price (`rubber`) a heat
    /// takes off, starting at heat `wear_at` and full one heat later.
    pub wear: f32,
    pub rubber: f32,
    pub wear_at: f32,
}

/// The artist's figure rating.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artist {
    /// What the figure turned the other way costs in rating.
    pub mirror_cost: f32,
    /// A leg this much (units) off the stride still counts as on it.
    pub slack: f32,
}

/// Level of detail by load: with more riders alive, every bot plans less.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tiers {
    /// Riders alive from which `t1`, then `t2`, apply.
    pub t1_riders: usize,
    pub t2_riders: usize,
    /// A build with at least this variety (the top builds) is always at the
    /// `full` tier, whatever the load (a pinned tier still wins).
    pub top_variety: u32,
    pub full: Limits,
    pub t1: Limits,
    pub t2: Limits,
}

/// What one tier lets a bot plan.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Cells a room measurement may flood.
    pub flood_cap: u32,
    /// Longest horizon, in ticks.
    pub max_horizon: u32,
    /// Richest maneuver variety (see `BotKnobs::variety`).
    pub max_variety: u32,
}

impl Tiers {
    /// The tier for `alive` riders, for a build of `variety`: a top build that
    /// fights is always at the full tier, whatever the load (an artist is not).
    pub fn of_load(&self, alive: usize, variety: u32, fights: bool) -> Tier {
        if fights && variety >= self.top_variety {
            Tier::Full
        } else if alive >= self.t2_riders {
            Tier::T2
        } else if alive >= self.t1_riders {
            Tier::T1
        } else {
            Tier::Full
        }
    }

    pub fn limits(&self, tier: Tier) -> Limits {
        match tier {
            Tier::Full => self.full,
            Tier::T1 => self.t1,
            Tier::T2 => self.t2,
        }
    }
}
