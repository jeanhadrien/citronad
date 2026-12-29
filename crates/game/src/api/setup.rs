//! What a mode's `init` produces, before the runner's overrides and before the
//! world exists: [`ModeSetup`], [`ModeOverrides`] and their validation.

use bevy_math::Vec2;
use bots::zones::ZoneRole;
use serde::Deserialize;
use shared::match_rules::RESPAWN_DELAY_SECS;
use shared::spawn::{SafeSpawn, SpawnLayout, SpawnRules, spawn_is_safe};
use shared::{
    ArenaSize, EndRules, MatchRules, Respawn, SimParams, Teams, TurnInterval, Zone, ZoneBehavior,
    ZoneOwner, ZoneShape, ZoneStyle,
};

use scene::room::{RespawnRule, RoomOverrides};

use super::MAX_WALLS;

/// Most zones of a mode: a zone index is a `u8`.
pub const MAX_ZONES: usize = 256;
/// A team's color band width, in degrees, unless the mode gives one.
pub const TEAM_SPREAD: f32 = 30.0;
/// A conquest zone's rates, in progress per second, unless the mode gives them.
pub const ATTACK_RATE: f32 = 0.2;
pub const DEFEND_RATE: f32 = 0.2;
pub const IDLE_REGEN_RATE: f32 = 0.1;
/// Longest minimum turn interval a mode may ask for.
const MAX_TURN_INTERVAL_SECS: f64 = 1.0;
/// Most riders a mode may ask bots to fill up to. Above [`scene::MAX_RIDERS`]
/// on purpose: a server seats more.
const MAX_MIN_RIDERS: u32 = 256;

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

    /// Finite numbers, an area above zero, rates the sim can apply and an owner
    /// the room has. With no `teams` any team may own it: nothing but its color
    /// follows. A conquest zone has an owner (ZONE-5).
    pub(crate) fn check(&self, teams: usize) -> Result<(), String> {
        let positive = |v: f32| v.is_finite() && v > 0.0;
        let not_negative = |v: f32| v.is_finite() && v >= 0.0;
        match self.zone.shape {
            ZoneShape::Circle { center, radius } => {
                if !(center.is_finite() && positive(radius)) {
                    return Err("zone: a circle needs a finite center and a radius".into());
                }
            }
            ZoneShape::Rect { a, b } => {
                let size = (b - a).abs();
                if !(a.is_finite() && b.is_finite() && size.x > 0.0 && size.y > 0.0) {
                    return Err("zone: a rectangle needs an area".into());
                }
            }
        }
        match self.behavior {
            ZoneBehavior::Conquest {
                attack_rate,
                defend_rate,
                idle_regen_rate,
                max_rate,
                shrink_with_progress: _,
                min_radius,
            } => {
                if !matches!(self.zone.owner, ZoneOwner::Team(_)) {
                    return Err("zone: a conquest zone needs a team as its owner".into());
                }
                if !(positive(attack_rate)
                    && [defend_rate, idle_regen_rate, min_radius]
                        .into_iter()
                        .all(not_negative)
                    && max_rate.is_none_or(positive))
                {
                    return Err("zone: a conquest rate or radius is out of range".into());
                }
            }
            ZoneBehavior::Shrink { rate, min_radius } => {
                if !matches!(self.zone.shape, ZoneShape::Circle { .. }) {
                    return Err("zone: only a circle shrinks".into());
                }
                if !(positive(rate) && not_negative(min_radius)) {
                    return Err("zone: a shrink rate or radius is out of range".into());
                }
            }
            ZoneBehavior::Trigger => {}
        }
        let owned = match self.zone.owner {
            ZoneOwner::Neutral => true,
            ZoneOwner::Team(team) => teams == 0 || usize::from(team.0) < teams,
            // An entity names nobody before the world exists.
            ZoneOwner::Rider(_) => false,
        };
        if !owned {
            return Err("zone: nobody can own it".into());
        }
        if !(self.style.spin.is_finite() && self.style.full_spin.is_finite()) {
            return Err("zone: a spin is not a number".into());
        }
        Ok(())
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

impl ModeOverrides {
    /// What a room config file sets.
    pub fn from_room(room: &RoomOverrides) -> Result<Self, String> {
        let physics_overrides = room
            .physics
            .clone()
            .map(|table| table.try_into::<PhysicsOverrides>())
            .transpose()
            .map_err(|e| format!("physics: {e}"))?;
        Ok(Self {
            match_overrides: room.r#match.as_ref().map(|m| MatchOverrides {
                rounds: m.rounds,
                intermission_secs: m.intermission_secs,
                end_screen_secs: m.end_screen_secs,
            }),
            round_overrides: room.round.as_ref().map(|r| RoundOverrides {
                secs: r.secs,
                respawn_anytime: r.respawn.map(|r| matches!(r, RespawnRule::Anytime)),
                respawn_delay_secs: r.respawn_delay_secs,
                last_standing: r.last_standing,
                end_without_humans: r.end_without_humans,
                end_without_humans_secs: r.end_without_humans_secs,
                countdown_secs: r.countdown_secs,
                wind_down_secs: r.wind_down_secs,
                turn_interval_secs: r.turn_interval_secs,
            }),
            physics_overrides,
            arena_overrides: room.arena.as_ref().map(|a| ArenaOverrides {
                width: a.width,
                height: a.height,
                walls: a.walls.clone(),
            }),
            bots_overrides: room.bots.as_ref().map(|b| BotsOverrides {
                roster: b.roster.clone(),
                min_riders: None,
            }),
        })
    }

    /// Whether a setting only a match has was given; a mode without one drops
    /// it. The turn interval is the arena's, so it does not count.
    pub fn has_match_overrides(&self) -> bool {
        let matched = self
            .match_overrides
            .as_ref()
            .is_some_and(|m| *m != MatchOverrides::default());
        let round = self.round_overrides.as_ref().is_some_and(|r| {
            let of_match = RoundOverrides {
                turn_interval_secs: None,
                ..r.clone()
            };
            of_match != RoundOverrides::default()
        });
        matched || round
    }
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

    /// Play the match by `rules` instead, past what `validate` checks: for a
    /// runner's fixture (the lab chains rounds with no break). Nothing without
    /// a match.
    pub fn set_match_rules(&mut self, rules: MatchRules) {
        if let Some(own) = &mut self.rules {
            *own = rules;
        }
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
        // The countdown follows an overridden intermission, unless the config
        // sets its own.
        let intermission = overrides
            .match_overrides
            .as_ref()
            .and_then(|m| m.intermission_secs);
        if intermission.is_some() {
            to.countdown_secs = None;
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
        if let Some(config) = &self.match_config {
            check_spawns(&config.spawns, config.teams.0.len(), &self.arena)?;
        }
        if self.bots.min_riders.is_some_and(|n| n > MAX_MIN_RIDERS) {
            return Err(format!("bots: min_riders is at most {MAX_MIN_RIDERS}"));
        }
        Ok(ValidatedSetup {
            setup: self.clone(),
            rules,
            interval: TurnInterval::from_secs(*secs, hz),
        })
    }
}

/// One entry per team, each region inside the arena and every formation slot a
/// safe start, clear of the walls and the other slots.
fn check_spawns(layout: &SpawnLayout, teams: usize, arena: &ArenaSetup) -> Result<(), String> {
    let (regions, formations): (Vec<_>, &[_]) = match layout {
        SpawnLayout::RandomSafe => return Ok(()),
        SpawnLayout::TeamRegions(regions) => (regions.clone(), &[]),
        SpawnLayout::Formation(formations) => {
            (formations.iter().map(|f| f.region).collect(), formations)
        }
    };
    if teams == 0 || regions.len() != teams {
        return Err("spawns: this layout needs one entry per team".into());
    }
    let ArenaSize { width, height } = arena.size;
    let half = Vec2::new(width, height) * 0.5;
    let inside = |p: Vec2| p.is_finite() && p.abs().cmple(half).all();
    for area in &regions {
        if !(inside(area.min) && inside(area.max) && area.min.cmplt(area.max).all()) {
            return Err("spawns: a region is empty or leaves the arena".into());
        }
    }
    let walls: Vec<[Vec2; 2]> = shared::arena_walls(width, height)
        .iter()
        .chain(&arena.walls)
        .map(|w| [Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])])
        .collect();
    let rules = SpawnRules::from_sim(&arena.physics);
    let mut taken = Vec::new();
    for formation in formations {
        let direction = formation.heading;
        if ![Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y].contains(&direction) {
            return Err("spawns: a formation heads along an axis".into());
        }
        for &position in &formation.slots {
            let spawn = SafeSpawn {
                position,
                direction,
            };
            if !inside(position) || !spawn_is_safe(&rules, spawn, arena.size, &walls, &taken) {
                return Err(format!(
                    "spawns: slot {position} is out of the arena or too close to a wall or slot"
                ));
            }
            taken.push(position);
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use shared::TeamInfo;
    use shared::spawn::{Formation, Region};

    use super::*;

    fn teams_setup(layout: SpawnLayout) -> ModeSetup {
        let team = |id| TeamInfo {
            id: shared::TeamId(id),
            ..TeamInfo::default()
        };
        ModeSetup {
            match_config: Some(MatchSetup {
                teams: Teams(vec![team(0), team(1)]),
                spawns: layout,
                ..MatchSetup::default()
            }),
            ..ModeSetup::default()
        }
    }

    fn side(x: f32, slot: Vec2) -> Formation {
        Formation {
            region: Region {
                min: Vec2::new(x - 100.0, -200.0),
                max: Vec2::new(x + 100.0, 200.0),
            },
            heading: Vec2::X,
            slots: vec![slot],
        }
    }

    #[test]
    fn a_formation_slot_no_rider_can_start_on_is_refused() {
        let check = |slot: Vec2| {
            let sides = vec![side(-300.0, Vec2::new(-300.0, 0.0)), side(300.0, slot)];
            teams_setup(SpawnLayout::Formation(sides)).validate(shared::TICK_HZ)
        };
        assert!(check(Vec2::new(300.0, 0.0)).is_ok());
        let half = ArenaSize::default().width * 0.5;
        for slot in [
            Vec2::new(half + 10.0, 0.0),
            Vec2::new(half, 0.0),
            Vec2::new(-300.0, 0.0),
            Vec2::new(f32::NAN, 0.0),
        ] {
            assert!(check(slot).is_err(), "{slot}");
        }
    }

    #[test]
    fn a_layout_needs_one_entry_per_team_inside_the_arena() {
        let region = |min: f32, max: f32| Region {
            min: Vec2::splat(min),
            max: Vec2::splat(max),
        };
        let check =
            |regions| teams_setup(SpawnLayout::TeamRegions(regions)).validate(shared::TICK_HZ);
        let good = region(-100.0, 100.0);
        assert!(check(vec![good, good]).is_ok());
        assert!(check(vec![good]).is_err());
        assert!(check(vec![good, region(100.0, 100.0)]).is_err());
        assert!(check(vec![good, region(0.0, ArenaSize::default().width)]).is_err());
    }

    #[test]
    fn a_zone_the_sim_cannot_play_is_refused() {
        let team = ZoneOwner::Team(shared::TeamId(0));
        let circle = ZoneShape::Circle {
            center: Vec2::ZERO,
            radius: 20.0,
        };
        let rect = |b| ZoneShape::Rect { a: Vec2::ZERO, b };
        let conquest = |attack_rate, defend_rate| ZoneBehavior::Conquest {
            attack_rate,
            defend_rate,
            idle_regen_rate: IDLE_REGEN_RATE,
            max_rate: None,
            shrink_with_progress: false,
            min_radius: 0.0,
        };
        let shrink = |rate| ZoneBehavior::Shrink {
            rate,
            min_radius: 0.0,
        };
        let check =
            |shape, owner, behavior| ZoneSpec::new(Zone { shape, owner }, behavior).check(2);
        let usual = conquest(ATTACK_RATE, DEFEND_RATE);
        assert_eq!(check(circle, team, usual), Ok(()));
        assert_eq!(check(circle, team, shrink(1.0)), Ok(()));
        let flat = rect(Vec2::new(10.0, 0.0));
        for (shape, owner, behavior) in [
            (circle, ZoneOwner::Neutral, usual),
            (circle, team, conquest(-ATTACK_RATE, DEFEND_RATE)),
            (circle, team, conquest(ATTACK_RATE, -DEFEND_RATE)),
            (circle, team, shrink(-1.0)),
            (rect(Vec2::splat(10.0)), team, shrink(1.0)),
            (flat, team, ZoneBehavior::Trigger),
        ] {
            assert!(
                check(shape, owner, behavior).is_err(),
                "{shape:?} {owner:?} {behavior:?}"
            );
        }
    }

    #[test]
    fn only_settings_of_a_match_count_as_match_overrides() {
        let overrides = |round| ModeOverrides {
            round_overrides: Some(round),
            ..ModeOverrides::default()
        };
        assert!(!ModeOverrides::default().has_match_overrides());
        let turns = RoundOverrides {
            turn_interval_secs: Some(0.1),
            ..RoundOverrides::default()
        };
        assert!(!overrides(turns).has_match_overrides());
        let timed = RoundOverrides {
            secs: Some(30.0),
            ..RoundOverrides::default()
        };
        assert!(overrides(timed).has_match_overrides());
        let rounds = ModeOverrides {
            match_overrides: Some(MatchOverrides {
                rounds: Some(2),
                ..MatchOverrides::default()
            }),
            ..ModeOverrides::default()
        };
        assert!(rounds.has_match_overrides());
    }
}
