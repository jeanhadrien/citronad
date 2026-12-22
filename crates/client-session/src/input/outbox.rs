//! Redundant turn delivery, client side.
//!
//! Every turn command stays in the [`TurnOutbox`] until the server reports it
//! decided, and *all* of the outbox goes out in every `TurnBatch` (one per
//! client tick while it is non-empty). A lost packet is therefore repaired by
//! the next tick's packet, 8 ms later, instead of by a reliable-channel resend
//! a round trip and a half later. The server drops the copies it has already
//! decided, so redundancy costs bandwidth only: a few dozen bytes per tick for
//! about one round trip after each press.
//!
//! The stamps are labels on Lightyear's input timeline, which a resync
//! (`SyncEvent`) relabels by a tick delta without re-simulating anything.
//! [`follow_timeline_resync`] moves every stamp in the outbox by that delta, so
//! the age-based prune and the stamps agree with the new labeling, and Lightyear's own
//! prediction/input histories (which it shifts by the same delta) still line
//! up with what the server is asked to do. Commands the server decided before
//! the resync keep their old stamp there (the shifted copies are dropped as
//! already decided): such a turn runs once, at the old label, and the client
//! corrects it by rollback like any late turn. Never lost, never doubled.

use std::collections::VecDeque;

use bevy::prelude::*;
use lightyear::prelude::{
    Client, Connected, LocalTimeline, LocalTimelineShift, MessageSender, Tick,
};
use shared::protocol::{TurnBatch, TurnChannel, TurnCommand};
use shared::{Arena, NetParams};

use super::keyboard::TurnAckState;

/// Commands the server has not yet reported as decided, oldest first. Because
/// the server acknowledges a prefix ("everything below N"), this is always a
/// contiguous run of sequence numbers.
///
/// Its size (`batch_max`) and how long a command is repeated (`resend_ticks`)
/// are the room's [`NetParams`], followed from the replicated Arena by
/// [`follow_room_net`]; the compiled defaults until the Arena arrives.
#[derive(Resource, Default, Debug)]
pub struct TurnOutbox {
    unacked: VecDeque<TurnCommand>,
    last_sent_tick: Option<u32>,
    /// Stamp of the newest command, decided or not.
    last_stamp: Option<u32>,
    net: NetParams,
}

impl TurnOutbox {
    /// Adopt the room's turn timing. A smaller `batch_max` gives up the oldest
    /// commands at once.
    pub fn set_net(&mut self, net: NetParams) {
        self.net = net;
        while self.unacked.len() > net.batch_max as usize {
            self.unacked.pop_front();
        }
    }

    pub fn net(&self) -> NetParams {
        self.net
    }

    pub fn len(&self) -> usize {
        self.unacked.len()
    }

    pub fn is_empty(&self) -> bool {
        self.unacked.is_empty()
    }

    /// The unacknowledged commands from `seq` on, oldest first.
    pub fn since(&self, seq: u64) -> impl Iterator<Item = TurnCommand> + '_ {
        self.unacked
            .iter()
            .copied()
            .filter(move |command| command.seq >= seq)
    }

    /// Intended ticks of the unacknowledged commands, oldest first.
    pub fn stamps(&self) -> impl Iterator<Item = u32> + '_ {
        self.unacked.iter().map(|command| command.tick)
    }

    /// `(seq, stamp)` of the commands an ack with `received_below` decides,
    /// read before [`Self::acknowledge`] drops them.
    pub fn decided(&self, received_below: u64) -> impl Iterator<Item = (u64, u32)> + '_ {
        self.unacked
            .iter()
            .take_while(move |command| command.seq < received_below)
            .map(|command| (command.seq, command.tick))
    }

    /// Whether a turn stamped `tick` keeps `interval` ticks from the newest
    /// one. With input delay that turn may still wait to be simulated, so the
    /// rider's cooldown does not show it yet.
    pub fn spaced(&self, tick: u32, interval: u16) -> bool {
        self.last_stamp
            .is_none_or(|last| Tick(tick) - Tick(last) >= i32::from(interval))
    }

    /// Add a freshly pressed command. A full outbox (the server has been silent
    /// for a whole batch worth of presses) gives up on its oldest command.
    pub fn push(&mut self, command: TurnCommand) {
        self.last_stamp = Some(command.tick);
        let cap = self.net.batch_max as usize;
        if cap == 0 {
            return;
        }
        while self.unacked.len() >= cap {
            self.unacked.pop_front();
        }
        self.unacked.push_back(command);
    }

    /// The server has decided every command below `received_below`.
    pub fn acknowledge(&mut self, received_below: u64) {
        while self
            .unacked
            .front()
            .is_some_and(|command| command.seq < received_below)
        {
            self.unacked.pop_front();
        }
    }

    /// The timeline was relabelled by `delta` ticks: renumber every stamp the
    /// same way, so the outbox keeps meaning "the tick the client predicted
    /// this turn at" in the new labeling.
    pub fn shift_ticks(&mut self, delta: i32) {
        let shift = |tick: u32| (Tick(tick) + delta).0;
        for command in &mut self.unacked {
            command.tick = shift(command.tick);
        }
        self.last_stamp = self.last_stamp.map(shift);
        // A batch already went out under the old labeling; the new tick that
        // happens to equal the old one is a different tick.
        self.last_sent_tick = None;
    }

    /// The batch to send at client tick `now`: everything still unacked, at
    /// most once per tick. Commands stamped more than `resend_ticks` ago
    /// are dropped first; for a lead up to `resend_ticks` minus the late
    /// window the server would reject them as too late anyway.
    pub fn batch(&mut self, now: u32) -> Option<TurnBatch> {
        self.unacked
            .retain(|command| Tick(now) - Tick(command.tick) <= self.net.resend_ticks as i32);
        if self.unacked.is_empty() || self.last_sent_tick == Some(now) {
            return None;
        }
        self.last_sent_tick = Some(now);
        Some(TurnBatch {
            commands: self.unacked.iter().copied().collect(),
        })
    }
}

/// Follow the room's [`NetParams`] (the Arena's, replicated; the defaults
/// before it arrives): the outbox size and resend age, the stamp memory of
/// the verdicts. PreUpdate, before the input systems read them.
pub fn follow_room_net(
    arena: Query<&NetParams, With<Arena>>,
    mut outbox: ResMut<TurnOutbox>,
    mut acks: ResMut<TurnAckState>,
) {
    let net = arena.single().copied().unwrap_or_default();
    if outbox.net != net {
        outbox.set_net(net);
        acks.follow_batch_max(net.batch_max);
    }
}

/// Keep the outbox stamps in step with the input timeline (see module docs).
pub fn follow_timeline_resync(event: On<LocalTimelineShift>, mut outbox: ResMut<TurnOutbox>) {
    outbox.shift_ticks(event.delta);
}

/// Send the outbox to the server. PostUpdate, before Lightyear serializes
/// messages, so a command popped this frame leaves in this frame's packet.
pub fn send_turn_batch(
    timeline: Option<Res<LocalTimeline>>,
    mut outbox: ResMut<TurnOutbox>,
    mut senders: Query<&mut MessageSender<TurnBatch>, (With<Client>, With<Connected>)>,
) {
    let Some(timeline) = timeline else {
        return;
    };
    let Some(batch) = outbox.batch(timeline.tick().0) else {
        return;
    };
    for mut sender in &mut senders {
        sender.send::<TurnChannel>(batch.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::protocol::{TURN_BATCH_MAX, TURN_RESEND_TICKS, TurnDirection};

    fn command(seq: u64, tick: u32) -> TurnCommand {
        TurnCommand {
            seq,
            direction: TurnDirection::Left,
            generation: 1,
            tick,
        }
    }

    fn seqs(batch: &TurnBatch) -> Vec<u64> {
        batch.commands.iter().map(|c| c.seq).collect()
    }

    #[test]
    fn every_tick_repeats_all_unacked_commands_until_acknowledged() {
        let mut outbox = TurnOutbox::default();
        assert!(outbox.batch(100).is_none(), "nothing to send");
        outbox.push(command(0, 100));
        outbox.push(command(1, 103));
        assert_eq!(seqs(&outbox.batch(103).unwrap()), vec![0, 1]);
        assert!(outbox.batch(103).is_none(), "at most one batch per tick");
        assert_eq!(seqs(&outbox.batch(104).unwrap()), vec![0, 1]);
        outbox.acknowledge(1);
        assert_eq!(seqs(&outbox.batch(105).unwrap()), vec![1]);
        outbox.acknowledge(2);
        assert!(outbox.is_empty());
        assert!(outbox.batch(106).is_none());
    }

    #[test]
    fn stale_and_surplus_commands_are_dropped_so_the_batch_stays_small() {
        let mut outbox = TurnOutbox::default();
        outbox.push(command(0, 100));
        outbox.push(command(1, 100 + TURN_RESEND_TICKS));
        let now = 100 + TURN_RESEND_TICKS + 1;
        assert_eq!(seqs(&outbox.batch(now).unwrap()), vec![1]);
        for seq in 2..2 + 2 * TURN_BATCH_MAX as u64 {
            outbox.push(command(seq, now));
        }
        let batch = outbox.batch(now + 1).unwrap();
        assert_eq!(batch.commands.len(), TURN_BATCH_MAX);
        assert_eq!(
            batch.commands.last().unwrap().seq,
            1 + 2 * TURN_BATCH_MAX as u64,
            "the newest commands survive"
        );
    }

    #[test]
    fn the_outbox_follows_the_replicated_net_params() {
        let mut app = App::new();
        app.init_resource::<TurnOutbox>();
        app.init_resource::<TurnAckState>();
        app.add_systems(Update, follow_room_net);
        app.update();
        assert_eq!(
            app.world().resource::<TurnOutbox>().net(),
            NetParams::DEFAULT
        );
        let arena = app
            .world_mut()
            .spawn((
                Arena,
                NetParams {
                    batch_max: 3,
                    resend_ticks: 20,
                    ..NetParams::DEFAULT
                },
            ))
            .id();
        for seq in 0..5 {
            app.world_mut()
                .resource_mut::<TurnOutbox>()
                .push(command(seq, 100));
        }
        assert_eq!(app.world().resource::<TurnOutbox>().len(), 5);
        app.update();
        // The smaller outbox gave up its oldest commands at once.
        let mut outbox = app.world_mut().resource_mut::<TurnOutbox>();
        assert_eq!(outbox.len(), 3);
        assert_eq!(outbox.stamps().count(), 3);
        // Surplus pushes drop the oldest at the new size.
        outbox.push(command(5, 100));
        assert_eq!(seqs(&outbox.batch(100).unwrap()), vec![3, 4, 5]);
        // Resend age follows: 21 ticks old is stale at 20, fine at 48.
        assert!(outbox.batch(121).is_none());
        assert!(outbox.is_empty());
        // The stamp memory resized with it.
        assert_eq!(app.world().resource::<TurnAckState>().stamp_memory(), 6);
        // The Arena going away falls back to the defaults.
        app.world_mut().despawn(arena);
        app.update();
        assert_eq!(
            app.world().resource::<TurnOutbox>().net(),
            NetParams::DEFAULT
        );
        assert_eq!(
            app.world().resource::<TurnAckState>().stamp_memory(),
            2 * TURN_BATCH_MAX
        );
    }

    #[test]
    fn a_resync_relabels_stamps_and_keeps_the_age_prune_honest() {
        let mut outbox = TurnOutbox::default();
        outbox.push(command(0, 100));
        outbox.push(command(1, 110));
        assert!(outbox.batch(112).is_some());
        // Backward jump: tick 112 is now labelled 101; the same batch tick
        // must not be skipped as "already sent".
        outbox.shift_ticks(-11);
        let batch = outbox.batch(101).expect("sent again under the new labels");
        assert_eq!(
            batch.commands.iter().map(|c| c.tick).collect::<Vec<_>>(),
            vec![89, 99]
        );
        // Forward jump: without the shift these would look 60 ticks old.
        outbox.shift_ticks(60);
        let batch = outbox.batch(161).expect("still within the resend window");
        assert_eq!(
            batch
                .commands
                .iter()
                .map(|c| (c.seq, c.tick))
                .collect::<Vec<_>>(),
            vec![(0, 149), (1, 159)]
        );
    }
}
