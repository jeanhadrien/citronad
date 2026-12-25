//! Benchmark mode of the server binary (`BENCH_MATCHES`, `BENCH_BMF`; read by
//! `main.rs` only): play the config's match a given number of times, then
//! write the cost of the server as Bencher Metric Format and exit. The
//! `perf` tool's `server` target and `capacity` command. A bench server never
//! announces itself.
//!
//! `BENCH_HUMANS=n` measures only while at least n humans are in the room.
//! `BENCH_SECS=s` ends the measurement after s measured seconds instead of
//! after the matches: the file is written, the server plays on (the other
//! rooms of a sweep are still being measured) and exits once no human is left.
//!
//! What is timed: every whole `Main` schedule run (one main-loop iteration:
//! receive, the fixed ticks, the bots, replication, send), from a schedule
//! before `First` to one after `Last`, only while a round is being played.
//! `update/*` are the iterations that ran at least one fixed tick; `busy` is
//! the share of the wall time spent in iterations (the main thread's load,
//! the wait for the next tick excluded); `tick/*` and `bots/tick/*` are the per-tick figures
//! `stats` already collects (one fixed tick; the bots' `drive_with`).
//!
//! Over the same window: `cpu` is the CPU time of the whole process, every
//! thread, in cores; `late/*` is how long after its deadline an iteration
//! started; `late/dropped` the ticks the loop gave up on; `ticks/rate` the
//! ticks run per second; `humans` and `bots` the fewest seen.
//!
//! Wall-clock timing here measures the runner, never feeds the simulation.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bevy::app::MainScheduleOrder;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use game::player::Human;
use serde_json::{Map, Value, json};
use shared::{MatchPhase, Player};

use crate::cpu::CpuMeter;
use crate::stats::ServerStats;
use game::round::MatchState;

/// Env var: matches to play before exiting.
pub const MATCHES_ENV: &str = "BENCH_MATCHES";
/// Env var: where the BMF goes.
pub const BMF_ENV: &str = "BENCH_BMF";
/// Env var: humans the room must hold to be measured.
pub const HUMANS_ENV: &str = "BENCH_HUMANS";
/// Env var: measured seconds after which the file is written.
pub const SECS_ENV: &str = "BENCH_SECS";

/// How the main loop kept its deadlines, written by the runner each iteration.
#[derive(Resource, Default)]
pub(crate) struct Pacing {
    /// From the deadline of this iteration to its start.
    pub late: Duration,
    /// Ticks of backlog dropped before it.
    pub dropped: u32,
}

/// The bench settings, from the environment.
#[derive(Resource, Debug, Clone)]
pub struct Bench {
    pub matches: u32,
    pub out: PathBuf,
    /// Humans the room must hold to be measured (0: no condition).
    pub humans: usize,
    /// Measured seconds that end the run, instead of the matches.
    pub secs: Option<u64>,
}

/// A number from `var`; `None` when unset or empty.
fn number(var: &str) -> Result<Option<u64>, String> {
    let Some(raw) = std::env::var(var).ok().filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    raw.trim()
        .parse()
        .map(Some)
        .map_err(|_| format!("{var} must be a number, not {raw:?}"))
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
            humans: number(HUMANS_ENV)?.unwrap_or(0) as usize,
            secs: number(SECS_ENV)?.filter(|&s| s > 0),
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
    /// CPU of the process over `wall`, in `meter`'s unit.
    cpu: u64,
    meter: CpuMeter,
    /// Ticks run over `wall`.
    run_ticks: u64,
    /// Lateness of each measured iteration, in nanoseconds.
    late_nanos: Vec<u64>,
    dropped: u64,
    /// Fewest humans and bots seen while measuring.
    seats: Option<(usize, usize)>,
    last_end: Option<(Instant, u64)>,
    written: bool,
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
    app.init_resource::<Pacing>();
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
    pacing: Res<Pacing>,
    humans: Query<(), With<Human>>,
    bots: Query<(), (With<Player>, Without<Human>)>,
    bench: Res<Bench>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = Instant::now();
    let Some(state) = state else {
        return;
    };
    if record.written {
        if humans.is_empty() {
            exit.write(AppExit::Success);
        }
        return;
    }
    let phase = state.phase();
    let seated = humans.iter().count();
    let measured = phase == MatchPhase::Playing && seated >= bench.humans;
    // A process clock that cannot be read leaves no `cpu` in the file.
    let cpu = record.meter.read();
    if measured && let Some(started) = record.started {
        let work = now - started;
        if record.ticks > 0 {
            record
                .update_nanos
                .push(u64::try_from(work.as_nanos()).unwrap_or(u64::MAX));
        }
        record.busy += work;
        record
            .late_nanos
            .push(u64::try_from(pacing.late.as_nanos()).unwrap_or(u64::MAX));
        record.dropped += u64::from(pacing.dropped);
        let bot_count = bots.iter().count();
        let (h, b) = record.seats.unwrap_or((seated, bot_count));
        record.seats = Some((h.min(seated), b.min(bot_count)));
        if let (Some((last, last_cpu)), Some(cpu)) = (record.last_end, cpu) {
            record.wall += now - last;
            record.cpu += cpu.saturating_sub(last_cpu);
            record.run_ticks += u64::from(record.ticks);
        }
    }
    record.last_end = cpu.filter(|_| measured).map(|cpu| (now, cpu));
    if let Some(stats) = stats
        && stats.uptime_secs != record.period
    {
        record.period = stats.uptime_secs;
        if measured {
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
    let done = match bench.secs {
        Some(secs) => record.wall >= Duration::from_secs(secs),
        None => record.finished >= bench.matches,
    };
    if done {
        match write(&record, &bench) {
            Ok(()) => {
                info!(path = %bench.out.display(), "Bench: written");
                if bench.secs.is_none() {
                    exit.write(AppExit::Success);
                }
                record.written = true;
            }
            Err(e) => {
                error!("Bench: {e}");
                exit.write(AppExit::error());
            }
        }
        // Only once: a failed write exits at the end of this update, and
        // without `secs` so does a written one.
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
    latencies(
        &mut bmf,
        "late",
        record.late_nanos.iter().map(|&n| n as f64).collect(),
    );
    let mut count = |name: &str, measure: &str, value: f64| {
        bmf.insert(name.into(), json!({ measure: { "value": value } }));
    };
    count("late/dropped", "count", record.dropped as f64);
    if !record.wall.is_zero() {
        let wall = record.wall.as_secs_f64();
        count("cpu", "cores", record.meter.secs(record.cpu) / wall);
        count("ticks/rate", "hertz", record.run_ticks as f64 / wall);
        count("window", "seconds", wall);
    }
    if let Some((humans, bots)) = record.seats {
        count("humans", "count", humans as f64);
        count("bots", "count", bots as f64);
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
