//! Game settings of a server, from a TOML file: the room, the match and round
//! rules, and the bots. `SERVER_CONFIG=path` loads a file; without it the
//! server runs the official config embedded at build time
//! (`config/official.toml` in this crate). Deployment settings (ports,
//! advertised host, manager, secrets) stay in env vars.
//!
//! ```toml
//! [server]
//! name = "Tron Zero"
//! max_players = 10            # humans; bots do not count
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
//! respawn_delay_secs = 2     # optional, 2 by default: a bot's wait before it
//!                             # rides again, with respawn = "anytime"
//! turn_interval_secs = 0.04   # optional, 0.04 by default: shortest gap between
//!                             # two turns of a rider, in (0, 1]
//!
//! [bots]
//! roster = "builtin"          # or a roster file, relative to this file
//!
//! [fog]                       # optional table: without it, no fog
//! enabled = true
//! glow = true                 # optional, true by default
//! sparks = true               # optional, true by default
//! cone_angle = 120            # optional, degrees, 120 by default
//! cone_range = 380            # optional, world units, 380 by default
//! proximity_radius = 90       # optional, always seen around the rider
//! glow_radius = 72            # optional, around every seen trail part; absent:
//!                             # the room's grind range
//! sparks_radius = 150         # optional, around a grinding rider
//! sparks_secs = 2             # optional, how long the sparks circle lasts
//!
//! [physics]                   # optional table, every key optional: the match
//! base_speed = 360.0          # physics, `shared::SimParams` (its field names;
//! trail_max_length = 2400.0   # the defaults are the `constants.rs` numbers)
//!
//! [arena]                     # optional table
//! width = 2000.0              # optional, `ARENA_WIDTH` by default
//! height = 2000.0             # optional, `ARENA_HEIGHT` by default
//!
//! [net]                       # optional table, every key optional: the turn
//! late_window_ticks = 12      # timing, `shared::NetParams` (the `TURN_*`
//! resend_ticks = 48           # constants by default: 0.1 s and 0.4 s at the
//!                             # session's rate)
//!
//! [session]                   # optional table
//! tick_hz = 120               # optional, ticks per second (120 by default). A
//!                             # property of the session: clients must run the
//!                             # same rate (`TRON_TICK_HZ`); the env var of the
//!                             # same name overrides this key. Not a number a
//!                             # timestep can be made of (0, negative, NaN):
//!                             # the default is kept, with a warning.
//! ```
//!
//! Every key is required unless marked optional. An invalid file stops the
//! server. `[physics]`, `[arena]` and `[net]` are parsed but never range
//! checked: they apply as written, nonsense included (the workbench rule,
//! `plans/workbench.md`); a wrong type or an unknown key is a parse error.
//! The checks that remain (`turn_interval_secs`, the rules, the fog cone)
//! guard files only.

use std::path::{Path, PathBuf};

use bots::config::BotBuild;
use serde::Deserialize;
use shared::match_rules::secs_to_ticks;
use shared::{
    ArenaSize, EndRules, FogRules, MatchRules, NetParams, Respawn, SimParams, TickRate,
    TurnInterval,
};

/// Env var naming the config file.
pub const CONFIG_ENV: &str = "SERVER_CONFIG";
/// The `roster` value that names the roster embedded in the bots crate.
const BUILTIN: &str = "builtin";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub server: Room,
    pub r#match: Match,
    pub round: Round,
    pub bots: Bots,
    pub fog: Option<Fog>,
    /// The match physics; every key optional, no range checks.
    #[serde(default)]
    pub physics: SimParams,
    /// The arena size; every key optional, no range checks.
    #[serde(default)]
    pub arena: Arena,
    /// Turn timing; every key optional, no range checks. An absent key is the
    /// default of the session's rate (`ServerConfig::net`).
    #[serde(default)]
    pub net: NetOverrides,
    /// Values of the session as a whole.
    #[serde(default)]
    pub session: Session,
    /// Directory relative paths resolve against: the file's.
    #[serde(skip)]
    dir: PathBuf,
}

/// The room as listed in the lobby.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Room {
    pub name: String,
    pub max_players: u32,
}

/// `[session]`: what is true of the room for as long as it runs.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Session {
    /// Ticks per second; absent: [`shared::TICK_HZ`].
    pub tick_hz: Option<f64>,
}

/// `[net]` as written: every key optional, so the defaults can follow the
/// rate (`NetParams::at`).
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetOverrides {
    pub late_window_ticks: Option<u32>,
    pub max_lead_ticks: Option<i32>,
    pub queue_cap: Option<u32>,
    pub batch_max: Option<u32>,
    pub resend_ticks: Option<u32>,
}

/// The arena's size in world units.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Arena {
    pub width: f32,
    pub height: f32,
}

impl Default for Arena {
    fn default() -> Self {
        let size = ArenaSize::default();
        Self {
            width: size.width,
            height: size.height,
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
}

fn respawn_delay_secs() -> f64 {
    crate::tuning::secs_of(shared::match_rules::RESPAWN_DELAY_TICKS, shared::TICK_HZ)
}

fn turn_interval_secs() -> f64 {
    shared::MIN_TURN_INTERVAL_SECS
}

/// Longest `round.turn_interval_secs` accepted.
const MAX_TURN_INTERVAL_SECS: f64 = 1.0;

/// Default of `round.end_without_humans_secs`.
pub(crate) const NO_HUMAN_DELAY_SECS: u32 = 4;

fn no_human_delay_secs() -> u32 {
    NO_HUMAN_DELAY_SECS
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RespawnRule {
    /// A dead rider comes back during the round.
    Anytime,
    /// A dead rider waits for the next round.
    NextRound,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bots {
    pub roster: String,
}

/// Fog of war (`docs/specs/fog.md`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fog {
    pub enabled: bool,
    #[serde(default = "yes")]
    pub glow: bool,
    #[serde(default = "yes")]
    pub sparks: bool,
    #[serde(default = "cone_angle")]
    pub cone_angle: f32,
    #[serde(default = "cone_range")]
    pub cone_range: f32,
    #[serde(default = "proximity_radius")]
    pub proximity_radius: f32,
    /// Absent: the room's live grind range.
    #[serde(default)]
    pub glow_radius: Option<f32>,
    #[serde(default = "sparks_radius")]
    pub sparks_radius: f32,
    #[serde(default = "sparks_secs")]
    pub sparks_secs: f32,
}

fn cone_angle() -> f32 {
    FogRules::DEFAULT.cone_angle
}

fn cone_range() -> f32 {
    FogRules::DEFAULT.cone_range
}

fn proximity_radius() -> f32 {
    FogRules::DEFAULT.proximity_radius
}

fn sparks_radius() -> f32 {
    FogRules::DEFAULT.sparks_radius
}

fn sparks_secs() -> f32 {
    FogRules::DEFAULT.sparks_secs
}

impl ServerConfig {
    /// The file named by `SERVER_CONFIG`, else the official one.
    pub fn from_env() -> Result<Self, String> {
        match std::env::var(CONFIG_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
        {
            Some(path) => Self::load(Path::new(path.trim())),
            None => Self::official(),
        }
    }

    /// The official config, embedded at build time.
    pub fn official() -> Result<Self, String> {
        Self::parse(include_str!("../config/official.toml"), Path::new(""))
            .map_err(|e| format!("official config: {e}"))
    }

    /// The local-play config (`config/local.toml`: five last-standing rounds
    /// with the built-in bots), used by the sidecar the client hosts.
    pub fn local() -> Result<Self, String> {
        Self::parse(include_str!("../config/local.toml"), Path::new(""))
            .map_err(|e| format!("local config: {e}"))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new(""));
        Self::parse(&text, dir).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let mut config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        config.dir = dir.to_path_buf();
        Ok(config)
    }

    /// The session's tick rate: `[session] tick_hz`, else the compiled one. A
    /// value no timestep can be made of keeps the default, with a warning.
    pub fn tick_rate(&self) -> TickRate {
        match self.session.tick_hz {
            None => TickRate::DEFAULT,
            Some(hz) => {
                let (rate, taken) = TickRate::DEFAULT.or_keep(hz);
                if !taken {
                    tracing::warn!(hz, "session.tick_hz is not a rate; keeping the default");
                }
                rate
            }
        }
    }

    /// The turn timing: the file's keys over the defaults of `hz`.
    pub fn net(&self, hz: f64) -> NetParams {
        let (set, base) = (&self.net, NetParams::at(hz));
        NetParams {
            late_window_ticks: set.late_window_ticks.unwrap_or(base.late_window_ticks),
            max_lead_ticks: set.max_lead_ticks.unwrap_or(base.max_lead_ticks),
            queue_cap: set.queue_cap.unwrap_or(base.queue_cap),
            batch_max: set.batch_max.unwrap_or(base.batch_max),
            resend_ticks: set.resend_ticks.unwrap_or(base.resend_ticks),
        }
    }

    /// The match rules at `hz` ticks per second. A match always needs a
    /// human: bots alone never play. Rules that cannot run are an error.
    pub fn rules(&self, hz: f64) -> Result<MatchRules, String> {
        let respawn = match self.round.respawn {
            RespawnRule::Anytime => {
                Respawn::After(crate::tuning::ticks_of(self.round.respawn_delay_secs, hz))
            }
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
            intermission: secs_to_ticks(self.r#match.intermission_secs, hz),
            final_intermission: secs_to_ticks(self.r#match.end_screen_secs, hz),
            needs_human: true,
        };
        rules.validate()?;
        if rules.intermission == 0 || rules.final_intermission == 0 {
            return Err("intermission_secs and end_screen_secs must be at least 1".into());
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

    /// Everything a break can change, as the config gives it: the first
    /// `applied` of a room's tuning. Runs the file checks.
    pub fn tuning(&self, hz: f64) -> Result<crate::tuning::MatchTuning, String> {
        let rules = self.rules(hz)?;
        self.turn_interval(hz)?;
        Ok(crate::tuning::MatchTuning {
            physics: self.physics,
            arena: self.arena_size(),
            turn_interval_secs: self.round.turn_interval_secs,
            rules: crate::tuning::MatchRulesDraft::from_rules(&rules, hz),
            fog: self.fog()?,
            net: self.net(hz),
        })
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

    /// The fog rules to replicate; `None` without a `[fog]` table or when it
    /// is not enabled.
    pub fn fog(&self) -> Result<Option<FogRules>, String> {
        let Some(fog) = self.fog.as_ref().filter(|f| f.enabled) else {
            return Ok(None);
        };
        if !(fog.cone_angle > 0.0 && fog.cone_angle < 360.0 && fog.cone_range > 0.0) {
            return Err("fog.cone_angle must be in (0, 360) and fog.cone_range above 0".into());
        }
        Ok(Some(FogRules {
            glow: fog.glow,
            sparks: fog.sparks,
            cone_angle: fog.cone_angle,
            cone_range: fog.cone_range,
            proximity_radius: fog.proximity_radius,
            glow_radius: fog.glow_radius,
            sparks_radius: fog.sparks_radius,
            sparks_secs: fog.sparks_secs,
        }))
    }

    /// The text of the roster [`ServerConfig::roster`] reads: the embedded
    /// string or the file, as written (the Bots tab edits it).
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

    #[test]
    fn every_shipped_config_and_its_roster_load() {
        for text in [
            include_str!("../config/official.toml"),
            include_str!("../config/local.toml"),
            include_str!("../config/dev-cloud.toml"),
        ] {
            let config = ServerConfig::parse(text, Path::new("")).unwrap();
            config.rules(shared::TICK_HZ).unwrap();
            // No shipped config sets the new tables: the compiled defaults.
            let tuning = config.tuning(shared::TICK_HZ).unwrap();
            assert_eq!(tuning.physics, SimParams::DEFAULT);
            assert_eq!(tuning.arena, ArenaSize::default());
            assert_eq!(tuning.net, NetParams::DEFAULT);
            assert!(!config.roster().unwrap().is_empty());
            // The text the Bots tab edits is what the builds were read from.
            let text = config.roster_text().unwrap();
            let names = |builds: Vec<BotBuild>| -> Vec<String> {
                builds.into_iter().map(|b| b.name).collect()
            };
            assert_eq!(
                names(bots::roster::parse(&text).unwrap()),
                names(config.roster().unwrap())
            );
        }
    }

    fn minimal(extra: &str) -> Result<ServerConfig, String> {
        let text = format!(
            "[server]
name = \"t\"
max_players = 4
             [match]
rounds = 1
intermission_secs = 3
end_screen_secs = 8
             [round]
secs = 0
respawn = \"next_round\"
last_standing = true
             [bots]
roster = \"builtin\"
{extra}"
        );
        ServerConfig::parse(&text, Path::new(""))
    }

    #[test]
    fn physics_arena_and_net_default_to_the_compiled_numbers() {
        let config = minimal("").unwrap();
        assert_eq!(config.physics, SimParams::DEFAULT);
        assert_eq!(config.arena_size(), ArenaSize::default());
        assert_eq!(config.net(shared::TICK_HZ), NetParams::DEFAULT);
        let tuning = config.tuning(shared::TICK_HZ).unwrap();
        assert_eq!(tuning.physics, SimParams::DEFAULT);
        assert_eq!(
            tuning.rules.to_rules(shared::TICK_HZ),
            config.rules(shared::TICK_HZ).unwrap()
        );
    }

    #[test]
    fn physics_arena_and_net_tables_set_some_keys_and_take_any_value() {
        let config = minimal(
            "[physics]
base_speed = 720.0
rubber_approach = 0.0
trail_max_length = -1.0
             [arena]
width = 300.0
             [net]
late_window_ticks = 0
resend_ticks = 0
",
        )
        .unwrap();
        assert_eq!(config.physics.base_speed, 720.0);
        assert_eq!(config.physics.rubber_approach, 0.0);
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
        assert_eq!(
            (
                config.net(shared::TICK_HZ).late_window_ticks,
                config.net(shared::TICK_HZ).resend_ticks
            ),
            (0, 0)
        );
        assert_eq!(
            config.net(shared::TICK_HZ).queue_cap,
            NetParams::DEFAULT.queue_cap
        );
        // The file checks are not run on these values.
        assert!(config.tuning(shared::TICK_HZ).is_ok());
    }

    #[test]
    fn an_unknown_key_or_a_wrong_type_in_the_new_tables_is_a_parse_error() {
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
            "[net]
late_window_ticks = 1.5",
            "[net]
batch = 3",
        ] {
            assert!(minimal(bad).is_err(), "{bad} accepted");
        }
    }

    #[test]
    fn rules_come_from_the_file_and_bad_ones_are_refused() {
        let file = |round: &str| {
            let text = format!(
                "[server]\nname = \"t\"\nmax_players = 4\n\
                 [match]\nrounds = 7\nintermission_secs = 3\nend_screen_secs = 8\n\
                 [round]\n{round}\n[bots]\nroster = \"builtin\"\n"
            );
            ServerConfig::parse(&text, Path::new(""))
        };
        let rounds = "secs = 0\nrespawn = \"next_round\"\nlast_standing = true";
        let rules = file(rounds).unwrap().rules(shared::TICK_HZ).unwrap();
        assert_eq!((rules.rounds, rules.end.time_limit), (7, None));
        assert_eq!(
            rules.end.no_human_left,
            Some(secs_to_ticks(4, shared::TICK_HZ))
        );
        assert!(rules.needs_human);
        let now = file(&format!("{rounds}\nend_without_humans_secs = 0")).unwrap();
        assert_eq!(
            now.rules(shared::TICK_HZ).unwrap().end.no_human_left,
            Some(0)
        );
        let off = file(&format!("{rounds}\nend_without_humans = false")).unwrap();
        assert_eq!(off.rules(shared::TICK_HZ).unwrap().end.no_human_left, None);
        // Last standing with respawns could never end a round.
        let bad = rounds.replace("next_round", "anytime");
        assert!(file(&bad).unwrap().rules(shared::TICK_HZ).is_err());
        assert!(file("secs = 90").is_err());
        assert!(file(&rounds.replace("next_round", "sometimes")).is_err());
    }

    #[test]
    fn the_turn_interval_defaults_to_the_shared_one_and_is_bounded() {
        let file = |extra: &str| {
            let text = format!(
                "[server]\nname = \"t\"\nmax_players = 4\n\
                 [match]\nrounds = 1\nintermission_secs = 3\nend_screen_secs = 8\n\
                 [round]\nsecs = 0\nrespawn = \"next_round\"\nlast_standing = true\n{extra}\n\
                 [bots]\nroster = \"builtin\"\n"
            );
            ServerConfig::parse(&text, Path::new("")).unwrap()
        };
        assert_eq!(
            file("").turn_interval(shared::TICK_HZ),
            Ok(TurnInterval::default())
        );
        assert_eq!(
            file("turn_interval_secs = 0.25").turn_interval(shared::TICK_HZ),
            Ok(TurnInterval::from_secs(0.25, shared::TICK_HZ))
        );
        for bad in ["0", "-0.1", "1.5", "nan"] {
            let config = file(&format!("turn_interval_secs = {bad}"));
            assert!(
                config.turn_interval(shared::TICK_HZ).is_err(),
                "{bad} accepted"
            );
        }
    }

    #[test]
    fn fog_is_off_without_its_table_and_has_defaults() {
        let text = |fog: &str| {
            format!(
                "[server]
name = \"t\"
max_players = 4
                 [match]
rounds = 1
intermission_secs = 3
end_screen_secs = 8
                 [round]
secs = 0
respawn = \"anytime\"
last_standing = false
                 [bots]
roster = \"builtin\"
{fog}"
            )
        };
        let fog = |fog: &str| {
            ServerConfig::parse(&text(fog), Path::new(""))
                .unwrap()
                .fog()
        };
        assert_eq!(fog("").unwrap(), None);
        assert_eq!(
            fog("[fog]
enabled = false")
            .unwrap(),
            None
        );
        let on = fog("[fog]
enabled = true")
        .unwrap()
        .unwrap();
        assert_eq!(
            (on.glow, on.sparks, on.cone_angle, on.cone_range),
            (true, true, 120.0, 380.0)
        );
        let tuned = fog("[fog]
enabled = true
glow = false
cone_range = 200")
        .unwrap();
        assert_eq!(tuned.map(|f| (f.glow, f.cone_range)), Some((false, 200.0)));
        assert!(
            fog("[fog]
enabled = true
cone_angle = 400")
            .is_err()
        );
    }

    #[test]
    fn the_fog_radii_default_to_the_shared_ones_and_take_the_files() {
        let fog = |extra: &str| {
            minimal(&format!("[fog]\nenabled = true\n{extra}"))
                .unwrap()
                .fog()
                .unwrap()
                .unwrap()
        };
        assert_eq!(fog(""), FogRules::DEFAULT);
        assert_eq!(fog("").glow_radius, None, "absent: the live grind range");
        let tuned = fog(
            "proximity_radius = 40\nglow_radius = 10.5\nsparks_radius = 300\nsparks_secs = 0.5",
        );
        assert_eq!(
            (
                tuned.proximity_radius,
                tuned.glow_radius,
                tuned.sparks_radius,
                tuned.sparks_secs
            ),
            (40.0, Some(10.5), 300.0, 0.5)
        );
    }

    #[test]
    fn the_respawn_delay_is_a_round_key_in_seconds() {
        let text = |delay: &str| {
            format!(
                "[server]\nname = \"t\"\nmax_players = 4\n[match]\nrounds = 1\nintermission_secs = 3\n\
                 end_screen_secs = 8\n[round]\nsecs = 30\nrespawn = \"anytime\"\n\
                 last_standing = false\n{delay}\n[bots]\nroster = \"builtin\"\n"
            )
        };
        let delay = |delay: &str| {
            ServerConfig::parse(&text(delay), Path::new(""))
                .unwrap()
                .rules(shared::TICK_HZ)
                .unwrap()
                .respawn
        };
        assert_eq!(
            delay(""),
            Respawn::After(shared::match_rules::RESPAWN_DELAY_TICKS)
        );
        assert_eq!(delay("respawn_delay_secs = 3.5"), Respawn::After(420));
        // The draft the workbench edits carries it back in seconds.
        let rules = ServerConfig::parse(&text("respawn_delay_secs = 0.5"), Path::new(""))
            .unwrap()
            .rules(shared::TICK_HZ)
            .unwrap();
        assert_eq!(
            crate::tuning::MatchRulesDraft::from_rules(&rules, shared::TICK_HZ).respawn_delay_secs,
            0.5
        );
    }
}
