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
    pub cut: Cut,
    pub lanes: Lanes,
    pub artist: Artist,
    pub tiers: Tiers,
    pub replan: Replan,
    pub levels: Levels,
    pub budget: Budget,
    pub strategy: Strategic,
    pub team: Team,
    pub intent: Intent,
    pub zones: Zones,
    pub goals: Goals,
}

/// Playing for the bases (`crate::coach`, the zone goals of `crate::intent`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goals {
    /// Seconds between two sets of orders when nothing happens.
    pub cadence_secs: f64,
    /// Team size from which one rider holds, and from which one guards.
    pub hold_from: usize,
    pub guard_from: usize,
    /// Guards more while the base is under attack.
    pub alarm_guards: usize,
    /// An opponent within this many base radii of a base's centre attacks it.
    pub alarm: f32,
    /// Score of a role the personality likes, and of the one already held.
    pub prefer: f32,
    pub keep: f32,
    /// Units of distance to a role's base that cost one point of score.
    pub near: f32,
    /// Weight of the way to the goal's place in a line's score.
    pub pull: f32,
    /// Weight of riding tight (the flood's hug) inside that place.
    pub hug: f32,
    /// Survival score a bot on a zone goal gives up for it, at least.
    pub risk: f32,
    /// Share of the grind weight it keeps.
    pub grind: f32,
    /// Share of a base's radius a holder or breacher aims inside.
    pub core: f32,
    /// A guard's post: base radii from the centre towards the opponent, and
    /// radius of the post.
    pub post: f32,
    pub leash: f32,
    /// A cell shut for longer than this many seconds is wall on the way there.
    pub block_secs: f64,
    /// `cadence_secs` and `block_secs` in ticks (`Tuning::at`); not part of
    /// the file.
    #[serde(skip)]
    pub cadence: u32,
    #[serde(skip)]
    pub block_ticks: u32,
}

/// Keeping inside lethal zones (`crate::zones`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zones {
    /// Units a bot keeps inside a lethal edge.
    pub margin: f32,
    /// Room counts only if it stays inside a closing edge this many seconds
    /// after the bot gets there.
    pub room_secs: f64,
    /// `room_secs` in ticks (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub room_ticks: u32,
}

/// Choosing what a bot is after (`crate::intent`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    /// Seconds between two picks of the steering goal; 0 = at every look.
    pub cadence_secs: f64,
    /// `cadence_secs` in ticks (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub cadence: u32,
}

/// Playing in a team.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    /// Score a line loses when it would cross a teammate's path ahead of it
    /// (within the `[tuning.cut]` margins). Above the survival terms' usual
    /// spread, so only a line that keeps the bot alive is worth it.
    pub cut_cost: f32,
}

/// The strategic map (`crate::strategy`): built on a slower cadence for all
/// the riders, read by the far-field terms of the planner.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strategic {
    /// Seconds between two builds of the map (it is also rebuilt whenever the
    /// set of riders alive changes); 0 = no map, the strategic terms read
    /// nothing.
    pub cadence_secs: f64,
    /// A coarse cell still shut after this many seconds counts as wall for the
    /// chokepoints and chambers.
    pub block_secs: f64,
    /// A chokepoint is a seal of a rider when closing it leaves the rider at
    /// most this many coarse cells; `seals_kept` tightest ones are kept.
    pub seal_max: u32,
    pub seals_kept: usize,
    /// A cut point further than this from the bot (units) is not a waypoint.
    pub waypoint_range: f32,
    /// A bot closer than this many coarse cells to its cut point has arrived:
    /// the waypoint term reads nothing.
    pub arrive_cells: f32,
    /// Seconds the arrival field spreads over (the map's horizon). A large
    /// arena may need more; a cell nobody reaches in time is nobody's.
    pub max_secs: f64,
    /// `cadence_secs`, `block_secs` and `max_secs` in ticks of the session's
    /// rate (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub cadence: u32,
    #[serde(skip)]
    pub block_ticks: u32,
    #[serde(skip)]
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
    /// Seconds the budget may hold a cadence look back, at most.
    pub max_defer_secs: f64,
    /// `max_defer_secs` in ticks (`Tuning::at`); not part of the file.
    #[serde(skip)]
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
    /// this many seconds is far enough for a Reflex look.
    pub reflex_contact_secs: f64,
    /// The same for a bot that does not fight (an artist): only a rider this
    /// close takes it out of Reflex.
    pub reflex_contact_calm_secs: f64,
    /// Cells the one flood of a Reflex look may cover.
    pub reflex_flood_cap: u32,
    /// Richest variety of a Tactical look.
    pub tactical_variety: u32,
    /// A build needs at least this much variety to reach Full; below it,
    /// Tactical is the highest level (difficulty caps the level).
    pub full_variety: u32,
    /// `reflex_contact_secs` and `reflex_contact_calm_secs` in ticks
    /// (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub reflex_contact: f32,
    #[serde(skip)]
    pub reflex_contact_calm: f32,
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
    /// A plan this many seconds old (or older) is replaced at the next look.
    pub max_stale_secs: f64,
    /// The look after the next must still fall within this share of the plan's
    /// horizon: a plan only vouches for the ticks it was verified over, so
    /// skipping a look is allowed while `age + period <= horizon_share * horizon`.
    pub horizon_share: f32,
    /// Obstacles closer than this many seconds straight ahead are never a quiet
    /// world: close quarters need every look.
    pub calm_secs: f64,
    /// An artist looks every time while its next planned turn is at most this
    /// many seconds away: the plan times the turn from the speed it assumed,
    /// and the figure wants the leg to the unit.
    pub turn_watch_secs: f64,
    /// The bot's own position (units) and target speed (multiplier) may be this
    /// far off what its plan's rollout predicted.
    pub drift: f32,
    pub drift_speed: f32,
    /// Width of a speed band, in speed multiplier.
    pub speed_step: f32,
    /// `max_stale_secs`, `calm_secs` and `turn_watch_secs` in ticks
    /// (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub max_stale: u32,
    #[serde(skip)]
    pub calm_ticks: f32,
    #[serde(skip)]
    pub turn_watch: u32,
}

/// Room and safety.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Room {
    /// Cells of room a bot wants around it; smaller regions are pockets. An
    /// opponent is sealed under a quarter of it (in coarse cells).
    pub need_cells: f32,
    /// Free seconds ahead of the end pose that count as fully clear.
    pub clear_secs: f64,
    /// Slowest cruise assumed when tracing a line (a rider that just turned).
    pub min_cruise: f32,
    /// Rubber kept in reserve when the burn is judged against what is left.
    pub rubber_slack: f32,
    /// Riders further than `rollout_reach_per_sec` units per second of the
    /// window, plus `rollout_margin`, are left out of a physics check.
    pub rollout_reach_per_sec: f64,
    pub rollout_margin: f32,
    /// Neighbours within that radius stepped through the physics, nearest
    /// first; the others ride straight on as ghosts (their trails grow, they
    /// stop where their road ends, never grind, turn or die). A number at
    /// least the riders in reach steps every one of them.
    pub rollout_stepped: usize,
    /// `clear_secs` in ticks and `rollout_reach_per_sec` in units per tick
    /// (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub clear_ticks: f32,
    #[serde(skip)]
    pub rollout_reach: f32,
}

/// How many candidates get the costly checks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// Candidates the physics may check, best first, before giving up.
    pub verify_top: usize,
    /// Candidates (best first, plus riding straight) that get the territory race.
    pub race_top: usize,
    /// Seconds ahead the race looks.
    pub race_secs: f64,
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
    /// Latest moment (seconds ahead) at which the race still hands out a
    /// cell: what nobody reaches sooner is left to the strategic map's far
    /// field. Cheaper the smaller; the whole arena takes about 8 s.
    pub race_horizon_secs: f64,
    /// Seconds the race's buckets cover: arrivals past it are dropped and
    /// `race_horizon_secs` is cut to it. A large arena may need more.
    pub race_max_secs: f64,
    /// `race_secs`, `race_horizon_secs` and `race_max_secs` in ticks
    /// (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub race_ticks: f32,
    #[serde(skip)]
    pub race_horizon: u32,
    #[serde(skip)]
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

/// Cutting across the target's line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cut {
    /// Seconds to spare at least; full value up to `best_margin_secs`, fading
    /// out over `fade_secs` more.
    pub min_margin_secs: f64,
    pub best_margin_secs: f64,
    pub fade_secs: f64,
    /// How far ahead (seconds) the bot's line is followed when looking for a
    /// cut.
    pub secs: f64,
    /// The four above in ticks (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub min_margin: f32,
    #[serde(skip)]
    pub best_margin: f32,
    #[serde(skip)]
    pub fade: f32,
    #[serde(skip)]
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
    /// Longest horizon, in seconds.
    pub max_horizon_secs: f64,
    /// Richest maneuver variety (see `BotKnobs::variety`).
    pub max_variety: u32,
    /// `max_horizon_secs` in ticks (`Tuning::at`); not part of the file.
    #[serde(skip)]
    pub max_horizon: u32,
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

/// The rate at which the file's seconds are the old tick counts (the game's
/// default). Rating ids hash the tuning converted at this rate, so they do not
/// depend on the rate a room runs at.
pub const REFERENCE_HZ: f64 = shared::TICK_HZ;

/// Seconds to whole ticks at `hz`, at least `min` (a value that must not be 0
/// where 0 would stall the planner).
pub fn secs_to_ticks(secs: f64, hz: f64, min: u32) -> u32 {
    ((secs * hz).round().max(0.0) as u32).max(min)
}

/// Seconds to fractional ticks at `hz`.
fn secs_to_ticks_f(secs: f64, hz: f64) -> f32 {
    (secs * hz) as f32
}

impl Tuning {
    /// This tuning with every duration converted from seconds to the ticks of
    /// a session running at `hz`: the planner reads the tick fields (`race_horizon`,
    /// `cadence`, ...), the file holds the `*_secs` ones. `rollout_reach_per_sec`
    /// becomes units per tick.
    #[must_use]
    pub fn at(mut self, hz: f64) -> Self {
        let t = |secs, min| secs_to_ticks(secs, hz, min);
        let f = |secs| secs_to_ticks_f(secs, hz);
        self.room.clear_ticks = f(self.room.clear_secs);
        self.room.rollout_reach = (self.room.rollout_reach_per_sec / hz) as f32;
        self.search.race_ticks = f(self.search.race_secs);
        self.search.race_horizon = t(self.search.race_horizon_secs, 1);
        self.search.race_max_ticks = t(self.search.race_max_secs, 1);
        self.cut.min_margin = f(self.cut.min_margin_secs);
        self.cut.best_margin = f(self.cut.best_margin_secs);
        self.cut.fade = f(self.cut.fade_secs);
        self.cut.ticks = f(self.cut.secs);
        for limits in [&mut self.tiers.full, &mut self.tiers.t1, &mut self.tiers.t2] {
            limits.max_horizon = t(limits.max_horizon_secs, 1);
        }
        self.replan.max_stale = t(self.replan.max_stale_secs, 0);
        self.replan.calm_ticks = f(self.replan.calm_secs);
        self.replan.turn_watch = t(self.replan.turn_watch_secs, 0);
        self.levels.reflex_contact = f(self.levels.reflex_contact_secs);
        self.levels.reflex_contact_calm = f(self.levels.reflex_contact_calm_secs);
        self.budget.max_defer = t(self.budget.max_defer_secs, 0);
        self.strategy.cadence = t(self.strategy.cadence_secs, 0);
        self.strategy.block_ticks = t(self.strategy.block_secs, 1);
        self.strategy.max_ticks = t(self.strategy.max_secs, 1);
        self.intent.cadence = t(self.intent.cadence_secs, 0);
        self.zones.room_ticks = t(self.zones.room_secs, 0);
        self.goals.cadence = t(self.goals.cadence_secs, 0);
        self.goals.block_ticks = t(self.goals.block_secs, 0);
        self
    }
}

/// How a key's value turns into the planner's number.
#[derive(Clone, Copy)]
enum Unit {
    /// Seconds to whole ticks.
    Ticks,
    /// Seconds to fractional ticks.
    TicksF,
    /// Units per second to units per tick.
    PerSec,
}

/// Every duration key of `[tuning]`: where it sits, its name in seconds, the
/// name it had in ticks (rejected now, and the name the rating id hashes) and
/// how the value converts.
const DURATIONS: [(&[&str], &str, &str, Unit); 25] = [
    (&["goals"], "cadence_secs", "cadence", Unit::Ticks),
    (&["goals"], "block_secs", "block_ticks", Unit::Ticks),
    (&["zones"], "room_secs", "room_ticks", Unit::Ticks),
    (&["intent"], "cadence_secs", "cadence", Unit::Ticks),
    (&["room"], "clear_secs", "clear_ticks", Unit::TicksF),
    (
        &["room"],
        "rollout_reach_per_sec",
        "rollout_reach",
        Unit::PerSec,
    ),
    (&["search"], "race_secs", "race_ticks", Unit::TicksF),
    (
        &["search"],
        "race_horizon_secs",
        "race_horizon",
        Unit::Ticks,
    ),
    (&["search"], "race_max_secs", "race_max_ticks", Unit::Ticks),
    (&["cut"], "min_margin_secs", "min_margin", Unit::TicksF),
    (&["cut"], "best_margin_secs", "best_margin", Unit::TicksF),
    (&["cut"], "fade_secs", "fade", Unit::TicksF),
    (&["cut"], "secs", "ticks", Unit::TicksF),
    (
        &["tiers", "full"],
        "max_horizon_secs",
        "max_horizon",
        Unit::Ticks,
    ),
    (
        &["tiers", "t1"],
        "max_horizon_secs",
        "max_horizon",
        Unit::Ticks,
    ),
    (
        &["tiers", "t2"],
        "max_horizon_secs",
        "max_horizon",
        Unit::Ticks,
    ),
    (&["replan"], "max_stale_secs", "max_stale", Unit::Ticks),
    (&["replan"], "calm_secs", "calm_ticks", Unit::TicksF),
    (&["replan"], "turn_watch_secs", "turn_watch", Unit::Ticks),
    (
        &["levels"],
        "reflex_contact_secs",
        "reflex_contact",
        Unit::TicksF,
    ),
    (
        &["levels"],
        "reflex_contact_calm_secs",
        "reflex_contact_calm",
        Unit::TicksF,
    ),
    (&["budget"], "max_defer_secs", "max_defer", Unit::Ticks),
    (&["strategy"], "cadence_secs", "cadence", Unit::Ticks),
    (&["strategy"], "block_secs", "block_ticks", Unit::Ticks),
    (&["strategy"], "max_secs", "max_ticks", Unit::Ticks),
];

/// Refuse the tick-denominated keys of the roster format before they were
/// seconds: a rename with a clear message, never a silent dual format. `table`
/// is a parsed `[tuning]` table.
pub fn reject_tick_keys(table: &toml::Table) -> Result<(), String> {
    for (path, new, old, _) in DURATIONS.iter() {
        let mut at = Some(table);
        for step in *path {
            at = at
                .and_then(|t| t.get(*step))
                .and_then(toml::Value::as_table);
        }
        if at.is_some_and(|t| t.contains_key(*old)) {
            return Err(format!(
                "[tuning.{}] {old} is now {new}: tuning durations are written in seconds",
                path.join(".")
            ));
        }
    }
    Ok(())
}

/// The tuning as the table it had when every duration was written in ticks of
/// `REFERENCE_HZ`: the shape the rating id hashes, so ids survive the move to
/// seconds.
pub(crate) fn reference_table(tuning: &Tuning) -> Option<toml::Table> {
    let mut table = toml::Table::try_from(tuning).ok()?;
    for (path, new, old, unit) in DURATIONS.iter() {
        let mut at = Some(&mut table);
        for step in *path {
            at = at
                .and_then(|t| t.get_mut(*step))
                .and_then(toml::Value::as_table_mut);
        }
        let section = at?;
        let secs = section.remove(*new)?.as_float()?;
        let value = match unit {
            Unit::Ticks => toml::Value::Integer(i64::from(secs_to_ticks(secs, REFERENCE_HZ, 0))),
            Unit::TicksF => toml::Value::Float(f64::from(secs_to_ticks_f(secs, REFERENCE_HZ))),
            Unit::PerSec => toml::Value::Float(f64::from((secs / REFERENCE_HZ) as f32)),
        };
        section.insert((*old).to_string(), value);
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BotBuild;

    fn roster_tuning() -> Tuning {
        crate::roster::builtin_tuning().unwrap()
    }

    /// Durations scale with the rate; counts and distances do not.
    #[test]
    fn durations_follow_the_session_rate() {
        let base = roster_tuning();
        let slow = base.at(REFERENCE_HZ / 2.0);
        assert_eq!(slow.search.race_horizon * 2, base.search.race_horizon);
        assert_eq!(slow.cut.ticks * 2.0, base.cut.ticks);
        assert_eq!(slow.room.rollout_reach, base.room.rollout_reach * 2.0);
        let fast = base.at(REFERENCE_HZ * 2.0);
        assert_eq!(fast.search.race_horizon, base.search.race_horizon * 2);
        assert_eq!(fast.strategy.max_ticks, base.strategy.max_ticks * 2);
        assert_eq!(fast.room.rollout_reach * 2.0, base.room.rollout_reach);
        assert_eq!(fast.tiers.full.max_horizon, base.tiers.full.max_horizon * 2);
        assert_eq!(fast.search.verify_top, base.search.verify_top);
        assert_eq!(fast.room.rollout_margin, base.room.rollout_margin);
        // The same file at the reference rate again.
        assert_eq!(fast.at(REFERENCE_HZ), base);
    }

    /// A duration that would round to 0 never stalls the planner.
    #[test]
    fn a_duration_that_rounds_to_nothing_is_one_tick_where_zero_would_stall() {
        let mut t = roster_tuning();
        t.search.race_horizon_secs = 0.0001;
        t.strategy.block_secs = 0.0;
        t.strategy.cadence_secs = 0.0;
        let t = t.at(120.0);
        assert_eq!(t.search.race_horizon, 1);
        assert_eq!(t.strategy.block_ticks, 1);
        assert_eq!(t.strategy.cadence, 0, "0 keeps the strategic map off");
    }

    #[test]
    fn a_brain_converts_its_build_once_at_its_rate() {
        let build = crate::roster::builtin().unwrap().remove(0);
        let brain = crate::Brain::new(build.clone(), 1, 0, 60.0);
        assert_eq!(brain.hz(), 60.0);
        let reaction = (build.knobs.reaction_secs * 60.0).round() as u32;
        assert_eq!(brain.build.knobs.reaction_ticks, reaction);
        let horizon = build.tuning.at(60.0).search.race_horizon;
        assert_eq!(brain.build.tuning.search.race_horizon, horizon);
        // A new life keeps the rate.
        assert_eq!(brain.reborn(2).build.knobs.reaction_ticks, reaction);
        // The file's build is untouched, in seconds.
        assert_eq!(build.knobs.reaction_secs, brain.build.knobs.reaction_secs);
    }

    #[test]
    fn the_rating_id_does_not_depend_on_the_rate() {
        let build: BotBuild = crate::roster::builtin().unwrap().remove(0);
        assert_eq!(build.rating_id(), build.clone().at(60.0).rating_id());
        assert_eq!(build.rating_id(), build.clone().at(240.0).rating_id());
    }

    #[test]
    fn the_tick_keys_of_the_old_format_are_refused_with_the_new_name() {
        let text = crate::roster::BUILTIN_TEXT
            .replace("race_horizon_secs = 3.333333333", "race_horizon = 400");
        let err = crate::roster::parse(&text).unwrap_err();
        assert!(
            err.contains("race_horizon is now race_horizon_secs"),
            "{err}"
        );
        let text = crate::roster::BUILTIN_TEXT
            .replace("reaction_secs = 0.183333333", "reaction_ticks = 22");
        let err = crate::roster::parse(&text).unwrap_err();
        assert!(err.contains("reaction_ticks is now reaction_secs"), "{err}");
        let spec: crate::spec::BuildSpec =
            toml::from_str("name = \"X\"\nbot = \"duelist\"\n[knobs]\nhorizon_ticks = 9").unwrap();
        let err = spec.build().unwrap_err();
        assert!(err.contains("horizon_ticks is now horizon_secs"), "{err}");
    }
}
