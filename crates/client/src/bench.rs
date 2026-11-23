//! Benchmark mode of the desktop client (`TRON_BENCH_BMF`, read by `main.rs`
//! only): the `perf` tool's `client-frame` target (`plans/perf.md`). The
//! client joins by itself (`TRON_AUTOCONNECT`), never presses a key (it
//! idles, then spectates), renders without vsync and records the time of
//! every frame while a round is played, up to `TRON_BENCH_SECS` of them. It
//! stays in the match (it may be the only human: leaving would end it) until
//! the server is done (the file `TRON_BENCH_STOP` exists, or the session ends
//! after it played), then writes the frame times as Bencher Metric Format and
//! exits.
//!
//! Wall-clock timing here measures the client, never feeds the simulation.

use std::path::PathBuf;
use std::time::Instant;

use bevy::prelude::*;
use bevy::window::PresentMode;
use serde_json::{Map, Value, json};
use shared::{MatchPhase, MatchStatus};

use crate::connection::{ConnectionPhase, Session};

/// Env var: where the BMF goes (sets benchmark mode).
pub const BMF_ENV: &str = "TRON_BENCH_BMF";
/// Env var: stop once this file exists.
pub const STOP_ENV: &str = "TRON_BENCH_STOP";
/// Env var: record this many seconds of frames at most.
pub const SECS_ENV: &str = "TRON_BENCH_SECS";
/// Env var: the window's size, `WIDTHxHEIGHT`.
pub const RESOLUTION_ENV: &str = "TRON_BENCH_RESOLUTION";
/// A frame longer than this is a hitch (as the overlay counts them).
const HITCH_NANOS: u64 = 50_000_000;

/// The bench settings, from the environment.
#[derive(Resource, Debug, Clone)]
pub struct Bench {
    pub out: PathBuf,
    pub stop: Option<PathBuf>,
    pub secs: Option<f64>,
    pub resolution: Option<(u32, u32)>,
}

impl Bench {
    /// `None` unless `TRON_BENCH_BMF` is set; bad optional values are ignored
    /// with a warning.
    pub fn from_env() -> Option<Self> {
        let get = |key: &str| crate::platform::env_var(key).filter(|v| !v.trim().is_empty());
        let out = PathBuf::from(get(BMF_ENV)?);
        let secs = get(SECS_ENV).and_then(|raw| match raw.trim().parse::<f64>() {
            Ok(secs) if secs > 0.0 => Some(secs),
            _ => {
                warn!(%raw, "Ignoring invalid {SECS_ENV}");
                None
            }
        });
        let resolution = get(RESOLUTION_ENV).and_then(|raw| {
            let parsed = raw
                .trim()
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
            if parsed.is_none() {
                warn!(%raw, "Ignoring invalid {RESOLUTION_ENV} (expected WIDTHxHEIGHT)");
            }
            parsed
        });
        Some(Self {
            out,
            stop: get(STOP_ENV).map(PathBuf::from),
            secs,
            resolution,
        })
    }

    /// The window a benchmark renders to: no vsync, the asked size.
    pub fn window(&self, mut window: Window) -> Window {
        window.present_mode = PresentMode::AutoNoVsync;
        if let Some((width, height)) = self.resolution {
            window.resolution = (width, height).into();
        }
        window
    }
}

#[derive(Resource)]
struct Record {
    /// Recorded frame time so far, in nanoseconds.
    recorded: u64,
    last: Option<Instant>,
    frame_nanos: Vec<u64>,
    played: bool,
    done: bool,
}

/// Record frames, write and exit at the end.
pub fn add(app: &mut App, bench: Bench) {
    info!(path = %bench.out.display(), "Bench mode: recording frame times");
    app.insert_resource(bench);
    app.insert_resource(Record {
        recorded: 0,
        last: None,
        frame_nanos: Vec::new(),
        played: false,
        done: false,
    });
    app.add_systems(Last, record_frame);
}

fn record_frame(
    mut record: ResMut<Record>,
    bench: Res<Bench>,
    session: Res<Session>,
    status: Query<&MatchStatus>,
    mut exit: MessageWriter<AppExit>,
) {
    if record.done {
        return;
    }
    let now = Instant::now();
    let connected = session.phase() == ConnectionPhase::Playing;
    let playing = connected
        && status
            .iter()
            .next()
            .is_some_and(|s| s.phase == MatchPhase::Playing);
    let full = bench
        .secs
        .is_some_and(|secs| record.recorded as f64 >= secs * 1e9);
    if let Some(last) = record.last
        && playing
        && !full
    {
        let nanos = u64::try_from((now - last).as_nanos()).unwrap_or(u64::MAX);
        record.frame_nanos.push(nanos);
        record.recorded = record.recorded.saturating_add(nanos);
    }
    record.last = Some(now);
    record.played |= connected;
    let stopped = bench.stop.as_ref().is_some_and(|path| path.exists());
    let gone = record.played && !connected;
    if stopped || gone {
        record.done = true;
        match write(&record, &bench) {
            Ok(()) => {
                info!(frames = record.frame_nanos.len(), "Bench: written");
                exit.write(AppExit::Success);
            }
            Err(e) => {
                error!("Bench: {e}");
                exit.write(AppExit::error());
            }
        }
    }
}

/// Nearest-rank quantile of an ascending slice.
fn quantile(sorted: &[u64], q: f64) -> f64 {
    let rank = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1] as f64
}

fn bmf(frames: &[u64]) -> Value {
    let mut bmf = Map::new();
    if !frames.is_empty() {
        let mut sorted = frames.to_vec();
        sorted.sort_unstable();
        let mean = sorted.iter().map(|&n| n as f64).sum::<f64>() / sorted.len() as f64;
        for (stat, value) in [
            ("mean", mean),
            ("p99", quantile(&sorted, 0.99)),
            ("p999", quantile(&sorted, 0.999)),
            ("max", sorted[sorted.len() - 1] as f64),
        ] {
            bmf.insert(
                format!("frame/{stat}"),
                json!({ "latency": { "value": value } }),
            );
        }
    }
    let hitches = frames.iter().filter(|&&n| n > HITCH_NANOS).count();
    bmf.insert("hitches".into(), json!({ "count": { "value": hitches } }));
    Value::Object(bmf)
}

fn write(record: &Record, bench: &Bench) -> Result<(), String> {
    let text =
        serde_json::to_string_pretty(&bmf(&record.frame_nanos)).map_err(|e| e.to_string())?;
    std::fs::write(&bench.out, text).map_err(|e| format!("{}: {e}", bench.out.display()))
}
