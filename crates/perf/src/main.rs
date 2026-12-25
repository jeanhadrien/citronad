//! `perf`: benchmarks and profiles of the game's programs.
//!
//! - `perf run <bench> [--only T,..] [--set k=v].. [--with timing]`: builds
//!   release binaries, plays the bench file's workload `repeat` times per
//!   target, folds the repeats (median) and uploads them to Bencher.
//! - `perf profile <bench> --with samply|tracy [--only T,..] [--set k=v]..`:
//!   one run with the instrument's build, captures kept, nothing uploaded.
//!
//! - `perf capacity run|serve`: the CPU of full rooms (`capacity`).
//!
//! Every run writes `target/perf/<date>-<sha>-<label>/`: `manifest.json`,
//! `input/` (what every target was given), `<target>/<n>.bmf|.log|.json`,
//! captures, and `bencher.bmf` (what was uploaded). It drives the programs
//! as child processes and links none of them. A run never fails on
//! performance; it fails when a program does.
//!
//! This binary's own output (progress, warnings) goes to stderr; it does not
//! log.

mod bench;
mod bencher;
mod capacity;
mod cargo;
mod frame;
mod run;
mod workload;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};

use crate::run::{Instrument, Programs, Repeat, Target, say};

#[derive(Parser)]
#[command(
    name = "perf",
    about = "Benchmarks (uploaded to Bencher) and profiles of the game's programs"
)]
struct Cli {
    #[command(subcommand)]
    command: Verb,
}

#[derive(Subcommand)]
enum Verb {
    /// Measure: release builds, `repeat` runs per target, upload the medians
    Run(RunArgs),
    /// Diagnose: one run with samply or Tracy, captures kept, no upload
    Profile(RunArgs),
    /// Size a server: the CPU of full rooms, over a sweep of combinations
    #[command(subcommand)]
    Capacity(capacity::Capacity),
}

#[derive(Args)]
struct RunArgs {
    /// Bench file: a name in crates/perf/benches, or a path to a .toml
    bench: String,
    /// Targets to run, comma separated (lab, server, client-net,
    /// client-frame; default: the bench file's `targets`)
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Change a parameter of the bench file or the config (repeatable)
    #[arg(long = "set", value_name = "KEY=VALUE")]
    sets: Vec<bench::Set>,
    /// Instruments, comma separated: timing (run), samply or tracy (profile)
    #[arg(long, value_delimiter = ',')]
    with: Vec<String>,
    /// Do not upload to Bencher
    #[arg(long)]
    no_upload: bool,
    /// Upload even with uncommitted changes (the numbers are filed under HEAD)
    #[arg(long)]
    allow_dirty: bool,
    /// Bencher branch (default: the git branch)
    #[arg(long)]
    branch: Option<String>,
}

/// The repository root: this crate is `crates/perf`.
fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.parent()
        .and_then(Path::parent)
        .map_or_else(|| here.to_path_buf(), Path::to_path_buf)
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// UTC `YYYYMMDD-HHMMSS` of `secs` since the epoch (civil-from-days).
fn stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A label made safe for a directory name.
fn dir_safe(label: &str) -> String {
    label
        .chars()
        .map(|c| if "/\\:*?\"<>| ".contains(c) { '_' } else { c })
        .collect()
}

/// The decision hash of the newest earlier run of `label`, if any.
fn previous_hash(perf_dir: &Path, label: &str, this: &Path) -> Option<(String, PathBuf)> {
    let mut runs: Vec<PathBuf> = std::fs::read_dir(perf_dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p != this)
        .collect();
    runs.sort();
    runs.into_iter().rev().find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
        let manifest: Value = serde_json::from_str(&text).ok()?;
        if manifest["label"] != label {
            return None;
        }
        let hash = manifest["lab"]["decision_hash"].as_str()?.to_owned();
        Some((hash, dir))
    })
}

fn execute(verb: &str, args: RunArgs) -> Result<(), String> {
    let root = root();
    let profile = verb == "profile";
    let loaded = bench::load(&root, &args.bench, &args.sets)?;
    let mut bench = loaded.bench.clone();
    let instruments: Vec<Instrument> = args
        .with
        .iter()
        .map(|w| Instrument::parse(w))
        .collect::<Result<_, _>>()?;
    let profilers = instruments
        .iter()
        .filter(|i| matches!(i, Instrument::Samply | Instrument::Tracy))
        .count();
    if profile && profilers != 1 {
        return Err("profile needs one of --with samply or --with tracy".into());
    }
    if !profile && profilers > 0 {
        return Err("samply and tracy change the timings: use `perf profile`".into());
    }
    let names = if args.only.is_empty() {
        bench.targets.clone()
    } else {
        args.only.clone()
    };
    let mut targets: Vec<Target> = names
        .iter()
        .map(|t| Target::parse(t))
        .collect::<Result<_, _>>()?;
    targets.sort();
    targets.dedup();
    if profile {
        bench.repeat = 1;
        bench.server.repeat = Some(1);
        bench.client_frame.repeat = Some(1);
    }

    let sha = git(&root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let dirty = git(&root, &["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|s| !s.is_empty());
    let branch = args
        .branch
        .clone()
        .or_else(|| git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]))
        .unwrap_or_else(|| "main".into());
    let now = now_secs();
    let perf_dir = root.join("target").join("perf");
    let short = sha.get(..7).unwrap_or(&sha);
    let dir = perf_dir.join(format!(
        "{}-{short}{}-{}",
        stamp(now),
        if dirty { "-dirty" } else { "" },
        dir_safe(&loaded.label)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    say(&format!("{} -> {}", loaded.label, dir.display()));

    let inputs = workload::write(&bench, &root, &dir.join("input"))?;

    // Build every program first, one package at a time.
    let mut programs = Programs::default();
    for (role, build) in run::builds(&targets, &instruments) {
        say(&format!("building: {}", build.command()));
        let exe = cargo::build(&root, &build)?;
        programs.builds.push(build.command());
        match role {
            "lab" => programs.lab = Some(exe),
            "server" => programs.server = Some(exe),
            "humans" => programs.humans = Some(exe),
            _ => programs.client = Some(exe),
        }
    }

    let ctx = run::Ctx {
        dir: &dir,
        bench: &bench,
        inputs: &inputs,
        programs: &programs,
        instruments: &instruments,
        targets: &targets,
    };
    let mut lab_runs = Vec::new();
    let mut lab_hashes = Vec::new();
    let mut lab_summary = Value::Null;
    if targets.contains(&Target::Lab) {
        for n in 1..=bench.repeat {
            say(&format!("lab {n}/{}", bench.repeat));
            let (bmf, summary) = run::lab(&ctx, n)?;
            lab_hashes.push(summary["decision_hash"].as_str().unwrap_or("").to_owned());
            lab_summary = summary;
            lab_runs.push(bmf);
        }
    }
    let wants = |t: Target| targets.contains(&t);
    let mut sessions: Vec<Repeat> = Vec::new();
    // A failed session ends the run but keeps the finished ones on file.
    let mut failure = None;
    if wants(Target::Server) || wants(Target::ClientNet) || wants(Target::ClientFrame) {
        let frame = wants(Target::ClientFrame);
        let repeat = if frame {
            bench.client_frame.repeat.unwrap_or(bench.repeat)
        } else {
            bench.server.repeat.unwrap_or(bench.repeat)
        };
        for n in 1..=repeat {
            say(&format!("session {n}/{repeat}"));
            match run::session(&ctx, n, frame) {
                Ok(repeat) => sessions.push(repeat),
                Err(e) => {
                    failure = Some(format!("session {n}/{repeat}: {e}"));
                    break;
                }
            }
        }
    }

    // The decision hash: every lab repeat plays the same decisions; a run
    // whose decisions changed is not comparable for speed with the last one.
    let mut warnings = Vec::new();
    let hash = lab_hashes.first().cloned();
    if lab_hashes.windows(2).any(|w| w[0] != w[1]) {
        warnings.push(format!(
            "the lab repeats made different decisions: {lab_hashes:?}"
        ));
    }
    let previous = hash
        .as_ref()
        .and_then(|_| previous_hash(&perf_dir, &loaded.label, &dir));
    if let (Some(hash), Some((before, at))) = (&hash, &previous)
        && hash != before
    {
        warnings.push(format!(
            "the bots' decisions changed since {} ({before} -> {hash}): its times are not comparable",
            at.display()
        ));
    }

    // Fold each target's repeats and name them `<label>/<target>/...`.
    let mut parts = Vec::new();
    let mut push = |target: Target, runs: Vec<Value>| {
        if targets.contains(&target) && !runs.is_empty() {
            let folded = bencher::fold(&runs);
            parts.push(bencher::prefixed(
                &folded,
                &format!("{}/{}", loaded.label, target.name()),
            ));
        }
    };
    // A timing build is 8-10% slower: only its kernel counters are kept, under
    // names of their own, so they never mix with the plain build's times.
    if instruments.contains(&Instrument::Timing) {
        lab_runs = lab_runs.iter().map(kernels_only).collect();
    }
    push(Target::Lab, lab_runs);
    push(
        Target::Server,
        sessions.iter().filter_map(|r| r.server.clone()).collect(),
    );
    push(
        Target::ClientNet,
        sessions.iter().filter_map(|r| r.humans.clone()).collect(),
    );
    push(
        Target::ClientFrame,
        sessions.iter().filter_map(|r| r.client.clone()).collect(),
    );
    let report = bencher::merge(&parts);
    let report_path = dir.join("bencher.bmf");
    std::fs::write(
        &report_path,
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", report_path.display()))?;

    // Upload: never for a profile, never a dirty tree unless asked.
    let mut upload = json!({ "uploaded": false });
    if profile {
        upload["reason"] = "profile".into();
    } else if failure.is_some() {
        upload["reason"] = "a session failed".into();
    } else if args.no_upload {
        upload["reason"] = "--no-upload".into();
    } else if dirty && !args.allow_dirty {
        upload["reason"] = "uncommitted changes (--allow-dirty to upload anyway)".into();
    } else if let Some(key) = bencher::key() {
        match bencher::upload(&report_path, &branch, &sha, &key) {
            Ok(text) => {
                std::fs::write(dir.join("bencher.log"), &text).ok();
                upload = json!({ "uploaded": true, "branch": branch });
            }
            Err(e) => {
                std::fs::write(dir.join("bencher.log"), &e).ok();
                upload["reason"] = format!(
                    "bencher run failed, see {}",
                    dir.join("bencher.log").display()
                )
                .into();
            }
        }
    } else {
        upload["reason"] = "no BENCHER_API_KEY".into();
    }

    let manifest = json!({
        "verb": verb,
        "bench": loaded.name,
        "bench_file": workload::slashes(loaded.path.strip_prefix(&root).unwrap_or(&loaded.path)),
        "label": loaded.label,
        "sha": sha,
        "dirty": dirty,
        "branch": branch,
        "started_utc": stamp(now),
        "testbed": std::env::var("BENCHER_TESTBED").unwrap_or_else(|_| bencher::TESTBED.into()),
        "sets": args.sets.iter().map(|s| format!("{}={}", s.key, s.value)).collect::<Vec<_>>(),
        "parameters": serde_json::to_value(&bench).map_err(|e| e.to_string())?,
        "targets": targets.iter().map(|t| t.name()).collect::<Vec<_>>(),
        "instruments": instruments.iter().map(|i| i.name()).collect::<Vec<_>>(),
        "builds": programs.builds,
        "threads": {
            "lab_bots": bench.lab.threads,
            "server_bots": bench.server.bot_threads,
            "bot_valve": "off",
        },
        "inputs": {
            "config": workload::slashes(&inputs.config),
            "roster": workload::slashes(&inputs.roster),
            "humans": inputs.humans.as_deref().map(workload::slashes),
            "idle": inputs.idle,
        },
        "seats": inputs.seats,
        "human_build": inputs.human_build,
        "lab": lab_summary,
        "upload": upload,
        "warnings": warnings,
        "failure": failure,
    });
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("manifest: {e}"))?;

    for warning in &warnings {
        say(&format!("warning: {warning}"));
    }
    print_summary(&report);
    match &manifest["upload"]["uploaded"] {
        Value::Bool(true) => say(&format!(
            "uploaded to https://bencher.dev/perf/{}",
            std::env::var("BENCHER_PROJECT").unwrap_or_else(|_| bencher::PROJECT.into())
        )),
        _ => say(&format!(
            "not uploaded: {}",
            manifest["upload"]["reason"].as_str().unwrap_or("?")
        )),
    }
    failure.map_or(Ok(()), Err)
}

/// The `kernel/*` entries of a lab BMF.
fn kernels_only(bmf: &Value) -> Value {
    let kept = bmf
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.starts_with("kernel/"))
        .map(|(name, v)| (name.clone(), v.clone()))
        .collect();
    Value::Object(kept)
}

/// The folded numbers, one per line, latencies in microseconds.
fn print_summary(report: &Value) {
    for (name, measures) in report.as_object().into_iter().flatten() {
        for (measure, metric) in measures.as_object().into_iter().flatten() {
            let value = metric["value"].as_f64().unwrap_or(f64::NAN);
            let (lo, hi) = (
                metric["lower_value"].as_f64().unwrap_or(value),
                metric["upper_value"].as_f64().unwrap_or(value),
            );
            if measure == "latency" {
                say(&format!(
                    "{name}: {:.1} us ({:.1}..{:.1})",
                    value / 1e3,
                    lo / 1e3,
                    hi / 1e3
                ));
            } else {
                say(&format!("{name}: {value:.2} {measure} ({lo:.2}..{hi:.2})"));
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Verb::Run(args) => execute("run", args),
        Verb::Profile(args) => execute("profile", args),
        Verb::Capacity(verb) => capacity::execute(&root(), verb, &stamp(now_secs())),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            say(&message);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_700_000_000), "20231114-221320");
        assert_eq!(
            dir_safe("ffa.humans.behaviour=bot:Moth"),
            "ffa.humans.behaviour=bot_Moth"
        );
    }
}
