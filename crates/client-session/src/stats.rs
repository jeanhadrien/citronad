//! Client figures: frame and network statistics.
//!
//! Each figure is computed once per frame, by a system here, into a plain
//! resource ([`FrameStats`], [`NetStats`]). Readers never compute anything:
//! the performance overlay (`render/perf.rs`) shows them, and a telemetry
//! publisher can export the same resources, so the two cannot disagree.
//!
//! FPS and frame time come from Bevy's `FrameTimeDiagnosticsPlugin`; ping and
//! jitter from the Lightyear `Link`; loss from the `Transport`; rollbacks from
//! `PredictionMetrics`; turn verdicts from [`TurnAckState`]. [`GraphHistory`]
//! keeps the last few seconds of frame time and ping for the overlay's graph.
//!
//! The server's own figures ([`RemoteServerStats`]) arrive as `ServerFigures`
//! messages while this client is subscribed, which it is exactly while the
//! overlay is at [`OverlayLevel::Full`] on a live session
//! ([`sync_figures_subscription`]).

use std::collections::VecDeque;
use std::time::Duration;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::platform::time::Instant;
use bevy::prelude::*;
use lightyear::prelude::{
    Client, ConfirmedHistory, Connected, Interpolated, InterpolationTimeline, Link,
    LocalTimelineShift, LocalTimelineSync, MessageReceiver, MessageSender, NetworkTimeline,
    PredictionMetrics, Transport,
};
use shared::protocol::{FiguresSubscription, ServerFigures, SessionChannel};

use crate::input::{TurnAckState, TurnTally};
use client_core::play::SessionSnapshot;
use client_core::settings::OverlayLevel;

/// Frames `FrameTimeDiagnosticsPlugin` keeps: the window of the frame p99
/// (about 5 s at 60 fps).
pub const FRAME_HISTORY: usize = 300;
/// A frame longer than this (ms) is a hitch: 1.5 frames at 60 Hz, so a missed
/// vblank counts and vsync jitter does not.
pub const HITCH_MS: f64 = 25.0;
/// Percentile of the frame time shown as "frame p99".
pub(crate) const FRAME_PERCENTILE: f64 = 0.99;
/// Window (seconds) of the rollback rate and depth.
pub const ROLLBACK_WINDOW_SECS: f64 = 5.0;
/// Samples kept for the server's outbound bandwidth history (~30 s at 1 Hz).
pub const SERVER_HISTORY_SAMPLES: usize = 30;

/// Measurement thresholds for `FrameStats` and `NetStats`, as a resource so
/// the workbench can edit them without `stats` depending on `render/perf`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct StatsParams {
    #[reflect(@10.0..=500.0)]
    pub hitch_ms: f64,
    #[reflect(@0.5..=1.0)]
    pub frame_percentile: f64,
    #[reflect(@0.5..=30.0)]
    pub rollback_window_secs: f64,
}

impl Default for StatsParams {
    fn default() -> Self {
        Self {
            hitch_ms: HITCH_MS,
            frame_percentile: FRAME_PERCENTILE,
            rollback_window_secs: ROLLBACK_WINDOW_SECS,
        }
    }
}

/// Frame figures, from `FrameTimeDiagnosticsPlugin`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameStats {
    /// Smoothed frames per second; 0 until the first measurement.
    pub fps: f64,
    /// Smoothed frame time (ms).
    pub frame_ms: f64,
    /// The newest frame's time (ms), unsmoothed: what the telemetry
    /// histogram records once per frame.
    pub last_frame_ms: f64,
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
    /// Input delay in force (ticks): Lightyear's pick from the ping and
    /// `SessionParams`.
    pub input_delay: u16,
    /// Worst-case (minimum) ticks the newest confirmed pose of any active
    /// interpolated opponent is ahead of the interpolation timeline; `None`
    /// when offline, unsynced, frozen, or without confirmed opponent poses.
    pub snapshot_lead_ticks: Option<f32>,
    /// Percentage (`0.0..=100.0`) of frames over [`ROLLBACK_WINDOW_SECS`]
    /// where an active interpolated opponent had `snapshot_lead_ticks <= 0.0`.
    pub interp_starvation_pct: f32,
    /// Timeline resyncs on this connection.
    pub resyncs: u32,
    /// Timeline resyncs per second over [`ROLLBACK_WINDOW_SECS`].
    pub resyncs_per_sec: f32,
    /// Tick delta of the most recent timeline resync on this connection.
    pub last_resync_delta: Option<i32>,
    /// Own rider's `Trail.0.len()` (0 when dead or no local rider).
    pub local_trail_corners: u32,
    /// Turn verdicts by outcome on this connection (a sample, see
    /// [`TurnTally`]; reset with the session).
    pub turns: TurnTally,
    /// Turn verdicts by outcome since launch: every session's tally summed.
    pub turns_since_launch: TurnTally,
}

/// Tracks `InputTimelineConfig` resync events for the active client link.
#[derive(Resource, Debug, Default)]
pub struct ResyncState {
    link: Option<Entity>,
    total: u32,
    last_delta: Option<i32>,
    timestamps: VecDeque<f64>,
}

impl ResyncState {
    pub fn record(&mut self, link: Entity, now: f64, delta: i32) {
        if self.link.is_some_and(|prev| prev != link) {
            self.total = 0;
            self.last_delta = None;
            self.timestamps.clear();
        }
        self.link = Some(link);
        self.total = self.total.saturating_add(1);
        self.last_delta = Some(delta);
        self.timestamps.push_back(now);
    }

    pub fn sync_link(&mut self, live_link: Option<Entity>) {
        match live_link {
            None => *self = Self::default(),
            Some(live) if self.link.is_some_and(|prev| prev != live) => {
                *self = Self::default();
                self.link = Some(live);
            }
            Some(_) => {}
        }
    }

    pub fn rate(&mut self, now: f64, window_secs: f64) -> f32 {
        while self
            .timestamps
            .front()
            .is_some_and(|&t| t < now - window_secs)
        {
            self.timestamps.pop_front();
        }
        if window_secs > 0.0 {
            (self.timestamps.len() as f64 / window_secs) as f32
        } else {
            0.0
        }
    }
}

/// Observer that records each local timeline resync into [`ResyncState`],
/// ignoring the initial connect sync before [`LocalTimelineSync::is_synced`] is true.
pub fn record_timeline_resync(
    event: On<LocalTimelineShift>,
    local_sync: Option<Res<LocalTimelineSync>>,
    clients: Query<Entity, (With<Client>, With<Connected>)>,
    time: Res<Time<Real>>,
    mut resyncs: ResMut<ResyncState>,
) {
    if !local_sync.is_some_and(|sync| sync.is_synced()) {
        return;
    }
    let Some(link) = clients.iter().next() else {
        return;
    };
    resyncs.record(link, time.elapsed_secs_f64(), event.delta);
}

/// Samples kept per graph series: one per frame, so a few seconds.
pub const GRAPH_SAMPLES: usize = 240;

/// The last [`GRAPH_SAMPLES`] frame times and pings (ms), oldest first,
/// plus the last [`SERVER_HISTORY_SAMPLES`] server outbound byte rates.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct GraphHistory {
    pub frame_ms: VecDeque<f32>,
    /// Only while connected; cleared offline.
    pub ping_ms: VecDeque<f32>,
    /// Server `bytes_out_per_sec` samples; cleared offline.
    pub bytes_out_history: VecDeque<f32>,
}

/// Min, median, p95 and max of a history series, plus a peak-downsampled copy
/// for a sparkline (the diagnostic bundle).
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesSummary {
    pub min: f32,
    pub p50: f32,
    pub p95: f32,
    pub max: f32,
    pub samples: Vec<f32>,
}

impl SeriesSummary {
    /// Points in the downsampled `samples`.
    pub const SPARKLINE_POINTS: usize = 20;

    /// `None` for an empty series.
    fn of<'a>(values: impl Iterator<Item = &'a f32>) -> Option<Self> {
        let raw: Vec<f32> = values.copied().collect();
        if raw.is_empty() {
            return None;
        }
        let mut sorted = raw.clone();
        sorted.sort_by(f32::total_cmp);
        let pick = |q: f32| {
            let rank = (q * sorted.len() as f32).ceil() as usize;
            sorted[rank.clamp(1, sorted.len()) - 1]
        };
        let n = raw.len();
        let bucket_count = n.min(Self::SPARKLINE_POINTS);
        let samples = (0..bucket_count)
            .map(|i| {
                let start = i * n / bucket_count;
                let end = ((i + 1) * n / bucket_count).max(start + 1);
                raw[start..end]
                    .iter()
                    .copied()
                    .fold(f32::NEG_INFINITY, f32::max)
            })
            .collect();
        Some(Self {
            min: sorted[0],
            p50: pick(0.5),
            p95: pick(0.95),
            max: sorted[sorted.len() - 1],
            samples,
        })
    }
}

impl GraphHistory {
    /// The frame times (ms) summarized.
    pub fn frame_summary(&self) -> Option<SeriesSummary> {
        SeriesSummary::of(self.frame_ms.iter())
    }

    /// The pings (ms) summarized.
    pub fn ping_summary(&self) -> Option<SeriesSummary> {
        SeriesSummary::of(self.ping_ms.iter())
    }

    /// The server's outbound rate summarized, in kB/s.
    pub fn server_out_kbs_summary(&self) -> Option<SeriesSummary> {
        let kbs: Vec<f32> = self.bytes_out_history.iter().map(|&b| b / 1000.0).collect();
        SeriesSummary::of(kbs.iter())
    }

    fn push_capped(series: &mut VecDeque<f32>, value: f32, cap: usize) {
        if series.len() == cap {
            series.pop_front();
        }
        series.push_back(value);
    }

    fn push(series: &mut VecDeque<f32>, value: f32) {
        Self::push_capped(series, value, GRAPH_SAMPLES);
    }
}

/// The server's figures as last received (see [`sync_figures_subscription`]).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct RemoteServerStats {
    /// The newest figures of the current subscription; `None` before the
    /// first one arrives, and whenever this client is not subscribed.
    pub latest: Option<ServerFigures>,
    /// When `latest` arrived (seconds of real time).
    pub received_at: f64,
    /// `ServerFigures` messages that arrived since launch, shown or not (one
    /// still in flight after an unsubscribe is counted, then dropped).
    pub arrivals: u32,
}

/// The link this client last subscribed on, if the subscription still holds.
#[derive(Resource, Debug, Default)]
pub struct FiguresSync {
    link: Option<Entity>,
}

/// What [`sync_figures_subscription`] does this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionStep {
    Nothing,
    Subscribe(Entity),
    Unsubscribe(Entity),
    /// The subscribed link is gone: nothing to tell, just forget it.
    Forget,
}

/// Subscribed on `subscribed`; the session's live link is `link`; the
/// overlay wants figures if `want`. A new link (a reconnect) subscribes
/// again; a dead one is forgotten, since the server drops it anyway.
pub fn subscription_step(
    subscribed: Option<Entity>,
    link: Option<Entity>,
    want: bool,
) -> SubscriptionStep {
    match (subscribed, link) {
        (Some(old), Some(live)) if old == live => {
            if want {
                SubscriptionStep::Nothing
            } else {
                SubscriptionStep::Unsubscribe(live)
            }
        }
        (_, Some(live)) if want => SubscriptionStep::Subscribe(live),
        (Some(_), _) => SubscriptionStep::Forget,
        (None, _) => SubscriptionStep::Nothing,
    }
}

/// Register the frame-time diagnostic and the systems that fill the figures.
pub fn add_stats(app: &mut App) {
    if !app.is_plugin_added::<FrameTimeDiagnosticsPlugin>() {
        app.add_plugins(FrameTimeDiagnosticsPlugin::new(FRAME_HISTORY));
    }
    app.init_resource::<StatsParams>();
    app.init_resource::<FrameStats>();
    app.init_resource::<NetStats>();
    app.init_resource::<ResyncState>();
    app.init_resource::<GraphHistory>();
    app.add_observer(record_timeline_resync);
    // PostUpdate: after this frame's measurement (Update) is in the store.
    app.add_systems(
        PostUpdate,
        ((update_frame_stats, update_net_stats), update_graph_history).chain(),
    );
}

/// The server-figures subscription and its receiver. Part of the connection
/// lifecycle (`connection::add_lifecycle_systems`), which orders
/// [`sync_figures_subscription`] right after the hello and the look; the real
/// client and the nettest client both get it.
pub fn add_server_figures(app: &mut App) {
    // Keeps a value inserted earlier (the saved preference).
    app.init_resource::<OverlayLevel>();
    app.init_resource::<RemoteServerStats>();
    app.init_resource::<FiguresSync>();
    app.add_systems(
        PreUpdate,
        receive_server_figures.after(lightyear::prelude::MessageSystems::Receive),
    );
}

/// Subscribe while the overlay is at `Full` on a live session, unsubscribe
/// when it leaves `Full`. Sent on the hello's ordered channel, so it never
/// overtakes the hello. Leaving `Full` or changing link drops the figures
/// shown, so a stale value never outlives its subscription.
pub fn sync_figures_subscription(
    session: Res<SessionSnapshot>,
    level: Res<OverlayLevel>,
    mut sync: ResMut<FiguresSync>,
    mut remote: ResMut<RemoteServerStats>,
    mut senders: Query<&mut MessageSender<FiguresSubscription>, With<Client>>,
) {
    let step = subscription_step(
        sync.link,
        session.hello_link(),
        *level == OverlayLevel::Full,
    );
    let (link, on) = match step {
        SubscriptionStep::Nothing => return,
        SubscriptionStep::Forget => {
            sync.link = None;
            remote.latest = None;
            return;
        }
        SubscriptionStep::Subscribe(link) => (link, true),
        SubscriptionStep::Unsubscribe(link) => (link, false),
    };
    let Ok(mut sender) = senders.get_mut(link) else {
        return;
    };
    sender.send::<SessionChannel>(FiguresSubscription { on });
    sync.link = on.then_some(link);
    remote.latest = None;
}

/// Keep the newest `ServerFigures` of the current subscription.
fn receive_server_figures(
    time: Res<Time<Real>>,
    sync: Res<FiguresSync>,
    mut links: Query<(Entity, &mut MessageReceiver<ServerFigures>), With<Client>>,
    mut remote: ResMut<RemoteServerStats>,
) {
    for (link, mut receiver) in &mut links {
        for figures in receiver.receive() {
            remote.arrivals = remote.arrivals.saturating_add(1);
            if sync.link == Some(link) {
                remote.latest = Some(figures);
                remote.received_at = time.elapsed_secs_f64();
            }
        }
    }
}

fn update_graph_history(
    store: Res<DiagnosticsStore>,
    net: Res<NetStats>,
    remote: Option<Res<RemoteServerStats>>,
    mut last_arrivals: Local<u32>,
    mut history: ResMut<GraphHistory>,
) {
    if let Some(ms) = store
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|frame| frame.value())
    {
        GraphHistory::push(&mut history.frame_ms, ms as f32);
    }
    if net.connected {
        GraphHistory::push(&mut history.ping_ms, net.rtt.as_secs_f32() * 1000.0);
        if let Some(remote) = remote.as_deref() {
            if remote.latest.is_none() {
                if !history.bytes_out_history.is_empty() {
                    history.bytes_out_history.clear();
                }
            } else if remote.arrivals != *last_arrivals {
                *last_arrivals = remote.arrivals;
                if let Some(figures) = remote.latest {
                    GraphHistory::push_capped(
                        &mut history.bytes_out_history,
                        figures.bytes_out_per_sec as f32,
                        SERVER_HISTORY_SAMPLES,
                    );
                }
            }
        }
    } else {
        if !history.ping_ms.is_empty() {
            history.ping_ms.clear();
        }
        if !history.bytes_out_history.is_empty() {
            history.bytes_out_history.clear();
        }
    }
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
    hitch_ms: f64,
) -> u64 {
    let mut hitches = 0;
    for (time, ms) in measurements {
        if last_seen.is_some_and(|seen| time <= seen) {
            continue;
        }
        if ms > hitch_ms {
            hitches += 1;
        }
        *last_seen = Some(time);
    }
    hitches
}

fn update_frame_stats(
    store: Res<DiagnosticsStore>,
    params: Res<StatsParams>,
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
    if let Some(ms) = frame.value() {
        stats.last_frame_ms = ms;
    }
    if let Some(p99) = percentile(
        frame.values().copied(),
        params.frame_percentile,
        &mut scratch,
    ) {
        stats.frame_p99_ms = p99;
    }
    stats.hitches += count_new_hitches(
        frame.measurements().map(|m| (m.time, m.value)),
        &mut last_seen,
        params.hitch_ms,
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
    pub fn sample(
        &mut self,
        now: f64,
        rollbacks: u32,
        ticks: u32,
        window_secs: f64,
    ) -> (f32, Option<f32>) {
        self.samples.push_back((now, rollbacks, ticks));
        // Keep the newest sample at or before the window start as baseline.
        while self
            .samples
            .get(1)
            .is_some_and(|&(time, _, _)| time <= now - window_secs)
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

/// Rolling frame samples of whether any active interpolated opponent starved
/// (`snapshot_lead <= 0.0`), reset when the active connection changes or ends.
#[derive(Debug, Default)]
pub struct StarvationWindow {
    link: Option<Entity>,
    /// `(seconds, starved)`, oldest first.
    samples: VecDeque<(f64, bool)>,
    starved: usize,
}

impl StarvationWindow {
    pub fn sync_link(&mut self, live_link: Option<Entity>) {
        match live_link {
            None => *self = Self::default(),
            Some(live) if self.link.is_some_and(|prev| prev != live) => {
                *self = Self::default();
                self.link = Some(live);
            }
            Some(live) => {
                self.link = Some(live);
            }
        }
    }

    /// Evict samples older than `window_secs`, record this frame's `lead` when
    /// present, and return the starvation percentage (`0.0..=100.0`).
    pub fn sample(&mut self, now: f64, lead: Option<f32>, window_secs: f64) -> f32 {
        let cutoff = now - window_secs.max(0.0);
        while self.samples.front().is_some_and(|&(t, _)| t < cutoff) {
            if let Some((_, true)) = self.samples.pop_front() {
                self.starved = self.starved.saturating_sub(1);
            }
        }
        if let Some(lead) = lead {
            let starved = lead <= 0.0;
            self.samples.push_back((now, starved));
            if starved {
                self.starved += 1;
            }
        }
        if self.samples.is_empty() {
            0.0
        } else {
            (self.starved as f32 / self.samples.len() as f32) * 100.0
        }
    }
}

/// Minimum snapshot lead (in ticks) across active interpolated opponents.
fn worst_snapshot_lead<'a>(
    timeline: &InterpolationTimeline,
    opponents: impl Iterator<Item = (&'a ConfirmedHistory<shared::Pose>, Option<&'a shared::Life>)>,
) -> Option<f32> {
    let tick = timeline.tick();
    let overstep = timeline.overstep().to_f32();
    opponents
        .filter(|(_, life)| life.is_none_or(|life| life.alive))
        .filter_map(|(history, _)| {
            let newest = history.get_nth_tick(history.len().checked_sub(1)?)?;
            Some((newest - tick) as f32 - overstep)
        })
        .reduce(f32::min)
}

/// Add to `launch` what `current` (a session tally) gained since `last`.
/// A tally smaller than `last` is a new session, which started from zero.
pub fn accumulate_turns(launch: &mut TurnTally, last: TurnTally, current: TurnTally) {
    let gained = |now: u64, before: u64| if now >= before { now - before } else { now };
    launch.on_time += gained(current.on_time, last.on_time);
    launch.applied_late += gained(current.applied_late, last.applied_late);
    launch.rejected_late += gained(current.rejected_late, last.rejected_late);
    launch.rejected_other += gained(current.rejected_other, last.rejected_other);
}

fn update_net_stats(
    time: Res<Time<Real>>,
    links: Query<(Entity, &Link, Option<&Transport>), (With<Client>, With<Connected>)>,
    local_trail: Query<&shared::Trail, With<client_core::play::LocalRider>>,
    opponents: Query<
        (&ConfirmedHistory<shared::Pose>, Option<&shared::Life>),
        (With<shared::Rider>, With<Interpolated>),
    >,
    status: Query<&shared::WorldStatus>,
    prediction: Option<Res<PredictionMetrics>>,
    acks: Res<TurnAckState>,
    params: Res<StatsParams>,
    local_sync: Option<Res<LocalTimelineSync>>,
    interp: Option<Res<InterpolationTimeline>>,
    mut resyncs: Option<ResMut<ResyncState>>,
    mut stats: ResMut<NetStats>,
    mut window: Local<RollbackWindow>,
    mut starvation: Local<StarvationWindow>,
) {
    let now = time.elapsed_secs_f64();
    let link = links.iter().next();
    let live_entity = link.map(|(e, _, _)| e);
    stats.connected = link.is_some();
    stats.rtt = link.map_or(Duration::ZERO, |(_, link, _)| link.stats.rtt);
    stats.jitter = link.map_or(Duration::ZERO, |(_, link, _)| link.stats.jitter);
    stats.loss = link
        .and_then(|(_, _, transport)| transport)
        .map_or(0.0, Transport::packet_loss);
    stats.input_delay = local_sync.map_or(0, |sync| sync.input_delay());
    let lead = live_entity.and_then(|_| {
        let timeline = interp.as_deref().filter(|t| t.is_synced())?;
        if status
            .iter()
            .next()
            .is_some_and(|s| s.frozen(timeline.tick().0))
        {
            return None;
        }
        worst_snapshot_lead(timeline, opponents.iter())
    });
    starvation.sync_link(live_entity);
    stats.snapshot_lead_ticks = lead;
    stats.interp_starvation_pct = starvation.sample(now, lead, params.rollback_window_secs);
    let (rollbacks, ticks) = prediction.map_or((0, 0), |m| (m.rollbacks, m.rollback_ticks));
    stats.rollbacks = rollbacks;
    (stats.rollbacks_per_sec, stats.rollback_depth) =
        window.sample(now, rollbacks, ticks, params.rollback_window_secs);
    if let Some(resyncs) = resyncs.as_deref_mut() {
        resyncs.sync_link(live_entity);
        stats.resyncs = resyncs.total;
        stats.resyncs_per_sec = resyncs.rate(now, params.rollback_window_secs);
        stats.last_resync_delta = resyncs.last_delta;
    } else {
        stats.resyncs = 0;
        stats.resyncs_per_sec = 0.0;
        stats.last_resync_delta = None;
    }
    stats.local_trail_corners = local_trail
        .iter()
        .next()
        .map_or(0, |trail| trail.0.len() as u32);
    let last = stats.turns;
    accumulate_turns(&mut stats.turns_since_launch, last, acks.tally);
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
        let hitch = |history: &[(Instant, f64)], seen: &mut Option<Instant>| {
            count_new_hitches(history.iter().copied(), seen, HITCH_MS)
        };
        let mut history = vec![(at(16), 16.0), (at(32), 51.0), (at(48), HITCH_MS)];
        assert_eq!(hitch(&history, &mut seen), 1);
        // Same history again (no new frame): nothing new.
        assert_eq!(hitch(&history, &mut seen), 0);
        // Two new frames, one slow; the oldest one left the history.
        history.remove(0);
        history.push((at(148), 100.0));
        history.push((at(164), 16.0));
        assert_eq!(hitch(&history, &mut seen), 1);
        assert_eq!(seen, Some(at(164)));
    }

    #[test]
    fn launch_turn_totals_survive_a_session_reset() {
        let tally = |on_time, applied_late| TurnTally {
            on_time,
            applied_late,
            ..TurnTally::default()
        };
        let mut launch = TurnTally::default();
        accumulate_turns(&mut launch, tally(0, 0), tally(5, 1));
        accumulate_turns(&mut launch, tally(5, 1), tally(5, 1));
        assert_eq!(launch, tally(5, 1));
        // New session: its tally restarted from zero.
        accumulate_turns(&mut launch, tally(5, 1), tally(2, 0));
        accumulate_turns(&mut launch, tally(2, 0), tally(3, 2));
        assert_eq!(launch, tally(8, 3));
    }

    #[test]
    fn rollback_rate_and_depth_cover_the_window_only() {
        let mut window = RollbackWindow::default();
        let w = ROLLBACK_WINDOW_SECS;
        assert_eq!(window.sample(0.0, 0, 0, w), (0.0, None));
        // 10 rollbacks of 4 ticks over 2 s.
        let (rate, depth) = window.sample(2.0, 10, 40, w);
        assert_eq!(rate, 5.0);
        assert_eq!(depth, Some(4.0));
        // Quiet for longer than the window: the old ones age out.
        window.sample(5.0, 10, 40, w);
        let (rate, depth) = window.sample(2.0 + ROLLBACK_WINDOW_SECS + 1.0, 10, 40, w);
        assert_eq!((rate, depth), (0.0, None));
        // A counter reset never shows as a burst.
        let (rate, depth) = window.sample(10.0, 0, 0, w);
        assert_eq!((rate, depth), (0.0, None));
    }

    fn entity(n: u32) -> Entity {
        Entity::from_raw_u32(n).unwrap()
    }

    #[test]
    fn the_subscription_follows_the_level_and_the_link() {
        use SubscriptionStep::*;
        let (a, b) = (entity(1), entity(2));
        // Offline: nothing to do, whatever the level.
        assert_eq!(subscription_step(None, None, true), Nothing);
        assert_eq!(subscription_step(None, None, false), Nothing);
        // Full on a live link (on connect, or on reaching Full): subscribe.
        assert_eq!(subscription_step(None, Some(a), true), Subscribe(a));
        assert_eq!(subscription_step(Some(a), Some(a), true), Nothing);
        // Not Full and not subscribed: nothing is ever sent.
        assert_eq!(subscription_step(None, Some(a), false), Nothing);
        // Leaving Full: unsubscribe on the same link.
        assert_eq!(subscription_step(Some(a), Some(a), false), Unsubscribe(a));
        // The link went away, or was replaced while not at Full: forget.
        assert_eq!(subscription_step(Some(a), None, true), Forget);
        assert_eq!(subscription_step(Some(a), Some(b), false), Forget);
        // A reconnect at Full subscribes on the new link.
        assert_eq!(subscription_step(Some(a), Some(b), true), Subscribe(b));
    }

    #[test]
    fn graph_history_keeps_the_newest_samples() {
        let mut history = GraphHistory::default();
        for value in 0..GRAPH_SAMPLES + 10 {
            GraphHistory::push(&mut history.frame_ms, value as f32);
        }
        assert_eq!(history.frame_ms.len(), GRAPH_SAMPLES);
        assert_eq!(history.frame_ms.front(), Some(&10.0));
        assert_eq!(history.frame_ms.back(), Some(&(GRAPH_SAMPLES as f32 + 9.0)));
    }

    #[test]
    fn ping_history_is_cleared_offline() {
        let mut world = World::new();
        world.init_resource::<DiagnosticsStore>();
        world.init_resource::<GraphHistory>();
        world.insert_resource(NetStats {
            connected: true,
            rtt: Duration::from_millis(30),
            ..Default::default()
        });
        let mut schedule = Schedule::default();
        schedule.add_systems(update_graph_history);
        schedule.run(&mut world);
        schedule.run(&mut world);
        assert_eq!(
            world.resource::<GraphHistory>().ping_ms,
            VecDeque::from([30.0, 30.0])
        );
        world.resource_mut::<NetStats>().connected = false;
        schedule.run(&mut world);
        assert!(world.resource::<GraphHistory>().ping_ms.is_empty());
    }

    #[test]
    fn net_figures_follow_the_connection_and_turn_tally() {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<NetStats>();
        world.init_resource::<TurnAckState>();
        world.init_resource::<StatsParams>();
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
            Client,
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

    #[test]
    fn sync_event_increments_resyncs_and_resets_on_new_link() {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<ResyncState>();
        world.init_resource::<LocalTimelineSync>();
        world.add_observer(record_timeline_resync);

        let _a = world
            .spawn((
                Client,
                lightyear::prelude::RemoteId(lightyear::prelude::PeerId::Server),
                Connected,
            ))
            .id();
        let b = world.spawn_empty().id();
        // Initial connect sync (before LocalTimelineSync::is_synced) is ignored.
        world.trigger(LocalTimelineShift { delta: 100 });
        assert_eq!(world.resource::<ResyncState>().total, 0);

        world.resource_mut::<LocalTimelineSync>().set_synced(true);
        world.trigger(LocalTimelineShift { delta: 3 });
        world.trigger(LocalTimelineShift { delta: -2 });

        let mut resyncs = world.resource_mut::<ResyncState>();
        assert_eq!(resyncs.total, 2);
        assert_eq!(resyncs.last_delta, Some(-2));
        assert!(resyncs.rate(0.0, ROLLBACK_WINDOW_SECS) > 0.0);
        assert_eq!(
            resyncs.rate(ROLLBACK_WINDOW_SECS + 1.0, ROLLBACK_WINDOW_SECS),
            0.0
        );

        resyncs.sync_link(Some(b));
        assert_eq!(resyncs.total, 0);
        assert_eq!(resyncs.last_delta, None);

        resyncs.record(b, 1.0, 5);
        assert_eq!(resyncs.total, 1);
        resyncs.sync_link(None);
        assert_eq!(resyncs.total, 0);
        assert_eq!(resyncs.last_delta, None);
    }

    #[test]
    fn bytes_out_history_caps_and_clears_offline() {
        let mut world = World::new();
        world.init_resource::<DiagnosticsStore>();
        world.init_resource::<GraphHistory>();
        world.insert_resource(NetStats {
            connected: true,
            ..Default::default()
        });
        world.init_resource::<RemoteServerStats>();
        let mut schedule = Schedule::default();
        schedule.add_systems(update_graph_history);

        for i in 1..=(SERVER_HISTORY_SAMPLES + 5) {
            let mut remote = world.resource_mut::<RemoteServerStats>();
            remote.arrivals = i as u32;
            remote.latest = Some(ServerFigures {
                bytes_out_per_sec: (i * 100) as u32,
                ..Default::default()
            });
            schedule.run(&mut world);
        }
        let history = &world.resource::<GraphHistory>().bytes_out_history;
        assert_eq!(history.len(), SERVER_HISTORY_SAMPLES);
        assert_eq!(history.front(), Some(&600.0));

        // Leaving Full (remote.latest = None) clears server_out_kbs even while connected.
        world.resource_mut::<RemoteServerStats>().latest = None;
        schedule.run(&mut world);
        assert!(
            world
                .resource::<GraphHistory>()
                .bytes_out_history
                .is_empty()
        );

        world.resource_mut::<NetStats>().connected = false;
        schedule.run(&mut world);
        assert!(
            world
                .resource::<GraphHistory>()
                .bytes_out_history
                .is_empty()
        );
    }

    #[test]
    fn snapshot_lead_tracks_worst_active_opponent_and_starvation_resets_offline() {
        use lightyear::core::time::{Overstep, TickInstant};
        use lightyear::prelude::{HistoryState, Tick};
        use lightyear_sync::timeline::sync::TimelineSync;

        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<NetStats>();
        world.init_resource::<TurnAckState>();
        world.init_resource::<StatsParams>();
        let mut interp = InterpolationTimeline::default();
        interp.set_now(TickInstant::from_tick_and_overstep(
            Tick(100),
            Overstep::from_f32(0.25),
        ));
        interp.set_synced(true);
        world.insert_resource(interp);

        let mut schedule = Schedule::default();
        schedule.add_systems(update_net_stats);

        let link = world
            .spawn((
                Client,
                lightyear::prelude::RemoteId(lightyear::prelude::PeerId::Server),
                Connected,
                Link::default(),
            ))
            .id();

        let history_at = |tick: u32| {
            let mut h = ConfirmedHistory::<shared::Pose>::default();
            h.insert_explicit(Tick(tick), HistoryState::Updated(shared::Pose::default()));
            h
        };
        // Dead opponent with stale pose must be ignored.
        world.spawn((
            shared::Rider,
            Interpolated,
            shared::Life::unplaced(None),
            history_at(10),
        ));
        // Alive opponent ahead by 2.75 ticks (103 - 100.25).
        world.spawn((
            shared::Rider,
            Interpolated,
            shared::Life::living(None),
            history_at(103),
        ));
        // Second alive opponent closer: ahead by 0.75 ticks (101 - 100.25).
        let closer = world
            .spawn((
                shared::Rider,
                Interpolated,
                shared::Life::living(None),
                history_at(101),
            ))
            .id();

        schedule.run(&mut world);
        let stats = *world.resource::<NetStats>();
        assert_eq!(stats.snapshot_lead_ticks, Some(0.75));
        assert_eq!(stats.interp_starvation_pct, 0.0);

        // Starve the closer opponent (newest confirmed tick <= timeline tick).
        world.entity_mut(closer).insert(history_at(100));
        world
            .resource_mut::<Time<Real>>()
            .advance_by(Duration::from_millis(16));
        schedule.run(&mut world);
        let stats = *world.resource::<NetStats>();
        assert_eq!(stats.snapshot_lead_ticks, Some(-0.25));
        assert_eq!(stats.interp_starvation_pct, 50.0);

        // Disconnect resets both lead and starvation window cleanly.
        world.despawn(link);
        schedule.run(&mut world);
        let stats = *world.resource::<NetStats>();
        assert_eq!(stats.snapshot_lead_ticks, None);
        assert_eq!(stats.interp_starvation_pct, 0.0);
    }

    #[test]
    fn starvation_window_ages_out_and_resets_on_link_change() {
        let mut window = StarvationWindow::default();
        let (a, b) = (entity(1), entity(2));
        window.sync_link(Some(a));
        assert_eq!(window.sample(0.0, Some(0.0), 5.0), 100.0);
        assert_eq!(window.sample(1.0, Some(1.5), 5.0), 50.0);
        // After the window expires, the old starved frame drops out.
        assert_eq!(window.sample(6.0, Some(1.5), 5.0), 0.0);
        // Switching links clears prior samples.
        assert_eq!(window.sample(6.5, Some(-0.5), 5.0), 50.0);
        window.sync_link(Some(b));
        assert_eq!(window.sample(6.6, None, 5.0), 0.0);
    }
}
