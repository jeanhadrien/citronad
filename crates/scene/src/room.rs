//! The game's part of a room's config file ([`RoomOverrides`]): the mode to
//! play, and only what differs from the mode's own setup. Whoever runs a room
//! reads these tables the same way; the rest of the file belongs to the runner.

use std::path::{Component, Path, PathBuf};

use bots::config::BotBuild;
use serde::Deserialize;
use shared::SimParams;
use toml::{Table, Value};

/// The `roster` value that names the roster embedded in the bots crate.
pub const BUILTIN: &str = "builtin";
/// The shipped server's wait before a round without humans ends, where no
/// rules give one.
pub const NO_HUMAN_DELAY_SECS: u32 = 4;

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
    /// absolute path, but not on a network share; everything else stays inside
    /// its folder.
    pub fn roster(&self, mode_roster: &str, mode_dir: Option<&Path>) -> Result<Roster, String> {
        match self.bots.as_ref().and_then(|bots| bots.roster.as_deref()) {
            Some(own) if self.base_dir.is_some() && is_network_path(own) => {
                Err(format!("bots.roster: {own:?} is on a network share"))
            }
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

/// Two leading separators, in any mix: a UNC or device path on Windows.
fn is_network_path(path: &str) -> bool {
    matches!(path.as_bytes(), [b'\\' | b'/', b'\\' | b'/', ..])
}

fn read_roster(path: &Path) -> Result<Roster, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((bots::roster::load(path)?, Some(text)))
}

/// Whether `path` stays inside the folder it is read from: no `..`, absolute
/// path, drive or network share, and not empty. `\\` and `:` are refused on
/// every system, so a file means the same everywhere.
pub fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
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

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RespawnRule {
    /// A dead rider comes back during the round.
    Anytime,
    /// A dead rider waits for the next round.
    NextRound,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<(RoomOverrides, Table), String> {
        RoomOverrides::parse(text, Path::new(""))
    }

    #[test]
    fn the_game_tables_are_taken_and_the_rest_is_left() {
        let (room, rest) =
            parse("mode = \"sumo\"\n[match]\nrounds = 2\n[server]\nname = \"t\"\n").unwrap();
        assert_eq!(room.mode, "sumo");
        assert_eq!(room.r#match.unwrap().rounds, Some(2));
        assert_eq!(rest.keys().collect::<Vec<_>>(), ["server"]);
    }

    #[test]
    fn a_missing_mode_an_unknown_key_or_a_wrong_type_is_refused() {
        for bad in [
            "[match]\nrounds = 1",
            "mode = \" \"",
            "mode = \"sumo\"\n[match]\nrouns = 1",
            "mode = \"sumo\"\n[round]\nrespawn = \"sometimes\"",
            "mode = \"sumo\"\n[physics]\nbase_spede = 1.0",
            "mode = \"sumo\"\n[physics]\nbase_speed = \"fast\"",
            "mode = \"sumo\"\n[arena]\ndepth = 1.0",
        ] {
            assert!(parse(bad).is_err(), "{bad} accepted");
        }
    }

    #[test]
    fn an_operators_roster_is_not_read_from_a_network_share() {
        for share in [
            r"\\host\share\x.toml",
            "//host/share/x.toml",
            r"\/host/x.toml",
        ] {
            let text = format!("mode = \"sumo\"\n[bots]\nroster = '{share}'\n");
            let (room, _) = RoomOverrides::parse(&text, Path::new("rooms")).unwrap();
            let error = room.roster("", None).unwrap_err();
            assert!(error.contains("network share"), "{share}: {error}");
        }
    }

    #[test]
    fn a_roster_file_stays_inside_the_rooms_folder() {
        for escape in [
            r"\\attacker\share\x.toml",
            "//attacker/share/x.toml",
            "C:/Windows/Temp/x.toml",
            "/etc/x.toml",
            "../../x.toml",
            "./x.toml",
        ] {
            let error =
                RoomOverrides::resolve_roster(escape, Some(Path::new("rooms"))).unwrap_err();
            assert!(error.contains("inside its folder"), "{escape}: {error}");
        }
        assert!(
            RoomOverrides::resolve_roster("mine.toml", None).is_err(),
            "no folder"
        );
        assert_eq!(dir_of(Path::new("room.toml")), Path::new("."));
    }
}
