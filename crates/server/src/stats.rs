//! Server figures: computed once, by a system, into [`ServerStats`], which
//! both sinks read: [`publish`] writes them to the `metrics` facade (only
//! the server binary adds it), and `figures` sends them to the links that
//! subscribed (the client's `Full` performance overlay). Counters of discrete events (admissions, turns,
//! budget refusals, deaths...) are `metrics` macros at their hook, named by
//! the consts of [`metric`].
//!
//! Wall-clock timing here measures the runner, never feeds the simulation.
//! Without a recorder every `metrics` call is a no-op, so the hosted server,
//! the lab and the netcode tests pay nothing for it.

use std::time::Instant;

use bevy::prelude::*;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;

use crate::admission::AwaitingHello;
use crate::figures::FiguresSubscriber;
use crate::systems::Human;

/// Every metric name the server emits (Lightyear's own `transport/*`,
/// `channel/*` and `packets/*` aside). All start with `server.`, so a
/// process that hosts a server and exports itself can tell them apart.
pub mod metric {
    /// Gauge: human riders.
    pub const PLAYERS_HUMANS: &str = "server.players.humans";
    /// Gauge: bot riders.
    pub const PLAYERS_BOTS: &str = "server.players.bots";
    /// Gauge: connected links (admitted or not).
    pub const LINKS: &str = "server.links";
    /// Gauge: links still waiting for their hello.
    pub const LINKS_UNADMITTED: &str = "server.links.unadmitted";
    /// Counter: hellos and refused links, by `result`; a protocol mismatch
    /// also carries `client_protocol`.
    pub const ADMISSION_TOTAL: &str = "server.admission.total";
    /// Histogram (ms): work of one fixed tick (`FixedFirst` to `FixedLast`).
    pub const TICK_DURATION: &str = "server.tick.duration";
    /// Gauge (ms): tick work percentiles over the last stats period.
    pub const TICK_P50: &str = "server.tick.p50";
    pub const TICK_P99: &str = "server.tick.p99";
    /// Counter: ticks whose work exceeded the tick budget.
    pub const TICK_OVERRUN_TOTAL: &str = "server.tick.overrun.total";
    /// Histogram (ms): each human link's RTT and jitter, sampled per period.
    pub const LINK_RTT: &str = "server.link.rtt";
    pub const LINK_JITTER: &str = "server.link.jitter";
    /// Histogram (%): each admitted link's loss (packets the server sent
    /// that were never acked), sampled per period.
    pub const LINK_LOSS: &str = "server.link.loss";
    /// Counter: turn command fates by `outcome` (`queued`, `applied`, or the
    /// rejection reason).
    pub const TURNS_TOTAL: &str = "server.turns.total";
    /// Counter: per-link budget refusals by `kind` (the meter).
    pub const BUDGET_DENIED_TOTAL: &str = "server.budget.denied.total";
    /// Counter: matches started.
    pub const MATCH_TOTAL: &str = "server.match.total";
    /// Histogram (s): played length of a round.
    pub const ROUND_DURATION: &str = "server.round.duration";
    /// Counter: rounds ended, by `reason`.
    pub const ROUND_END_TOTAL: &str = "server.round.end.total";
    /// Counter: rider deaths, by `cause` (`wall`, `own_trail`, `trail`).
    pub const DEATHS_TOTAL: &str = "server.deaths.total";
    /// Histogram (ms): the bots' look-plan-emit of one tick, all bots.
    pub const BOT_PLAN_DURATION: &str = "server.bots.plan.duration";
    /// Gauge: the highest detail level the bots may plan at (0 skip, 1 reflex,
    /// 2 tactical, 3 full = no cap), set by the load valve (`bot::load`).
    pub const BOT_LEVEL_CAP: &str = "server.bots.level_cap";
    /// Gauge (s): time since the server started.
    pub const UPTIME: &str = "server.uptime";
    /// Counter: failed calls to the lobby manager, by `op`.
    pub const ANNOUNCE_FAILURE_TOTAL: &str = "server.announce.failure.total";
    /// Counter: exits for a certificate rotation.
    pub const CERT_RESTART_TOTAL: &str = "server.cert_restart.total";
}

/// Label keys. Label values are fixed vocabularies chosen in code: never a
/// player, an address or anything else a client controls freely.
pub mod label {
    pub const RESULT: &str = "result";
    pub const CLIENT_PROTOCOL: &str = "client_protocol";
    pub const OUTCOME: &str = "outcome";
    pub const KIND: &str = "kind";
    pub const REASON: &str = "reason";
    pub const CAUSE: &str = "cause";
    pub const OP: &str = "op";
}

/// The time one fixed tick may take at the compiled rate: 1 / `TICK_HZ`, in
/// milliseconds. A session at another rate has its own (`Samples::at`).
pub const TICK_BUDGET_MS: f32 = (1000.0 / shared::TICK_HZ) as f32;

/// Seconds between two computations of [`ServerStats`] (and two publishes).
pub const STATS_PERIOD_SECS: f64 = 1.0;

/// Periods' worth of ticks kept per kind: a stalled period cannot grow the
/// buffers without bound.
const SAMPLE_PERIODS: usize = 4;

/// Histogram bucket bounds, set when the recorder is installed (OTLP's
/// defaults, 0-5-10-25-50..., hide everything under the tick budget).
pub const TICK_BOUNDS_MS: &[f64] = &[
    0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.33, 10.0, 12.5, 16.7, 25.0, 50.0, 100.0,
];
pub const BOT_PLAN_BOUNDS_MS: &[f64] = &[
    0.05, 0.1, 0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.33, 16.7,
];
pub const RTT_BOUNDS_MS: &[f64] = &[
    10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 80.0, 100.0, 125.0, 150.0, 200.0, 250.0, 300.0, 400.0,
    500.0, 1000.0,
];
pub const JITTER_BOUNDS_MS: &[f64] =
    &[1.0, 2.0, 3.0, 5.0, 7.5, 10.0, 15.0, 20.0, 30.0, 50.0, 100.0];
pub const LOSS_BOUNDS_PCT: &[f64] = &[
    0.1, 0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 7.5, 10.0, 15.0, 20.0, 30.0, 50.0, 100.0,
];
pub const ROUND_BOUNDS_SECS: &[f64] = &[
    5.0, 10.0, 20.0, 30.0, 45.0, 60.0, 75.0, 90.0, 120.0, 180.0, 300.0, 600.0,
];

/// The bucket bounds of every histogram, for the recorder.
pub fn histogram_bounds() -> [(&'static str, &'static [f64]); 6] {
    [
        (metric::TICK_DURATION, TICK_BOUNDS_MS),
        (metric::BOT_PLAN_DURATION, BOT_PLAN_BOUNDS_MS),
        (metric::LINK_RTT, RTT_BOUNDS_MS),
        (metric::LINK_JITTER, JITTER_BOUNDS_MS),
        (metric::LINK_LOSS, LOSS_BOUNDS_PCT),
        (metric::ROUND_DURATION, ROUND_BOUNDS_SECS),
    ]
}

/// Units and descriptions; call once, after installing the recorder and
/// before the app runs (an instrument takes them when first used).
pub fn describe() {
    use metrics::{Unit, describe_counter, describe_gauge, describe_histogram};
    describe_gauge!(metric::PLAYERS_HUMANS, Unit::Count, "Human riders");
    describe_gauge!(metric::PLAYERS_BOTS, Unit::Count, "Bot riders");
    describe_gauge!(metric::LINKS, Unit::Count, "Connected links");
    describe_gauge!(
        metric::LINKS_UNADMITTED,
        Unit::Count,
        "Links waiting for a hello"
    );
    describe_counter!(
        metric::ADMISSION_TOTAL,
        Unit::Count,
        "Join attempts by result"
    );
    describe_histogram!(
        metric::TICK_DURATION,
        Unit::Milliseconds,
        "Work of one fixed tick"
    );
    describe_gauge!(metric::TICK_P50, Unit::Milliseconds, "Tick work, median");
    describe_gauge!(
        metric::TICK_P99,
        Unit::Milliseconds,
        "Tick work, 99th percentile"
    );
    describe_counter!(
        metric::TICK_OVERRUN_TOTAL,
        Unit::Count,
        "Ticks over the tick budget"
    );
    describe_histogram!(
        metric::LINK_RTT,
        Unit::Milliseconds,
        "Round-trip time per link"
    );
    describe_histogram!(metric::LINK_JITTER, Unit::Milliseconds, "Jitter per link");
    describe_histogram!(
        metric::LINK_LOSS,
        Unit::Percent,
        "Packet loss per link, server to client"
    );
    describe_counter!(metric::TURNS_TOTAL, Unit::Count, "Turn commands by outcome");
    describe_counter!(
        metric::BUDGET_DENIED_TOTAL,
        Unit::Count,
        "Per-link budget refusals"
    );
    describe_counter!(metric::MATCH_TOTAL, Unit::Count, "Matches started");
    describe_histogram!(
        metric::ROUND_DURATION,
        Unit::Seconds,
        "Played length of a round"
    );
    describe_counter!(
        metric::ROUND_END_TOTAL,
        Unit::Count,
        "Rounds ended by reason"
    );
    describe_counter!(metric::DEATHS_TOTAL, Unit::Count, "Rider deaths by cause");
    describe_histogram!(
        metric::BOT_PLAN_DURATION,
        Unit::Milliseconds,
        "Bot planning per tick, all bots"
    );
    describe_gauge!(
        metric::BOT_LEVEL_CAP,
        Unit::Count,
        "Highest bot detail level (3 = no cap)"
    );
    describe_gauge!(metric::UPTIME, Unit::Seconds, "Time since start");
    describe_counter!(
        metric::ANNOUNCE_FAILURE_TOTAL,
        Unit::Count,
        "Failed lobby manager calls"
    );
    describe_counter!(
        metric::CERT_RESTART_TOTAL,
        Unit::Count,
        "Exits for a certificate rotation"
    );
}

/// The server's figures as of the last stats period ([`STATS_PERIOD_SECS`]).
/// Updated by [`update_stats`] on every server (hosted ones included); read
/// by [`publish`] and by `figures::send_figures`.
#[derive(Resource, Debug, Clone, Default)]
pub struct ServerStats {
    pub uptime_secs: f64,
    /// Fixed ticks run in the last period.
    pub ticks: u32,
    pub tick_p50_ms: f32,
    pub tick_p99_ms: f32,
    pub tick_max_ms: f32,
    /// Ticks over [`TICK_BUDGET_MS`] since the start.
    pub overruns: u64,
    pub humans: u32,
    pub bots: u32,
    pub links: u32,
    pub unadmitted: u32,
    /// Over human links, as of the end of the period.
    pub rtt_p50_ms: f32,
    pub rtt_max_ms: f32,
    pub jitter_p50_ms: f32,
    pub bot_plan_p99_ms: f32,
    /// Each admitted link, sorted by entity.
    pub per_link: Vec<LinkFigures>,
    /// The period's raw samples, for histograms.
    pub period: PeriodSamples,
}

impl ServerStats {
    /// The figures of `link`, if it was admitted at the end of the period.
    pub fn link(&self, link: Entity) -> Option<&LinkFigures> {
        self.per_link
            .binary_search_by_key(&link, |figures| figures.link)
            .ok()
            .map(|index| &self.per_link[index])
    }
}

/// One admitted link as of the end of a stats period.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinkFigures {
    pub link: Entity,
    /// Fraction (0..=1) of the packets the server sent on this link that
    /// were never acked, over the transport's rolling window (5 s).
    pub loss: f32,
    /// Payload bytes per second over the period; only counted while the
    /// link is subscribed to figures (`figures::FiguresSubscriber`), else 0.
    pub bytes_in_per_sec: u32,
    pub bytes_out_per_sec: u32,
}

/// Samples of one stats period.
#[derive(Debug, Clone, Default)]
pub struct PeriodSamples {
    pub tick_ms: Vec<f32>,
    pub bot_plan_ms: Vec<f32>,
    pub rtt_ms: Vec<f32>,
    pub jitter_ms: Vec<f32>,
    /// Loss per admitted link, in percent.
    pub loss_pct: Vec<f32>,
}

/// Raw timings collected between two stats periods.
#[derive(Resource, Debug)]
pub struct Samples {
    /// What one tick may take, in milliseconds (1000 / rate).
    budget_ms: f32,
    /// Most samples kept per period and kind.
    cap: usize,
    tick_started: Option<Instant>,
    tick_ms: Vec<f32>,
    bot_plan_ms: Vec<f32>,
    overruns: u64,
}

impl Default for Samples {
    fn default() -> Self {
        Self::at(shared::TICK_HZ)
    }
}

impl Samples {
    /// Samples of a session running at `hz` ticks per second.
    pub fn at(hz: f64) -> Self {
        Self {
            budget_ms: (1000.0 / hz) as f32,
            cap: SAMPLE_PERIODS * hz as usize,
            tick_started: None,
            tick_ms: Vec::new(),
            bot_plan_ms: Vec::new(),
            overruns: 0,
        }
    }

    /// One run of the bots' planner took `ms`.
    pub fn bot_plan(&mut self, ms: f32) {
        push_capped(&mut self.bot_plan_ms, ms, self.cap);
    }
}

fn push_capped(samples: &mut Vec<f32>, value: f32, cap: usize) {
    if samples.len() < cap {
        samples.push(value);
    }
}

/// Nearest-rank percentile (`q` in 0..=1) of `sorted`; 0 when empty.
pub fn percentile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (q * sorted.len() as f32).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn sorted(samples: &[f32]) -> Vec<f32> {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted
}

/// Compute [`ServerStats`] on every server. Call from `add_core`.
pub fn add(app: &mut App) {
    let hz = app
        .world()
        .get_resource::<shared::TickRate>()
        .map_or(shared::TICK_HZ, |r| r.hz());
    app.insert_resource(Samples::at(hz));
    app.init_resource::<ServerStats>();
    // The whole fixed schedule of a tick: Lightyear's input, the sim, bots,
    // the director.
    app.add_systems(FixedFirst, start_tick);
    app.add_systems(FixedLast, end_tick);
    app.add_systems(Update, update_stats);
}

/// Export [`ServerStats`] through the `metrics` facade. Only the server
/// binary calls this (after installing a recorder).
pub fn add_publish(app: &mut App) {
    app.add_systems(
        Update,
        publish
            .after(update_stats)
            .run_if(resource_changed::<ServerStats>),
    );
}

fn start_tick(mut samples: ResMut<Samples>) {
    samples.tick_started = Some(Instant::now());
}

fn end_tick(mut samples: ResMut<Samples>) {
    let Some(started) = samples.tick_started.take() else {
        return;
    };
    let ms = started.elapsed().as_secs_f32() * 1000.0;
    if ms > samples.budget_ms {
        samples.overruns += 1;
    }
    let cap = samples.cap;
    push_capped(&mut samples.tick_ms, ms, cap);
}

/// Once per [`STATS_PERIOD_SECS`]: fold the period's samples and the current
/// counts into [`ServerStats`] (only then is it marked changed).
pub fn update_stats(
    time: Res<Time<Real>>,
    mut next: Local<f64>,
    mut samples: ResMut<Samples>,
    mut stats: ResMut<ServerStats>,
    humans: Query<&ControlledBy, (With<Human>, With<shared::Player>)>,
    bots: Query<(), (With<crate::bot::BotBrain>, With<shared::Player>)>,
    mut links: Query<
        (
            Entity,
            &Link,
            Option<&Transport>,
            Option<&mut FiguresSubscriber>,
            Has<AwaitingHello>,
        ),
        (With<ClientOf>, With<Connected>),
    >,
) {
    let now = time.elapsed_secs_f64();
    if now < *next {
        return;
    }
    *next = now + STATS_PERIOD_SECS;

    let tick_ms = std::mem::take(&mut samples.tick_ms);
    let bot_plan_ms = std::mem::take(&mut samples.bot_plan_ms);
    let ticks = sorted(&tick_ms);
    let plans = sorted(&bot_plan_ms);
    let (rtt_ms, jitter_ms): (Vec<f32>, Vec<f32>) = humans
        .iter()
        .filter_map(|controlled| links.get(controlled.owner).ok())
        .map(|(_, link, ..)| {
            (
                link.stats.rtt.as_secs_f32() * 1000.0,
                link.stats.jitter.as_secs_f32() * 1000.0,
            )
        })
        .unzip();
    let rtts = sorted(&rtt_ms);
    let mut per_link = Vec::new();
    let (mut link_count, mut unadmitted) = (0, 0);
    for (entity, _, transport, subscriber, waiting) in &mut links {
        link_count += 1;
        if waiting {
            unadmitted += 1;
            continue;
        }
        let (bytes_in_per_sec, bytes_out_per_sec) =
            subscriber.map_or((0, 0), |mut subscriber| subscriber.take_rates(now));
        per_link.push(LinkFigures {
            link: entity,
            loss: transport.map_or(0.0, Transport::packet_loss),
            bytes_in_per_sec,
            bytes_out_per_sec,
        });
    }
    per_link.sort_by_key(|figures| figures.link);
    let loss_pct = per_link
        .iter()
        .map(|figures| figures.loss * 100.0)
        .collect();

    *stats = ServerStats {
        uptime_secs: now,
        ticks: ticks.len() as u32,
        tick_p50_ms: percentile(&ticks, 0.5),
        tick_p99_ms: percentile(&ticks, 0.99),
        tick_max_ms: ticks.last().copied().unwrap_or(0.0),
        overruns: samples.overruns,
        humans: humans.iter().count() as u32,
        bots: bots.iter().count() as u32,
        links: link_count,
        unadmitted,
        rtt_p50_ms: percentile(&rtts, 0.5),
        rtt_max_ms: rtts.last().copied().unwrap_or(0.0),
        jitter_p50_ms: percentile(&sorted(&jitter_ms), 0.5),
        bot_plan_p99_ms: percentile(&plans, 0.99),
        per_link,
        period: PeriodSamples {
            tick_ms,
            bot_plan_ms,
            rtt_ms,
            jitter_ms,
            loss_pct,
        },
    };
}

/// Write the period's figures to the `metrics` facade.
pub fn publish(stats: Res<ServerStats>, valve: Option<Res<crate::bot::BotValve>>) {
    use metrics::{counter, gauge, histogram};
    gauge!(metric::UPTIME).set(stats.uptime_secs);
    if let Some(valve) = valve {
        gauge!(metric::BOT_LEVEL_CAP).set(valve.cap().index() as f32);
    }
    gauge!(metric::PLAYERS_HUMANS).set(stats.humans);
    gauge!(metric::PLAYERS_BOTS).set(stats.bots);
    gauge!(metric::LINKS).set(stats.links);
    gauge!(metric::LINKS_UNADMITTED).set(stats.unadmitted);
    gauge!(metric::TICK_P50).set(stats.tick_p50_ms);
    gauge!(metric::TICK_P99).set(stats.tick_p99_ms);
    counter!(metric::TICK_OVERRUN_TOTAL).absolute(stats.overruns);
    let record = |name: &'static str, samples: &[f32]| {
        let histogram = histogram!(name);
        for &value in samples {
            histogram.record(value);
        }
    };
    record(metric::TICK_DURATION, &stats.period.tick_ms);
    record(metric::BOT_PLAN_DURATION, &stats.period.bot_plan_ms);
    record(metric::LINK_RTT, &stats.period.rtt_ms);
    record(metric::LINK_JITTER, &stats.period.jitter_ms);
    record(metric::LINK_LOSS, &stats.period.loss_pct);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_is_nearest_rank() {
        assert_eq!(percentile(&[], 0.5), 0.0);
        let hundred: Vec<f32> = (1..=100).map(|v| v as f32).collect();
        assert_eq!(percentile(&hundred, 0.5), 50.0);
        assert_eq!(percentile(&hundred, 0.99), 99.0);
        assert_eq!(percentile(&hundred, 1.0), 100.0);
        assert_eq!(percentile(&[7.0], 0.99), 7.0);
    }

    #[test]
    fn budget_is_one_tick() {
        assert!((TICK_BUDGET_MS - 8.333).abs() < 0.01);
        assert!(TICK_BOUNDS_MS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn stats_count_ticks_and_overruns_per_period() {
        // Only the fold: the tick timers would add real samples.
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Samples>();
        app.init_resource::<ServerStats>();
        app.add_systems(Update, update_stats);
        app.update();
        {
            let mut samples = app.world_mut().resource_mut::<Samples>();
            samples.tick_ms = vec![1.0, 2.0, 3.0, 20.0];
            samples.overruns = 1;
            samples.bot_plan(0.5);
        }
        // Past the period: the next update folds the samples.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        app.update();
        let stats = app.world().resource::<ServerStats>();
        assert_eq!(stats.ticks, 4);
        assert_eq!(stats.tick_p50_ms, 2.0);
        assert_eq!(stats.tick_max_ms, 20.0);
        assert_eq!(stats.overruns, 1);
        assert_eq!(stats.period.bot_plan_ms, [0.5]);
    }

    #[test]
    fn admitted_links_get_figures_and_subscribers_their_byte_rates() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Samples>();
        app.init_resource::<ServerStats>();
        app.add_systems(Update, update_stats);
        let waiting = app
            .world_mut()
            .spawn((
                ClientOf,
                RemoteId(PeerId::Local(1)),
                Connected,
                Link::default(),
                AwaitingHello::default(),
            ))
            .id();
        let plain = app
            .world_mut()
            .spawn((
                ClientOf,
                RemoteId(PeerId::Local(2)),
                Connected,
                Link::default(),
            ))
            .id();
        app.update();
        let subscribed = app
            .world_mut()
            .spawn((
                ClientOf,
                RemoteId(PeerId::Local(3)),
                Connected,
                Link::default(),
                FiguresSubscriber {
                    received: 1_000,
                    sent: 9_000,
                    since: 0.0,
                },
            ))
            .id();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        app.update();
        let stats = app.world().resource::<ServerStats>();
        assert_eq!((stats.links, stats.unadmitted), (3, 1));
        assert!(stats.link(waiting).is_none(), "not admitted");
        let plain = stats.link(plain).unwrap();
        assert_eq!((plain.bytes_in_per_sec, plain.bytes_out_per_sec), (0, 0));
        assert_eq!(plain.loss, 0.0, "no transport");
        let rates = stats.link(subscribed).unwrap();
        assert!(rates.bytes_in_per_sec > 0 && rates.bytes_in_per_sec <= 1_000);
        let (sent, received) = (rates.bytes_out_per_sec, rates.bytes_in_per_sec);
        assert!(sent.abs_diff(9 * received) <= 9, "{sent} vs 9 x {received}");
        assert_eq!(stats.period.loss_pct, [0.0, 0.0]);
        let counted = app.world().get::<FiguresSubscriber>(subscribed).unwrap();
        assert_eq!((counted.received, counted.sent), (0, 0), "count restarted");
    }
}
