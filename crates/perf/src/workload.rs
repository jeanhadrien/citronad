//! The inputs of a run, written into its directory from the bench file: the
//! server config with the overrides, the seed and the roster in place, the
//! roster cycled up to `bots` seats, and the humans' builds. Every target
//! reads the same files, so they play the same match.
//!
//! Only file formats are known here (the config's tables, a roster's
//! `[tuning]` and `[[build]]`): `perf` links no game crate.

use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::bench::{Bench, set_path};

/// The `roster` value naming the roster embedded in the server, and its file.
const BUILTIN: &str = "builtin";
const BUILTIN_FILE: &str = "crates/bots/rosters/default.toml";

/// What the targets are given.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// The server config (game tables, `[session] seed`, roster path).
    pub config: PathBuf,
    /// The bots' roster, `bots` seats.
    pub roster: PathBuf,
    pub seats: usize,
    /// The humans' builds, one per human (`behaviour = "bot:<name>"`).
    pub humans: Option<PathBuf>,
    /// Humans that idle (`behaviour = "idle"`).
    pub idle: usize,
    /// The build the humans play, when they are bots.
    pub human_build: Option<String>,
    /// Round length and count after overrides, for the server's timeout.
    pub rounds: u64,
    pub round_secs: u64,
    /// The config's `[session] tick_hz`, which the humans must play at; `None`:
    /// the programs' default.
    pub tick_hz: Option<f64>,
}

/// Write the inputs of `bench` into `dir`; relative paths of the bench file
/// are relative to `root`.
pub fn write(bench: &Bench, root: &Path, dir: &Path) -> Result<Inputs, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let config_path = root.join(&bench.config);
    let mut config = read_table(&config_path)?;
    for (key, value) in &bench.overrides {
        set_path(&mut config, key, value.clone())?;
    }

    // The roster: the bench's, else the config's.
    let source = match &bench.roster {
        Some(path) => root.join(path),
        None => match crate::bench::get_path(&config, "bots.roster").and_then(Value::as_str) {
            Some(BUILTIN) | None => root.join(BUILTIN_FILE),
            Some(path) => config_path.parent().unwrap_or(Path::new("")).join(path),
        },
    };
    let roster = read_table(&source)?;
    let builds = roster
        .get("build")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| format!("{}: no [[build]]", source.display()))?;
    let seats = bench.bots.unwrap_or(builds.len());
    let cycled = cycled(builds, seats);
    let roster_path = dir.join("roster.toml");
    write_table(&roster_path, &with_builds(&roster, cycled))?;

    // The humans: idle, or a build of the source roster by name.
    let humans = &bench.humans;
    let (mut humans_path, mut idle, mut human_build) = (None, 0, None);
    if humans.count > 0 {
        match humans.behaviour.as_str() {
            "idle" => idle = humans.count,
            other => {
                let wanted = other.strip_prefix("bot:").ok_or_else(|| {
                    format!("humans.behaviour: \"idle\" or \"bot:<build>\", not {other:?}")
                })?;
                let build = find_build(builds, wanted).ok_or_else(|| {
                    format!(
                        "humans.behaviour: no build {wanted:?} in {}",
                        source.display()
                    )
                })?;
                human_build = build.get("name").and_then(Value::as_str).map(str::to_owned);
                let named: Vec<Value> = (1..=humans.count)
                    .map(|k| {
                        let mut build = Value::Table(build.clone());
                        if let Some(table) = build.as_table_mut() {
                            table.insert("name".into(), Value::String(format!("Human {k}")));
                        }
                        build
                    })
                    .collect();
                let path = dir.join("humans.toml");
                write_table(&path, &with_builds(&roster, named))?;
                humans_path = Some(path);
            }
        }
    }

    set_path(
        &mut config,
        "bots.roster",
        Value::String(slashes(&absolute(&roster_path))),
    )?;
    let seed = i64::try_from(bench.seed).map_err(|_| "seed: too large")?;
    set_path(&mut config, "session.seed", Value::Integer(seed))?;
    let count = |key: &str| {
        crate::bench::get_path(&config, key)
            .and_then(Value::as_integer)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0)
    };
    let (rounds, round_secs) = (count("match.rounds"), count("round.secs"));
    let tick_hz = crate::bench::get_path(&config, "session.tick_hz")
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|hz| hz as f64)));
    let config_out = dir.join("config.toml");
    write_table(&config_out, &config)?;
    Ok(Inputs {
        config: config_out,
        roster: roster_path,
        seats,
        humans: humans_path,
        idle,
        human_build,
        rounds,
        round_secs,
        tick_hz,
    })
}

/// `builds` cycled up to `seats`, the repeats renamed `Name 2`, `Name 3`...
pub fn cycled(builds: &[Value], seats: usize) -> Vec<Value> {
    (0..seats)
        .map(|i| {
            let mut build = builds[i % builds.len()].clone();
            if i >= builds.len()
                && let Some(table) = build.as_table_mut()
            {
                let name = table.get("name").and_then(Value::as_str).unwrap_or("Bot");
                let renamed = format!("{name} {}", i / builds.len() + 1);
                table.insert("name".into(), Value::String(renamed));
            }
            build
        })
        .collect()
}

/// The build named `wanted`, else the only one whose name contains it
/// (ignoring case).
pub fn find_build<'a>(builds: &'a [Value], wanted: &str) -> Option<&'a Table> {
    let name = |b: &'a Value| b.get("name").and_then(Value::as_str).unwrap_or("");
    if let Some(exact) = builds.iter().find(|b| name(b) == wanted) {
        return exact.as_table();
    }
    let lower = wanted.to_lowercase();
    let mut matching = builds
        .iter()
        .filter(|b| name(b).to_lowercase().contains(&lower));
    match (matching.next(), matching.next()) {
        (Some(only), None) => only.as_table(),
        _ => None,
    }
}

/// `roster` with its `[[build]]` replaced.
pub fn with_builds(roster: &Table, builds: Vec<Value>) -> Table {
    let mut out = roster.clone();
    out.insert("build".into(), Value::Array(builds));
    out
}

pub fn read_table(path: &Path) -> Result<Table, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_table(path: &Path, table: &Table) -> Result<(), String> {
    let text = toml::to_string(table).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// `path` made absolute against the current directory.
pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A path with forward slashes (TOML strings, no escapes needed).
pub fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builds() -> Vec<Value> {
        toml::from_str::<Table>(
            "[[build]]\nname = \"Moth (Medium)\"\n[[build]]\nname = \"Raptor (Hard)\"\n[[build]]\nname = \"Raven (Hard)\"",
        )
        .unwrap()["build"]
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn a_build_is_found_by_its_name_or_a_unique_part_of_it() {
        let builds = builds();
        let name = |t: Option<&Table>| t.map(|t| t["name"].as_str().unwrap().to_owned());
        assert_eq!(
            name(find_build(&builds, "Moth (Medium)")).as_deref(),
            Some("Moth (Medium)")
        );
        assert_eq!(
            name(find_build(&builds, "moth")).as_deref(),
            Some("Moth (Medium)")
        );
        assert_eq!(find_build(&builds, "Hard"), None);
        assert_eq!(find_build(&builds, "Owl"), None);
    }
}
