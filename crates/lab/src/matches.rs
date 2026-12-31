//! `lab match`: x matches of a room's config file, played offline as the
//! server would play them, timed. The workload of the `perf` tool's `lab`
//! target.
//!
//! The riders are the config's bots (its `[bots] roster`) and the room's
//! humans played by stand-ins: a bot build each, or an idle rider that rides
//! straight on. Stand-ins count as humans for the match rules
//! (`Lab::with_humans`), so `end_without_humans` ends a round when the last
//! of them is out, as on the server; with no stand-in that rule is dropped
//! (a server never plays a match without a human). Match k plays with spawn
//! seed `seed + k`.
//!
//! The bots decide on the server's path (`Lab::with_server_path`): a tick's
//! bot time is the whole `drive_with` call, snapshot and atlas included. The
//! decision hash is deterministic; every time is wall clock and is not.

use bots::config::BotBuild;
use game::api::ValidatedSetup;
use scene::Rider;
use serde_json::{Value, json};

use crate::decisions::DecisionHash;
use crate::{Lab, Scenario};

/// Hard cap of one match, in ticks (an hour at 120 Hz): a config without a
/// round time limit still ends.
pub const MAX_MATCH_TICKS: u32 = 120 * 3600;

/// Who plays the room's humans.
#[derive(Clone, Debug)]
pub enum Stand {
    /// A bot of this build.
    Bot(Box<BotBuild>),
    /// Nobody: the rider rides straight on until it crashes.
    Idle(String),
}

/// What [`play`] measured.
#[derive(Debug)]
pub struct MatchReport {
    pub matches: u32,
    pub rounds: usize,
    pub ticks: u64,
    pub riders: usize,
    pub humans: usize,
    /// Every bot decision of every match, folded in match order.
    pub decisions: DecisionHash,
    /// Per tick, nanoseconds: the bots' `drive_with` call (0 when no bot
    /// looked), and `simulate_riders`.
    pub bot_nanos: Vec<u32>,
    pub sim_nanos: Vec<u32>,
}

/// Play `matches` matches of the rules of `setup` with its `bots` and the `humans`
/// stand-ins, the bots' looks on `threads` threads (0 or 1: in order).
pub fn play(
    setup: &ValidatedSetup,
    bots: Vec<BotBuild>,
    humans: Vec<Stand>,
    matches: u32,
    seed: u64,
    threads: usize,
) -> Result<MatchReport, String> {
    if setup.match_rules().is_none() {
        return Err("the mode plays no match".into());
    }
    let mut report = MatchReport {
        matches,
        rounds: 0,
        ticks: 0,
        riders: bots.len() + humans.len(),
        humans: humans.len(),
        decisions: DecisionHash::default(),
        bot_nanos: Vec::new(),
        sim_nanos: Vec::new(),
    };
    for k in 0..matches {
        let mut scenario =
            Scenario::from_mode(setup, bots.clone(), seed + u64::from(k), MAX_MATCH_TICKS)?;
        for stand in &humans {
            scenario.scene.riders.push(match stand {
                Stand::Bot(build) => rider(build.name.clone(), Some((**build).clone()), setup),
                Stand::Idle(name) => rider(name.clone(), None, setup),
            });
            scenario.respawn_after.push(None);
        }
        if let Some(rules) = scenario.rules.as_mut()
            && humans.is_empty()
        {
            rules.end.no_human_left = None;
        }
        let mut lab = Lab::with_seed(&scenario, scenario.seed)
            .with_server_path(threads)
            .with_humans(humans.len());
        lab.run(scenario.until, 0);
        if !lab.done() {
            return Err(format!("match {k} did not end in {MAX_MATCH_TICKS} ticks"));
        }
        report.rounds += lab.rounds().len();
        report.ticks += u64::from(lab.tick());
        report.decisions.fold(lab.decision_hash());
        report.bot_nanos.extend_from_slice(lab.tick_nanos());
        report.sim_nanos.extend_from_slice(lab.sim_nanos());
    }
    Ok(report)
}

/// A rider of the match placed on a safe spawn, as `Scenario::from_mode`
/// places the config's bots.
fn rider(name: String, bot: Option<BotBuild>, setup: &ValidatedSetup) -> Rider {
    Rider {
        name,
        at: None,
        speed: 1.0,
        rubber: setup.setup().arena.physics.base_rubber,
        trail: Vec::new(),
        script: Default::default(),
        bot,
    }
}

/// Value at quantile `q` of an ascending-sorted slice (nearest rank).
fn quantile(sorted: &[u32], q: f64) -> f64 {
    let rank = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len());
    f64::from(sorted[rank - 1])
}

/// `{name}/mean`, `/p99`, `/p999` and `/max` of `nanos` as BMF latencies (ns).
fn latencies(bmf: &mut serde_json::Map<String, Value>, name: &str, nanos: &[u32]) {
    if nanos.is_empty() {
        return;
    }
    let mut sorted = nanos.to_vec();
    sorted.sort_unstable();
    let mean = sorted.iter().map(|&n| f64::from(n)).sum::<f64>() / sorted.len() as f64;
    for (stat, value) in [
        ("mean", mean),
        ("p99", quantile(&sorted, 0.99)),
        ("p999", quantile(&sorted, 0.999)),
        ("max", f64::from(sorted[sorted.len() - 1])),
    ] {
        bmf.insert(
            format!("{name}/{stat}"),
            json!({ "latency": { "value": value } }),
        );
    }
}

impl MatchReport {
    /// The times as Bencher Metric Format: `bots/tick/*` and `sim/tick/*`, in
    /// nanoseconds. The caller prefixes the names.
    pub fn bmf(&self) -> Value {
        let mut bmf = serde_json::Map::new();
        latencies(&mut bmf, "bots/tick", &self.bot_nanos);
        latencies(&mut bmf, "sim/tick", &self.sim_nanos);
        Value::Object(bmf)
    }

    /// The planner's kernel counters as BMF (`kernel/<name>`): a timer's
    /// total nanoseconds as `latency` and its `calls`; a work counter's total
    /// as `count`. Built with `--features timing` only; process-wide totals,
    /// so one run per process.
    #[cfg(feature = "timing")]
    pub fn kernel_bmf() -> Value {
        let mut bmf = serde_json::Map::new();
        for (name, calls, total, work) in bots::kernel::totals() {
            let value = if work {
                json!({ "count": { "value": total } })
            } else {
                json!({ "latency": { "value": total }, "calls": { "value": calls } })
            };
            bmf.insert(format!("kernel/{name}"), value);
        }
        Value::Object(bmf)
    }

    /// What the run played, for a manifest: counts and the decision hash.
    pub fn summary(&self) -> Value {
        json!({
            "matches": self.matches,
            "rounds": self.rounds,
            "ticks": self.ticks,
            "riders": self.riders,
            "humans": self.humans,
            "decision_hash": format!("{:016x}", self.decisions.value()),
        })
    }
}
