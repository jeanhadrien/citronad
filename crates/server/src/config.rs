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
//! # `mode = "..."` (before the first table) and the optional [match], [round],
//! # [physics], [arena] and [bots]: what differs from the mode's own setup, read
//! # by `scene::room::RoomOverrides` (keys there).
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
//! enabled = true              # record matches and upload each truth file
//!                             # to the manager (or save locally when hosted)
//! ```
//!
//! Every key is required unless marked optional. An invalid file stops the
//! server. The game's keys go to `scene::room`; the server checks what is
//! left, so a typo anywhere still fails. A match on a server always needs a
//! human. `[net]` is parsed but never range checked: it applies as written,
//! nonsense included (the workbench rule); a wrong type or an unknown key is a
//! parse error. The fog cone check guards files only.

use std::path::Path;

use bots::config::BotBuild;
use game::api::{ModeOverrides, ModeSetup, ValidatedSetup};
use scene::room::RoomOverrides;
use script::ScriptMode;
use serde::Deserialize;
use shared::{FogRules, MatchRules, NetParams, TickRate};
use toml::Value;

/// Env var naming the config file.
pub const CONFIG_ENV: &str = "SERVER_CONFIG";

/// A config's mode, ready to start.
pub struct LoadedMode {
    pub setup: ValidatedSetup,
    pub controller: ScriptMode,
    /// The builds to seat; empty without a roster.
    pub roster: Vec<BotBuild>,
    /// What `roster` was read from, for the workbench's Bots tab.
    pub roster_text: Option<String>,
}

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
    /// The game's keys (`scene::room::OVERRIDE_TABLES`).
    pub room: RoomOverrides,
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

/// `[replay]`: whether matches are recorded.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Replay {
    pub enabled: bool,
}

impl Default for Replay {
    fn default() -> Self {
        Self { enabled: true }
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

    /// The local-play config (`config/local.toml`), used by the server the
    /// client hosts.
    pub fn local() -> Result<Self, String> {
        Self::parse(include_str!("../config/local.toml"), Path::new(""))
            .map_err(|e| format!("local config: {e}"))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = scene::room::dir_of(path);
        Self::parse(&text, dir).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The game's keys go to `scene::room`; the rest must be the server's.
    pub fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let (room, table) = RoomOverrides::parse(text, dir)?;
        let own: ServerTables = Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        Ok(Self {
            server: own.server,
            fog: own.fog,
            net: own.net,
            session: own.session,
            replay: own.replay,
            room,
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

    /// Load the mode and apply the config's overrides, for a session at `hz`
    /// ticks per second. The error may name files of the host: not for players.
    pub fn load_mode(&self, hz: f64) -> Result<LoadedMode, String> {
        let spec = self.room.mode.as_str();
        let (mut setup, controller) = script::load_mode(spec, self.room.base_dir())?;
        // A mode file's roster is beside it; a shipped mode has no folder.
        let mode_dir = match script::builtin_mode(spec) {
            Some(_) => None,
            None => script::resolve_mode_path(spec, self.room.base_dir())?
                .parent()
                .map(Path::to_path_buf),
        };
        let overrides = ModeOverrides::from_room(&self.room)?;
        if setup.match_config.is_none() && overrides.has_match_overrides() {
            tracing::warn!(
                mode = spec,
                "[match] and [round] settings are ignored: the mode plays no match"
            );
        }
        let mode_roster = setup.bots.roster.clone();
        setup.apply_overrides(&overrides);
        // Bots alone never play on a server.
        if let Some(config) = &mut setup.match_config {
            config.needs_human = true;
        }
        let setup = setup.validate(hz)?;
        let (roster, roster_text) = self.room.roster(&mode_roster, mode_dir.as_deref())?;
        Ok(LoadedMode {
            setup,
            controller,
            roster,
            roster_text,
        })
    }

    /// Everything a break can change, as `setup` and this config give it: the
    /// first `applied` of a room's tuning.
    pub fn tuning_of(
        &self,
        setup: &ValidatedSetup,
        hz: f64,
    ) -> Result<crate::tuning::MatchTuning, String> {
        let arena = &setup.setup().arena;
        let rules = setup
            .match_rules()
            .copied()
            .unwrap_or_else(MatchRules::default);
        Ok(crate::tuning::MatchTuning {
            physics: arena.physics,
            arena: arena.size,
            turn_interval_secs: arena.turn_interval_secs,
            rules: crate::tuning::MatchRulesDraft::from_rules(&rules, hz),
            fog: self.fog()?,
            net: self.net(hz),
        })
    }

    /// [`ServerConfig::tuning_of`] the config's own mode. Runs the file checks.
    pub fn tuning(&self, hz: f64) -> Result<crate::tuning::MatchTuning, String> {
        self.tuning_of(&self.load_mode(hz)?.setup, hz)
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

/// `setup` with the values of a restarted room (`tuning::InitialTuning`) in
/// place of its own.
pub(crate) fn retuned(setup: &ModeSetup, tuning: &crate::tuning::MatchTuning) -> ModeSetup {
    let mut setup = setup.clone();
    setup.arena.size = tuning.arena;
    setup.arena.physics = tuning.physics;
    setup.arena.turn_interval_secs = tuning.turn_interval_secs;
    if let Some(to) = &mut setup.match_config {
        let from = tuning.rules;
        to.rounds = from.rounds;
        to.round_secs = from.round_secs;
        to.respawn_anytime = from.respawn_anytime;
        to.respawn_delay_secs = from.respawn_delay_secs;
        to.last_standing = from.last_standing;
        to.end_without_humans = from.end_without_humans;
        to.end_without_humans_secs = from.end_without_humans_secs;
        to.intermission_secs = from.intermission_secs;
        to.countdown_secs = Some(from.intermission_secs);
        to.wind_down_secs = from.wind_down_secs;
        to.end_screen_secs = from.end_screen_secs;
    }
    setup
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
            let loaded = config.load_mode(shared::TICK_HZ).unwrap();
            // A match on a server waits for a human.
            assert!(loaded.setup.match_rules().unwrap().needs_human);
            // No shipped config changes the physics, arena or turn timing.
            let tuning = config.tuning(shared::TICK_HZ).unwrap();
            assert_eq!(tuning.physics, SimParams::DEFAULT);
            assert_eq!(tuning.arena, ArenaSize::default());
            assert_eq!(tuning.net, NetParams::DEFAULT);
            // The text the Bots tab edits is what the builds were read from.
            let names = |builds: &[BotBuild]| -> Vec<String> {
                builds.iter().map(|b| b.name.clone()).collect()
            };
            let text = loaded.roster_text.unwrap();
            assert!(!loaded.roster.is_empty());
            assert_eq!(
                names(&bots::roster::parse(&text).unwrap()),
                names(&loaded.roster)
            );
        }
    }

    /// A free for all of the `rounds` mode, `extra` appended.
    fn minimal(extra: &str) -> Result<ServerConfig, String> {
        let text = format!("mode = \"rounds\"\n[server]\nname = \"t\"\nmax_players = 4\n{extra}");
        ServerConfig::parse(&text, Path::new(""))
    }

    #[test]
    fn overrides_change_only_what_they_name() {
        let hz = shared::TICK_HZ;
        let plain = minimal("").unwrap().load_mode(hz).unwrap();
        let tuned = minimal(
            "[match]\nrounds = 2\n[round]\nrespawn_delay_secs = 0.5\nrespawn = \"anytime\"\n\
             last_standing = false\n[physics]\nbase_speed = 720\n[arena]\nwidth = 3000\n",
        )
        .unwrap()
        .load_mode(hz)
        .unwrap();
        let (before, after) = (
            plain.setup.match_rules().unwrap(),
            tuned.setup.match_rules().unwrap(),
        );
        assert_eq!(after.rounds, 2);
        assert_eq!(after.respawn, Respawn::After((0.5 * hz) as u32));
        assert_eq!(after.intermission, before.intermission);
        let arena = &tuned.setup.setup().arena;
        assert_eq!(arena.physics.base_speed, 720.0);
        assert_eq!(arena.size.width, 3000.0);
        assert_eq!(arena.size.height, ArenaSize::default().height);
    }

    #[test]
    fn an_unknown_key_or_a_wrong_type_anywhere_in_the_file_is_a_parse_error() {
        for bad in [
            // The game's tables (`scene::room`).
            "[physics]\nbase_spede = 1.0",
            "[arena]\ndepth = 1.0",
            "[round]\nsec = 1",
            "[match]\nround = 1",
            "[bots]\nmin_riders = 1",
            // The server's.
            "[net]\nlate_window_ticks = 1.5",
            "[net]\nbatch = 3",
            "[session]\ntickhz = 60",
            // A table nobody owns.
            "[lobby]\nname = \"x\"",
            "[teams]",
        ] {
            assert!(minimal(bad).is_err(), "{bad} accepted");
        }
        let no_mode = "[server]\nname = \"t\"\nmax_players = 4";
        assert!(ServerConfig::parse(no_mode, Path::new("")).is_err());
    }

    #[test]
    fn what_cannot_be_played_is_refused_at_load() {
        for bad in [
            // Last standing with respawns could never end a round.
            "[round]\nrespawn = \"anytime\"",
            "[round]\nturn_interval_secs = 0",
            // Text without a folder reads no file.
            "[bots]\nroster = \"mine.toml\"",
        ] {
            let config = minimal(bad).unwrap();
            assert!(config.load_mode(shared::TICK_HZ).is_err(), "{bad} accepted");
        }
        let outside = "mode = \"../x.luau\"\n[server]\nname = \"t\"\nmax_players = 4";
        let config = ServerConfig::parse(outside, Path::new(".")).unwrap();
        assert!(config.load_mode(shared::TICK_HZ).is_err());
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
}
