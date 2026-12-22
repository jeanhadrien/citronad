//! Per-link misbehavior budget.
//!
//! A well-behaved client sends a few kinds of message at a low, bounded rate.
//! Anything far above that is a broken or hostile peer, and the cheapest
//! defence is to drop its link: every counter here is a fixed one-second
//! window, so the check costs a few integer operations per message.

use bevy::prelude::*;
use shared::TICK_HZ;

/// What is being counted. Each meter has its own allowance per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meter {
    /// `TurnBatch` messages: one per client tick while turns are unacked, so
    /// one per tick of the session's rate (120/s by default) at most; the
    /// allowance leaves room for catch-up bursts.
    TurnBatches,
    /// Turn commands refused on receipt (stale life, dead rider, too far
    /// ahead, queue full). Resent copies of decided commands do not count.
    TurnRejections,
    /// Heartbeat and leave messages, which a client sends about once a second.
    SessionRequests,
    /// Respawn requests; a client has at most one in flight.
    RespawnRequests,
    /// `SessionHello` and `SessionTicket`: one of each per join, so a few
    /// retransmissions at most.
    Handshake,
    /// `ChatSend` messages. Far above the soft [`LinkBudget::allow_chat`] rate
    /// (which silently drops), so only a hostile peer reaches it.
    ChatMessages,
    /// `SetLook` messages. A client coalesces color-picker drags to at most a
    /// handful per second; this leaves room for bursts and reconnect resends.
    LookChanges,
    /// `FiguresSubscription` messages: one per overlay level change or
    /// reconnect, so a few per second at most even when F3 is mashed.
    FigureSubscriptions,
    /// `FireShot` messages: a soldier fires once per press, and the game
    /// refuses all but one per tick and any while empty or reloading; this
    /// only bounds a flood.
    FireShots,
    /// `ReplayAck` messages: at most one per client frame while a replay file
    /// arrives.
    ReplayAcks,
}

impl Meter {
    const COUNT: usize = 10;

    /// The `kind` label of a refusal (`metric::BUDGET_DENIED_TOTAL`).
    fn label(self) -> &'static str {
        match self {
            Self::TurnBatches => "turn_batches",
            Self::TurnRejections => "turn_rejections",
            Self::SessionRequests => "session_requests",
            Self::RespawnRequests => "respawn_requests",
            Self::Handshake => "handshake",
            Self::ChatMessages => "chat_messages",
            Self::LookChanges => "look_changes",
            Self::FigureSubscriptions => "figure_subscriptions",
            Self::FireShots => "fire_shots",
            Self::ReplayAcks => "replay_acks",
        }
    }

    fn allowance_per_sec(self, hz: f64) -> u32 {
        match self {
            Self::TurnBatches => 5 * hz.max(1.0) as u32,
            Self::TurnRejections => 60,
            Self::SessionRequests
            | Self::RespawnRequests
            | Self::Handshake
            | Self::FigureSubscriptions => 10,
            Self::ChatMessages | Self::LookChanges | Self::FireShots => 20,
            Self::ReplayAcks => 1000,
        }
    }
}

/// Chat messages a player may send back to back before the soft limit drops.
const CHAT_BURST: f64 = 4.0;
/// Chat messages per second a player may sustain.
const CHAT_REFILL_PER_SEC: f64 = 1.0;

/// The `kind` label of a chat message dropped by the soft limit.
const CHAT_SOFT_LABEL: &str = "chat_soft";

fn count_denied(kind: &'static str) {
    use crate::stats::{label, metric};
    metrics::counter!(metric::BUDGET_DENIED_TOTAL, label::KIND => kind).increment(1);
}

#[derive(Clone, Copy, Default, Debug)]
struct Window {
    started: f64,
    used: u32,
}

/// Lives on the client link entity, so it dies with the connection.
#[derive(Component, Debug)]
pub struct LinkBudget {
    /// The session's tick rate: what a well-behaved client's per-tick
    /// messages are counted against.
    hz: f64,
    windows: [Window; Meter::COUNT],
    /// Leaky-bucket fill of the soft chat limit, as of `chat_at`.
    chat_fill: f64,
    chat_at: f64,
}

impl Default for LinkBudget {
    fn default() -> Self {
        Self::at(TICK_HZ)
    }
}

impl LinkBudget {
    /// A budget for a link of a session running at `hz`.
    pub fn at(hz: f64) -> Self {
        Self {
            hz,
            windows: [Window::default(); Meter::COUNT],
            chat_fill: 0.0,
            chat_at: 0.0,
        }
    }

    /// Soft chat limit: a leaky bucket of [`CHAT_BURST`] messages draining at
    /// [`CHAT_REFILL_PER_SEC`]. `false` means drop this message (the link
    /// stays open); a dropped message does not count against the bucket.
    pub fn allow_chat(&mut self, now: f64) -> bool {
        let drained = (now - self.chat_at).max(0.0) * CHAT_REFILL_PER_SEC;
        let fill = (self.chat_fill - drained).max(0.0);
        self.chat_at = now;
        self.chat_fill = fill;
        if fill + 1.0 > CHAT_BURST {
            count_denied(CHAT_SOFT_LABEL);
            return false;
        }
        self.chat_fill = fill + 1.0;
        true
    }

    /// Count `n` events of `meter` at time `now` (seconds). Returns `false`
    /// once the current one-second window is over its allowance.
    pub fn spend(&mut self, meter: Meter, n: u32, now: f64) -> bool {
        let window = &mut self.windows[meter as usize];
        if now - window.started >= 1.0 {
            *window = Window {
                started: now,
                used: 0,
            };
        }
        window.used = window.used.saturating_add(n);
        let allowed = window.used <= meter.allowance_per_sec(self.hz);
        if !allowed {
            count_denied(meter.label());
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowance_resets_every_second_and_meters_are_independent() {
        let mut budget = LinkBudget::default();
        let limit = Meter::SessionRequests.allowance_per_sec(TICK_HZ);
        for _ in 0..limit {
            assert!(budget.spend(Meter::SessionRequests, 1, 10.0));
        }
        assert!(!budget.spend(Meter::SessionRequests, 1, 10.5));
        assert!(budget.spend(Meter::RespawnRequests, 1, 10.5));
        assert!(budget.spend(Meter::SessionRequests, 1, 11.0));
    }

    #[test]
    fn look_changes_have_their_own_meter() {
        let mut budget = LinkBudget::default();
        for _ in 0..Meter::LookChanges.allowance_per_sec(TICK_HZ) {
            assert!(budget.spend(Meter::LookChanges, 1, 5.0));
        }
        assert!(!budget.spend(Meter::LookChanges, 1, 5.5));
        assert!(budget.spend(Meter::ChatMessages, 1, 5.5));
        assert!(budget.spend(Meter::LookChanges, 1, 6.0));
    }

    #[test]
    fn figure_subscriptions_have_their_own_meter() {
        let mut budget = LinkBudget::default();
        for _ in 0..Meter::FigureSubscriptions.allowance_per_sec(TICK_HZ) {
            assert!(budget.spend(Meter::FigureSubscriptions, 1, 3.0));
        }
        assert!(!budget.spend(Meter::FigureSubscriptions, 1, 3.5));
        assert!(budget.spend(Meter::LookChanges, 1, 3.5));
        assert!(budget.spend(Meter::FigureSubscriptions, 1, 4.0));
    }

    #[test]
    fn chat_allows_a_burst_then_refills_slowly() {
        let mut budget = LinkBudget::default();
        for _ in 0..4 {
            assert!(budget.allow_chat(100.0));
        }
        assert!(!budget.allow_chat(100.0));
        assert!(!budget.allow_chat(100.5));
        assert!(budget.allow_chat(101.5));
        assert!(!budget.allow_chat(101.5));
    }

    #[test]
    fn a_legitimate_turn_stream_stays_far_inside_the_allowance() {
        let mut budget = LinkBudget::default();
        // One batch per tick for ten seconds.
        for tick in 0..10 * TICK_HZ as u32 {
            let now = f64::from(tick) / TICK_HZ;
            assert!(budget.spend(Meter::TurnBatches, 1, now));
        }
    }

    /// The turn-batch allowance follows the rate: one batch per tick of any
    /// session stays far inside it.
    #[test]
    fn the_turn_batch_allowance_follows_the_tick_rate() {
        for hz in [60.0, 120.0, 240.0, 1000.0] {
            let mut budget = LinkBudget::at(hz);
            for tick in 0..10 * hz as u32 {
                assert!(budget.spend(Meter::TurnBatches, 1, f64::from(tick) / hz));
            }
        }
        // 120/s is not enough for 240 Hz clients of a 60 Hz allowance.
        let mut slow = LinkBudget::at(60.0);
        let burst = (0..1000)
            .filter(|_| !slow.spend(Meter::TurnBatches, 1, 5.0))
            .count();
        assert!(burst > 0, "a flood is still refused");
    }
}
