//! Server figures for the links that ask for them (the client's `Full`
//! performance overlay): `LinkTraffic` counts payload bytes, packets, and
//! outbound fragments on every admitted link, while `FiguresSubscriber` marks
//! the links that subscribed to receive one `ServerFigures` per stats period.

use bevy::prelude::*;
use lightyear::prelude::*;
use shared::protocol::{FiguresChannel, FiguresSubscription, ServerFigures};

use crate::admission::AwaitingHello;
use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;
use crate::stats::{LinkFigures, ServerStats};

/// Lightyear `PacketType::DataFragment` and `PacketType::DataFragmentCompressed`
/// (byte 0 of every serialized packet header).
const PACKET_TYPE_FRAGMENT: u8 = 1;
const PACKET_TYPE_FRAGMENT_COMPRESSED: u8 = 3;

/// Whether a serialized Lightyear packet payload is a fragment (`DataFragment`
/// or `DataFragmentCompressed`).
pub fn is_fragment_packet(payload: &[u8]) -> bool {
    matches!(
        payload.first().copied(),
        Some(PACKET_TYPE_FRAGMENT | PACKET_TYPE_FRAGMENT_COMPRESSED)
    )
}

/// Per-second traffic rates computed from [`LinkTraffic::take_rates`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrafficRates {
    pub bytes_in_per_sec: u32,
    pub bytes_out_per_sec: u32,
    pub packets_in_per_sec: u32,
    pub packets_out_per_sec: u32,
    pub fragments_out_per_sec: u32,
}

/// On every admitted link entity: counts payload bytes, packets, and outbound
/// fragments since `since` (`update_stats` folds and resets them).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct LinkTraffic {
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub packets_in: u64,
    pub packets_out: u64,
    pub fragments_out: u64,
    /// Start of the current count (seconds of real time).
    pub since: f64,
}

impl LinkTraffic {
    pub fn new(now: f64) -> Self {
        Self {
            bytes_in: 0,
            bytes_out: 0,
            packets_in: 0,
            packets_out: 0,
            fragments_out: 0,
            since: now,
        }
    }

    /// Rates per second since `since`, then start a new count at `now`.
    /// Clamps the divisor to [`crate::stats::STATS_PERIOD_SECS`] so a link
    /// admitted just before a stats fold does not extrapolate its initial
    /// join burst into an artificial spike.
    pub fn take_rates(&mut self, now: f64) -> TrafficRates {
        let span = now - self.since;
        let denom = span.max(crate::stats::STATS_PERIOD_SECS);
        let rate = |count: u64| {
            if span > 0.0 {
                // Float to int saturates: a rate never wraps.
                (count as f64 / denom).round() as u32
            } else {
                0
            }
        };
        let rates = TrafficRates {
            bytes_in_per_sec: rate(self.bytes_in),
            bytes_out_per_sec: rate(self.bytes_out),
            packets_in_per_sec: rate(self.packets_in),
            packets_out_per_sec: rate(self.packets_out),
            fragments_out_per_sec: rate(self.fragments_out),
        };
        *self = Self::new(now);
        rates
    }
}

/// Marker on a link entity while it is subscribed to [`ServerFigures`].
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FiguresSubscriber;

/// Register subscription handling, byte counting and sending. Every server
/// (hosted ones included) calls this from `add_core`.
pub fn add(app: &mut App) {
    app.add_systems(
        PreUpdate,
        (
            collect_subscriptions.after(MessageSystems::Receive),
            // Payloads the IO backend put on the link, before the transport
            // parses (and consumes) them.
            count_received
                .after(LinkSystems::Receive)
                .before(lightyear_transport::plugin::TransportSystems::Receive),
        ),
    );
    // After the transport wrote this frame's packets into each link, before
    // the IO backend drains them.
    app.add_systems(
        PostUpdate,
        count_sent
            .after(lightyear_transport::plugin::TransportSystems::Send)
            .before(LinkSystems::Send),
    );
    // Once per stats period: right after `update_stats` marks it changed.
    app.add_systems(
        Update,
        send_figures
            .after(crate::stats::update_stats)
            .run_if(resource_changed::<ServerStats>),
    );
}

/// Apply each link's newest `FiguresSubscription`. Links still waiting for
/// their hello are read too (a subscription can arrive in the hello's packet),
/// but only admitted links are sent figures. A flood closes the link, like the
/// other message kinds.
fn collect_subscriptions(
    time: Res<Time<Real>>,
    mut commands: Commands,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<FiguresSubscription>,
            &mut LinkBudget,
            &mut SessionLease,
            Has<FiguresSubscriber>,
        ),
        With<Connected>,
    >,
) {
    let now = time.elapsed_secs_f64();
    for (link, mut receiver, mut budget, mut lease, subscribed) in &mut links {
        if lease.is_closing() {
            continue;
        }
        let requests = receiver.receive().map(|request| request.on);
        let newest = match newest_request(requests, &mut budget, now) {
            Ok(newest) => newest,
            Err(Flood) => {
                warn!(?link, "Figure subscription flood; closing the link");
                lease.close();
                continue;
            }
        };
        match newest {
            Some(true) if !subscribed => {
                debug!(?link, "Subscribed to server figures");
                commands.entity(link).insert(FiguresSubscriber);
            }
            Some(false) if subscribed => {
                debug!(?link, "Unsubscribed from server figures");
                commands.entity(link).remove::<FiguresSubscriber>();
            }
            _ => {}
        }
    }
}

/// A link sent more subscriptions than its budget allows.
#[derive(Debug, PartialEq, Eq)]
struct Flood;

/// The newest of this frame's requests (`on` values, oldest first), each one
/// spent against the link's budget; `None` when there were none.
fn newest_request(
    requests: impl Iterator<Item = bool>,
    budget: &mut LinkBudget,
    now: f64,
) -> Result<Option<bool>, Flood> {
    let mut newest = None;
    for on in requests {
        if !budget.spend(Meter::FigureSubscriptions, 1, now) {
            return Err(Flood);
        }
        newest = Some(on);
    }
    Ok(newest)
}

/// Add up the payloads waiting on each admitted link. `LinkReceiver` and
/// `LinkSender` only iterate by draining, so each queue is drained and
/// refilled in order (`Bytes` clones are reference counts).
fn count_received(
    mut links: Query<(&mut Link, &mut LinkTraffic)>,
    mut scratch: Local<Vec<lightyear::link::RecvPayload>>,
) {
    for (mut link, mut traffic) in &mut links {
        scratch.extend(link.recv.drain());
        for payload in scratch.drain(..) {
            traffic.bytes_in += payload.len() as u64;
            traffic.packets_in += 1;
            link.recv.push_raw(payload);
        }
    }
}

/// See [`count_received`].
fn count_sent(
    mut links: Query<(&mut Link, &mut LinkTraffic)>,
    mut scratch: Local<Vec<lightyear::link::SendPayload>>,
) {
    for (mut link, mut traffic) in &mut links {
        scratch.extend(link.send.drain());
        for payload in scratch.drain(..) {
            traffic.bytes_out += payload.len() as u64;
            traffic.packets_out += 1;
            if is_fragment_packet(&payload) {
                traffic.fragments_out += 1;
            }
            link.send.push(payload);
        }
    }
}

/// Microseconds of `ms`, rounded (saturating; negative is 0).
fn micros(ms: f32) -> u32 {
    (ms * 1000.0).round() as u32
}

/// The wire figures for `link`, from the period's [`ServerStats`] only.
pub fn figures(stats: &ServerStats, link: &LinkFigures) -> ServerFigures {
    let basis_points = f32::from(ServerFigures::BASIS_POINTS);
    ServerFigures {
        tick_p50_us: micros(stats.tick_p50_ms),
        tick_p99_us: micros(stats.tick_p99_ms),
        overruns: u32::try_from(stats.overruns).unwrap_or(u32::MAX),
        humans: u16::try_from(stats.humans).unwrap_or(u16::MAX),
        bots: u16::try_from(stats.bots).unwrap_or(u16::MAX),
        loss_bp: (link.loss.clamp(0.0, 1.0) * basis_points).round() as u16,
        bytes_in_per_sec: link.bytes_in_per_sec,
        bytes_out_per_sec: link.bytes_out_per_sec,
        bot_p99_us: micros(stats.bot_plan_p99_ms),
        loop_gap_max_us: micros(stats.loop_gap_max_ms),
        packets_out_per_sec: link.packets_out_per_sec,
        fragments_out_per_sec: link.fragments_out_per_sec,
    }
}

/// One `ServerFigures` per subscribed, admitted link that the period's
/// stats know (a link subscribed since the fold waits for the next one).
fn send_figures(
    stats: Res<ServerStats>,
    mut links: Query<
        (Entity, &mut MessageSender<ServerFigures>),
        (
            With<FiguresSubscriber>,
            With<Connected>,
            Without<AwaitingHello>,
        ),
    >,
) {
    for (link, mut sender) in &mut links {
        if let Some(detail) = stats.link(link) {
            sender.send::<FiguresChannel>(figures(&stats, detail));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_come_from_the_stats_in_compact_units() {
        let stats = ServerStats {
            tick_p50_ms: 0.4204,
            tick_p99_ms: 1.25,
            bot_plan_p99_ms: 0.4,
            loop_gap_max_ms: 1.2,
            overruns: u64::from(u32::MAX) + 5,
            humans: 2,
            bots: 5,
            ..Default::default()
        };
        let link = LinkFigures {
            link: Entity::PLACEHOLDER,
            rtt_ms: 21.0,
            jitter_ms: 3.0,
            loss: 0.015,
            bytes_in_per_sec: 1_800,
            bytes_out_per_sec: 14_000,
            packets_in_per_sec: 20,
            packets_out_per_sec: 60,
            fragments_out_per_sec: 2,
        };
        let sent = figures(&stats, &link);
        assert_eq!(
            sent,
            ServerFigures {
                tick_p50_us: 420,
                tick_p99_us: 1_250,
                overruns: u32::MAX,
                humans: 2,
                bots: 5,
                loss_bp: 150,
                bytes_in_per_sec: 1_800,
                bytes_out_per_sec: 14_000,
                bot_p99_us: 400,
                loop_gap_max_us: 1_200,
                packets_out_per_sec: 60,
                fragments_out_per_sec: 2,
            }
        );
        let lossy = LinkFigures { loss: 3.0, ..link };
        assert_eq!(figures(&stats, &lossy).loss_bp, ServerFigures::BASIS_POINTS);
    }

    #[test]
    fn packet_and_fragment_classification() {
        assert!(!is_fragment_packet(&[]));
        assert!(!is_fragment_packet(&[0, 1, 2])); // Data
        assert!(is_fragment_packet(&[1, 1, 2])); // DataFragment
        assert!(!is_fragment_packet(&[2, 1, 2])); // DataCompressed
        assert!(is_fragment_packet(&[3, 1, 2])); // DataFragmentCompressed
        assert!(!is_fragment_packet(&[4, 1, 2])); // unknown
    }

    #[test]
    fn link_traffic_rates_cover_the_count_then_restart() {
        let mut traffic = LinkTraffic::new(10.0);
        traffic.bytes_in = 1_000;
        traffic.bytes_out = 5_000;
        traffic.packets_in = 20;
        traffic.packets_out = 60;
        traffic.fragments_out = 4;
        assert_eq!(
            traffic.take_rates(12.0),
            TrafficRates {
                bytes_in_per_sec: 500,
                bytes_out_per_sec: 2_500,
                packets_in_per_sec: 10,
                packets_out_per_sec: 30,
                fragments_out_per_sec: 2,
            }
        );
        assert_eq!(traffic, LinkTraffic::new(12.0));
        assert_eq!(
            traffic.take_rates(12.0),
            TrafficRates::default(),
            "empty span"
        );
    }

    #[test]
    fn sub_period_burst_is_not_extrapolated() {
        let mut traffic = LinkTraffic::new(10.0);
        traffic.bytes_out = 1_500;
        traffic.packets_out = 3;
        traffic.fragments_out = 1;
        let rates = traffic.take_rates(10.005);
        assert_eq!(rates.bytes_out_per_sec, 1_500);
        assert_eq!(rates.packets_out_per_sec, 3);
        assert_eq!(rates.fragments_out_per_sec, 1);
    }

    #[test]
    fn the_newest_request_wins_and_a_flood_is_refused() {
        let mut budget = LinkBudget::default();
        let none = newest_request(std::iter::empty(), &mut budget, 1.0);
        assert_eq!(none, Ok(None));
        let newest = newest_request([true, false].into_iter(), &mut budget, 1.0);
        assert_eq!(newest, Ok(Some(false)));
        // Far more than any client sends in a second.
        let flood = newest_request(std::iter::repeat_n(true, 50), &mut budget, 1.5);
        assert_eq!(flood, Err(Flood));
        // The next window is open again.
        let later = newest_request([true].into_iter(), &mut budget, 2.5);
        assert_eq!(later, Ok(Some(true)));
    }
}
