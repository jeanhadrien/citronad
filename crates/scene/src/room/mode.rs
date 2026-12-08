//! The mode tables of a room file, all optional (`docs/specs/gameplay/`): the
//! mode's name, teams, spawn layout, zones, scoring and rules.
//!
//! ```toml
//! mode = "Fortress"           # a display label, before the first table
//!
//! [[teams.team]]              # none, or at least two
//! name = "Blue"
//! hue = 215.0                 # degrees
//! spread = 30.0               # optional: width of the color band, degrees
//!
//! [spawns]
//! layout = "formation"        # "random" (default), "team_regions", "formation"
//! [[spawns.team]]             # one per team, in the teams' order
//! region = [-665.0, -465.0, -400.0, 465.0]  # two corners
//! heading = "right"           # formation: "right", "left", "up", "down"
//! slots = [[-600.0, 0.0]]     # formation: a start per rider
//!
//! [[zone]]
//! circle = { center = [-500.0, 0.0], radius = 150.0 }
//! # or rect = { from = [0.0, 0.0], to = [100.0, 100.0] }
//! owner = "Blue"              # optional team name; neutral without
//! conquest = {}               # or shrink = { rate = 12.0, min_radius = 80.0 };
//!                             # neither: entry and exit events only
//! # conquest keys, all optional: attack_rate, defend_rate, idle_regen_rate
//! # (progress per second, 1 is a capture), max_rate, shrink_with_progress,
//! # min_radius
//! style = { segments = 12, spin = 0.5, full_spin = 4.0 }  # optional keys
//!
//! [scoring]                   # points, every key optional
//! kill = 1
//! team_kill = -1
//! death = 0
//! round_win = 0
//! target = 10                 # reaching it ends the match
//!
//! [[rule]]
//! on = "zone_conquered"       # kill, team_kill, zone_conquered,
//!                             # zone_entered, zone_exited, last_rider,
//!                             # last_team, score_target, time_limit, no_humans
//! zone = 0                    # zone triggers, optional: any zone without
//! score = 10                  # score_target only
//! do = [
//!   { add_points = { to = "actor", points = 5 } },  # actor, victim, leader
//!   { retire = "victim" },
//!   { announce = { text = "Down!", color = 0xFFFFFF } },
//!   { end_round = { winner = "actor", reason = "Conquest" } },  # no winner: draw
//! ]
//! ```

use glam::Vec2;
use serde::Deserialize;
use shared::spawn::{Formation, Region, SafeSpawn, SpawnLayout, SpawnRules, spawn_is_safe};
use shared::{
    ArenaSize, ModeAction, ModeRules, Rule, Scoring, Target, TeamId, TeamInfo, Teams, Trigger,
    Zone, ZoneBehavior, ZoneOwner, ZoneShape, ZoneStyle,
};

use super::GameConfig;

/// Defaults of a team's color band width, in degrees.
pub const TEAM_SPREAD: f32 = 30.0;
/// Defaults of a conquest zone, in progress per second.
pub const ATTACK_RATE: f32 = 0.2;
pub const DEFEND_RATE: f32 = 0.2;
pub const IDLE_REGEN_RATE: f32 = 0.1;
/// Default color of an announcement.
pub const ANNOUNCE_COLOR: u32 = 0xFF_FFFF;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamsTable {
    #[serde(default)]
    pub team: Vec<TeamEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamEntry {
    pub name: String,
    pub hue: f32,
    #[serde(default = "team_spread")]
    pub spread: f32,
}

fn team_spread() -> f32 {
    TEAM_SPREAD
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    #[default]
    Random,
    TeamRegions,
    Formation,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Spawns {
    pub layout: LayoutKind,
    pub team: Vec<TeamSpawn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamSpawn {
    pub region: [f32; 4],
    pub heading: Option<Heading>,
    #[serde(default)]
    pub slots: Vec<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heading {
    Right,
    Left,
    Up,
    Down,
}

impl Heading {
    fn vector(self) -> Vec2 {
        match self {
            Self::Right => Vec2::X,
            Self::Left => Vec2::NEG_X,
            Self::Up => Vec2::Y,
            Self::Down => Vec2::NEG_Y,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneEntry {
    pub circle: Option<Circle>,
    pub rect: Option<Rect>,
    pub owner: Option<String>,
    pub conquest: Option<Conquest>,
    pub shrink: Option<Shrink>,
    #[serde(default)]
    pub style: Style,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Circle {
    pub center: [f32; 2],
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub from: [f32; 2],
    pub to: [f32; 2],
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Conquest {
    pub attack_rate: f32,
    pub defend_rate: f32,
    pub idle_regen_rate: f32,
    pub max_rate: Option<f32>,
    pub shrink_with_progress: bool,
    pub min_radius: f32,
}

impl Default for Conquest {
    fn default() -> Self {
        Self {
            attack_rate: ATTACK_RATE,
            defend_rate: DEFEND_RATE,
            idle_regen_rate: IDLE_REGEN_RATE,
            max_rate: None,
            shrink_with_progress: false,
            min_radius: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shrink {
    pub rate: f32,
    #[serde(default)]
    pub min_radius: f32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub segments: u8,
    pub spin: f32,
    pub full_spin: f32,
}

impl Default for Style {
    fn default() -> Self {
        let style = ZoneStyle::default();
        Self {
            segments: style.segments,
            spin: style.spin,
            full_spin: style.full_spin,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScoringTable {
    pub kill: i32,
    pub team_kill: i32,
    pub death: i32,
    pub round_win: i32,
    pub target: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleEntry {
    pub on: TriggerName,
    pub zone: Option<u8>,
    pub score: Option<i32>,
    pub r#do: Vec<ActionEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerName {
    Kill,
    TeamKill,
    ZoneConquered,
    ZoneEntered,
    ZoneExited,
    LastRider,
    LastTeam,
    ScoreTarget,
    TimeLimit,
    NoHumans,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionEntry {
    AddPoints(AddPoints),
    Retire(TargetName),
    EndRound(EndRound),
    Announce(Announce),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddPoints {
    pub to: TargetName,
    pub points: i32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndRound {
    pub winner: Option<TargetName>,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Announce {
    pub text: String,
    #[serde(default = "announce_color")]
    pub color: u32,
}

fn announce_color() -> u32 {
    ANNOUNCE_COLOR
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetName {
    Actor,
    Victim,
    Leader,
}

impl From<TargetName> for Target {
    fn from(name: TargetName) -> Self {
        match name {
            TargetName::Actor => Self::Actor,
            TargetName::Victim => Self::Victim,
            TargetName::Leader => Self::Leader,
        }
    }
}

/// A zone as the room sets it up: what a runner spawns at each `Countdown`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoneSetup {
    pub zone: Zone,
    pub behavior: ZoneBehavior,
    pub style: ZoneStyle,
}

fn vec2(p: [f32; 2]) -> Vec2 {
    Vec2::from_array(p)
}

fn region([x0, y0, x1, y1]: [f32; 4]) -> Region {
    let (a, b) = (Vec2::new(x0, y0), Vec2::new(x1, y1));
    Region {
        min: a.min(b),
        max: a.max(b),
    }
}

/// A finite number, zero or above.
fn amount(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

impl GameConfig {
    /// The mode's display name, empty when the file names none.
    pub fn mode_name(&self) -> &str {
        self.mode.as_deref().unwrap_or("")
    }

    /// The inner walls; the arena boundary is not among them.
    pub fn walls(&self) -> &[[f32; 4]] {
        &self.arena.walls
    }

    /// The room's teams with empty scores; empty for a free-for-all.
    pub fn teams(&self) -> Teams {
        Teams(
            self.teams
                .team
                .iter()
                .zip(0..=u8::MAX)
                .map(|(team, id)| TeamInfo {
                    id: TeamId(id),
                    name: team.name.clone(),
                    hue: team.hue,
                    spread: team.spread,
                    score: Default::default(),
                })
                .collect(),
        )
    }

    pub fn spawn_layout(&self) -> SpawnLayout {
        let teams = self.spawns.team.iter();
        match self.spawns.layout {
            LayoutKind::Random => SpawnLayout::RandomSafe,
            LayoutKind::TeamRegions => {
                SpawnLayout::TeamRegions(teams.map(|t| region(t.region)).collect())
            }
            LayoutKind::Formation => SpawnLayout::Formation(
                teams
                    .map(|t| Formation {
                        region: region(t.region),
                        heading: t.heading.map_or(Vec2::X, Heading::vector),
                        slots: t.slots.iter().map(|&p| vec2(p)).collect(),
                    })
                    .collect(),
            ),
        }
    }

    /// The zones, in the file's order (what a rule's `zone` indexes).
    pub fn zones(&self) -> Vec<ZoneSetup> {
        self.zones
            .iter()
            .map(|entry| {
                let shape = match (entry.circle, entry.rect) {
                    (Some(c), _) => ZoneShape::Circle {
                        center: vec2(c.center),
                        radius: c.radius,
                    },
                    (None, rect) => {
                        let rect = rect.unwrap_or(Rect {
                            from: [0.0; 2],
                            to: [0.0; 2],
                        });
                        ZoneShape::Rect {
                            a: vec2(rect.from),
                            b: vec2(rect.to),
                        }
                    }
                };
                let owner = entry
                    .owner
                    .as_ref()
                    .and_then(|name| self.team_id(name))
                    .map_or(ZoneOwner::Neutral, ZoneOwner::Team);
                let behavior = match (entry.conquest, entry.shrink) {
                    (Some(c), _) => ZoneBehavior::Conquest {
                        attack_rate: c.attack_rate,
                        defend_rate: c.defend_rate,
                        idle_regen_rate: c.idle_regen_rate,
                        max_rate: c.max_rate,
                        shrink_with_progress: c.shrink_with_progress,
                        min_radius: c.min_radius,
                    },
                    (None, Some(s)) => ZoneBehavior::Shrink {
                        rate: s.rate,
                        min_radius: s.min_radius,
                    },
                    (None, None) => ZoneBehavior::Trigger,
                };
                ZoneSetup {
                    zone: Zone { shape, owner },
                    behavior,
                    style: ZoneStyle {
                        segments: entry.style.segments,
                        spin: entry.style.spin,
                        full_spin: entry.style.full_spin,
                    },
                }
            })
            .collect()
    }

    /// The scoring and rules. `[scoring] target` is a rule of its own.
    pub fn mode_rules(&self) -> ModeRules {
        let mut rules: Vec<Rule> = self
            .rules
            .iter()
            .map(|entry| Rule {
                on: match entry.on {
                    TriggerName::Kill => Trigger::Kill,
                    TriggerName::TeamKill => Trigger::TeamKill,
                    TriggerName::ZoneConquered => Trigger::ZoneConquered(entry.zone),
                    TriggerName::ZoneEntered => Trigger::ZoneEntered(entry.zone),
                    TriggerName::ZoneExited => Trigger::ZoneExited(entry.zone),
                    TriggerName::LastRider => Trigger::LastRider,
                    TriggerName::LastTeam => Trigger::LastTeam,
                    TriggerName::ScoreTarget => Trigger::ScoreTarget(entry.score.unwrap_or(0)),
                    TriggerName::TimeLimit => Trigger::TimeLimit,
                    TriggerName::NoHumans => Trigger::NoHumans,
                },
                then: entry
                    .r#do
                    .iter()
                    .map(|action| match action {
                        ActionEntry::AddPoints(a) => ModeAction::AddPoints {
                            to: a.to.into(),
                            points: a.points,
                        },
                        ActionEntry::Retire(target) => ModeAction::Retire((*target).into()),
                        ActionEntry::EndRound(e) => ModeAction::EndRound {
                            winner: e.winner.map(Into::into),
                            reason: e.reason.clone(),
                        },
                        ActionEntry::Announce(a) => ModeAction::Announce {
                            text: a.text.clone(),
                            color: a.color,
                        },
                    })
                    .collect(),
            })
            .collect();
        if let Some(target) = self.scoring.target {
            rules.push(Rule {
                on: Trigger::ScoreTarget(target),
                then: vec![ModeAction::EndRound {
                    winner: Some(Target::Actor),
                    reason: None,
                }],
            });
        }
        let s = self.scoring;
        ModeRules {
            scoring: Scoring {
                kill: s.kill,
                team_kill: s.team_kill,
                death: s.death,
                round_win: s.round_win,
            },
            rules,
        }
    }

    fn team_id(&self, name: &str) -> Option<TeamId> {
        let index = self.teams.team.iter().position(|t| t.name == name)?;
        u8::try_from(index).ok().map(TeamId)
    }

    /// Refuse mode tables no room can play. What needs the session's rate
    /// (MATCH-24) is checked by [`GameConfig::rules`].
    pub(super) fn check_mode(&self) -> Result<(), String> {
        if self.mode.as_ref().is_some_and(|m| m.trim().is_empty()) {
            return Err("mode: the name is empty".into());
        }
        self.check_teams()?;
        self.check_walls()?;
        self.check_spawns()?;
        self.check_zones()?;
        self.check_rules()
    }

    fn check_teams(&self) -> Result<(), String> {
        let teams = &self.teams.team;
        if teams.len() == 1 || teams.len() > usize::from(u8::MAX) {
            return Err(format!(
                "teams: 2 to 255 teams or none, not {}",
                teams.len()
            ));
        }
        for (i, team) in teams.iter().enumerate() {
            if team.name.trim().is_empty() || teams[..i].iter().any(|t| t.name == team.name) {
                return Err(format!("teams: empty or repeated name {:?}", team.name));
            }
            if !team.hue.is_finite() || !amount(team.spread) {
                return Err(format!("teams: bad hue or spread for {:?}", team.name));
            }
        }
        Ok(())
    }

    fn check_walls(&self) -> Result<(), String> {
        let half = Vec2::new(self.arena.width, self.arena.height) * 0.5;
        for &[x0, y0, x1, y1] in &self.arena.walls {
            let (a, b) = (Vec2::new(x0, y0), Vec2::new(x1, y1));
            let inside = |p: Vec2| p.is_finite() && p.abs().cmple(half).all();
            if !inside(a) || !inside(b) || a == b {
                return Err(format!(
                    "arena.walls: [{x0}, {y0}, {x1}, {y1}] is a point or leaves the arena"
                ));
            }
        }
        Ok(())
    }

    fn check_spawns(&self) -> Result<(), String> {
        let Spawns { layout, team } = &self.spawns;
        if *layout == LayoutKind::Random {
            return if team.is_empty() {
                Ok(())
            } else {
                Err("spawns: the random layout takes no [[spawns.team]]".into())
            };
        }
        if self.teams.team.is_empty() || team.len() != self.teams.team.len() {
            return Err("spawns: this layout needs one [[spawns.team]] per team".into());
        }
        let size = ArenaSize {
            width: self.arena.width,
            height: self.arena.height,
        };
        let half = Vec2::new(size.width, size.height) * 0.5;
        let walls: Vec<[Vec2; 2]> = shared::arena_walls(size.width, size.height)
            .iter()
            .chain(&self.arena.walls)
            .map(|w| [Vec2::new(w[0], w[1]), Vec2::new(w[2], w[3])])
            .collect();
        let rules = SpawnRules::from_sim(&self.physics);
        let mut taken = Vec::new();
        for entry in team {
            let area = region(entry.region);
            if !area.min.is_finite()
                || !area.max.is_finite()
                || area.min.cmpge(half).any()
                || area.max.cmple(-half).any()
            {
                return Err(format!(
                    "spawns: region {:?} is outside the arena",
                    entry.region
                ));
            }
            if *layout == LayoutKind::TeamRegions {
                if entry.heading.is_some() || !entry.slots.is_empty() {
                    return Err("spawns: heading and slots belong to the formation layout".into());
                }
                continue;
            }
            let Some(heading) = entry.heading else {
                return Err("spawns: a formation needs a heading".into());
            };
            for &slot in &entry.slots {
                let spawn = SafeSpawn {
                    position: vec2(slot),
                    direction: heading.vector(),
                };
                if !spawn_is_safe(&rules, spawn, size, &walls, &taken) {
                    return Err(format!(
                        "spawns: slot {slot:?} is too close to a wall or another slot"
                    ));
                }
                taken.push(spawn.position);
            }
        }
        Ok(())
    }

    fn check_zones(&self) -> Result<(), String> {
        if self.zones.len() > usize::from(u8::MAX) {
            return Err("zone: too many zones".into());
        }
        for (i, zone) in self.zones.iter().enumerate() {
            let err = |what: &str| Err(format!("zone {i}: {what}"));
            match (zone.circle, zone.rect) {
                (Some(c), None) => {
                    if !vec2(c.center).is_finite() || !amount(c.radius) || c.radius == 0.0 {
                        return err("a circle needs a center and a radius above 0");
                    }
                }
                (None, Some(r)) => {
                    let size = (vec2(r.to) - vec2(r.from)).abs();
                    if !size.is_finite() || size.min_element() == 0.0 {
                        return err("a rect needs two opposite corners");
                    }
                }
                _ => return err("give one of circle or rect"),
            }
            if let Some(owner) = &zone.owner
                && self.team_id(owner).is_none()
            {
                return err("the owner is not a team of this room");
            }
            if zone.conquest.is_some() && zone.shrink.is_some() {
                return err("give at most one of conquest or shrink");
            }
            if let Some(c) = zone.conquest {
                if zone.owner.is_none() {
                    return err("a conquest zone needs an owner");
                }
                let rates = [
                    c.attack_rate,
                    c.defend_rate,
                    c.idle_regen_rate,
                    c.max_rate.unwrap_or(0.0),
                    c.min_radius,
                ];
                if !rates.into_iter().all(amount) {
                    return err("conquest values must be 0 or above");
                }
                if c.shrink_with_progress && zone.circle.is_none() {
                    return err("only a circle shrinks");
                }
            }
            if let Some(s) = zone.shrink {
                if zone.circle.is_none() {
                    return err("only a circle shrinks");
                }
                if !amount(s.rate) || !amount(s.min_radius) {
                    return err("shrink values must be 0 or above");
                }
            }
            if zone.style.segments == 0
                || !zone.style.spin.is_finite()
                || !zone.style.full_spin.is_finite()
            {
                return err("bad style");
            }
        }
        Ok(())
    }

    fn check_rules(&self) -> Result<(), String> {
        let teams = !self.teams.team.is_empty();
        for (i, rule) in self.rules.iter().enumerate() {
            let err = |what: &str| Err(format!("rule {i}: {what}"));
            let zone_trigger = matches!(
                rule.on,
                TriggerName::ZoneConquered | TriggerName::ZoneEntered | TriggerName::ZoneExited
            );
            if rule.r#do.is_empty() {
                return err("`do` is empty");
            }
            if rule.zone.is_some() && !zone_trigger {
                return err("`zone` is for zone triggers");
            }
            if rule.score.is_some() != (rule.on == TriggerName::ScoreTarget) {
                return err("`score` goes with on = \"score_target\"");
            }
            if rule.score.is_some_and(|s| s <= 0) {
                return err("`score` must be above 0");
            }
            if zone_trigger {
                let watched: Vec<&ZoneEntry> = match rule.zone {
                    Some(z) => self.zones.get(usize::from(z)).into_iter().collect(),
                    None => self.zones.iter().collect(),
                };
                if watched.is_empty() {
                    return err("no such zone");
                }
                if rule.on == TriggerName::ZoneConquered
                    && watched.iter().all(|z| z.conquest.is_none())
                {
                    return err("no conquest zone to conquer");
                }
            }
            if matches!(rule.on, TriggerName::TeamKill | TriggerName::LastTeam) && !teams {
                return err("this trigger needs teams");
            }
        }
        Ok(())
    }
}
