//! Server figures for the links that ask for them (the client's `Full`
//! performance overlay): a link subscribes with `FiguresSubscription`, and
//! then gets one `ServerFigures` per stats period, built from [`ServerStats`]
//! and nothing else. A link that never subscribes costs nothing: no
//! component, no byte counting, no message.

use bevy::prelude::*;
use lightyear::prelude::*;
use shared::protocol::{FiguresChannel, FiguresSubscription, ServerFigures};

use crate::admission::AwaitingHello;
use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;
use crate::stats::{LinkFigures, ServerStats};

/// On a link entity while it is subscribed to [`ServerFigures`]. Also counts
/// the link's payload bytes since the last stats period (`update_stats`
/// folds and resets them).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct FiguresSubscriber {
    /// Payload bytes read from the link since `since`.
    pub received: u64,
    /// Payload bytes handed to the link since `since`.
    pub sent: u64,
    /// Start of the current count (seconds of real time).
    pub since: f64,
}

impl FiguresSubscriber {
    fn new(now: f64) -> Self {
        Self {
            received: 0,
            sent: 0,
            since: now,
        }
    }

    /// Bytes per second (received, sent) since `since`, then start a new
    /// count at `now`.
    pub fn take_rates(&mut self, now: f64) -> (u32, u32) {
        let span = now - self.since;
        let rate = |bytes: u64| {
            if span > 0.0 {
                // Float to int saturates: a rate never wraps.
                (bytes as f64 / span).round() as u32
            } else {
                0
            }
        };
        let rates = (rate(self.received), rate(self.sent));
        *self = Self::new(now);
        rates
    }
}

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
                commands.entity(link).insert(FiguresSubscriber::new(now));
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

/// Add up the payloads waiting on each subscribed link. `LinkReceiver` and
/// `LinkSender` only iterate by draining, so each queue is drained and
/// refilled in order (`Bytes` clones are reference counts).
fn count_received(
    mut links: Query<(&mut Link, &mut FiguresSubscriber)>,
    mut scratch: Local<Vec<lightyear::link::RecvPayload>>,
) {
    for (mut link, mut subscriber) in &mut links {
        scratch.extend(link.recv.drain());
        for payload in scratch.drain(..) {
            subscriber.received += payload.len() as u64;
            link.recv.push_raw(payload);
        }
    }
}

/// See [`count_received`].
fn count_sent(
    mut links: Query<(&mut Link, &mut FiguresSubscriber)>,
    mut scratch: Local<Vec<lightyear::link::SendPayload>>,
) {
    for (mut link, mut subscriber) in &mut links {
        scratch.extend(link.send.drain());
        for payload in scratch.drain(..) {
            subscriber.sent += payload.len() as u64;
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
            overruns: u64::from(u32::MAX) + 5,
            humans: 2,
            bots: 5,
            ..Default::default()
        };
        let link = LinkFigures {
            link: Entity::PLACEHOLDER,
            loss: 0.015,
            bytes_in_per_sec: 1_800,
            bytes_out_per_sec: 14_000,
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
            }
        );
        let lossy = LinkFigures { loss: 3.0, ..link };
        assert_eq!(figures(&stats, &lossy).loss_bp, ServerFigures::BASIS_POINTS);
    }

    #[test]
    fn byte_rates_cover_the_count_then_restart() {
        let mut subscriber = FiguresSubscriber::new(10.0);
        subscriber.received = 1_000;
        subscriber.sent = 5_000;
        assert_eq!(subscriber.take_rates(12.0), (500, 2_500));
        assert_eq!(subscriber, FiguresSubscriber::new(12.0));
        assert_eq!(subscriber.take_rates(12.0), (0, 0), "empty span");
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
