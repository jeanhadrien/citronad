//! Bench files (`crates/perf/benches/*.toml`): a workload (x matches of a
//! server config with roster y and z simulated humans), its parameters and
//! the settings of each target. `--set key=value` changes any of them before
//! the file is read; the values that differ from the file name the run
//! (`label`), so runs with other parameters never share a history.
//!
//! ```toml
//! matches = 1                    # match k plays with seed `seed` + k (lab)
//! seed = 1                       # also the server's `[session] seed`
//! config = "crates/server/config/official.toml"
//! roster = "crates/bots/rosters/default.toml"   # optional: the config's
//! bots = 6                       # optional: seats, the roster cycled
//! repeat = 5                     # runs of every target (median)
//! targets = ["lab", "server", "client-net"]     # the default `--only`
//!
//! [overrides]                    # keys of the config file, dotted
//! "round.secs" = 60
//!
//! [humans]
//! count = 1
//! behaviour = "bot:Moth"         # or "idle"; a build of the roster, by name
//! rtt_ms = 20
//!
//! [lab]
//! threads = 1                    # the bots' looks (1: in order)
//!
//! [server]
//! bot_threads = 1                # BOT_THREADS
//! repeat = 3                     # optional, instead of `repeat`
//!
//! [client-frame]
//! secs = 30
//! ```
//!
//! `--set` keys: a key of this file (`bots`, `humans.count`,
//! `server.bot_threads`...), `riders` (= bots + humans, sets `bots`), or
//! anything else, which is a config override (`round.secs=30`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

/// Where `perf run <name>` finds `<name>.toml`.
pub const BENCH_DIR: &str = "crates/perf/benches";

/// Top-level keys of a bench file: a `--set` on anything else is a config
/// override.
const KEYS: [&str; 13] = [
    "matches",
    "seed",
    "config",
    "roster",
    "bots",
    "repeat",
    "targets",
    "overrides",
    "humans",
    "lab",
    "server",
    "client-frame",
    "client-net",
];

/// Keys that change how often or how long a run is, not what it measures:
/// left out of the label.
const NOT_WORKLOAD: [&str; 5] = [
    "repeat",
    "server.repeat",
    "client-frame.repeat",
    "server.timeout_secs",
    "targets",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bench {
    pub matches: u32,
    #[serde(default = "one")]
    pub seed: u64,
    pub config: String,
    #[serde(default)]
    pub roster: Option<String>,
    #[serde(default)]
    pub bots: Option<usize>,
    #[serde(default = "five")]
    pub repeat: u32,
    #[serde(default = "default_targets")]
    pub targets: Vec<String>,
    #[serde(default)]
    pub overrides: Table,
    #[serde(default)]
    pub humans: Humans,
    #[serde(default)]
    pub lab: LabSection,
    #[serde(default)]
    pub server: ServerSection,
    #[serde(default, rename = "client-net")]
    pub client_net: ClientNetSection,
    #[serde(default, rename = "client-frame")]
    pub client_frame: FrameSection,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Humans {
    #[serde(default)]
    pub count: usize,
    #[serde(default = "idle")]
    pub behaviour: String,
    #[serde(default)]
    pub rtt_ms: u64,
}

impl Default for Humans {
    fn default() -> Self {
        Self {
            count: 0,
            behaviour: idle(),
            rtt_ms: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabSection {
    #[serde(default = "one_usize")]
    pub threads: usize,
}

impl Default for LabSection {
    fn default() -> Self {
        Self { threads: 1 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSection {
    #[serde(default = "one_usize")]
    pub bot_threads: usize,
    #[serde(default)]
    pub repeat: Option<u32>,
    /// Longest a server run may take (default: from the rules).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            bot_threads: 1,
            repeat: None,
            timeout_secs: None,
        }
    }
}

/// The simulated humans of the server run; nothing to set yet.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientNetSection {}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameSection {
    #[serde(default)]
    pub headless: bool,
    #[serde(default = "thirty")]
    pub secs: u64,
    #[serde(default = "resolution")]
    pub resolution: [u32; 2],
    #[serde(default)]
    pub repeat: Option<u32>,
}

impl Default for FrameSection {
    fn default() -> Self {
        Self {
            headless: false,
            secs: thirty(),
            resolution: resolution(),
            repeat: None,
        }
    }
}

fn one() -> u64 {
    1
}
fn one_usize() -> usize {
    1
}
fn five() -> u32 {
    5
}
fn thirty() -> u64 {
    30
}
fn resolution() -> [u32; 2] {
    [1920, 1080]
}
fn idle() -> String {
    "idle".into()
}
fn default_targets() -> Vec<String> {
    vec!["lab".into(), "server".into(), "client-net".into()]
}

/// One `--set key=value`.
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    pub key: String,
    pub value: Value,
}

impl std::str::FromStr for Set {
    type Err = String;

    /// `key=value`; the value is TOML (`3`, `true`, `"x"`, `[1, 2]`), or a
    /// bare string.
    fn from_str(text: &str) -> Result<Self, String> {
        let (key, raw) = text
            .split_once('=')
            .ok_or_else(|| format!("--set {text}: expected key=value"))?;
        let key = key.trim().to_owned();
        if key.is_empty() {
            return Err(format!("--set {text}: empty key"));
        }
        let raw = raw.trim();
        let value = toml::from_str::<Table>(&format!("v = {raw}"))
            .ok()
            .and_then(|mut t| t.remove("v"))
            .unwrap_or_else(|| Value::String(raw.to_owned()));
        Ok(Self { key, value })
    }
}

/// A bench file read with its `--set`s applied.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub name: String,
    pub path: PathBuf,
    pub bench: Bench,
    /// `name` plus every set value that differs from the file, sorted:
    /// `ffa`, `ffa.bots=31`.
    pub label: String,
}

/// The file of `name_or_path`: a path as given, else `BENCH_DIR/<name>.toml`.
pub fn resolve(root: &Path, name_or_path: &str) -> PathBuf {
    let given = PathBuf::from(name_or_path);
    if given.extension().is_some_and(|e| e == "toml") {
        return given;
    }
    root.join(BENCH_DIR).join(format!("{name_or_path}.toml"))
}

/// Read a bench file and apply `sets`.
pub fn load(root: &Path, name_or_path: &str, sets: &[Set]) -> Result<Loaded, String> {
    let path = resolve(root, name_or_path);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .map_or_else(|| "bench".into(), |s| s.to_string_lossy().into_owned());
    let (bench, label) =
        apply(&name, &text, sets).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Loaded {
        name,
        path,
        bench,
        label,
    })
}

/// The file's text with `sets` applied, and the run's label.
pub fn apply(name: &str, text: &str, sets: &[Set]) -> Result<(Bench, String), String> {
    let original: Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut raw = original.clone();
    let mut changed: Vec<(String, String)> = Vec::new();
    let mut riders = None;
    for set in sets {
        let before = if set.key == "riders" {
            riders = Some(&set.value);
            None
        } else if is_bench_key(&set.key) {
            let before = get_path(&original, &set.key).cloned();
            set_path(&mut raw, &set.key, set.value.clone())?;
            before
        } else {
            let overrides = raw
                .entry("overrides")
                .or_insert_with(|| Value::Table(Table::new()))
                .as_table_mut()
                .ok_or("overrides: not a table")?;
            let before = original
                .get("overrides")
                .and_then(Value::as_table)
                .and_then(|t| t.get(&set.key))
                .cloned();
            overrides.insert(set.key.clone(), set.value.clone());
            before
        };
        if set.key != "riders"
            && before.as_ref() != Some(&set.value)
            && !NOT_WORKLOAD.contains(&set.key.as_str())
        {
            changed.push((set.key.clone(), display(&set.value)));
        }
    }
    let mut bench: Bench = Value::Table(raw)
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    if let Some(riders) = riders {
        let total = riders
            .as_integer()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("riders: expected a number")?;
        let bots = total
            .checked_sub(bench.humans.count)
            .ok_or("riders: fewer than the humans")?;
        let before: Bench = Value::Table(original)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        if before.bots.map(|b| b + before.humans.count) != Some(total) {
            changed.push(("riders".into(), total.to_string()));
        }
        bench.bots = Some(bots);
    }
    changed.sort();
    changed.dedup_by(|a, b| a.0 == b.0);
    let mut label = name.to_owned();
    for (key, value) in changed {
        label.push_str(&format!(".{key}={value}"));
    }
    Ok((bench, label))
}

fn is_bench_key(key: &str) -> bool {
    let first = key.split('.').next().unwrap_or(key);
    KEYS.contains(&first)
}

/// A value as it reads in a label: strings without quotes.
fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The value at a dotted path, if any.
pub fn get_path<'a>(table: &'a Table, key: &str) -> Option<&'a Value> {
    let mut parts = key.split('.');
    let mut value = table.get(parts.next()?)?;
    for part in parts {
        value = value.as_table()?.get(part)?;
    }
    Some(value)
}

/// Set the value at a dotted path, making the tables on the way.
pub fn set_path(table: &mut Table, key: &str, value: Value) -> Result<(), String> {
    let parts: Vec<&str> = key.split('.').collect();
    let (last, path) = parts.split_last().ok_or("empty key")?;
    let mut at = table;
    for part in path {
        at = at
            .entry(*part)
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| format!("{key}: {part} is not a table"))?;
    }
    at.insert((*last).to_owned(), value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
matches = 2
config = "c.toml"
bots = 6
[overrides]
"round.secs" = 60
[humans]
count = 1
"#;

    fn set(text: &str) -> Set {
        text.parse().unwrap()
    }

    #[test]
    fn sets_change_the_bench_and_name_the_run() {
        let (bench, label) = apply("ffa", FILE, &[]).unwrap();
        assert_eq!(
            (bench.matches, bench.bots, label.as_str()),
            (2, Some(6), "ffa")
        );

        let sets = [set("bots=31"), set("round.secs=30"), set("repeat=2")];
        let (bench, label) = apply("ffa", FILE, &sets).unwrap();
        assert_eq!(bench.bots, Some(31));
        assert_eq!(bench.repeat, 2);
        assert_eq!(bench.overrides["round.secs"], Value::Integer(30));
        assert_eq!(label, "ffa.bots=31.round.secs=30");

        // A value equal to the file's does not rename the run.
        let (_, label) = apply("ffa", FILE, &[set("bots=6"), set("round.secs=60")]).unwrap();
        assert_eq!(label, "ffa");
    }

    #[test]
    fn riders_sets_the_bots_after_the_humans() {
        let (bench, label) = apply("ffa", FILE, &[set("riders=32")]).unwrap();
        assert_eq!(bench.bots, Some(31));
        assert_eq!(label, "ffa.riders=32");
        let (_, label) = apply("ffa", FILE, &[set("riders=7")]).unwrap();
        assert_eq!(label, "ffa");
    }

    #[test]
    fn typos_fail_and_strings_need_no_quotes() {
        assert!(apply("ffa", FILE, &[set("humans.cuont=2")]).is_err());
        let (bench, label) = apply("ffa", FILE, &[set("humans.behaviour=bot:Moth")]).unwrap();
        assert_eq!(bench.humans.behaviour, "bot:Moth");
        assert_eq!(label, "ffa.humans.behaviour=bot:Moth");
        assert!("novalue".parse::<Set>().is_err());
    }
}
