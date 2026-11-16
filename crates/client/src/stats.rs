//! Client figures: frame and network statistics.
//!
//! Each figure is computed once per frame, by a system here, into a plain
//! resource ([`FrameStats`], [`NetStats`]). Readers never compute anything:
//! the performance overlay (`render/perf.rs`) shows them, and a telemetry
//! publisher can export the same resources, so the two cannot disagree.
//!
//! FPS and frame time come from Bevy's `FrameTimeDiagnosticsPlugin`; ping and
//! jitter from the Lightyear `Link`; loss from the `Transport`; rollbacks from
//! `PredictionMetrics`; turn verdicts from [`TurnAckState`].

use std::collections::VecDeque;
use std::time::Duration;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::platform::time::Instant;
use bevy::prelude::*;
use lightyear::prelude::{Client, Connected, Link, PredictionMetrics, Transport};

use crate::input::{TurnAckState, TurnTally};

/// Frames `FrameTimeDiagnosticsPlugin` keeps: the window of the frame p99
/// (about 5 s at 60 fps).
pub const FRAME_HISTORY: usize = 300;
/// A frame longer than this (ms) is a hitch.
pub const HITCH_MS: f64 = 50.0;
/// Percentile of the frame time shown as "frame p99".
const FRAME_PERCENTILE: f64 = 0.99;
/// Window (seconds) of the rollback rate and depth.
pub const ROLLBACK_WINDOW_SECS: f64 = 5.0;

/// Frame figures, from `FrameTimeDiagnosticsPlugin`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameStats {
    /// Smoothed frames per second; 0 until the first measurement.
    pub fps: f64,
    /// Smoothed frame time (ms).
    pub frame_ms: f64,
    /// 99th percentile frame time (ms) over the last [`FRAME_HISTORY`] frames.
    pub frame_p99_ms: f64,
    /// Frames longer than [`HITCH_MS`] since launch.
    pub hitches: u64,
}

/// Network figures of the current connection (zero while offline, except
/// the rollback counters, which run since launch).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct NetStats {
    /// A connected link exists; the link figures below are meaningful.
    pub connected: bool,
    /// Round-trip time estimated by Lightyear (pings and packet acks).
    pub rtt: Duration,
    /// Variation of the round-trip time.
    pub jitter: Duration,
    /// Fraction (0..=1) of the packets this client sent that were never
    /// acked, over the transport's rolling window (5 s).
    pub loss: f32,
    /// Rollbacks since launch.
    pub rollbacks: u32,
    /// Rollbacks per second over [`ROLLBACK_WINDOW_SECS`].
    pub rollbacks_per_sec: f32,
    /// Mean ticks re-simulated per rollback over [`ROLLBACK_WINDOW_SECS`];
    /// `None` without a rollback in the window.
    pub rollback_depth: Option<f32>,
    /// Turn verdicts by outcome on this connection (a sample, see
    /// [`TurnTally`]; reset with the session).
    pub turns: TurnTally,
}

/// Register the frame-time diagnostic and the systems that fill the figures.
pub fn add_stats(app: &mut App) {
    if !app.is_plugin_added::<FrameTimeDiagnosticsPlugin>() {
        app.add_plugins(FrameTimeDiagnosticsPlugin::new(FRAME_HISTORY));
    }
    app.init_resource::<FrameStats>();
    app.init_resource::<NetStats>();
    // PostUpdate: after this frame's measurement (Update) is in the store.
    app.add_systems(PostUpdate, (update_frame_stats, update_net_stats));
}

/// Nearest-rank percentile (`q` in 0..=1) of `values`; `None` when empty.
/// `scratch` is reused between calls to avoid allocating every frame.
pub fn percentile(
    values: impl Iterator<Item = f64>,
    q: f64,
    scratch: &mut Vec<f64>,
) -> Option<f64> {
    scratch.clear();
    scratch.extend(values);
    if scratch.is_empty() {
        return None;
    }
    scratch.sort_unstable_by(f64::total_cmp);
    let rank = (q * scratch.len() as f64).ceil() as usize;
    Some(scratch[rank.clamp(1, scratch.len()) - 1])
}

/// Hitches among the measurements `(time, frame ms)` newer than `last_seen`,
/// which then moves to the newest one, so a frame is counted once however
/// often the history is scanned.
pub fn count_new_hitches(
    measurements: impl Iterator<Item = (Instant, f64)>,
    last_seen: &mut Option<Instant>,
) -> u64 {
    let mut hitches = 0;
    for (time, ms) in measurements {
        if last_seen.is_some_and(|seen| time <= seen) {
            continue;
        }
        if ms > HITCH_MS {
            hitches += 1;
        }
        *last_seen = Some(time);
    }
    hitches
}

fn update_frame_stats(
    store: Res<DiagnosticsStore>,
    mut stats: ResMut<FrameStats>,
    mut last_seen: Local<Option<Instant>>,
    mut scratch: Local<Vec<f64>>,
) {
    if let Some(fps) = store
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|fps| fps.smoothed())
    {
        stats.fps = fps;
    }
    let Some(frame) = store.get(&FrameTimeDiagnosticsPlugin::FRAME_TIME) else {
        return;
    };
    if let Some(ms) = frame.smoothed() {
        stats.frame_ms = ms;
    }
    if let Some(p99) = percentile(frame.values().copied(), FRAME_PERCENTILE, &mut scratch) {
        stats.frame_p99_ms = p99;
    }
    stats.hitches += count_new_hitches(
        frame.measurements().map(|m| (m.time, m.value)),
        &mut last_seen,
    );
}

/// Cumulative rollback counters sampled over time, for windowed figures.
#[derive(Debug, Default)]
pub struct RollbackWindow {
    /// `(seconds, rollbacks, rollback ticks)`, oldest first.
    samples: VecDeque<(f64, u32, u32)>,
}

impl RollbackWindow {
    /// Add the counters at `now` and return (rollbacks per second, mean
    /// depth) over the last [`ROLLBACK_WINDOW_SECS`]. Counters that went
    /// backwards (a reset) count as no rollback.
    pub fn sample(&mut self, now: f64, rollbacks: u32, ticks: u32) -> (f32, Option<f32>) {
        self.samples.push_back((now, rollbacks, ticks));
        // Keep the newest sample at or before the window start as baseline.
        while self
            .samples
            .get(1)
            .is_some_and(|&(time, _, _)| time <= now - ROLLBACK_WINDOW_SECS)
        {
            self.samples.pop_front();
        }
        let (since, base_rollbacks, base_ticks) = self
            .samples
            .front()
            .copied()
            .unwrap_or((now, rollbacks, ticks));
        let span = now - since;
        let count = rollbacks.saturating_sub(base_rollbacks);
        let resimulated = ticks.saturating_sub(base_ticks);
        let rate = if span > 0.0 {
            (f64::from(count) / span) as f32
        } else {
            0.0
        };
        let depth = (count > 0).then(|| resimulated as f32 / count as f32);
        (rate, depth)
    }
}

fn update_net_stats(
    time: Res<Time<Real>>,
    links: Query<(&Link, Option<&Transport>), (With<Client>, With<Connected>)>,
    prediction: Option<Res<PredictionMetrics>>,
    acks: Res<TurnAckState>,
    mut stats: ResMut<NetStats>,
    mut window: Local<RollbackWindow>,
) {
    let link = links.iter().next();
    stats.connected = link.is_some();
    stats.rtt = link.map_or(Duration::ZERO, |(link, _)| link.stats.rtt);
    stats.jitter = link.map_or(Duration::ZERO, |(link, _)| link.stats.jitter);
    stats.loss = link
        .and_then(|(_, transport)| transport)
        .map_or(0.0, Transport::packet_loss);
    let (rollbacks, ticks) = prediction.map_or((0, 0), |m| (m.rollbacks, m.rollback_ticks));
    stats.rollbacks = rollbacks;
    (stats.rollbacks_per_sec, stats.rollback_depth) =
        window.sample(time.elapsed_secs_f64(), rollbacks, ticks);
    stats.turns = acks.tally;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_is_nearest_rank() {
        let mut scratch = Vec::new();
        assert_eq!(percentile(std::iter::empty(), 0.99, &mut scratch), None);
        assert_eq!(percentile([7.0].into_iter(), 0.99, &mut scratch), Some(7.0));
        // 1..=100 shuffled: p99 is 99, p50 is 50, p100 the max.
        let values = (1..=100).map(|v| f64::from((v * 37) % 100 + 1));
        assert_eq!(percentile(values.clone(), 0.99, &mut scratch), Some(99.0));
        assert_eq!(percentile(values.clone(), 0.5, &mut scratch), Some(50.0));
        assert_eq!(percentile(values, 1.0, &mut scratch), Some(100.0));
        // One slow frame in 300 does not set the p99; four do.
        let mut frames = vec![16.0; 300];
        frames[10] = 80.0;
        assert_eq!(
            percentile(frames.iter().copied(), 0.99, &mut scratch),
            Some(16.0)
        );
        frames[20..23].fill(80.0);
        assert_eq!(
            percentile(frames.iter().copied(), 0.99, &mut scratch),
            Some(80.0)
        );
    }

    #[test]
    fn a_hitch_is_counted_once_however_often_the_history_is_scanned() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut seen = None;
        let mut history = vec![(at(16), 16.0), (at(32), 51.0), (at(48), HITCH_MS)];
        assert_eq!(count_new_hitches(history.iter().copied(), &mut seen), 1);
        // Same history again (no new frame): nothing new.
        assert_eq!(count_new_hitches(history.iter().copied(), &mut seen), 0);
        // Two new frames, one slow; the oldest one left the history.
        history.remove(0);
        history.push((at(148), 100.0));
        history.push((at(164), 16.0));
        assert_eq!(count_new_hitches(history.iter().copied(), &mut seen), 1);
        assert_eq!(seen, Some(at(164)));
    }

    #[test]
    fn rollback_rate_and_depth_cover_the_window_only() {
        let mut window = RollbackWindow::default();
        assert_eq!(window.sample(0.0, 0, 0), (0.0, None));
        // 10 rollbacks of 4 ticks over 2 s.
        let (rate, depth) = window.sample(2.0, 10, 40);
        assert_eq!(rate, 5.0);
        assert_eq!(depth, Some(4.0));
        // Quiet for longer than the window: the old ones age out.
        window.sample(5.0, 10, 40);
        let (rate, depth) = window.sample(2.0 + ROLLBACK_WINDOW_SECS + 1.0, 10, 40);
        assert_eq!((rate, depth), (0.0, None));
        // A counter reset never shows as a burst.
        let (rate, depth) = window.sample(10.0, 0, 0);
        assert_eq!((rate, depth), (0.0, None));
    }

    #[test]
    fn net_figures_follow_the_connection_and_turn_tally() {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<NetStats>();
        world.init_resource::<TurnAckState>();
        world.insert_resource(PredictionMetrics {
            rollbacks: 3,
            rollback_ticks: 12,
        });
        world.resource_mut::<TurnAckState>().tally.applied_late = 2;
        let mut schedule = Schedule::default();
        schedule.add_systems(update_net_stats);
        schedule.run(&mut world);
        let stats = *world.resource::<NetStats>();
        assert!(!stats.connected);
        assert_eq!(stats.rtt, Duration::ZERO);
        assert_eq!(stats.rollbacks, 3);
        assert_eq!(stats.turns.late(), 2);

        let mut link = Link::default();
        link.stats.rtt = Duration::from_millis(42);
        link.stats.jitter = Duration::from_millis(3);
        world.spawn((
            Client::default(),
            lightyear::prelude::RemoteId(lightyear::prelude::PeerId::Server),
            Connected,
            link,
        ));
        schedule.run(&mut world);
        let stats = *world.resource::<NetStats>();
        assert!(stats.connected);
        assert_eq!(stats.rtt, Duration::from_millis(42));
        assert_eq!(stats.jitter, Duration::from_millis(3));
        assert_eq!(stats.loss, 0.0, "no transport yet");
    }
}
