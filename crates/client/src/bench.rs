//! Benchmark mode of the desktop client (`CITRONAD_BENCH_BMF`, read by `main.rs`
//! only): the `perf` tool's `client-frame` target. The
//! client joins by itself (`CITRONAD_AUTOCONNECT`), never presses a key (it
//! idles, then spectates), renders without vsync and records the time of
//! every frame from the first to the exit, up to `CITRONAD_BENCH_SECS` of them in
//! all. Each frame is tagged by what is on screen ([`View`]: menu, connecting,
//! match over, between rounds, riding, spectating), and the output has one
//! series for `all` and one per view that got frames. A hitch is a frame over
//! the overlay's threshold (`PerfParams::hitch_ms`). It stays in the match (it
//! may be the only human: leaving would end it) until the server is done (the
//! file `CITRONAD_BENCH_STOP` exists, or the session ends after it played), then
//! writes the frame times as Bencher Metric Format and exits.
//!
//! Wall-clock timing here measures the client, never feeds the simulation.

use std::path::PathBuf;
use std::time::Instant;

use bevy::prelude::*;
use bevy::window::PresentMode;
use serde_json::{Map, Value, json};
use shared::{IsAlive, MatchPhase, MatchStatus};

use crate::connection::{ConnectionPhase, Session};
use crate::menu::MenuState;
use crate::play::{GameView, LocalRider};
use crate::render::perf::PerfParams;

/// Env var: where the BMF goes (sets benchmark mode).
pub const BMF_ENV: &str = "CITRONAD_BENCH_BMF";
/// Env var: stop once this file exists.
pub const STOP_ENV: &str = "CITRONAD_BENCH_STOP";
/// Env var: record this many seconds of frames at most.
pub const SECS_ENV: &str = "CITRONAD_BENCH_SECS";
/// Env var: the window's size, `WIDTHxHEIGHT`.
pub const RESOLUTION_ENV: &str = "CITRONAD_BENCH_RESOLUTION";

/// The bench settings, from the environment.
#[derive(Resource, Debug, Clone)]
pub struct Bench {
    pub out: PathBuf,
    pub stop: Option<PathBuf>,
    pub secs: Option<f64>,
    pub resolution: Option<(u32, u32)>,
}

impl Bench {
    /// `None` unless `CITRONAD_BENCH_BMF` is set; bad optional values are ignored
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

/// What the frame shows, from the most to the least specific cause of a
/// different cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Menu,
    Connecting,
    MatchOver,
    Between,
    Riding,
    Spectating,
}

impl View {
    const ALL: [View; 6] = [
        View::Menu,
        View::Connecting,
        View::MatchOver,
        View::Between,
        View::Riding,
        View::Spectating,
    ];

    fn name(self) -> &'static str {
        match self {
            View::Menu => "menu",
            View::Connecting => "connecting",
            View::MatchOver => "match_over",
            View::Between => "between",
            View::Riding => "riding",
            View::Spectating => "spectating",
        }
    }

    /// First match wins. `phase` is the match's, `None` before it replicates.
    fn classify(menu_open: bool, live: bool, phase: Option<MatchPhase>, riding: bool) -> View {
        if menu_open {
            View::Menu
        } else if !live {
            View::Connecting
        } else if phase == Some(MatchPhase::MatchOver) {
            View::MatchOver
        } else if matches!(phase, Some(MatchPhase::Starting | MatchPhase::Intermission)) {
            View::Between
        } else if riding {
            View::Riding
        } else {
            View::Spectating
        }
    }
}

#[derive(Resource)]
struct Record {
    /// Recorded frame time so far, in nanoseconds.
    recorded: u64,
    last: Option<Instant>,
    /// Frame times (ns) per view, indexed like [`View::ALL`].
    frames: [Vec<u64>; View::ALL.len()],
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
        frames: Default::default(),
        played: false,
        done: false,
    });
    app.add_systems(Last, record_frame);
}

fn record_frame(
    mut record: ResMut<Record>,
    bench: Res<Bench>,
    session: Res<Session>,
    menu: Res<MenuState>,
    params: Res<PerfParams>,
    view: GameView,
    status: Query<&MatchStatus>,
    riders: Query<&IsAlive, With<LocalRider>>,
    mut exit: MessageWriter<AppExit>,
) {
    if record.done {
        return;
    }
    let now = Instant::now();
    let connected = session.phase() == ConnectionPhase::Playing;
    let full = bench
        .secs
        .is_some_and(|secs| record.recorded as f64 >= secs * 1e9);
    if let Some(last) = record.last
        && !full
    {
        let nanos = u64::try_from((now - last).as_nanos()).unwrap_or(u64::MAX);
        let kind = View::classify(
            menu.open,
            view.live(),
            status.iter().next().map(|s| s.phase),
            riders.iter().any(|alive| alive.0),
        );
        record.frames[kind as usize].push(nanos);
        record.recorded = record.recorded.saturating_add(nanos);
    }
    record.last = Some(now);
    record.played |= connected;
    let stopped = bench.stop.as_ref().is_some_and(|path| path.exists());
    let gone = record.played && !connected;
    if stopped || gone {
        record.done = true;
        match write(&record, &bench, params.hitch_ms) {
            Ok(()) => {
                info!(
                    frames = record.frames.iter().map(Vec::len).sum::<usize>(),
                    "Bench: written"
                );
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

/// One series' entries: `frame/<name>/{mean,p99,p999,max}` and
/// `hitches/<name>`. Frames over `hitch_nanos` are hitches.
fn series(bmf: &mut Map<String, Value>, name: &str, frames: &[u64], hitch_nanos: u64) {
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
                format!("frame/{name}/{stat}"),
                json!({ "latency": { "value": value } }),
            );
        }
    }
    let hitches = frames.iter().filter(|&&n| n > hitch_nanos).count();
    bmf.insert(
        format!("hitches/{name}"),
        json!({ "count": { "value": hitches } }),
    );
}

/// `all`, then each view that got frames.
fn bmf(frames: &[Vec<u64>; View::ALL.len()], hitch_nanos: u64) -> Value {
    let mut bmf = Map::new();
    series(&mut bmf, "all", &frames.concat(), hitch_nanos);
    for view in View::ALL {
        let own = &frames[view as usize];
        if !own.is_empty() {
            series(&mut bmf, view.name(), own, hitch_nanos);
        }
    }
    Value::Object(bmf)
}

fn write(record: &Record, bench: &Bench, hitch_ms: f64) -> Result<(), String> {
    let hitch_nanos = (hitch_ms * 1e6) as u64;
    let text = serde_json::to_string_pretty(&bmf(&record.frames, hitch_nanos))
        .map_err(|e| e.to_string())?;
    std::fs::write(&bench.out, text).map_err(|e| format!("{}: {e}", bench.out.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_priority() {
        use MatchPhase::*;
        let classify = View::classify;
        // The menu wins over everything; not live beats the match phase.
        assert_eq!(classify(true, true, Some(MatchOver), true), View::Menu);
        assert_eq!(
            classify(false, false, Some(Playing), true),
            View::Connecting
        );
        assert_eq!(
            classify(false, true, Some(MatchOver), true),
            View::MatchOver
        );
        assert_eq!(classify(false, true, Some(Starting), true), View::Between);
        assert_eq!(
            classify(false, true, Some(Intermission), false),
            View::Between
        );
        assert_eq!(classify(false, true, Some(Playing), true), View::Riding);
        assert_eq!(
            classify(false, true, Some(Playing), false),
            View::Spectating
        );
    }

    #[test]
    fn bmf_has_all_and_only_views_with_frames() {
        let mut frames: [Vec<u64>; View::ALL.len()] = Default::default();
        frames[View::Riding as usize] = vec![10_000_000, 30_000_000];
        let out = bmf(&frames, 25_000_000);
        assert_eq!(out["hitches/all"]["count"]["value"], 1);
        assert_eq!(out["hitches/riding"]["count"]["value"], 1);
        assert_eq!(out["frame/all/max"]["latency"]["value"], 30_000_000.0);
        assert!(out.get("frame/menu/max").is_none());
        assert!(out.get("hitches/menu").is_none());
    }
}
