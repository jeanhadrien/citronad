//! Server side of one-shot turn delivery.
//!
//! Each physical press is a sequenced `TurnCommand` stamped with the tick the
//! client predicted it at. The client repeats every command the server has not
//! yet acknowledged in each of its per-tick `TurnBatch` packets, so a lost
//! packet is made up by the next one. Per link, the [`TurnQueue`]:
//!
//! - **decides each seq once.** Everything below `next_seq` is decided (queued
//!   or rejected); resent copies of those are dropped silently, without a log
//!   entry, a reply or any cost to the sender's budget. `next_seq` is also the
//!   cumulative acknowledgment the client prunes its outbox with.
//! - **tolerates gaps by skipping them.** A batch always holds every command
//!   its sender still considers unacknowledged, and acknowledgments are a
//!   prefix, so a batch that contains seq `n+1` contains `n` too unless the
//!   client deliberately gave `n` up (it was far too old to run). Waiting for
//!   such a seq would only delay the later ones, so it is skipped. Commands in
//!   a batch are processed in ascending seq regardless of wire order.
//! - **schedules.** Execution tick = `max(intended, previous turn's tick +
//!   interval)`: in order, never closer than the rider's `TurnInterval`,
//!   early commands wait. A due turn whose rider's `Drive::cooldown`
//!   is still running (the previous turn ran late) waits too, so the sim never
//!   drops a turn the server let through.
//! - **rejects what cannot be spaced.** A command the interval would push
//!   more than the late window (`NetParams::late_window_ticks`) past its stamp
//!   is rejected
//!   (`TooSoon`). The client holds a press until its predicted cooldown is
//!   over, so its stamps are an interval apart; a resync that relabels them
//!   by a few ticks only delays a turn (corrected by rollback), it never
//!   loses one. A client that stamps closer gains nothing: the floor spaces
//!   its turns anyway.
//! - **bounds lateness.** A turn that is late but within the late window runs
//!   on the first tick it can; older ones are rejected (`TooLate`), never
//!   silently dropped. Intended ticks beyond `max_lead_ticks` ahead are
//!   rejected, and a client can never schedule earlier than receipt, so
//!   backdating gains nothing.
//!
//! The timing values are the room's [`NetParams`], read from the `Arena` by
//! the two systems below and passed down to the queue; they change only when
//! the room's tuning writes the Arena at a break (`tuning.rs`), when no turn
//! in flight matters. Without an Arena (unit tests) the compiled defaults
//! apply.
//!
//! `apply_turn_commands` overwrites the human riders' `ActionState` every tick,
//! so Lightyear's native-input fallback (repeat the last input) can neither
//! fire a phantom turn nor add a second one next to a command. The server never
//! rewinds: late turns only ever execute on future ticks.
//!
//! Replies are one coalesced, unreliable `TurnAck` per link per frame
//! (`send_turn_acks`): the cumulative `received_below` plus the newest verdict.
//! Nothing is buffered per command, so a client that floods the server cannot
//! make it queue acknowledgments; a link that misbehaves is closed
//! (`budget.rs`).

use std::collections::VecDeque;

use bevy::prelude::*;
use lightyear::prelude::*;
use shared::WorldStatus;
use shared::protocol::{
    TURN_QUEUE_CAP, TurnAck, TurnAckChannel, TurnBatch, TurnCommand, TurnDirection, TurnOutcome,
    TurnRejectReason, TurnVerdict,
};
use shared::{ActionState, Arena, Drive, Life, NetParams, PlayerInput, Rider, Turn, TurnInterval};

use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;

/// An accepted command waiting for its execution tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduledTurn {
    pub seq: u64,
    pub direction: TurnDirection,
    pub generation: u128,
    /// Execution tick: the intended tick, pushed past the previous turn's.
    pub due: u32,
    /// The tick the client stamped.
    pub stamped: u32,
}

/// What `TurnQueue` needs to know about the rider that owns a link.
#[derive(Clone, Copy, Debug)]
pub struct RiderView {
    pub alive: bool,
    pub generation: u128,
    /// The rider's minimum turn interval, in ticks.
    pub interval: u16,
}

/// What became of a newly decided command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Accepted; `intended` is the tick the client stamped.
    Queued {
        turn: ScheduledTurn,
        intended: u32,
    },
    Rejected {
        seq: u64,
        reason: TurnRejectReason,
    },
}

/// Per-link turn schedule. Lives on the link entity, so it dies with the
/// connection and cannot leak turns into a later session.
#[derive(Component, Default, Debug)]
pub struct TurnQueue {
    pending: VecDeque<ScheduledTurn>,
    /// Every seq below this is decided. Seqs are monotonic for a whole
    /// connection (they do not restart with a new life).
    next_seq: u64,
    /// Generation and execution tick of the newest queued turn: the
    /// interval floor, which a new life starts afresh.
    floor: Option<(u128, u32)>,
    /// A batch arrived (or a verdict is new) since the last ack went out.
    ack_due: bool,
    /// Newest verdict not yet reported to the client.
    verdict: Option<TurnVerdict>,
    /// Every verdict since the replay recorder last looked, newest kept.
    decided: Vec<(TurnVerdict, u32)>,
}

/// Signed tick distance `a - b`; wrap-safe for any two ticks less than 2^31 apart.
fn ticks_between(a: u32, b: u32) -> i64 {
    i64::from(a.wrapping_sub(b) as i32)
}

impl TurnQueue {
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Every seq below this has been decided; the client may forget them.
    pub fn received_below(&self) -> u64 {
        self.next_seq
    }

    /// Decide one received command while the server's last simulated tick is
    /// `now` (so the first tick it can run on is `now + 1`). `None` means the
    /// seq was decided before: a redundant copy, ignored without a trace.
    pub fn receive(
        &mut self,
        cmd: TurnCommand,
        now: u32,
        rider: Option<RiderView>,
        net: &NetParams,
    ) -> Option<Decision> {
        if cmd.seq < self.next_seq {
            return None;
        }
        // Rejections are final too, or the client would resend them forever.
        self.next_seq = cmd.seq.saturating_add(1);
        let decision = match self.schedule(cmd, now, rider, net) {
            Ok(turn) => Decision::Queued {
                turn,
                intended: cmd.tick,
            },
            Err(reason) => {
                self.note_verdict(cmd.seq, cmd.tick, TurnOutcome::Rejected { reason });
                Decision::Rejected {
                    seq: cmd.seq,
                    reason,
                }
            }
        };
        Some(decision)
    }

    fn schedule(
        &mut self,
        cmd: TurnCommand,
        now: u32,
        rider: Option<RiderView>,
        net: &NetParams,
    ) -> Result<ScheduledTurn, TurnRejectReason> {
        let rider = rider.ok_or(TurnRejectReason::NotEligible)?;
        if cmd.generation != rider.generation {
            return Err(TurnRejectReason::StaleLife);
        }
        if !rider.alive {
            return Err(TurnRejectReason::NotAlive);
        }
        if ticks_between(cmd.tick, now) > i64::from(net.max_lead_ticks) {
            return Err(TurnRejectReason::TooFarAhead);
        }
        let interval = u32::from(rider.interval.max(1));
        let earliest = self
            .floor
            .filter(|(generation, _)| *generation == cmd.generation)
            .map(|(_, due)| due.wrapping_add(interval));
        let due = match earliest {
            Some(earliest) if ticks_between(cmd.tick, earliest) < 0 => earliest,
            _ => cmd.tick,
        };
        if ticks_between(due, cmd.tick) > i64::from(net.late_window_ticks) {
            return Err(TurnRejectReason::TooSoon);
        }
        if self.pending.len() >= net.queue_cap as usize {
            return Err(TurnRejectReason::QueueFull);
        }
        let turn = ScheduledTurn {
            seq: cmd.seq,
            direction: cmd.direction,
            generation: cmd.generation,
            due,
            stamped: cmd.tick,
        };
        self.pending.push_back(turn);
        self.floor = Some((cmd.generation, due));
        Ok(turn)
    }

    /// Take what happens on tick `now`: turns that missed the late window
    /// (to be rejected) and at most one turn to execute.
    pub fn poll(
        &mut self,
        now: u32,
        net: &NetParams,
    ) -> (Vec<ScheduledTurn>, Option<ScheduledTurn>) {
        let mut expired = Vec::new();
        while let Some(head) = self.pending.front().copied() {
            let lateness = ticks_between(now, head.due);
            if lateness < 0 {
                break;
            }
            self.pending.pop_front();
            if lateness > i64::from(net.late_window_ticks) {
                expired.push(head);
            } else {
                return (expired, Some(head));
            }
        }
        (expired, None)
    }

    /// Put back a turn [`Self::poll`] gave out that cannot run yet (its rider
    /// is still in its cooldown): it stays first and keeps its late window.
    pub fn hold(&mut self, turn: ScheduledTurn) {
        self.pending.push_front(turn);
    }

    /// A queued turn was rejected after all (and has left the queue): the
    /// floor falls back to the newest turn still queued. One that already ran
    /// spaces the next by the rider's cooldown instead.
    fn forget(&mut self) {
        self.floor = self.pending.back().map(|turn| (turn.generation, turn.due));
    }

    /// Remove turns the current rider state can no longer execute: all of them
    /// when it is dead, otherwise those from another life.
    pub fn remove_invalid(&mut self, rider: RiderView) -> Vec<(ScheduledTurn, TurnRejectReason)> {
        let mut removed = Vec::new();
        self.pending.retain(|turn| {
            let reason = if !rider.alive {
                TurnRejectReason::NotAlive
            } else if turn.generation != rider.generation {
                TurnRejectReason::StaleLife
            } else {
                return true;
            };
            removed.push((*turn, reason));
            false
        });
        removed
    }

    /// A batch arrived: answer it, even when every command in it was already
    /// decided, so a lost ack is repaired by the next copy.
    pub fn mark_received(&mut self) {
        self.ack_due = true;
    }

    /// Remember the newest outcome for the next ack (older ones are
    /// superseded: acks are diagnostics, not a delivery channel).
    pub fn note_verdict(&mut self, seq: u64, stamped: u32, outcome: TurnOutcome) {
        let verdict = TurnVerdict { seq, outcome };
        self.verdict = Some(verdict);
        self.ack_due = true;
        // Bounded: nobody drains it when replays are off.
        if self.decided.len() >= 2 * TURN_QUEUE_CAP {
            self.decided.remove(0);
        }
        self.decided.push((verdict, stamped));
    }

    /// The verdicts since the last call, each with its command's stamp,
    /// oldest first.
    pub fn take_decided(&mut self) -> Vec<(TurnVerdict, u32)> {
        std::mem::take(&mut self.decided)
    }

    /// The ack to send now, if any; clears the pending state.
    pub fn take_ack(&mut self) -> Option<TurnAck> {
        std::mem::take(&mut self.ack_due).then(|| TurnAck {
            received_below: self.next_seq,
            newest: self.verdict.take(),
        })
    }
}

/// Opt-in diagnostics: insert this resource to record every command's fate
/// (the headless network harness does; the production server does not).
#[derive(Resource, Default, Debug)]
pub struct TurnLog(pub Vec<TurnEvent>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnEvent {
    pub link: Entity,
    pub seq: u64,
    /// Server `LocalTimeline` tick when this happened.
    pub server_tick: u32,
    pub kind: TurnEventKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEventKind {
    /// Accepted at receipt; `intended` is the tick the client stamped.
    Queued {
        intended: u32,
        due: u32,
    },
    /// Written to the rider's `ActionState` for `server_tick`.
    Applied {
        due: u32,
    },
    Rejected(TurnRejectReason),
}

/// The `outcome` label of a command's fate (`metric::TURNS_TOTAL`).
fn outcome_label(kind: TurnEventKind) -> &'static str {
    match kind {
        TurnEventKind::Queued { .. } => "queued",
        TurnEventKind::Applied { .. } => "applied",
        TurnEventKind::Rejected(reason) => match reason {
            TurnRejectReason::StaleLife => "stale_life",
            TurnRejectReason::NotAlive => "not_alive",
            TurnRejectReason::QueueFull => "queue_full",
            TurnRejectReason::TooFarAhead => "too_far_ahead",
            TurnRejectReason::TooLate => "too_late",
            TurnRejectReason::NotEligible => "not_eligible",
            TurnRejectReason::TooSoon => "too_soon",
        },
    }
}

/// Every command's fate goes through here: counted, and logged when a
/// [`TurnLog`] is present.
fn note(
    log: &mut Option<ResMut<TurnLog>>,
    link: Entity,
    seq: u64,
    server_tick: u32,
    kind: TurnEventKind,
) {
    let outcome = outcome_label(kind);
    metrics::counter!(crate::stats::metric::TURNS_TOTAL, crate::stats::label::OUTCOME => outcome)
        .increment(1);
    if let Some(log) = log {
        log.0.push(TurnEvent {
            link,
            seq,
            server_tick,
            kind,
        });
    }
}

/// Record a rejection that happened after receipt (expiry, death) and report
/// it in the next ack.
fn reject_queued(
    log: &mut Option<ResMut<TurnLog>>,
    queue: &mut TurnQueue,
    link: Entity,
    turn: ScheduledTurn,
    server_tick: u32,
    reason: TurnRejectReason,
) {
    let seq = turn.seq;
    debug!(?link, seq, server_tick, ?reason, "Turn rejected");
    note(log, link, seq, server_tick, TurnEventKind::Rejected(reason));
    queue.forget();
    queue.note_verdict(seq, turn.stamped, TurnOutcome::Rejected { reason });
}

/// The room's turn timing: the Arena's [`NetParams`], the compiled defaults
/// while there is no Arena (unit tests).
fn room_net(arena: &Query<&NetParams, With<Arena>>) -> NetParams {
    arena.single().copied().unwrap_or_default()
}

/// The room's minimum turn interval: the Arena's, the compiled default while
/// there is no Arena (unit tests).
fn room_interval(arena: &Query<&TurnInterval, With<Arena>>) -> TurnInterval {
    arena.single().copied().unwrap_or_default()
}

/// What the queue needs of a human rider; `None` for one with no generation
/// (a human always has one).
fn rider_view(life: &Life, interval: TurnInterval) -> Option<RiderView> {
    Some(RiderView {
        alive: life.alive,
        generation: life.generation?.0,
        interval: interval.0,
    })
}

/// Decide the commands of received `TurnBatch`es and queue the accepted ones
/// on the owning link.
///
/// PreUpdate, after `MessageSystems::Receive`: Lightyear clears receivers in
/// `Last`, even on frames without a fixed tick, so drain every frame. Ownership
/// comes from the link (no entity id in the message). A link that exceeds its
/// message or rejection budget is closed.
pub fn collect_turn_commands(
    timeline: Res<LocalTimeline>,
    time: Res<Time<Real>>,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<TurnBatch>,
            &mut TurnQueue,
            &mut LinkBudget,
            &mut SessionLease,
        ),
        With<Connected>,
    >,
    riders: Query<(&ControlledBy, &Life), With<Rider>>,
    arena: Query<&NetParams, With<Arena>>,
    intervals: Query<&TurnInterval, With<Arena>>,
    mut log: Option<ResMut<TurnLog>>,
) {
    let now = timeline.tick().0;
    let net = room_net(&arena);
    let interval = room_interval(&intervals);
    let clock = time.elapsed_secs_f64();
    for (link, mut receiver, mut queue, mut budget, mut lease) in &mut links {
        let rider = riders
            .iter()
            .find(|(controlled, ..)| controlled.owner == link)
            .and_then(|(_, life)| rider_view(life, interval));
        for mut batch in receiver.receive() {
            let oversized = batch.commands.len() > net.batch_max as usize;
            if oversized || !budget.spend(Meter::TurnBatches, 1, clock) {
                warn!(?link, oversized, "Turn message flood; closing the link");
                lease.close();
                break;
            }
            queue.mark_received();
            batch.commands.sort_by_key(|cmd| cmd.seq);
            for cmd in batch.commands {
                match queue.receive(cmd, now, rider, &net) {
                    None => {}
                    Some(Decision::Queued { turn, intended }) => {
                        debug!(
                            ?link,
                            seq = cmd.seq,
                            intended,
                            due = turn.due,
                            now,
                            "Turn queued"
                        );
                        let kind = TurnEventKind::Queued {
                            intended,
                            due: turn.due,
                        };
                        note(&mut log, link, cmd.seq, now, kind);
                    }
                    Some(Decision::Rejected { seq, reason }) => {
                        debug!(?link, seq, now, ?reason, "Turn rejected");
                        note(&mut log, link, seq, now, TurnEventKind::Rejected(reason));
                        if !budget.spend(Meter::TurnRejections, 1, clock) {
                            warn!(?link, "Too many rejected turns; closing the link");
                            lease.close();
                        }
                    }
                }
            }
            if lease.is_closing() {
                break;
            }
        }
    }
}

/// Write each human rider's turn for this tick: `None`, or the one turn
/// scheduled for it. The brake stays as Lightyear's input buffer delivered it:
/// a held state, repeated on a gap.
///
/// FixedUpdate, before `simulate_riders` and therefore after Lightyear's
/// `UpdateActionState` (FixedPreUpdate), whose turn this overrides. A bot's
/// rider has no `ControlledBy` and keeps its own input.
pub fn apply_turn_commands(
    timeline: Res<LocalTimeline>,
    mut links: Query<&mut TurnQueue>,
    mut riders: Query<(&ControlledBy, &Life, &Drive, &mut ActionState<PlayerInput>), With<Rider>>,
    arena: Query<&NetParams, With<Arena>>,
    intervals: Query<&TurnInterval, With<Arena>>,
    mut log: Option<ResMut<TurnLog>>,
    statuses: Query<&WorldStatus>,
) {
    // A paused mode runs no sim, so a cooldown never ends: a turn must still
    // reach the mode.
    let paused = statuses.iter().any(|status| status.paused);
    let now = timeline.tick().0;
    let net = room_net(&arena);
    let interval = room_interval(&intervals);
    for (controlled, life, drive, mut action) in &mut riders {
        action.0.turn = Turn::None;
        let link = controlled.owner;
        let Ok(mut queue) = links.get_mut(link) else {
            continue;
        };
        let Some(view) = rider_view(life, interval) else {
            continue;
        };
        for (turn, reason) in queue.remove_invalid(view) {
            reject_queued(&mut log, &mut queue, link, turn, now, reason);
        }
        let (expired, due) = queue.poll(now, &net);
        for turn in expired {
            let reason = TurnRejectReason::TooLate;
            reject_queued(&mut log, &mut queue, link, turn, now, reason);
        }
        if let Some(turn) = due {
            if drive.cooldown > 0 && !paused {
                // The previous turn ran late: this one waits for the sim.
                queue.hold(turn);
                continue;
            }
            action.0.turn = turn.direction.to_turn(turn.generation);
            debug!(?link, seq = turn.seq, due = turn.due, now, "Turn applied");
            note(
                &mut log,
                link,
                turn.seq,
                now,
                TurnEventKind::Applied { due: turn.due },
            );
            let outcome = TurnOutcome::Applied { server_tick: now };
            queue.note_verdict(turn.seq, turn.stamped, outcome);
        }
    }
}

/// Send each link's pending ack: at most one small unreliable message per link
/// per frame, whatever the client sent.
pub fn send_turn_acks(mut links: Query<(&mut TurnQueue, &mut MessageSender<TurnAck>)>) {
    for (mut queue, mut sender) in &mut links {
        if let Some(ack) = queue.take_ack() {
            sender.send::<TurnAckChannel>(ack);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::LifeGeneration;
    use shared::protocol::{TURN_LATE_WINDOW_TICKS, TURN_MAX_LEAD_TICKS, TURN_QUEUE_CAP};

    const NET: NetParams = NetParams::DEFAULT;
    const GEN: u128 = 7;
    /// A rider in a room that allows a turn every tick: the queue mechanics
    /// without the interval.
    const ALIVE: RiderView = RiderView {
        alive: true,
        generation: GEN,
        interval: 1,
    };
    /// The default room: 12 ticks between turns.
    const SPACED: RiderView = RiderView {
        interval: 12,
        ..ALIVE
    };

    fn cmd(seq: u64, tick: u32) -> TurnCommand {
        TurnCommand {
            seq,
            direction: TurnDirection::Left,
            generation: GEN,
            tick,
        }
    }

    /// Receive one command; `Ok(due)` if queued, `Err(None)` if it was a
    /// redundant copy, `Err(Some(reason))` if rejected.
    fn admit(
        queue: &mut TurnQueue,
        seq: u64,
        tick: u32,
        now: u32,
    ) -> Result<u32, Option<TurnRejectReason>> {
        admit_for(queue, seq, tick, now, ALIVE)
    }

    fn admit_for(
        queue: &mut TurnQueue,
        seq: u64,
        tick: u32,
        now: u32,
        rider: RiderView,
    ) -> Result<u32, Option<TurnRejectReason>> {
        match queue.receive(cmd(seq, tick), now, Some(rider), &NET) {
            Some(Decision::Queued { turn, .. }) => Ok(turn.due),
            Some(Decision::Rejected { reason, .. }) => Err(Some(reason)),
            None => Err(None),
        }
    }

    #[test]
    fn early_command_waits_for_its_tick() {
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 110, 100), Ok(110));
        for now in 101..110 {
            assert_eq!(queue.poll(now, &NET), (vec![], None));
        }
        let (expired, due) = queue.poll(110, &NET);
        assert!(expired.is_empty());
        assert_eq!(due.map(|t| t.seq), Some(0));
        assert!(queue.is_empty());
    }

    #[test]
    fn spaced_commands_run_in_order_one_per_interval() {
        let mut queue = TurnQueue::default();
        for seq in 0..3 {
            let tick = 110 + 12 * seq as u32;
            assert_eq!(admit_for(&mut queue, seq, tick, 100, SPACED), Ok(tick));
        }
        let ran: Vec<(u32, u64)> = (100..150)
            .filter_map(|now| queue.poll(now, &NET).1.map(|t| (now, t.seq)))
            .collect();
        assert_eq!(ran, [(110, 0), (122, 1), (134, 2)]);
    }

    #[test]
    fn close_stamps_are_spaced_and_those_too_close_rejected() {
        let mut queue = TurnQueue::default();
        assert_eq!(admit_for(&mut queue, 0, 110, 100, SPACED), Ok(110));
        // Pushed a whole interval: just within the late window.
        assert_eq!(admit_for(&mut queue, 1, 110, 100, SPACED), Ok(122));
        // Would run 23 ticks after its stamp: rejected, the floor stays.
        assert_eq!(
            admit_for(&mut queue, 2, 111, 100, SPACED),
            Err(Some(TurnRejectReason::TooSoon))
        );
        assert_eq!(admit_for(&mut queue, 3, 134, 100, SPACED), Ok(134));
        // A turn every tick: a same-tick burst runs on consecutive ticks.
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 110, 100), Ok(110));
        assert_eq!(admit(&mut queue, 1, 110, 100), Ok(111));
        assert_eq!(admit(&mut queue, 2, 110, 100), Ok(112));
    }

    #[test]
    fn a_resync_that_relabels_stamps_delays_a_turn_but_never_loses_it() {
        // An honest press made one interval after turn 0, its stamp moved 11
        // ticks back by a timeline resync on the client.
        let mut queue = TurnQueue::default();
        assert_eq!(admit_for(&mut queue, 0, 1000, 990, SPACED), Ok(1000));
        assert_eq!(admit_for(&mut queue, 1, 1001, 990, SPACED), Ok(1012));
    }

    #[test]
    fn a_late_turn_pushes_the_next_one_by_the_interval() {
        let mut queue = TurnQueue::default();
        // Intended 110 but arriving at 118: it runs on 119. The queue spaces
        // the next one from 110; the rider's cooldown (see
        // `a_due_turn_waits_while_the_rider_is_in_its_cooldown`) then holds it
        // until one interval after 119.
        assert_eq!(admit_for(&mut queue, 0, 110, 118, SPACED), Ok(110));
        assert_eq!(queue.poll(119, &NET).1.map(|t| t.seq), Some(0));
        assert_eq!(admit_for(&mut queue, 1, 122, 119, SPACED), Ok(122));
        assert_eq!(queue.poll(122, &NET).1.map(|t| t.seq), Some(1));
    }

    #[test]
    fn a_turn_rejected_after_receipt_does_not_make_the_next_too_soon() {
        let mut queue = TurnQueue::default();
        assert_eq!(admit_for(&mut queue, 0, 110, 100, SPACED), Ok(110));
        let link = Entity::PLACEHOLDER;
        let (expired, _) = queue.poll(110 + TURN_LATE_WINDOW_TICKS + 1, &NET);
        assert_eq!(expired.len(), 1);
        reject_queued(
            &mut None,
            &mut queue,
            link,
            expired[0],
            123,
            TurnRejectReason::TooLate,
        );
        // The client's correction lets it turn again sooner than 122.
        assert_eq!(admit_for(&mut queue, 1, 115, 100, SPACED), Ok(115));
    }

    #[test]
    fn late_within_window_runs_on_first_free_tick_beyond_is_rejected() {
        let mut queue = TurnQueue::default();
        // Intended 100, received while the server is at 105: runs at once.
        assert_eq!(admit(&mut queue, 0, 100, 105), Ok(100));
        assert_eq!(queue.poll(106, &NET).1.map(|t| t.seq), Some(0));
        // Intended 110, but the first chance is 110 + window + 1.
        assert_eq!(admit(&mut queue, 1, 110, 100), Ok(110));
        let now = 110 + TURN_LATE_WINDOW_TICKS + 1;
        let (expired, due) = queue.poll(now, &NET);
        assert_eq!(expired.iter().map(|t| t.seq).collect::<Vec<_>>(), vec![1]);
        assert!(due.is_none());
    }

    #[test]
    fn expired_head_does_not_block_a_runnable_follower() {
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 100, 99), Ok(100));
        assert_eq!(admit(&mut queue, 1, 105, 99), Ok(105));
        let (expired, due) = queue.poll(100 + TURN_LATE_WINDOW_TICKS + 1, &NET);
        assert_eq!(expired.len(), 1);
        assert_eq!(due.map(|t| t.seq), Some(1));
        assert!(queue.is_empty());
    }

    #[test]
    fn redundant_copies_are_silent_and_never_execute_twice() {
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 5, 110, 100), Ok(110));
        // The same command in every following batch: no decision, no effect.
        for _ in 0..100 {
            assert_eq!(admit(&mut queue, 5, 110, 100), Err(None));
        }
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.received_below(), 6);
        // A rejected command is decided as well: its copies stay silent.
        let too_far = 100 + TURN_MAX_LEAD_TICKS as u32 + 1;
        assert_eq!(
            admit(&mut queue, 6, too_far, 100),
            Err(Some(TurnRejectReason::TooFarAhead))
        );
        assert_eq!(admit(&mut queue, 6, too_far, 100), Err(None));
        assert_eq!(queue.received_below(), 7);
    }

    #[test]
    fn a_batch_is_processed_in_seq_order_and_gaps_are_skipped() {
        // The client repeats everything unacked, so seq 1 normally rides with
        // seq 2; the server decides in ascending order whatever the wire order.
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 110, 100), Ok(110));
        assert_eq!(admit(&mut queue, 1, 111, 100), Ok(111));
        assert_eq!(admit(&mut queue, 2, 112, 100), Ok(112));
        // Seq 3 and 4 were given up by the client; 5 still runs normally.
        assert_eq!(admit(&mut queue, 5, 120, 100), Ok(120));
        assert_eq!(queue.received_below(), 6);
        // An older batch arriving late only holds decided commands.
        assert_eq!(admit(&mut queue, 2, 110, 100), Err(None));
        assert_eq!(admit(&mut queue, 1, 110, 100), Err(None));
    }

    #[test]
    fn ack_is_cumulative_coalesced_and_sent_only_when_something_arrived() {
        let mut queue = TurnQueue::default();
        assert!(queue.take_ack().is_none());
        queue.mark_received();
        assert_eq!(
            queue.take_ack(),
            Some(TurnAck {
                received_below: 0,
                newest: None
            })
        );
        assert!(queue.take_ack().is_none(), "one ack per arrival");
        assert_eq!(admit(&mut queue, 0, 110, 100), Ok(110));
        queue.note_verdict(0, 110, TurnOutcome::Applied { server_tick: 110 });
        queue.note_verdict(
            1,
            110,
            TurnOutcome::Rejected {
                reason: TurnRejectReason::TooLate,
            },
        );
        let ack = queue.take_ack().unwrap();
        assert_eq!(ack.received_below, 1);
        assert_eq!(ack.newest.map(|v| v.seq), Some(1), "newest verdict wins");
        // A redundant batch re-triggers the ack so a lost one is repaired.
        queue.mark_received();
        assert_eq!(queue.take_ack().unwrap().newest, None);
    }

    #[test]
    fn client_ticks_are_bounded_and_cannot_backdate_execution() {
        let mut queue = TurnQueue::default();
        let far = 100 + TURN_MAX_LEAD_TICKS as u32;
        assert_eq!(
            admit(&mut queue, 0, far + 1, 100),
            Err(Some(TurnRejectReason::TooFarAhead))
        );
        assert_eq!(
            admit(&mut queue, 1, 100 + i32::MAX as u32, 100),
            Err(Some(TurnRejectReason::TooFarAhead))
        );
        assert_eq!(admit(&mut queue, 2, far, 100), Ok(far));
        // A backdated stamp is only "late": it still waits for the next tick
        // the server simulates, never an already-simulated one.
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 0, 100), Ok(0));
        let (expired, due) = queue.poll(101, &NET);
        assert_eq!(expired.len(), 1);
        assert!(due.is_none());
    }

    #[test]
    fn tick_arithmetic_survives_wraparound() {
        assert_eq!(ticks_between(5, u32::MAX - 4), 10);
        assert_eq!(ticks_between(u32::MAX - 4, 5), -10);
        let mut queue = TurnQueue::default();
        let now = u32::MAX - 2;
        let at = |ahead: u32| now.wrapping_add(ahead);
        // Intended 3 ticks ahead, past the wrap: not "far in the past".
        assert_eq!(admit(&mut queue, 0, at(3), now), Ok(at(3)));
        // The interval check and floor also work across the wrap.
        assert_eq!(admit_for(&mut queue, 1, at(8), now, SPACED), Ok(at(15)));
        assert_eq!(
            admit_for(&mut queue, 2, at(9), now, SPACED),
            Err(Some(TurnRejectReason::TooSoon))
        );
        assert_eq!(queue.poll(at(2), &NET), (vec![], None));
        assert_eq!(queue.poll(at(3), &NET).1.map(|t| t.seq), Some(0));
        assert_eq!(queue.poll(at(15), &NET).1.map(|t| t.seq), Some(1));
    }

    #[test]
    fn rider_state_gates_admission_and_execution() {
        let mut queue = TurnQueue::default();
        let dead = RiderView {
            alive: false,
            ..ALIVE
        };
        let other_life = RiderView {
            generation: GEN + 1,
            ..ALIVE
        };
        let rejected = |queue: &mut TurnQueue, seq, rider| match queue.receive(
            cmd(seq, 110),
            100,
            rider,
            &NET,
        ) {
            Some(Decision::Rejected { reason, .. }) => Some(reason),
            _ => None,
        };
        assert_eq!(
            rejected(&mut queue, 0, None),
            Some(TurnRejectReason::NotEligible)
        );
        assert_eq!(
            rejected(&mut queue, 1, Some(dead)),
            Some(TurnRejectReason::NotAlive)
        );
        assert_eq!(
            rejected(&mut queue, 2, Some(other_life)),
            Some(TurnRejectReason::StaleLife)
        );
        assert_eq!(admit(&mut queue, 3, 110, 100), Ok(110));
        let removed = queue.remove_invalid(other_life);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].1, TurnRejectReason::StaleLife);
        assert_eq!(admit(&mut queue, 4, 120, 100), Ok(120));
        assert_eq!(queue.remove_invalid(dead)[0].1, TurnRejectReason::NotAlive);
        assert!(queue.is_empty());
    }

    #[test]
    fn new_life_restarts_the_floor_but_seqs_keep_counting() {
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 9, 110, 100), Ok(110));
        let next = RiderView {
            generation: GEN + 1,
            ..ALIVE
        };
        let first = TurnCommand {
            generation: GEN + 1,
            ..cmd(10, 100)
        };
        let due = match queue.receive(first, 100, Some(next), &NET) {
            Some(Decision::Queued { turn, .. }) => turn.due,
            other => panic!("expected the first turn of a new life to queue: {other:?}"),
        };
        assert_eq!(due, 100, "not pushed behind the old life's last turn");
    }

    #[test]
    fn queue_cap_rejects_new_commands_without_dropping_accepted_ones() {
        let mut queue = TurnQueue::default();
        for seq in 0..TURN_QUEUE_CAP as u64 {
            assert!(admit(&mut queue, seq, 100 + seq as u32, 100).is_ok());
        }
        assert_eq!(
            admit(&mut queue, 99, 100 + TURN_QUEUE_CAP as u32, 100),
            Err(Some(TurnRejectReason::QueueFull))
        );
        assert_eq!(queue.len(), TURN_QUEUE_CAP);
    }

    #[test]
    fn verdicts_follow_a_non_default_late_window() {
        let net = NetParams {
            late_window_ticks: 6,
            ..NET
        };
        // Late by 7 ticks: within the default window of 12, beyond 6.
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 110, 100), Ok(110));
        let (expired, due) = queue.poll(110 + 7, &net);
        assert_eq!(expired.len(), 1);
        assert!(due.is_none());
        let mut queue = TurnQueue::default();
        assert_eq!(admit(&mut queue, 0, 110, 100), Ok(110));
        assert_eq!(queue.poll(110 + 6, &net).1.map(|t| t.seq), Some(0));
        // The interval floor pushes a stamp 11 ticks past it: too soon at 6.
        let mut queue = TurnQueue::default();
        let receive = |queue: &mut TurnQueue, seq, tick| match queue.receive(
            cmd(seq, tick),
            100,
            Some(SPACED),
            &net,
        ) {
            Some(Decision::Queued { turn, .. }) => Ok(turn.due),
            Some(Decision::Rejected { reason, .. }) => Err(reason),
            None => panic!("decided twice"),
        };
        assert_eq!(receive(&mut queue, 0, 110), Ok(110));
        assert_eq!(receive(&mut queue, 1, 111), Err(TurnRejectReason::TooSoon));
    }

    #[test]
    fn verdicts_follow_a_non_default_queue_cap_and_lead() {
        let net = NetParams {
            queue_cap: 3,
            max_lead_ticks: 10,
            ..NET
        };
        let mut queue = TurnQueue::default();
        let receive = |queue: &mut TurnQueue, seq: u64, tick: u32| match queue.receive(
            cmd(seq, tick),
            100,
            Some(ALIVE),
            &net,
        ) {
            Some(Decision::Queued { .. }) => None,
            Some(Decision::Rejected { reason, .. }) => Some(reason),
            None => panic!("decided twice"),
        };
        for seq in 0..3 {
            assert_eq!(receive(&mut queue, seq, 100 + seq as u32), None);
        }
        assert_eq!(
            receive(&mut queue, 3, 103),
            Some(TurnRejectReason::QueueFull)
        );
        assert_eq!(queue.len(), 3);
        queue = TurnQueue::default();
        assert_eq!(receive(&mut queue, 0, 110), None);
        assert_eq!(
            receive(&mut queue, 1, 111),
            Some(TurnRejectReason::TooFarAhead)
        );
    }

    #[test]
    fn the_arena_net_params_reach_the_systems() {
        let mut app = App::new();
        app.init_resource::<LocalTimeline>();
        app.add_systems(Update, apply_turn_commands);
        app.world_mut().spawn((
            Arena,
            NetParams {
                late_window_ticks: 2,
                ..NET
            },
        ));
        let link = app.world_mut().spawn(TurnQueue::default()).id();
        let rider = app
            .world_mut()
            .spawn((
                Rider,
                ControlledBy {
                    owner: link,
                    lifetime: Lifetime::SessionBased,
                },
                Life::living(Some(LifeGeneration(GEN))),
                Drive::default(),
                ActionState(PlayerInput::default()),
            ))
            .id();
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(100);
        let mut queue = app.world_mut().get_mut::<TurnQueue>(link).unwrap();
        queue.receive(cmd(0, 101), 100, Some(ALIVE), &NET).unwrap();
        // Three ticks past the stamp: the default window would still run it.
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(4);
        app.update();
        let action = app.world().get::<ActionState<PlayerInput>>(rider).unwrap();
        assert_eq!(action.0, PlayerInput::default());
        let ack = app
            .world_mut()
            .get_mut::<TurnQueue>(link)
            .unwrap()
            .take_ack()
            .unwrap();
        assert_eq!(
            ack.newest.map(|v| v.outcome),
            Some(TurnOutcome::Rejected {
                reason: TurnRejectReason::TooLate
            })
        );
    }

    #[test]
    fn apply_overwrites_native_input_every_tick() {
        let mut app = App::new();
        app.init_resource::<LocalTimeline>();
        app.add_systems(Update, apply_turn_commands);
        let link = app.world_mut().spawn(TurnQueue::default()).id();
        let rider = app
            .world_mut()
            .spawn((
                Rider,
                ControlledBy {
                    owner: link,
                    lifetime: Lifetime::SessionBased,
                },
                Life::living(Some(LifeGeneration(GEN))),
                Drive::default(),
                // Lightyear's last-input fallback has just repeated a turn.
                ActionState(PlayerInput::from(Turn::LeftFor(GEN))),
            ))
            .id();
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(110);
        app.update();
        assert_eq!(
            app.world()
                .get::<ActionState<PlayerInput>>(rider)
                .unwrap()
                .0,
            PlayerInput::default()
        );
        let mut queue = app.world_mut().get_mut::<TurnQueue>(link).unwrap();
        queue.receive(cmd(0, 111), 110, Some(ALIVE), &NET).unwrap();
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(1);
        app.update();
        assert_eq!(
            app.world()
                .get::<ActionState<PlayerInput>>(rider)
                .unwrap()
                .0,
            PlayerInput::from(Turn::LeftFor(GEN))
        );
        // The execution is reported in the next ack.
        let ack = app
            .world_mut()
            .get_mut::<TurnQueue>(link)
            .unwrap()
            .take_ack()
            .unwrap();
        assert_eq!(
            ack.newest,
            Some(TurnVerdict {
                seq: 0,
                outcome: TurnOutcome::Applied { server_tick: 111 }
            })
        );
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(1);
        app.update();
        assert_eq!(
            app.world()
                .get::<ActionState<PlayerInput>>(rider)
                .unwrap()
                .0,
            PlayerInput::default()
        );
    }

    /// The override owns the turn only: the held brake Lightyear delivered
    /// stays, with or without a turn this tick.
    #[test]
    fn apply_keeps_the_native_brake() {
        let mut app = App::new();
        app.init_resource::<LocalTimeline>();
        app.add_systems(Update, apply_turn_commands);
        let link = app.world_mut().spawn(TurnQueue::default()).id();
        let held = PlayerInput {
            turn: Turn::LeftFor(GEN),
            brake: true,
            ..PlayerInput::default()
        };
        let rider = app
            .world_mut()
            .spawn((
                Rider,
                ControlledBy {
                    owner: link,
                    lifetime: Lifetime::SessionBased,
                },
                Life::living(Some(LifeGeneration(GEN))),
                Drive::default(),
                ActionState(held),
            ))
            .id();
        let input = |app: &App| {
            app.world()
                .get::<ActionState<PlayerInput>>(rider)
                .unwrap()
                .0
        };
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(110);
        app.update();
        assert_eq!(
            input(&app),
            PlayerInput {
                turn: Turn::None,
                brake: true,
                ..PlayerInput::default()
            }
        );
        let mut queue = app.world_mut().get_mut::<TurnQueue>(link).unwrap();
        queue.receive(cmd(0, 111), 110, Some(ALIVE), &NET).unwrap();
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(1);
        app.update();
        assert_eq!(input(&app), held);
    }

    #[test]
    fn a_due_turn_waits_while_the_rider_is_in_its_cooldown() {
        let mut app = App::new();
        app.init_resource::<LocalTimeline>();
        app.add_systems(Update, apply_turn_commands);
        let link = app.world_mut().spawn(TurnQueue::default()).id();
        let rider = app
            .world_mut()
            .spawn((
                Rider,
                ControlledBy {
                    owner: link,
                    lifetime: Lifetime::SessionBased,
                },
                Life::living(Some(LifeGeneration(GEN))),
                // The previous turn ran late: two ticks of cooldown are left.
                Drive {
                    cooldown: 2,
                    ..Drive::default()
                },
                ActionState(PlayerInput::default()),
            ))
            .id();
        app.world_mut()
            .resource_mut::<LocalTimeline>()
            .apply_delta(110);
        let mut queue = app.world_mut().get_mut::<TurnQueue>(link).unwrap();
        queue.receive(cmd(0, 111), 110, Some(SPACED), &NET).unwrap();
        let mut inputs = Vec::new();
        for _ in 0..3 {
            app.world_mut()
                .resource_mut::<LocalTimeline>()
                .apply_delta(1);
            app.update();
            inputs.push(
                app.world()
                    .get::<ActionState<PlayerInput>>(rider)
                    .unwrap()
                    .0,
            );
            // The sim counts the cooldown down.
            let mut drive = app.world_mut().get_mut::<Drive>(rider).unwrap();
            drive.cooldown = drive.cooldown.saturating_sub(1);
        }
        assert_eq!(
            inputs,
            [
                PlayerInput::default(),
                PlayerInput::default(),
                PlayerInput::from(Turn::LeftFor(GEN))
            ]
        );
    }
}
