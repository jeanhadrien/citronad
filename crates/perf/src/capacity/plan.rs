//! The sweep file (`crates/perf/capacity/*.toml`), its combinations, and the
//! server config and rosters of one combination.

use std::path::Path;

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::bench::set_path;
use crate::workload::{find_build, read_table, with_builds};

/// Where `perf capacity run <name>` finds `<name>.toml`.
const PLAN_DIR: &str = "crates/perf/capacity";
/// The room presets a sweep's `modes` name.
const ROOM_DIR: &str = "crates/scene/rooms";
/// The tables of a server config that are the server's; the game's come from
/// the room preset.
const SERVER_TABLES: [&str; 5] = ["server", "net", "session", "fog", "replay"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub config: String,
    pub roster: String,
    /// The humans: `"idle"` or `"bot:<build>"`.
    pub behaviour: String,
    #[serde(default)]
    pub rtt_ms: u64,
    /// Frames per second of each simulated player: a client sends a packet
    /// every frame.
    #[serde(default = "sixty")]
    pub fps: u32,
    /// Measured seconds of each combination.
    pub secs: u64,
    #[serde(default)]
    pub bot_valve: bool,
    /// `BOT_THREADS`; absent: the server's default, as in production.
    #[serde(default)]
    pub bot_threads: Option<usize>,
    #[serde(default = "one")]
    pub seed: u64,
    pub sweep: Vec<Sweep>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sweep {
    pub modes: Vec<String>,
    pub tick_hz: Vec<u32>,
    pub humans: Vec<usize>,
    pub bots: Vec<usize>,
    pub rooms: Vec<usize>,
}

fn sixty() -> u32 {
    60
}

fn one() -> u64 {
    1
}

/// One thing to measure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Combo {
    pub mode: String,
    pub tick_hz: u32,
    pub humans: usize,
    pub bots: usize,
    pub rooms: usize,
}

impl std::fmt::Display for Combo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} Hz, {} humans + {} bots, {} room(s)",
            self.mode, self.tick_hz, self.humans, self.bots, self.rooms
        )
    }
}

impl Plan {
    /// A name of `PLAN_DIR` or a path to a .toml.
    pub fn load(root: &Path, name_or_path: &str) -> Result<Self, String> {
        let given = Path::new(name_or_path);
        let path = if given.extension().is_some_and(|e| e == "toml") {
            given.to_path_buf()
        } else {
            root.join(PLAN_DIR).join(format!("{name_or_path}.toml"))
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let plan: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if plan.secs == 0 || plan.fps == 0 {
            return Err("secs and fps: at least 1".into());
        }
        for combo in plan.combos() {
            // Bots alone never play, and a room needs a tick and a process.
            if combo.humans == 0 || combo.rooms == 0 || combo.tick_hz == 0 {
                return Err("humans, rooms and tick_hz: at least 1".into());
            }
        }
        if plan.combos().is_empty() {
            return Err("no combination: an empty sweep list".into());
        }
        Ok(plan)
    }

    /// Every combination, in file order, each once.
    pub fn combos(&self) -> Vec<Combo> {
        let mut out: Vec<Combo> = Vec::new();
        for sweep in &self.sweep {
            for mode in &sweep.modes {
                for &tick_hz in &sweep.tick_hz {
                    for &humans in &sweep.humans {
                        for &bots in &sweep.bots {
                            for &rooms in &sweep.rooms {
                                let combo = Combo {
                                    mode: mode.clone(),
                                    tick_hz,
                                    humans,
                                    bots,
                                    rooms,
                                };
                                if !out.contains(&combo) {
                                    out.push(combo);
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// What the files of one combination say: the server config (without its
/// roster path and seed, which the server's machine sets), the bots' roster
/// and the humans' builds.
pub struct Files {
    pub config: String,
    pub roster: String,
    pub humans: Option<String>,
}

pub fn files(root: &Path, plan: &Plan, combo: &Combo) -> Result<Files, String> {
    let base = read_table(&root.join(&plan.config))?;
    let preset = read_table(&root.join(ROOM_DIR).join(format!("{}.toml", combo.mode)))?;
    let config = compose(&base, preset, combo)?;

    let path = root.join(&plan.roster);
    let roster = read_table(&path)?;
    let builds = roster
        .get("build")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| format!("{}: no [[build]]", path.display()))?;
    // A roster needs a build even in a room that seats none.
    let bots = crate::workload::cycled(builds, combo.bots.max(1));
    let humans = match plan.behaviour.as_str() {
        "idle" => None,
        other => {
            let build = other
                .strip_prefix("bot:")
                .and_then(|name| find_build(builds, name))
                .ok_or_else(|| {
                    format!("behaviour: \"idle\" or \"bot:<build>\" of the roster, not {other:?}")
                })?;
            Some(text(&with_builds(
                &roster,
                vec![Value::Table(build.clone())],
            ))?)
        }
    };
    Ok(Files {
        config: text(&config)?,
        roster: text(&with_builds(&roster, bots))?,
        humans,
    })
}

/// The server's tables of `base` and the game of `preset`, a room for
/// `combo`'s riders.
fn compose(base: &Table, preset: Table, combo: &Combo) -> Result<Table, String> {
    let mut config = Table::new();
    for key in SERVER_TABLES {
        if let Some(table) = base.get(key) {
            config.insert(key.into(), table.clone());
        }
    }
    config.extend(preset);
    let humans = i64::try_from(combo.humans).map_err(|e| e.to_string())?;
    set_path(&mut config, "server.max_players", Value::Integer(humans))?;
    let server = config
        .get_mut("server")
        .and_then(Value::as_table_mut)
        .ok_or("server: not a table")?;
    // Every bot of the roster rides; `min_riders = 0` seats none.
    server.remove("min_riders");
    if combo.bots == 0 {
        server.insert("min_riders".into(), Value::Integer(0));
    }
    set_path(
        &mut config,
        "session.tick_hz",
        Value::Integer(combo.tick_hz.into()),
    )?;
    Ok(config)
}

fn text(table: &Table) -> Result<String, String> {
    toml::to_string(table).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"
config = "c.toml"
roster = "r.toml"
behaviour = "idle"
secs = 5
[[sweep]]
modes = ["ffa"]
tick_hz = [60, 120]
humans = [2]
bots = [0]
rooms = [1]
[[sweep]]
modes = ["ffa"]
tick_hz = [60]
humans = [2]
bots = [0]
rooms = [1, 4]
"#;

    #[test]
    fn a_plan_is_every_combination_of_its_sweeps_once() {
        let combos = Plan::parse(PLAN).unwrap().combos();
        let seen: Vec<(u32, usize)> = combos.iter().map(|c| (c.tick_hz, c.rooms)).collect();
        assert_eq!(seen, [(60, 1), (120, 1), (60, 4)]);
        assert!(Plan::parse(&PLAN.replace("humans = [2]", "humans = [0]")).is_err());
        assert!(Plan::parse(&PLAN.replace("secs = 5", "sec = 5")).is_err());
    }

    #[test]
    fn a_room_takes_the_servers_tables_and_the_presets_game() {
        let base = toml::from_str(
            "[server]\nname = \"n\"\nmax_players = 10\nmin_riders = 3\n\
             [round]\nsecs = 90\n[bots]\nroster = \"builtin\"",
        )
        .unwrap();
        let preset: Table = toml::from_str("mode = \"Sumo\"\n[round]\nsecs = 7").unwrap();
        let mut combo = Combo {
            mode: "sumo".into(),
            tick_hz: 60,
            humans: 4,
            bots: 2,
            rooms: 1,
        };
        let config = compose(&base, preset.clone(), &combo).unwrap();
        assert_eq!(config["round"]["secs"], Value::Integer(7));
        assert_eq!(config["server"]["max_players"], Value::Integer(4));
        assert_eq!(config["session"]["tick_hz"], Value::Integer(60));
        assert!(config["server"].get("min_riders").is_none());
        assert!(config.get("bots").is_none());
        combo.bots = 0;
        let config = compose(&base, preset, &combo).unwrap();
        assert_eq!(config["server"]["min_riders"], Value::Integer(0));
    }
}
