//! The game part of a room's config file: the match and round rules, the
//! physics, the arena, the bots and the optional mode tables ([`mode`]). Whoever runs a room reads these tables
//! the same way; the rest of the file belongs to the runner (it takes the
//! tables left over, see [`GameConfig::take`]).
//!
//! ```toml
//! script = "my_mode.luau"     # optional: a Luau match mode, a file in this
//!                             # one's folder or below
//!
//! [match]
//! rounds = 5
//! intermission_secs = 3       # before round 1 and between rounds
//! end_screen_secs = 8         # after the last round, showing the scores
//!
//! [round]
//! secs = 90                   # 0: no time limit
//! respawn = "next_round"      # or "anytime"
//! last_standing = true        # needs respawn = "next_round"
//! end_without_humans = true   # optional, true by default
//! end_without_humans_secs = 4 # optional, 4 by default: bots ride on this long
//! respawn_delay_secs = 2      # optional, 2 by default: a bot's wait before it
//!                             # rides again, with respawn = "anytime"
//! turn_interval_secs = 0.04   # optional, 0.04 by default: shortest gap between
//!                             # two turns of a rider, in (0, 1]
//! countdown_secs = 3          # optional, `match.intermission_secs` by default:
//!                             # riders placed and frozen before a round
//! wind_down_secs = 0          # optional, 0 by default: riding on after a round
//!
//! [bots]
//! roster = "builtin"          # or a roster file, relative to this file
//!
//! [physics]                   # optional table, every key optional: the match
//! base_speed = 360.0          # physics, `shared::SimParams` (its field names;
//! trail_max_length = 2400.0   # the defaults are the `constants.rs` numbers)
//! on_foot = true              # dead human riders go on as soldiers (false by
//!                             # default; docs/specs/gameplay/soldier.md)
//! raygun = true               # soldiers may fire (true by default)
//! walk_speed = 50.0           # a soldier's top speed, units per second
//! reload_duration_secs = 5.0  # a soldier's wait after hitting a rider
//! soldier_radius = 4.0        # a soldier's body: kept from walls and trails,
//!                             # splatted by a head, hit by a shot
//! rider_radius = 6.0          # a rider's body around its head, for a shot
//! trail_height = 10.0         # walls and trails stop a shot below this
//! rider_height = 10.0         # a rider's body for a shot, from the floor
//! soldier_height = 8.0        # a soldier's body for a shot, from the floor
//! eye_height = 7.0            # a soldier's eye: its view and its shots
//!
//! [arena]                     # optional table
//! width = 2000.0              # optional, `ARENA_WIDTH` by default
//! height = 2000.0             # optional, `ARENA_HEIGHT` by default
//! walls = [[0.0, -100.0, 0.0, 100.0]]  # optional: inner walls, x1 y1 x2 y2
//! ```
//!
//! Every key is required unless marked optional. `[physics]` and `[arena]`
//! are parsed but never range checked: they apply as written, nonsense
//! included (the workbench rule); a wrong type or an
//! unknown key is a parse error. The checks that remain
//! (`turn_interval_secs`, the rules) guard files only.

pub mod mode;

use std::path::{Component, Path, PathBuf};

use bots::config::BotBuild;
pub use mode::ZoneSetup;
use mode::{RuleEntry, ScoringTable, Spawns, TeamsTable, ZoneEntry};
use serde::Deserialize;
use shared::match_rules::{RESPAWN_DELAY_TICKS, secs_to_ticks};
use shared::{ArenaSize, EndRules, MatchRules, Respawn, SimParams, TurnInterval};
use toml::{Table, Value};

/// The top-level keys of a config file that are the game's.
pub const TABLES: [&str; 12] = [
    "script", "match", "round", "bots", "physics", "arena", "mode", "teams", "spawns", "zone",
    "scoring", "rule",
];
/// The practice room: the game tables a client plays against the roster's
/// bots with no server. Parse it with [`GameConfig::parse`] (the builtin
/// roster needs no directory).
pub const PRACTICE: &str = include_str!("../rooms/practice.toml");
pub const FFA: &str = include_str!("../rooms/ffa.toml");
pub const ROUNDS: &str = include_str!("../rooms/rounds.toml");
pub const FORTRESS: &str = include_str!("../rooms/fortress.toml");
pub const SUMO: &str = include_str!("../rooms/sumo.toml");

/// A shipped room, as a menu offers it.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    /// The room file: game tables only, the builtin roster.
    pub text: &'static str,
}

/// Every shipped room, in menu order.
pub const PRESETS: [Preset; 5] = [
    Preset {
        id: "practice",
        label: "Practice",
        text: PRACTICE,
    },
    Preset {
        id: "ffa",
        label: "Free for all",
        text: FFA,
    },
    Preset {
        id: "rounds",
        label: "Rounds",
        text: ROUNDS,
    },
    Preset {
        id: "fortress",
        label: "Fortress",
        text: FORTRESS,
    },
    Preset {
        id: "sumo",
        label: "Sumo",
        text: SUMO,
    },
];
/// The `roster` value that names the roster embedded in the bots crate.
pub const BUILTIN: &str = "builtin";
/// Default of `round.end_without_humans_secs`.
pub const NO_HUMAN_DELAY_SECS: u32 = 4;
/// Longest `round.turn_interval_secs` accepted.
const MAX_TURN_INTERVAL_SECS: f64 = 1.0;

/// The game's tables of a config file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameConfig {
    pub r#match: Match,
    pub round: Round,
    pub bots: Bots,
    /// The match physics; every key optional, no range checks.
    #[serde(default)]
    pub physics: SimParams,
    /// The arena; every key optional, the size not range checked.
    #[serde(default)]
    pub arena: Arena,
    /// The Luau mode, as written ([`GameConfig::mode_script`]).
    #[serde(default)]
    pub script: Option<String>,
    /// The mode's display name.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub teams: TeamsTable,
    #[serde(default)]
    pub spawns: Spawns,
    #[serde(default, rename = "zone")]
    pub zones: Vec<ZoneEntry>,
    #[serde(default)]
    pub scoring: ScoringTable,
    #[serde(default, rename = "rule")]
    pub rules: Vec<RuleEntry>,
    /// Directory relative paths resolve against: the file's.
    #[serde(skip)]
    dir: PathBuf,
}

/// The top-level keys of an override config that are the game's.
pub const OVERRIDE_TABLES: [&str; 6] = ["mode", "match", "round", "physics", "arena", "bots"];

/// The game's part of an override-only room config: the mode to play, and only
/// what differs from the mode's own setup.
///
/// ```toml
/// mode = "fortress"          # a shipped mode's id, or a `.luau` file in this
///                            # one's folder or below
///
/// [match]                    # optional, as every key below
/// rounds = 10
/// intermission_secs = 3
/// end_screen_secs = 8
///
/// [round]
/// secs = 90                  # 0: no time limit
/// respawn = "next_round"     # or "anytime"
/// respawn_delay_secs = 2
/// last_standing = true
/// end_without_humans = true
/// end_without_humans_secs = 2
/// turn_interval_secs = 0.03
/// countdown_secs = 3
/// wind_down_secs = 2
///
/// [physics]                  # `shared::SimParams` fields
/// [arena]                    # width, height, walls
/// [bots]                     # roster: "builtin" or a file
/// ```
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomOverrides {
    pub mode: String,
    pub r#match: Option<MatchKeys>,
    pub round: Option<RoundKeys>,
    /// The `[physics]` keys as written, checked against [`SimParams`].
    pub physics: Option<Table>,
    pub arena: Option<ArenaKeys>,
    pub bots: Option<BotsKeys>,
    /// The file's folder; `None` for text that has none.
    #[serde(skip)]
    base_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchKeys {
    pub rounds: Option<u32>,
    pub intermission_secs: Option<f64>,
    pub end_screen_secs: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundKeys {
    pub secs: Option<f64>,
    pub respawn: Option<RespawnRule>,
    pub respawn_delay_secs: Option<f64>,
    pub last_standing: Option<bool>,
    pub end_without_humans: Option<bool>,
    pub end_without_humans_secs: Option<f64>,
    pub turn_interval_secs: Option<f64>,
    pub countdown_secs: Option<f64>,
    pub wind_down_secs: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArenaKeys {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub walls: Option<Vec<[f32; 4]>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotsKeys {
    pub roster: Option<String>,
}

/// The builds of a roster and the text they were read from; no text without a
/// roster.
pub type Roster = (Vec<BotBuild>, Option<String>);

impl RoomOverrides {
    /// Take the game's tables ([`OVERRIDE_TABLES`]) out of `text` and read
    /// them, unknown keys refused; the rest is the runner's to check. `base_dir`
    /// is the file's folder, empty for text that has none.
    pub fn parse(text: &str, base_dir: &Path) -> Result<(Self, Table), String> {
        let mut rest: Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut game = Table::new();
        for key in OVERRIDE_TABLES {
            if let Some(value) = rest.remove(key) {
                game.insert(key.into(), value);
            }
        }
        let mut config: Self = Value::Table(game)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        if config.mode.trim().is_empty() {
            return Err("mode: the name is empty".into());
        }
        if let Some(physics) = &config.physics {
            Value::Table(physics.clone())
                .try_into::<SimParams>()
                .map_err(|e| format!("physics: {e}"))?;
        }
        config.base_dir = (!base_dir.as_os_str().is_empty()).then(|| base_dir.to_path_buf());
        Ok((config, rest))
    }

    /// [`RoomOverrides::parse`] of the file at `path`.
    pub fn load(path: &Path) -> Result<(Self, Table), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text, dir_of(path)).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn base_dir(&self) -> Option<&Path> {
        self.base_dir.as_deref()
    }

    /// The room's roster: `[bots] roster` of this config, else `mode_roster`,
    /// the one the mode in `mode_dir` asks for.
    ///
    /// A config on disk is the operator's own, so it may name a file by its
    /// absolute path; everything else stays inside its folder.
    pub fn roster(&self, mode_roster: &str, mode_dir: Option<&Path>) -> Result<Roster, String> {
        match self.bots.as_ref().and_then(|bots| bots.roster.as_deref()) {
            Some(own) if self.base_dir.is_some() && Path::new(own).is_absolute() => {
                read_roster(Path::new(own))
            }
            Some(own) => Self::resolve_roster(own, self.base_dir()),
            None => Self::resolve_roster(mode_roster, mode_dir),
        }
    }

    /// `""` (no roster), [`BUILTIN`], or a file inside `base_dir`.
    pub fn resolve_roster(spec: &str, base_dir: Option<&Path>) -> Result<Roster, String> {
        match spec {
            "" => Ok((Vec::new(), None)),
            BUILTIN => Ok((
                bots::roster::builtin()?,
                Some(bots::roster::BUILTIN_TEXT.to_owned()),
            )),
            _ if !is_inside(spec) => Err(format!(
                "bots.roster: {spec:?} must be a path inside its folder, written with `/`"
            )),
            _ => match base_dir {
                Some(dir) => read_roster(&dir.join(spec)),
                None => Err(format!("bots.roster: {spec:?} needs a folder on disk")),
            },
        }
    }
}

fn read_roster(path: &Path) -> Result<Roster, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((bots::roster::load(path)?, Some(text)))
}

/// No `..`, absolute path, drive or network share. `\\` and `:` are refused on
/// every system, so a file means the same everywhere.
fn is_inside(path: &str) -> bool {
    !path.contains(['\\', ':'])
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The folder of the room file at `path`, `.` for a bare file name.
pub fn dir_of(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The arena's size in world units and its inner walls.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Arena {
    pub width: f32,
    pub height: f32,
    /// `[x1, y1, x2, y2]`.
    pub walls: Vec<[f32; 4]>,
}

impl Default for Arena {
    fn default() -> Self {
        let size = ArenaSize::default();
        Self {
            width: size.width,
            height: size.height,
            walls: Vec::new(),
        }
    }
}

/// A match: its rounds and the breaks around them.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Match {
    pub rounds: u32,
    pub intermission_secs: u32,
    pub end_screen_secs: u32,
}

/// One round: its length, respawns and end conditions.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Round {
    pub secs: u32,
    pub respawn: RespawnRule,
    pub last_standing: bool,
    #[serde(default = "yes")]
    pub end_without_humans: bool,
    /// Seconds the bots keep riding after the last human is out.
    #[serde(default = "no_human_delay_secs")]
    pub end_without_humans_secs: u32,
    /// Shortest time between two executed turns of one rider.
    #[serde(default = "turn_interval_secs")]
    pub turn_interval_secs: f64,
    /// Seconds a bot waits before it rides again (`respawn = "anytime"`).
    #[serde(default = "respawn_delay_secs")]
    pub respawn_delay_secs: f64,
    /// Seconds of the countdown; `match.intermission_secs` without.
    pub countdown_secs: Option<u32>,
    /// Seconds the riders ride on after a round is decided.
    #[serde(default)]
    pub wind_down_secs: u32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RespawnRule {
    /// A dead rider comes back during the round.
    Anytime,
    /// A dead rider waits for the next round.
    NextRound,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bots {
    pub roster: String,
}

fn yes() -> bool {
    true
}

fn respawn_delay_secs() -> f64 {
    secs_of(RESPAWN_DELAY_TICKS, shared::TICK_HZ)
}

fn turn_interval_secs() -> f64 {
    shared::MIN_TURN_INTERVAL_SECS
}

fn no_human_delay_secs() -> u32 {
    NO_HUMAN_DELAY_SECS
}

/// `secs` in ticks at `hz`, rounded; a negative or NaN value is 0, a huge one
/// saturates.
pub fn ticks_of(secs: f64, hz: f64) -> u32 {
    (secs * hz).round().max(0.0) as u32
}

/// `ticks` in seconds at `hz`.
pub fn secs_of(ticks: u32, hz: f64) -> f64 {
    f64::from(ticks) / hz
}

impl GameConfig {
    /// Take the game's tables ([`TABLES`]) out of a parsed file and read
    /// them, unknown keys refused; what is left in `table` is the runner's to
    /// check. Relative paths (`bots.roster`) resolve against `dir`.
    pub fn take(table: &mut Table, dir: &Path) -> Result<Self, String> {
        let mut game = Table::new();
        for key in TABLES {
            if let Some(value) = table.remove(key) {
                game.insert(key.into(), value);
            }
        }
        let mut config: Self = Value::Table(game)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        config.dir = dir.to_path_buf();
        config.check_mode()?;
        Ok(config)
    }

    /// A whole file's text: the game's tables and the rest, unread.
    pub fn parse(text: &str, dir: &Path) -> Result<(Self, Table), String> {
        let mut table: Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let config = Self::take(&mut table, dir)?;
        Ok((config, table))
    }

    /// [`GameConfig::parse`] of the file at `path`.
    pub fn load(path: &Path) -> Result<(Self, Table), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text, dir_of(path)).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The file of the room's Luau mode (`script`), in the room's folder.
    ///
    /// A room file may come from anyone, so the file stays inside that folder:
    /// an absolute path, a network share or a `..` is refused, and so is any
    /// script for text that has no folder.
    pub fn mode_script(&self) -> Result<Option<PathBuf>, String> {
        let Some(script) = self.script.as_deref() else {
            return Ok(None);
        };
        if !script.ends_with(".luau") {
            return Err(format!("script: {script:?} is not a `.luau` file"));
        }
        if !is_inside(script) {
            return Err(format!(
                "script: {script:?} must be a path inside the room's folder, written with `/`"
            ));
        }
        if self.dir.as_os_str().is_empty() {
            return Err(format!("script: {script:?} needs a room file on disk"));
        }
        Ok(Some(self.dir.join(script)))
    }

    /// The match rules at `hz` ticks per second. `needs_human` is the
    /// runner's: whether the match waits for a person. Rules that cannot run
    /// are an error.
    pub fn rules(&self, hz: f64, needs_human: bool) -> Result<MatchRules, String> {
        let respawn = match self.round.respawn {
            RespawnRule::Anytime => Respawn::After(ticks_of(self.round.respawn_delay_secs, hz)),
            RespawnRule::NextRound => Respawn::Never,
        };
        let rules = MatchRules {
            respawn,
            end: EndRules {
                time_limit: (self.round.secs > 0).then(|| secs_to_ticks(self.round.secs, hz)),
                last_standing: self.round.last_standing,
                no_human_left: self
                    .round
                    .end_without_humans
                    .then(|| secs_to_ticks(self.round.end_without_humans_secs, hz)),
            },
            rounds: self.r#match.rounds,
            intermission: secs_to_ticks(
                self.round
                    .countdown_secs
                    .unwrap_or(self.r#match.intermission_secs),
                hz,
            ),
            wind_down: secs_to_ticks(self.round.wind_down_secs, hz),
            final_intermission: secs_to_ticks(self.r#match.end_screen_secs, hz),
            needs_human,
        };
        rules.validate_with(self.mode_rules().can_end_round_with(&rules))?;
        if rules.intermission == 0 || rules.final_intermission == 0 {
            return Err(
                "intermission_secs, countdown_secs and end_screen_secs must be at least 1".into(),
            );
        }
        Ok(rules)
    }

    /// The arena size as written (unchecked).
    pub fn arena_size(&self) -> ArenaSize {
        ArenaSize {
            width: self.arena.width,
            height: self.arena.height,
        }
    }

    /// The room's minimum turn interval, in ticks of `hz` (rounded up).
    pub fn turn_interval(&self, hz: f64) -> Result<TurnInterval, String> {
        let secs = self.round.turn_interval_secs;
        if !(secs > 0.0 && secs <= MAX_TURN_INTERVAL_SECS) {
            return Err(format!(
                "round.turn_interval_secs must be in (0, {MAX_TURN_INTERVAL_SECS}], not {secs}"
            ));
        }
        Ok(TurnInterval::from_secs(secs, hz))
    }

    /// The text of the roster [`GameConfig::roster`] reads: the embedded
    /// string or the file, as written.
    pub fn roster_text(&self) -> Result<String, String> {
        match self.bots.roster.as_str() {
            BUILTIN => Ok(bots::roster::BUILTIN_TEXT.to_owned()),
            path => {
                let path = self.dir.join(path);
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
            }
        }
    }

    /// The builds to seat, one bot each.
    pub fn roster(&self) -> Result<Vec<BotBuild>, String> {
        match self.bots.roster.as_str() {
            BUILTIN => bots::roster::builtin(),
            path => bots::roster::load(&self.dir.join(path)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::ZoneOwner;
    use shared::spawn::SpawnLayout;

    const MINIMAL: &str = "[match]
rounds = 1
intermission_secs = 3
end_screen_secs = 8
[round]
secs = 0
respawn = \"next_round\"
last_standing = true
[bots]
roster = \"builtin\"
";

    fn file(extra: &str) -> Result<(GameConfig, Table), String> {
        GameConfig::parse(&format!("{MINIMAL}{extra}"), Path::new(""))
    }

    fn rules_file(round: &str) -> Result<GameConfig, String> {
        let text = format!(
            "[match]\nrounds = 7\nintermission_secs = 3\nend_screen_secs = 8\n\
             [round]\n{round}\n[bots]\nroster = \"builtin\"\n"
        );
        GameConfig::parse(&text, Path::new("")).map(|(config, _)| config)
    }

    #[test]
    fn the_practice_room_holds_only_game_tables_and_plays_without_a_filesystem() {
        let (config, rest) = GameConfig::parse(PRACTICE, Path::new("")).unwrap();
        assert!(
            rest.is_empty(),
            "left over: {:?}",
            rest.keys().collect::<Vec<_>>()
        );
        let rules = config.rules(shared::TICK_HZ, true).unwrap();
        assert!(rules.needs_human && rules.rounds >= 1);
        assert!(config.turn_interval(shared::TICK_HZ).is_ok());
        assert!(!config.roster().unwrap().is_empty());
    }

    #[test]
    fn the_game_tables_are_taken_and_the_rest_is_left() {
        let (config, rest) = file("[server]\nname = \"t\"\n[fog]\nenabled = true\n").unwrap();
        assert_eq!(config.r#match.rounds, 1);
        let mut left: Vec<&str> = rest.keys().map(String::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, ["fog", "server"]);
        // A missing game table is an error, not left to the runner.
        assert!(GameConfig::parse("[server]\nname = \"t\"", Path::new("")).is_err());
    }

    #[test]
    fn physics_and_arena_default_to_the_compiled_numbers() {
        let (config, _) = file("").unwrap();
        assert_eq!(config.physics, SimParams::DEFAULT);
        assert_eq!(config.arena_size(), ArenaSize::default());
    }

    #[test]
    fn physics_and_arena_tables_set_some_keys_and_take_any_value() {
        let (config, _) = file(
            "[physics]
base_speed = 720.0
rubber_approach_per_sec = 0.0
trail_max_length = -1.0
[arena]
width = 300.0
",
        )
        .unwrap();
        assert_eq!(config.physics.base_speed, 720.0);
        assert_eq!(config.physics.rubber_approach_per_sec, 0.0);
        assert_eq!(config.physics.trail_max_length, -1.0);
        assert_eq!(
            config.physics.max_speed_mult,
            SimParams::DEFAULT.max_speed_mult
        );
        assert_eq!(
            config.arena_size(),
            ArenaSize {
                width: 300.0,
                height: ArenaSize::default().height
            }
        );
    }

    #[test]
    fn an_unknown_key_or_a_wrong_type_in_the_game_tables_is_a_parse_error() {
        for bad in [
            "[physics]
base_spede = 1.0",
            // Removed with the grind falloff: an old config fails loudly.
            "[physics]
grind_offset = 24.0",
            "[physics]
base_speed = \"fast\"",
            "[arena]
depth = 1.0",
        ] {
            assert!(file(bad).is_err(), "{bad} accepted");
        }
        let extra_bots_key =
            MINIMAL.replace("roster = \"builtin\"\n", "roster = \"b\"\ncount = 3\n");
        assert!(GameConfig::parse(&extra_bots_key, Path::new("")).is_err());
    }

    #[test]
    fn rules_come_from_the_file_and_bad_ones_are_refused() {
        let rounds = "secs = 0\nrespawn = \"next_round\"\nlast_standing = true";
        let rules = rules_file(rounds)
            .unwrap()
            .rules(shared::TICK_HZ, true)
            .unwrap();
        assert_eq!((rules.rounds, rules.end.time_limit), (7, None));
        assert_eq!(
            rules.end.no_human_left,
            Some(secs_to_ticks(4, shared::TICK_HZ))
        );
        assert!(rules.needs_human);
        let lab = rules_file(rounds)
            .unwrap()
            .rules(shared::TICK_HZ, false)
            .unwrap();
        assert_eq!(
            MatchRules {
                needs_human: true,
                ..lab
            },
            rules
        );
        let now = rules_file(&format!("{rounds}\nend_without_humans_secs = 0")).unwrap();
        assert_eq!(
            now.rules(shared::TICK_HZ, true).unwrap().end.no_human_left,
            Some(0)
        );
        let off = rules_file(&format!("{rounds}\nend_without_humans = false")).unwrap();
        assert_eq!(
            off.rules(shared::TICK_HZ, true).unwrap().end.no_human_left,
            None
        );
        // Last standing with respawns could never end a round.
        let bad = rounds.replace("next_round", "anytime");
        assert!(
            rules_file(&bad)
                .unwrap()
                .rules(shared::TICK_HZ, true)
                .is_err()
        );
        assert!(rules_file("secs = 90").is_err());
        assert!(rules_file(&rounds.replace("next_round", "sometimes")).is_err());
    }

    #[test]
    fn the_turn_interval_defaults_to_the_shared_one_and_is_bounded() {
        let round = |extra: &str| {
            rules_file(&format!(
                "secs = 0\nrespawn = \"next_round\"\nlast_standing = true\n{extra}"
            ))
            .unwrap()
        };
        assert_eq!(
            round("").turn_interval(shared::TICK_HZ),
            Ok(TurnInterval::default())
        );
        assert_eq!(
            round("turn_interval_secs = 0.25").turn_interval(shared::TICK_HZ),
            Ok(TurnInterval::from_secs(0.25, shared::TICK_HZ))
        );
        for bad in ["0", "-0.1", "1.5", "nan"] {
            let config = round(&format!("turn_interval_secs = {bad}"));
            assert!(
                config.turn_interval(shared::TICK_HZ).is_err(),
                "{bad} accepted"
            );
        }
    }

    #[test]
    fn every_preset_parses_and_plays_without_a_filesystem() {
        for preset in PRESETS {
            let (config, rest) = GameConfig::parse(preset.text, Path::new(""))
                .unwrap_or_else(|e| panic!("{}: {e}", preset.id));
            assert!(rest.is_empty(), "{}: {rest:?}", preset.id);
            config
                .rules(shared::TICK_HZ, true)
                .unwrap_or_else(|e| panic!("{}: {e}", preset.id));
            assert!(config.turn_interval(shared::TICK_HZ).is_ok());
            assert!(!config.roster().unwrap().is_empty());
        }
    }

    #[test]
    fn the_mode_tables_resolve_to_what_a_runner_plays() {
        let load = |text| GameConfig::parse(text, Path::new("")).unwrap().0;
        let fortress = load(FORTRESS);
        let teams = fortress.teams().0;
        assert_eq!(teams.len(), 2);
        let owners: Vec<_> = fortress.zones().iter().map(|z| z.zone.owner).collect();
        assert_eq!(
            owners,
            [ZoneOwner::Team(teams[0].id), ZoneOwner::Team(teams[1].id)]
        );
        let SpawnLayout::Formation(sides) = fortress.spawn_layout() else {
            panic!("not a formation");
        };
        // Mirrored across the arena.
        for (a, b) in sides[0].slots.iter().zip(&sides[1].slots) {
            assert_eq!((-a.x, a.y), (b.x, b.y));
        }
        assert_eq!(sides[0].heading, -sides[1].heading);
        assert!(fortress.mode_rules().can_end_round());
        assert!(fortress.rules(shared::TICK_HZ, true).unwrap().wind_down > 0);

        // Sumo's ring starts around every corner of its arena.
        let sumo = load(SUMO);
        let size = sumo.arena_size();
        let corner = glam::DVec2::new(size.width.into(), size.height.into()) * 0.5;
        assert!(sumo.zones()[0].zone.shape.contains(corner));
        assert!(load(FFA).mode_rules().awards_points());
    }

    const TEAMS: &str = "[[teams.team]]\nname = \"a\"\nhue = 0.0\n\
                         [[teams.team]]\nname = \"b\"\nhue = 90.0\n";
    const CIRCLE: &str = "circle = { center = [0.0, 0.0], radius = 50.0 }";

    #[test]
    fn mode_tables_no_room_can_play_are_refused() {
        let zone = |body: &str| format!("{TEAMS}[[zone]]\n{body}\n");
        let spawns = |a: &str, b: &str| {
            format!(
                "{TEAMS}[spawns]\nlayout = \"formation\"\n\
                 [[spawns.team]]\nregion = [-500.0, -400.0, -300.0, 400.0]\n{a}\n\
                 [[spawns.team]]\nregion = [300.0, -400.0, 500.0, 400.0]\n{b}\n"
            )
        };
        let side = "heading = \"right\"\nslots = [[-400.0, 0.0]]";
        let other = "heading = \"left\"\nslots = [[400.0, 0.0]]";
        assert!(file(&spawns(side, other)).is_ok());
        assert!(file(&zone(&format!("{CIRCLE}\nowner = \"a\"\nconquest = {{}}"))).is_ok());
        for (why, bad) in [
            (
                "one team",
                "[[teams.team]]\nname = \"a\"\nhue = 0.0\n".into(),
            ),
            ("repeated name", TEAMS.replace("\"b\"", "\"a\"")),
            (
                "neutral conquest",
                zone(&format!("{CIRCLE}\nconquest = {{}}")),
            ),
            ("unknown owner", zone(&format!("{CIRCLE}\nowner = \"c\""))),
            ("no shape", zone("owner = \"a\"")),
            (
                "shrinking rect",
                zone("rect = { from = [0.0, 0.0], to = [9.0, 9.0] }\nshrink = { rate = 1.0 }"),
            ),
            ("unknown zone key", zone(&format!("{CIRCLE}\ncolour = 1"))),
            (
                "wall outside",
                "[arena]\nwalls = [[0.0, 0.0, 9000.0, 0.0]]".into(),
            ),
            (
                "slot in a wall",
                spawns("heading = \"left\"\nslots = [[-740.0, 0.0]]", other),
            ),
            ("no heading", spawns("slots = [[-400.0, 0.0]]", other)),
            (
                "layout without teams",
                "[spawns]\nlayout = \"team_regions\"".into(),
            ),
            (
                "rule on a missing zone",
                "[[rule]]\non = \"zone_exited\"\ndo = [{ retire = \"actor\" }]".into(),
            ),
            (
                "score target without a score",
                "[[rule]]\non = \"score_target\"\ndo = [{ end_round = {} }]".into(),
            ),
            (
                "team trigger without teams",
                "[[rule]]\non = \"last_team\"\ndo = [{ end_round = {} }]".into(),
            ),
        ] {
            assert!(file(&bad).is_err(), "{why} accepted");
        }
    }

    #[test]
    fn a_round_without_respawns_needs_something_to_end_it() {
        let endless = "secs = 0\nrespawn = \"next_round\"\nlast_standing = false\n\
                       end_without_humans = false";
        let rules = |round: &str| rules_file(round).unwrap().rules(shared::TICK_HZ, true);
        assert!(rules(endless).is_err());
        let ending = format!("{endless}\n[scoring]\ntarget = 3\nkill = 1");
        assert!(rules(&ending).is_ok());
    }

    #[test]
    fn the_countdown_defaults_to_the_intermission() {
        let rules = |extra: &str| {
            rules_file(&format!(
                "secs = 30\nrespawn = \"anytime\"\nlast_standing = false\n{extra}"
            ))
            .unwrap()
            .rules(shared::TICK_HZ, true)
        };
        let plain = rules("").unwrap();
        assert_eq!(plain.intermission, secs_to_ticks(3, shared::TICK_HZ));
        assert_eq!(plain.wind_down, 0);
        let own = rules("countdown_secs = 5\nwind_down_secs = 2").unwrap();
        assert_eq!(own.intermission, secs_to_ticks(5, shared::TICK_HZ));
        assert_eq!(own.wind_down, secs_to_ticks(2, shared::TICK_HZ));
        assert!(rules("countdown_secs = 0").is_err());
    }

    #[test]
    fn the_respawn_delay_is_a_round_key_in_seconds() {
        let delay = |delay: &str| {
            rules_file(&format!(
                "secs = 30\nrespawn = \"anytime\"\nlast_standing = false\n{delay}"
            ))
            .unwrap()
            .rules(shared::TICK_HZ, true)
            .unwrap()
            .respawn
        };
        assert_eq!(delay(""), Respawn::After(RESPAWN_DELAY_TICKS));
        assert_eq!(delay("respawn_delay_secs = 3.5"), Respawn::After(420));
    }

    #[test]
    fn a_script_file_stays_inside_the_rooms_folder() {
        let script = |script: &str, dir: &str| {
            let text = format!("script = '{script}'\n{MINIMAL}");
            let (config, _) = GameConfig::parse(&text, Path::new(dir)).unwrap();
            config.mode_script().map(|found| found.is_some())
        };
        for escape in [
            r"\\attacker\share\x.luau",
            "//attacker/share/x.luau",
            "C:/Windows/Temp/x.luau",
            "/etc/x.luau",
            "../../x.luau",
            "modes/../../x.luau",
            "./x.luau",
        ] {
            assert!(script(escape, "rooms").is_err(), "{escape}");
        }
        assert_eq!(script("modes/mine.luau", "rooms"), Ok(true));
        assert!(script("mine.luau", "").is_err(), "no folder");
        assert!(script("mine", "rooms").is_err(), "not a `.luau` file");
        assert_eq!(dir_of(Path::new("room.toml")), Path::new("."));
    }
}
