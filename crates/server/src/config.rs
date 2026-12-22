//! Game settings of a server, from a TOML file: the room, the match and round
//! rules (`scene::room`), and the bots. `SERVER_CONFIG=path` loads a file; without it the
//! server runs the official config embedded at build time
//! (`config/official.toml` in this crate). Deployment settings (ports,
//! advertised host, manager, secrets) stay in env vars.
//!
//! ```toml
//! [server]
//! name = "Citronad"
//! max_players = 10            # humans; bots do not count
//! min_riders = 3              # optional: bots fill the room up to this many
//!                             # riders, the first builds of the roster first,
//!                             # and none without a human. Absent: the whole
//!                             # roster is seated.
//!
//! # [match], [round], [bots], [physics], [arena] and the mode's (mode, [teams],
//! # [spawns], [[zone]], [scoring], [[rule]]): the game's tables, read by
//! # `scene::room::GameConfig` (keys and defaults there).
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
//! [net]                       # optional table, every key optional: the turn
//! late_window_ticks = 12      # timing, `shared::NetParams` (the `TURN_*`
//! resend_ticks = 48           # constants by default: 0.1 s and 0.4 s at the
//!                             # session's rate)
//!
//! [session]                   # optional table
//! tick_hz = 120               # optional, ticks per second (120 by default). A
//!                             # property of the session: a client at another
//!                             # rate is refused, switches to this one and joins
//!                             # again; `CITRONAD_TICK_HZ` overrides this key. Not a number a
//!                             # timestep can be made of (0, negative, NaN):
//!                             # the default is kept, with a warning.
//! seed = 42                   # optional: bot brains and spawn spots come
//!                             # from this seed (`crate::seed`), so a match
//!                             # replays; absent: random, as in production.
//!
//! [replay]                    # optional table, every key optional
//! enabled = true              # record matches and send each file to the
//!                             # clients after it
//! send_kb_per_sec = 256       # how fast files leave, all clients together
//! ```
//!
//! Every key is required unless marked optional. An invalid file stops the
//! server. The game's tables go to `scene::room` (the lab reads the same
//! ones); the server checks what is left, so a typo anywhere still fails.
//! `[net]` is parsed but never range checked: it applies as written, nonsense
//! included (the workbench rule); a wrong type or an
//! unknown key is a parse error. The fog cone check guards files only.

use std::path::Path;

use scene::room::GameConfig;
use serde::Deserialize;
use shared::{FogRules, MatchRules, NetParams, TickRate};
use toml::{Table, Value};

/// Env var naming the config file.
pub const CONFIG_ENV: &str = "SERVER_CONFIG";

/// A server config file: the game's tables (`scene::room`) and the server's
/// own, each checked for unknown keys by its owner.
#[derive(Debug)]
pub struct ServerConfig {
    pub server: Room,
    pub fog: Option<Fog>,
    /// Turn timing; every key optional, no range checks. An absent key is the
    /// default of the session's rate (`ServerConfig::net`).
    pub net: NetOverrides,
    /// Values of the session as a whole.
    pub session: Session,
    /// Match replays.
    pub replay: Replay,
    /// The game's tables (`scene::room::TABLES`).
    pub game: GameConfig,
}

/// The tables of the file that are the server's.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServerTables {
    server: Room,
    fog: Option<Fog>,
    #[serde(default)]
    net: NetOverrides,
    #[serde(default)]
    session: Session,
    #[serde(default)]
    replay: Replay,
}

/// The room as listed in the lobby.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Room {
    pub name: String,
    pub max_players: u32,
    /// Seat only the bots needed to reach this many riders, none while no
    /// human is here (`bot::fill`); absent: the whole roster is seated.
    #[serde(default)]
    pub min_riders: Option<u32>,
}

/// `[session]`: what is true of the room for as long as it runs.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Session {
    /// Ticks per second; absent: [`shared::TICK_HZ`].
    pub tick_hz: Option<f64>,
    /// Seeds every draw the server makes alone (`crate::seed`); absent:
    /// random draws.
    pub seed: Option<u64>,
}

/// `[replay]`: whether matches are recorded and sent to the clients.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Replay {
    pub enabled: bool,
    /// How fast finished files leave, for all clients together.
    pub send_kb_per_sec: u32,
}

/// Default of `replay.send_kb_per_sec`.
pub const REPLAY_SEND_KB_PER_SEC: u32 = 256;

impl Default for Replay {
    fn default() -> Self {
        Self {
            enabled: true,
            send_kb_per_sec: REPLAY_SEND_KB_PER_SEC,
        }
    }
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

fn yes() -> bool {
    true
}

/// Fog of war (`docs/to_handle/fog.md`).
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

    /// The game's tables go to `scene::room`; the rest must be the server's.
    pub fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let mut table: Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let game = GameConfig::take(&mut table, dir)?;
        let own: ServerTables = Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        Ok(Self {
            server: own.server,
            fog: own.fog,
            net: own.net,
            session: own.session,
            replay: own.replay,
            game,
        })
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

    /// The match rules at `hz` ticks per second. A match on a server always
    /// needs a human: bots alone never play. Rules that cannot run are an error.
    pub fn rules(&self, hz: f64) -> Result<MatchRules, String> {
        self.game.rules(hz, true)
    }

    /// Everything a break can change, as the config gives it: the first
    /// `applied` of a room's tuning. Runs the file checks.
    pub fn tuning(&self, hz: f64) -> Result<crate::tuning::MatchTuning, String> {
        let rules = self.rules(hz)?;
        self.game.turn_interval(hz)?;
        Ok(crate::tuning::MatchTuning {
            physics: self.game.physics,
            arena: self.game.arena_size(),
            turn_interval_secs: self.game.round.turn_interval_secs,
            rules: crate::tuning::MatchRulesDraft::from_rules(&rules, hz),
            fog: self.fog()?,
            net: self.net(hz),
        })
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
}

#[cfg(test)]
mod tests {
    use bots::config::BotBuild;
    use shared::{ArenaSize, Respawn, SimParams};

    use super::*;

    #[test]
    fn every_shipped_config_and_its_roster_load() {
        for text in [
            include_str!("../config/official.toml"),
            include_str!("../config/local.toml"),
            include_str!("../config/dev-cloud.toml"),
        ] {
            let config = ServerConfig::parse(text, Path::new("")).unwrap();
            let rules = config.rules(shared::TICK_HZ).unwrap();
            // The server's rules are the game's, waiting for a human.
            assert!(rules.needs_human);
            assert_eq!(rules, config.game.rules(shared::TICK_HZ, true).unwrap());
            // No shipped config sets the game's optional tables: the compiled defaults.
            let tuning = config.tuning(shared::TICK_HZ).unwrap();
            assert_eq!(tuning.physics, SimParams::DEFAULT);
            assert_eq!(tuning.arena, ArenaSize::default());
            assert_eq!(tuning.net, NetParams::DEFAULT);
            assert!(!config.game.roster().unwrap().is_empty());
            // The text the Bots tab edits is what the builds were read from.
            let text = config.game.roster_text().unwrap();
            let names = |builds: Vec<BotBuild>| -> Vec<String> {
                builds.into_iter().map(|b| b.name).collect()
            };
            assert_eq!(
                names(bots::roster::parse(&text).unwrap()),
                names(config.game.roster().unwrap())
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
        assert_eq!(config.game.physics, SimParams::DEFAULT);
        assert_eq!(config.game.arena_size(), ArenaSize::default());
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
trail_max_length = -1.0
             [arena]
width = 300.0
             [net]
late_window_ticks = 0
resend_ticks = 0
",
        )
        .unwrap();
        assert_eq!(config.game.physics.base_speed, 720.0);
        assert_eq!(config.game.arena_size().width, 300.0);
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
    fn an_unknown_key_or_a_wrong_type_anywhere_in_the_file_is_a_parse_error() {
        for bad in [
            // The game's tables (`scene::room`, tested there in full).
            "[physics]
base_spede = 1.0",
            "[arena]
depth = 1.0",
            // The server's.
            "[net]
late_window_ticks = 1.5",
            "[net]
batch = 3",
            "[session]
tickhz = 60",
            // A table nobody owns.
            "[lobby]
name = \"x\"",
            "seed = 3",
        ] {
            assert!(minimal(bad).is_err(), "{bad} accepted");
        }
        // Either owner's required table is still required.
        assert!(
            ServerConfig::parse("[server]\nname = \"t\"\nmax_players = 4", Path::new("")).is_err()
        );
    }

    #[test]
    fn rules_come_from_the_file_and_always_need_a_human() {
        let rules = minimal("").unwrap().rules(shared::TICK_HZ).unwrap();
        assert_eq!((rules.rounds, rules.end.time_limit), (1, None));
        assert!(rules.needs_human);
        let bad = ServerConfig::parse(
            "[server]\nname = \"t\"\nmax_players = 4\n\
             [match]\nrounds = 1\nintermission_secs = 3\nend_screen_secs = 8\n\
             [round]\nsecs = 0\nrespawn = \"anytime\"\nlast_standing = true\n\
             [bots]\nroster = \"builtin\"\n",
            Path::new(""),
        );
        // Last standing with respawns could never end a round.
        assert!(bad.unwrap().rules(shared::TICK_HZ).is_err());
    }

    #[test]
    fn fog_is_off_without_its_table_and_has_defaults() {
        let fog = |fog: &str| minimal(fog).unwrap().fog();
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
            (true, true, cone_angle(), cone_range())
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
    fn the_respawn_delay_draft_carries_it_back_in_seconds() {
        let text = "[server]\nname = \"t\"\nmax_players = 4\n[match]\nrounds = 1\nintermission_secs = 3\n\
                    end_screen_secs = 8\n[round]\nsecs = 30\nrespawn = \"anytime\"\n\
                    last_standing = false\nrespawn_delay_secs = 0.5\n[bots]\nroster = \"builtin\"\n";
        let rules = ServerConfig::parse(text, Path::new(""))
            .unwrap()
            .rules(shared::TICK_HZ)
            .unwrap();
        assert_eq!(rules.respawn, Respawn::After(60));
        assert_eq!(
            crate::tuning::MatchRulesDraft::from_rules(&rules, shared::TICK_HZ).respawn_delay_secs,
            0.5
        );
    }
}
