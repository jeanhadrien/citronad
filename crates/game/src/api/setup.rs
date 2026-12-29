//! What a mode's `init` produces, before the runner's overrides and before the
//! world exists: [`ModeSetup`], [`ModeOverrides`] and their validation.

use bevy_math::Vec2;
use bots::zones::ZoneRole;
use serde::Deserialize;
use shared::match_rules::RESPAWN_DELAY_SECS;
use shared::spawn::SpawnLayout;
use shared::{
    ArenaSize, EndRules, MatchRules, Respawn, SimParams, Teams, TurnInterval, Zone, ZoneBehavior,
    ZoneOwner, ZoneShape, ZoneStyle,
};

use super::MAX_WALLS;

/// Most zones of a mode: a zone index is a `u8`.
pub const MAX_ZONES: usize = 256;
/// Longest minimum turn interval a mode may ask for.
const MAX_TURN_INTERVAL_SECS: f64 = 1.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModeSetup {
    /// Display label.
    pub name: String,
    pub arena: ArenaSetup,
    pub zones: Vec<ZoneSpec>,
    /// `Some` plays the mode as a match of rounds; `None` leaves everything to
    /// the mode.
    pub match_config: Option<MatchSetup>,
    pub bots: BotSetup,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArenaSetup {
    pub size: ArenaSize,
    /// Inner walls, `[x1, y1, x2, y2]`.
    pub walls: Vec<[f32; 4]>,
    pub physics: SimParams,
    pub turn_interval_secs: f64,
}

impl Default for ArenaSetup {
    fn default() -> Self {
        Self {
            size: ArenaSize::default(),
            walls: Vec::new(),
            physics: SimParams::DEFAULT,
            turn_interval_secs: shared::MIN_TURN_INTERVAL_SECS,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ZoneSpec {
    /// Shape and owner.
    pub zone: Zone,
    pub behavior: ZoneBehavior,
    pub style: ZoneStyle,
    /// What the zone means to the bots. `index` and `base` are set on spawn.
    pub role: ZoneRole,
}

impl ZoneSpec {
    pub fn new(zone: Zone, behavior: ZoneBehavior) -> Self {
        Self {
            zone,
            behavior,
            style: ZoneStyle::default(),
            role: ZoneRole::default(),
        }
    }

    /// The role as spawned at `index`: a team's conquest zone is its base.
    pub(crate) fn role_at(&self, index: u8) -> ZoneRole {
        ZoneRole {
            index,
            base: matches!(self.behavior, ZoneBehavior::Conquest { .. })
                && matches!(self.zone.owner, ZoneOwner::Team(_)),
            ..self.role
        }
    }

    /// Finite numbers, a size above zero and an owner the room has. With no
    /// `teams` any team may own it: nothing but its color follows.
    pub(crate) fn check(&self, teams: usize) -> Result<(), String> {
        let shaped = match self.zone.shape {
            ZoneShape::Circle { center, radius } => {
                center.is_finite() && radius.is_finite() && radius > 0.0
            }
            ZoneShape::Rect { a, b } => a.is_finite() && b.is_finite(),
        };
        let behaves = match self.behavior {
            ZoneBehavior::Conquest {
                attack_rate,
                defend_rate,
                idle_regen_rate,
                max_rate,
                shrink_with_progress: _,
                min_radius,
            } => [attack_rate, defend_rate, idle_regen_rate, min_radius]
                .into_iter()
                .chain(max_rate)
                .all(f32::is_finite),
            ZoneBehavior::Shrink { rate, min_radius } => rate.is_finite() && min_radius.is_finite(),
            ZoneBehavior::Trigger => true,
        };
        let owned = match self.zone.owner {
            ZoneOwner::Neutral => true,
            ZoneOwner::Team(team) => teams == 0 || usize::from(team.0) < teams,
            // An entity names nobody before the world exists.
            ZoneOwner::Rider(_) => false,
        };
        let style = self.style.spin.is_finite() && self.style.full_spin.is_finite();
        if shaped && behaves && owned && style {
            Ok(())
        } else {
            Err("zone: a number is out of range, or nobody can own it".to_owned())
        }
    }
}

/// The match subflow of a mode (`docs/specs/gameplay/match.md`).
#[derive(Clone, Debug, PartialEq)]
pub struct MatchSetup {
    pub rounds: u32,
    /// 0 is no time limit.
    pub round_secs: f64,
    pub respawn_anytime: bool,
    pub respawn_delay_secs: f64,
    pub last_standing: bool,
    pub end_without_humans: bool,
    pub end_without_humans_secs: f64,
    pub intermission_secs: f64,
    /// `intermission_secs` when `None`.
    pub countdown_secs: Option<f64>,
    pub wind_down_secs: f64,
    pub end_screen_secs: f64,
    /// Empty for a free for all.
    pub teams: Teams,
    pub spawns: SpawnLayout,
    /// Whether points, not round wins, decide the match (RULE-5).
    pub awards_points: bool,
    pub round_win_points: i32,
    /// Points that end the round and the match.
    pub score_target: Option<i32>,
    pub needs_human: bool,
}

impl Default for MatchSetup {
    fn default() -> Self {
        Self {
            rounds: 1,
            round_secs: 0.0,
            respawn_anytime: false,
            respawn_delay_secs: RESPAWN_DELAY_SECS,
            last_standing: false,
            end_without_humans: true,
            end_without_humans_secs: 2.0,
            intermission_secs: 3.0,
            countdown_secs: None,
            wind_down_secs: 0.0,
            end_screen_secs: 8.0,
            teams: Teams::default(),
            spawns: SpawnLayout::default(),
            awards_points: false,
            round_win_points: 0,
            score_target: None,
            needs_human: true,
        }
    }
}

impl MatchSetup {
    fn rules(&self, hz: f64) -> Result<MatchRules, String> {
        let ticks = |name: &str, secs: f64| {
            if secs.is_finite() && secs >= 0.0 {
                // Saturates, as `scene::room::ticks_of`.
                Ok((secs * hz).round() as u32)
            } else {
                Err(format!("match: {name} must be a time, not {secs}"))
            }
        };
        let round = ticks("round_secs", self.round_secs)?;
        let delay = ticks("respawn_delay_secs", self.respawn_delay_secs)?;
        let humanless = ticks("end_without_humans_secs", self.end_without_humans_secs)?;
        let intermission = ticks("intermission_secs", self.intermission_secs)?;
        let countdown = self
            .countdown_secs
            .map(|secs| ticks("countdown_secs", secs))
            .transpose()?
            .unwrap_or(intermission);
        let final_intermission = ticks("end_screen_secs", self.end_screen_secs)?;
        if countdown == 0 || final_intermission == 0 {
            return Err("match: the countdown and the end screen need at least one tick".into());
        }
        if self.round_secs > 0.0 && round == 0 {
            return Err("match: round_secs is shorter than a tick".into());
        }
        let teams = self.teams.0.len();
        if teams == 1 || teams > usize::from(u8::MAX) {
            return Err(format!("match: {teams} teams; none, or at least 2"));
        }
        // A `TeamId` indexes the spawn layout and names zone owners.
        if (self.teams.0.iter().enumerate()).any(|(i, team)| usize::from(team.id.0) != i) {
            return Err("match: a team's id is its place in the list".into());
        }
        if self.score_target.is_some_and(|target| target <= 0) {
            return Err("match: score_target must be above zero".into());
        }
        let rules = MatchRules {
            respawn: if self.respawn_anytime {
                Respawn::After(delay)
            } else {
                Respawn::Never
            },
            end: EndRules {
                time_limit: (round > 0).then_some(round),
                last_standing: self.last_standing,
                no_human_left: self.end_without_humans.then_some(humanless),
            },
            rounds: self.rounds,
            intermission: countdown,
            wind_down: ticks("wind_down_secs", self.wind_down_secs)?,
            final_intermission,
            needs_human: self.needs_human,
        };
        // A mode can always end a round itself.
        rules.validate_with(true)?;
        Ok(rules)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BotSetup {
    /// `"builtin"` or a roster the runner reads; empty for no roster of its own.
    pub roster: String,
    pub min_riders: Option<u32>,
}

/// Set each `Some` field of `from` on `to`.
macro_rules! apply {
    ($from:expr => $to:expr; $($field:ident),+) => {
        $(if let Some(value) = &$from.$field {
            $to.$field = value.clone();
        })+
    };
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MatchOverrides {
    pub rounds: Option<u32>,
    pub intermission_secs: Option<f64>,
    pub end_screen_secs: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoundOverrides {
    pub secs: Option<f64>,
    pub respawn_anytime: Option<bool>,
    pub respawn_delay_secs: Option<f64>,
    pub last_standing: Option<bool>,
    pub end_without_humans: Option<bool>,
    pub end_without_humans_secs: Option<f64>,
    pub countdown_secs: Option<f64>,
    pub wind_down_secs: Option<f64>,
    pub turn_interval_secs: Option<f64>,
}

/// An `Option` for every field of [`SimParams`]; a new field there does not
/// compile until it is listed here.
macro_rules! physics_overrides {
    ($($field:ident: $ty:ty),+ $(,)?) => {
        #[derive(Clone, Debug, Default, PartialEq, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct PhysicsOverrides {
            $(pub $field: Option<$ty>,)+
        }

        impl PhysicsOverrides {
            fn apply(&self, to: &mut SimParams) {
                let SimParams { $($field: _,)+ } = *to;
                apply!(self => to; $($field),+);
            }
        }
    };
}

physics_overrides! {
    base_speed: f32,
    max_speed_mult: f32,
    min_speed_mult: f32,
    turn_speed_factor: f32,
    speed_decay_per_sec: f32,
    speed_recover_per_sec: f32,
    grind_range: f32,
    arena_wall_grind: f32,
    grind_accel_per_sec: f32,
    own_grind_min_from_head: u32,
    base_rubber: f32,
    rubber_cost: f32,
    rubber_regen_per_sec: f32,
    rubber_regen_floor: f32,
    rubber_regen_delay_secs: f32,
    rubber_approach_per_sec: f32,
    slow_down_distance: f32,
    trail_max_length: f32,
    spawn_clearance: f32,
    spawn_forward_secs: f32,
    spawn_wall_margin: f32,
    brake_decel_per_sec: f32,
    brake_drain_per_sec: f32,
    brake_refill_per_sec: f32,
    on_foot: bool,
    raygun: bool,
    walk_speed: f32,
    reload_duration_secs: f32,
    soldier_radius: f32,
    rider_radius: f32,
    trail_height: f32,
    rider_height: f32,
    soldier_height: f32,
    eye_height: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArenaOverrides {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub walls: Option<Vec<[f32; 4]>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BotsOverrides {
    pub roster: Option<String>,
    pub min_riders: Option<u32>,
}

/// What a runner's config sets over a mode's own defaults.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModeOverrides {
    pub match_overrides: Option<MatchOverrides>,
    pub round_overrides: Option<RoundOverrides>,
    pub physics_overrides: Option<PhysicsOverrides>,
    pub arena_overrides: Option<ArenaOverrides>,
    pub bots_overrides: Option<BotsOverrides>,
}

/// A [`ModeSetup`] that passed [`ModeSetup::validate`].
#[derive(Clone, Debug)]
pub struct ValidatedSetup {
    pub(crate) setup: ModeSetup,
    pub(crate) rules: Option<MatchRules>,
    pub(crate) interval: TurnInterval,
}

impl ValidatedSetup {
    pub fn setup(&self) -> &ModeSetup {
        &self.setup
    }

    /// The match's rules in ticks; `None` without a match.
    pub fn match_rules(&self) -> Option<&MatchRules> {
        self.rules.as_ref()
    }
}

impl ModeSetup {
    /// Set what `overrides` gives, and nothing else. A mode without a match
    /// does not become one: match and round settings of a match are dropped.
    pub fn apply_overrides(&mut self, overrides: &ModeOverrides) {
        if let Some(from) = &overrides.arena_overrides {
            apply!(from => self.arena.size; width, height);
            apply!(from => self.arena; walls);
        }
        if let Some(from) = &overrides.physics_overrides {
            from.apply(&mut self.arena.physics);
        }
        if let Some(from) = &overrides.round_overrides {
            apply!(from => self.arena; turn_interval_secs);
        }
        if let Some(from) = &overrides.bots_overrides {
            apply!(from => self.bots; roster);
            self.bots.min_riders = from.min_riders.or(self.bots.min_riders);
        }
        let Some(to) = &mut self.match_config else {
            return;
        };
        if let Some(from) = &overrides.match_overrides {
            apply!(from => to; rounds, intermission_secs, end_screen_secs);
        }
        if let Some(from) = &overrides.round_overrides {
            apply!(from => to; respawn_anytime, respawn_delay_secs, last_standing,
                end_without_humans, end_without_humans_secs, wind_down_secs);
            to.round_secs = from.secs.unwrap_or(to.round_secs);
            to.countdown_secs = from.countdown_secs.or(to.countdown_secs);
        }
    }

    /// Check that a session at `hz` ticks per second can run this.
    pub fn validate(&self, hz: f64) -> Result<ValidatedSetup, String> {
        if !(hz.is_finite() && hz > 0.0) {
            return Err(format!("mode: no session runs at {hz} ticks per second"));
        }
        let ArenaSetup {
            size,
            walls,
            physics,
            turn_interval_secs: secs,
        } = &self.arena;
        let sides = [size.width, size.height];
        if !sides.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err("arena: the size must be above zero".into());
        }
        check_walls(walls, *size)?;
        if !physics_is_sane(physics) {
            return Err("physics: a number the sim cannot run on".into());
        }
        if !(*secs > 0.0 && *secs <= MAX_TURN_INTERVAL_SECS) {
            return Err(format!(
                "turn_interval_secs must be in (0, {MAX_TURN_INTERVAL_SECS}], not {secs}"
            ));
        }
        if self.zones.len() > MAX_ZONES {
            return Err(format!("more than {MAX_ZONES} zones"));
        }
        let teams = self.match_config.as_ref().map_or(0, |m| m.teams.0.len());
        for zone in &self.zones {
            zone.check(teams)?;
        }
        let rules = self
            .match_config
            .as_ref()
            .map(|m| m.rules(hz))
            .transpose()?;
        Ok(ValidatedSetup {
            setup: self.clone(),
            rules,
            interval: TurnInterval::from_secs(*secs, hz),
        })
    }
}

/// At most [`MAX_WALLS`] walls, all inside the arena.
pub(crate) fn check_walls(walls: &[[f32; 4]], size: ArenaSize) -> Result<(), String> {
    let half = Vec2::new(size.width, size.height) * 0.5;
    let inside = |x: f32, y: f32| x.abs() <= half.x && y.abs() <= half.y;
    if walls.len() > MAX_WALLS {
        return Err(format!("more than {MAX_WALLS} walls"));
    }
    if !walls
        .iter()
        .all(|&[x1, y1, x2, y2]| inside(x1, y1) && inside(x2, y2))
    {
        return Err("a wall is out of the arena".into());
    }
    Ok(())
}

/// Whether every number of `p` is one the sim can run on.
pub(crate) fn physics_is_sane(p: &SimParams) -> bool {
    // Spelled out in full, so a new field has to be sorted here.
    let SimParams {
        base_speed,
        max_speed_mult,
        min_speed_mult,
        turn_speed_factor,
        speed_decay_per_sec,
        speed_recover_per_sec,
        grind_range,
        arena_wall_grind,
        grind_accel_per_sec,
        own_grind_min_from_head: _,
        base_rubber,
        rubber_cost,
        rubber_regen_per_sec,
        rubber_regen_floor,
        rubber_regen_delay_secs,
        rubber_approach_per_sec,
        slow_down_distance,
        trail_max_length,
        spawn_clearance,
        spawn_forward_secs,
        spawn_wall_margin,
        brake_decel_per_sec,
        brake_drain_per_sec,
        brake_refill_per_sec,
        on_foot: _,
        raygun: _,
        walk_speed,
        reload_duration_secs,
        soldier_radius,
        rider_radius,
        trail_height,
        rider_height,
        soldier_height,
        eye_height,
    } = *p;
    [
        base_speed,
        max_speed_mult,
        min_speed_mult,
        turn_speed_factor,
        speed_decay_per_sec,
        speed_recover_per_sec,
        grind_range,
        arena_wall_grind,
        grind_accel_per_sec,
        base_rubber,
        rubber_cost,
        rubber_regen_per_sec,
        rubber_regen_floor,
        rubber_regen_delay_secs,
        rubber_approach_per_sec,
        slow_down_distance,
        trail_max_length,
        spawn_clearance,
        spawn_forward_secs,
        spawn_wall_margin,
        brake_decel_per_sec,
        brake_drain_per_sec,
        brake_refill_per_sec,
        walk_speed,
        reload_duration_secs,
        soldier_radius,
        rider_radius,
        trail_height,
        rider_height,
        soldier_height,
        eye_height,
    ]
    .iter()
    .all(|v| v.is_finite() && *v >= 0.0)
        && min_speed_mult <= max_speed_mult
}
