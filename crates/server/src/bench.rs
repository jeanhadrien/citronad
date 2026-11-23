//! Benchmark mode of the server binary (`BENCH_MATCHES`, `BENCH_BMF`; read by
//! `main.rs` only): play the config's match a given number of times, then
//! write the cost of the main loop as Bencher Metric Format and exit. The
//! `perf` tool's `server` target (`plans/perf.md`). A bench server never
//! announces itself.
//!
//! What is timed: every whole `Main` schedule run (one main-loop iteration:
//! receive, the fixed ticks, the bots, replication, send), from a schedule
//! before `First` to one after `Last`, only while a round is being played.
//! `update/*` are the iterations that ran at least one fixed tick; `busy` is
//! the share of the wall time spent in iterations (the main thread's load,
//! the 1 ms pause excluded); `tick/*` and `bots/tick/*` are the per-tick figures
//! `stats` already collects (one fixed tick; the bots' `drive_with`).
//!
//! Wall-clock timing here measures the runner, never feeds the simulation.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bevy::app::MainScheduleOrder;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use serde_json::{Map, Value, json};
use shared::MatchPhase;

use crate::game::MatchState;
use crate::stats::ServerStats;

/// Env var: matches to play before exiting.
pub const MATCHES_ENV: &str = "BENCH_MATCHES";
/// Env var: where the BMF goes.
pub const BMF_ENV: &str = "BENCH_BMF";

/// The bench settings, from the environment.
#[derive(Resource, Debug, Clone)]
pub struct Bench {
    pub matches: u32,
    pub out: PathBuf,
}

impl Bench {
    /// `Ok(None)` when `BENCH_MATCHES` is unset or empty; an error when it is
    /// not a positive number or `BENCH_BMF` is missing.
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(raw) = std::env::var(MATCHES_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
        else {
            return Ok(None);
        };
        let matches: u32 = raw
            .trim()
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("{MATCHES_ENV} must be a positive number, not {raw:?}"))?;
        let out = std::env::var(BMF_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| format!("{MATCHES_ENV} needs {BMF_ENV}, the output path"))?;
        Ok(Some(Self {
            matches,
            out: PathBuf::from(out),
        }))
    }
}

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct FrameStart;

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct FrameEnd;

/// What the bench has seen so far.
#[derive(Resource, Default)]
struct Record {
    started: Option<Instant>,
    /// Fixed ticks run in the current main-loop iteration.
    ticks: u32,
    /// Iterations with at least one tick, in nanoseconds.
    update_nanos: Vec<u64>,
    /// Work and wall time while a round is played.
    busy: Duration,
    wall: Duration,
    last_end: Option<Instant>,
    tick_ms: Vec<f32>,
    bot_ms: Vec<f32>,
    /// `ServerStats.uptime_secs` last read: a new period when it changes.
    period: f64,
    phase: MatchPhase,
    finished: u32,
    rounds: u32,
}

/// Time the main loop, count matches, write and exit after the last one.
pub fn add(app: &mut App, bench: Bench) {
    app.insert_resource(bench);
    app.init_resource::<Record>();
    app.init_schedule(FrameStart);
    app.init_schedule(FrameEnd);
    {
        let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
        order.insert_before(First, FrameStart);
        order.insert_after(Last, FrameEnd);
    }
    app.add_systems(FrameStart, start_frame);
    app.add_systems(FixedFirst, count_tick);
    app.add_systems(FrameEnd, end_frame);
}

fn start_frame(mut record: ResMut<Record>) {
    record.started = Some(Instant::now());
    record.ticks = 0;
}

fn count_tick(mut record: ResMut<Record>) {
    record.ticks += 1;
}

fn end_frame(
    mut record: ResMut<Record>,
    state: Option<Res<MatchState>>,
    stats: Option<Res<ServerStats>>,
    bench: Res<Bench>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = Instant::now();
    let Some(state) = state else {
        return;
    };
    let phase = state.phase();
    let playing = phase == MatchPhase::Playing;
    if playing && let Some(started) = record.started {
        let work = now - started;
        if record.ticks > 0 {
            record
                .update_nanos
                .push(u64::try_from(work.as_nanos()).unwrap_or(u64::MAX));
        }
        record.busy += work;
        if let Some(last) = record.last_end {
            record.wall += now - last;
        }
    }
    record.last_end = playing.then_some(now);
    if let Some(stats) = stats
        && stats.uptime_secs != record.period
    {
        record.period = stats.uptime_secs;
        if playing {
            record.tick_ms.extend_from_slice(&stats.period.tick_ms);
            record.bot_ms.extend_from_slice(&stats.period.bot_plan_ms);
        }
    }
    if phase != record.phase {
        if record.phase == MatchPhase::Playing {
            record.rounds += 1;
        }
        if phase == MatchPhase::MatchOver {
            record.finished += 1;
            info!(
                matches = record.finished,
                of = bench.matches,
                "Bench: match over"
            );
        }
        record.phase = phase;
    }
    if record.finished >= bench.matches {
        match write(&record, &bench) {
            Ok(()) => {
                info!(path = %bench.out.display(), "Bench: written");
                exit.write(AppExit::Success);
            }
            Err(e) => {
                error!("Bench: {e}");
                exit.write(AppExit::error());
            }
        }
        // Only once: the app exits at the end of this update.
        record.finished = 0;
        record.phase = MatchPhase::Free;
    }
}

/// Nearest-rank quantile of an ascending slice.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    let rank = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn latencies(bmf: &mut Map<String, Value>, name: &str, mut nanos: Vec<f64>) {
    if nanos.is_empty() {
        return;
    }
    nanos.sort_by(f64::total_cmp);
    let mean = nanos.iter().sum::<f64>() / nanos.len() as f64;
    for (stat, value) in [
        ("mean", mean),
        ("p99", quantile(&nanos, 0.99)),
        ("p999", quantile(&nanos, 0.999)),
        ("max", nanos[nanos.len() - 1]),
    ] {
        bmf.insert(
            format!("{name}/{stat}"),
            json!({ "latency": { "value": value } }),
        );
    }
}

fn bmf(record: &Record) -> Value {
    let mut bmf = Map::new();
    let ms = |v: &[f32]| v.iter().map(|&ms| f64::from(ms) * 1e6).collect();
    latencies(
        &mut bmf,
        "update",
        record.update_nanos.iter().map(|&n| n as f64).collect(),
    );
    latencies(&mut bmf, "tick", ms(&record.tick_ms));
    latencies(&mut bmf, "bots/tick", ms(&record.bot_ms));
    if !record.wall.is_zero() {
        let share = record.busy.as_secs_f64() / record.wall.as_secs_f64() * 100.0;
        bmf.insert("busy".into(), json!({ "load": { "value": share } }));
    }
    bmf.insert(
        "rounds".into(),
        json!({ "count": { "value": record.rounds } }),
    );
    Value::Object(bmf)
}

fn write(record: &Record, bench: &Bench) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&bmf(record)).map_err(|e| e.to_string())?;
    std::fs::write(&bench.out, text).map_err(|e| format!("{}: {e}", bench.out.display()))
}
