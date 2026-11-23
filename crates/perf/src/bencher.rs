//! Bencher: the repeats of a run folded into one report, uploaded with
//! `bencher run` (bencher.dev, public project, a chosen testbed name).
//!
//! The fold is ours rather than `bencher run --iter N --fold median`: one
//! repeat of a target can be several processes (a server and its humans), and
//! the run directory keeps each repeat's own file. The median is the value;
//! the smallest and the largest repeat are the bounds.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

/// The Bencher project and testbed unless `BENCHER_PROJECT` /
/// `BENCHER_TESTBED` say otherwise.
pub const PROJECT: &str = "tron-zero-rust";
pub const TESTBED: &str = "jh-desktop";

/// The alert rule set on every upload: a Student's t-test on the latency
/// history of the branch and testbed, upper side only. A run never fails on
/// it (no `--err`): an alert only marks the plot.
const THRESHOLD: [&str; 8] = [
    "--threshold-measure",
    "latency",
    "--threshold-test",
    "t_test",
    "--threshold-max-sample-size",
    "64",
    "--threshold-upper-boundary",
    "0.99",
];

/// Median of each benchmark's measure over `runs`, with min and max as bounds.
pub fn fold(runs: &[Value]) -> Value {
    let mut values: BTreeMap<(String, String), Vec<f64>> = BTreeMap::new();
    for run in runs {
        let Some(benchmarks) = run.as_object() else {
            continue;
        };
        for (name, measures) in benchmarks {
            for (measure, metric) in measures.as_object().into_iter().flatten() {
                if let Some(value) = metric["value"].as_f64() {
                    values
                        .entry((name.clone(), measure.clone()))
                        .or_default()
                        .push(value);
                }
            }
        }
    }
    let mut out = Map::new();
    for ((name, measure), mut v) in values {
        v.sort_by(f64::total_cmp);
        let median = if v.len() % 2 == 1 {
            v[v.len() / 2]
        } else {
            (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0
        };
        let entry = out.entry(name).or_insert_with(|| Value::Object(Map::new()));
        if let Some(entry) = entry.as_object_mut() {
            entry.insert(
                measure,
                json!({ "value": median, "lower_value": v[0], "upper_value": v[v.len() - 1] }),
            );
        }
    }
    Value::Object(out)
}

/// Every benchmark name of `bmf` prefixed with `prefix/`.
pub fn prefixed(bmf: &Value, prefix: &str) -> Value {
    let mut out = Map::new();
    for (name, measures) in bmf.as_object().into_iter().flatten() {
        out.insert(format!("{prefix}/{name}"), measures.clone());
    }
    Value::Object(out)
}

/// Merge several BMF objects into one.
pub fn merge(parts: &[Value]) -> Value {
    let mut out = Map::new();
    for part in parts {
        for (name, measures) in part.as_object().into_iter().flatten() {
            out.insert(name.clone(), measures.clone());
        }
    }
    Value::Object(out)
}

/// The API key from `BENCHER_API_KEY`, else `BENCHER_API_TOKEN` (which the
/// CLI only accepts for old JWT tokens, so a key found there is moved).
pub fn key() -> Option<String> {
    ["BENCHER_API_KEY", "BENCHER_API_TOKEN"]
        .iter()
        .filter_map(|var| std::env::var(var).ok())
        .map(|v| v.trim().to_owned())
        .find(|v| !v.is_empty())
}

/// Upload `file` (BMF) for `branch` at `hash`. Returns what `bencher` printed.
pub fn upload(file: &Path, branch: &str, hash: &str, key: &str) -> Result<String, String> {
    let mut cmd = Command::new("bencher");
    cmd.args(["run", "--adapter", "json", "--file"])
        .arg(file)
        .args(["--branch", branch, "--hash", hash, "--quiet"])
        .args(THRESHOLD)
        .env("BENCHER_API_KEY", key)
        .env_remove("BENCHER_API_TOKEN")
        .stdin(Stdio::null());
    if std::env::var_os("BENCHER_PROJECT").is_none() {
        cmd.args(["--project", PROJECT]);
    }
    if std::env::var_os("BENCHER_TESTBED").is_none() {
        cmd.args(["--testbed", TESTBED]);
    }
    let output = cmd.output().map_err(|e| {
        format!("bencher: {e} (install: https://bencher.dev/docs/how-to/install-cli/)")
    })?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // The CLI echoes the key in some errors: never pass it on.
    let text = text.replace(key, "<key>");
    if output.status.success() {
        Ok(text)
    } else {
        Err(format!("bencher run failed ({}):\n{text}", output.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fold_keeps_the_median_and_the_extremes() {
        let run = |v: f64| json!({ "lab/tick/mean": { "latency": { "value": v } } });
        let folded = fold(&[run(3.0), run(1.0), run(2.0)]);
        assert_eq!(
            folded["lab/tick/mean"]["latency"],
            json!({ "value": 2.0, "lower_value": 1.0, "upper_value": 3.0 })
        );
        let folded = fold(&[run(1.0), run(4.0)]);
        assert_eq!(folded["lab/tick/mean"]["latency"]["value"], 2.5);
        assert_eq!(
            prefixed(&run(1.0), "ffa")["ffa/lab/tick/mean"]["latency"]["value"],
            1.0
        );
    }
}
