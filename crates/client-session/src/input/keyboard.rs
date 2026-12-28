//! Keyboard → turn-input mapping.
//!
//! `buffer_keyboard_input` (PreUpdate) reads raw `KeyboardInput` messages directly
//! — each physical key press is one event — and pushes each key's turn into a
//! queue, spread over subsequent ticks. `read_keyboard` (FixedPreUpdate,
//! WriteClientInputs) always writes the current tick's input — from the queue
//! if non-empty, else `None` — following the lightyear continuous-input pattern
//! where ActionState is set every new tick. Rollback replays historical input
//! without consuming the live queue.
//!
//! MINIMUM TURN INTERVAL: every press is kept, but one only leaves the queue
//! on a tick the predicted rider's turn cooldown (`Drive::cooldown`) is over
//! (the room's `TurnInterval`, set by the server and replicated with the
//! Arena). Four
//! presses in 20 ms become four turns one interval apart, each stamped with
//! the tick it runs on, so the server (which rejects closer stamps as
//! `TooSoon`) agrees with the prediction. With input delay a stamped turn has
//! not run yet, so the stamps themselves are kept an interval apart too
//! (`TurnOutbox::spaced`).
//!
//! ONE-SHOT TURN CONTRACT: the native `ActionState` path above drives
//! prediction (and rollback replay). The turn itself reaches the server as a
//! sequenced `TurnCommand`, created in the same place the press is popped into
//! `ActionState`: `read_keyboard`. It goes into the [`TurnOutbox`], which
//! `send_turn_batch` repeats in every outgoing packet until the server reports
//! the command decided (see `outbox.rs`). Its `tick` is exactly the tick the
//! prediction applies the turn at (`LocalTimeline` + input delay, the formula
//! Lightyear's own input buffering uses), on the timeline that runs ahead of
//! the server. The server executes the command on that tick when it arrives in
//! time (see `citronad_server::turns`), so a delivered turn matches the
//! prediction and causes no correction. Rollback never pops the queue or
//! creates a command.
//!
//! PREDICTED DEATH IS NOT A REASON TO DROP A PRESS. `Life` is predicted, so
//! a rider can be dead locally only because the prediction disagrees with the
//! opponents' interpolated trails while the server still has it alive. Presses
//! therefore keep flowing (the server is the judge and answers `NotAlive` if
//! the rider really is dead), and the queue is cleared only when the rider
//! entity or its life generation changes, on the menu, and on disconnect. The
//! generation tag on every press and command keeps anything from a previous
//! life from ever firing in the next one.
//!
//! THE BRAKE IS HELD, NOT QUEUED (`docs/specs/gameplay/brake.md` BRK-15..17, 21):
//! [`BrakeHold`] keeps the brake keys that went down while the game had the
//! keys; the menu, the chat box and a lost keyboard focus empty it. The writers
//! copy it into every fresh tick's `PlayerInput::brake`; rollback replays the
//! recorded value. A brake key pressed on a dead rider also asks to respawn.
//!
//! A TUTORIAL MESSAGE TAKES THE KEYS, like the menu, but for the one it waits
//! for: Space, or a turn that is also ridden.

use std::collections::VecDeque;

use bevy::ecs::message::MessageReader;
use bevy::ecs::system::SystemParam;
use bevy::input::keyboard::{Key, KeyboardFocusLost, KeyboardInput};
use bevy::prelude::*;
use client_core::play::{
    ChatState, FirstPerson, LocalRider, MenuState, PlayMode, RespawnRefused, TurnPlayed,
};
use client_core::settings::{Binding, KeyAction, KeyBindings, RebindState};
use game::tutorial::{Tutorial, Wait};
use lightyear::prelude::input::native::{InputMarker, NativeBuffer};
use lightyear::prelude::{
    Client, Connected, LocalTimeline, LocalTimelineSync, MessageReceiver, MessageSender, Rollback,
    Tick,
};
use shared::ActionState;
use shared::protocol::{
    RespawnChannel, RespawnOutcome, RespawnReply, RespawnRequest, TurnAck, TurnCommand,
    TurnDirection, TurnOutcome, TurnRejectReason,
};
use shared::{PlayerInput, Turn};
use tracing::debug;

use super::outbox::TurnOutbox;
use shared::{Arena, Drive, Life, NetParams, TurnInterval};

/// One queued physical press, tagged with the life it was pressed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingPress {
    pub direction: TurnDirection,
    pub generation: u128,
}

#[derive(Resource, Default)]
pub struct PendingInput(pub VecDeque<PendingPress>);

/// Next `TurnCommand::seq`. Monotonic for the whole connection: queue clears
/// (menu, death) must not rewind it, or the server would see duplicates.
#[derive(Resource, Default)]
pub struct TurnSeq(pub u64);

/// Last observed server ack (diagnostics only; prediction never waits for it).
#[derive(Resource)]
pub struct TurnAckState {
    pub last_seq: Option<u64>,
    pub last_outcome: Option<TurnOutcome>,
    /// Commands below this seq are known to be decided by the server.
    pub received_below: u64,
    /// Verdicts seen on this connection, by outcome.
    pub tally: TurnTally,
    /// `(seq, stamp)` of decided commands still waiting for their verdict,
    /// oldest first, so an `Applied` verdict can be compared with its stamp.
    stamps: VecDeque<(u64, u32)>,
    /// Most decided commands remembered while waiting for their verdict. Older
    /// ones are forgotten (their verdict was skipped, or the server is
    /// silent). `STAMP_MEMORY_BATCHES` batches of the room's `batch_max`.
    stamp_memory: usize,
}

/// How many batches' worth of decided stamps are kept for their verdicts.
const STAMP_MEMORY_BATCHES: usize = 2;

impl Default for TurnAckState {
    fn default() -> Self {
        TurnAckState {
            last_seq: None,
            last_outcome: None,
            received_below: 0,
            tally: TurnTally::default(),
            stamps: VecDeque::new(),
            stamp_memory: Self::memory_for(NetParams::DEFAULT.batch_max),
        }
    }
}

/// Turn verdicts by outcome, for the performance overlay. A sample: the
/// server reports only the newest verdict per ack and acks are unreliable,
/// so some verdicts are never seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnTally {
    /// Executed on the tick the client predicted (or no stamp to compare).
    pub on_time: u64,
    /// Executed after the predicted tick: the client corrects by rollback.
    pub applied_late: u64,
    /// Rejected as too late (`TooLate`): the turn never happened.
    pub rejected_late: u64,
    /// Rejected for any other reason.
    pub rejected_other: u64,
}

impl TurnTally {
    /// Turns that missed their predicted tick, applied or not.
    pub fn late(&self) -> u64 {
        self.applied_late + self.rejected_late
    }

    pub fn total(&self) -> u64 {
        self.on_time + self.late() + self.rejected_other
    }
}

impl TurnAckState {
    pub fn stamp_memory(&self) -> usize {
        self.stamp_memory
    }

    fn memory_for(batch_max: u32) -> usize {
        STAMP_MEMORY_BATCHES * batch_max as usize
    }

    /// The room's `batch_max` changed: resize the stamp memory, forgetting the
    /// oldest stamps if it shrank.
    pub fn follow_batch_max(&mut self, batch_max: u32) {
        self.stamp_memory = Self::memory_for(batch_max);
        while self.stamps.len() > self.stamp_memory {
            self.stamps.pop_front();
        }
    }

    /// Keep the stamps of commands an ack is about to decide.
    fn remember(&mut self, decided: impl Iterator<Item = (u64, u32)>) {
        for (seq, stamp) in decided {
            if self.stamps.iter().any(|&(known, _)| known == seq) {
                continue;
            }
            if self.stamps.len() >= self.stamp_memory {
                self.stamps.pop_front();
            }
            if self.stamp_memory == 0 {
                continue;
            }
            self.stamps.push_back((seq, stamp));
        }
    }

    fn take_stamp(&mut self, seq: u64) -> Option<u32> {
        let index = self.stamps.iter().position(|&(known, _)| known == seq)?;
        self.stamps.remove(index).map(|(_, stamp)| stamp)
    }
}

/// The local rider the queue was last filled for: its entity and life. A
/// change of either drops the queued presses; its alive flag deliberately does
/// not (see the module docs).
#[derive(Resource, Default)]
pub struct InputLifecycle {
    observed: Option<(Entity, Option<u128>)>,
}

impl InputLifecycle {
    fn observe(&mut self, state: Option<(Entity, Option<u128>)>, pending: &mut PendingInput) {
        if self.observed != state {
            pending.0.clear();
        }
        self.observed = state;
    }
}

#[derive(Resource, Default)]
pub struct RespawnUi {
    pub pending_generation: Option<u128>,
    pub outcome: Option<RespawnOutcome>,
    life: Option<(Entity, u128)>,
}

pub use client_core::play::SpectateSteps;

/// The brake keys down now that went down while the game had the keys
/// ("holding the brake"). A key that went down while the menu or the chat had
/// them is never in it: it brakes only once released and pressed again.
#[derive(Resource, Default, Debug)]
pub struct BrakeHold {
    down: Vec<KeyCode>,
}

impl BrakeHold {
    pub fn held(&self) -> bool {
        !self.down.is_empty()
    }

    fn press(&mut self, key: KeyCode) {
        if !self.down.contains(&key) {
            self.down.push(key);
        }
    }

    fn release(&mut self, key: KeyCode) {
        self.down.retain(|down| *down != key);
    }

    /// The game lost the keys: the brake stops whatever is down.
    fn clear(&mut self) {
        self.down.clear();
    }
}

/// A brake key on a dead local rider: it asks to ride again in `generation`'s next
/// life. Online `send_respawn_request` sends it to the server; a local game's
/// `local::respawn` places the rider itself.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct RespawnIntent {
    pub generation: u128,
}

/// The local rider the key queue is read for: online it must be fully set up
/// for Lightyear (`InputMarker` and its buffer), locally the marker is enough.
type RiderQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Life,
        Has<InputMarker<PlayerInput>>,
        Has<NativeBuffer<PlayerInput>>,
    ),
    With<LocalRider>,
>;

#[derive(SystemParam)]
pub struct TimelineState<'w> {
    local_sync: Option<Res<'w, LocalTimelineSync>>,
    rollback: Option<Res<'w, Rollback>>,
}

/// Name the bound letter keys as the keyboard prints them, from what each press
/// types: a layout the system could not tell us still shows right.
pub fn learn_key_names(
    mut presses: MessageReader<KeyboardInput>,
    held: Res<ButtonInput<KeyCode>>,
    mut bindings: ResMut<KeyBindings>,
) {
    // Alt types other characters than the printed one.
    let alt = held.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    for press in presses.read().filter(|_| !alt) {
        let Key::Character(typed) = &press.logical_key else {
            continue;
        };
        let letter = typed.to_uppercase();
        if letter.chars().count() == 1
            && letter.chars().all(char::is_alphabetic)
            && bindings.misnames(press.key_code, &letter)
        {
            bindings.rename(press.key_code, &letter);
        }
    }
}

pub fn buffer_keyboard_input(
    mut key_events: MessageReader<KeyboardInput>,
    mut pending: ResMut<PendingInput>,
    mut lifecycle: ResMut<InputLifecycle>,
    mut respawn: ResMut<RespawnUi>,
    mut bindings: ResMut<KeyBindings>,
    mut rebind: ResMut<RebindState>,
    mut spectate: ResMut<SpectateSteps>,
    (menu, chat, first_person): (Res<MenuState>, Res<ChatState>, Option<Res<FirstPerson>>),
    mut tutorial: Option<ResMut<Tutorial>>,
    clients: Query<Entity, (With<Client>, With<Connected>)>,
    timeline: TimelineState,
    players: RiderQuery,
    mode: Option<Res<State<PlayMode>>>,
    mut intents: MessageWriter<RespawnIntent>,
    mut brake: ResMut<BrakeHold>,
    mut focus_lost: MessageReader<KeyboardFocusLost>,
) {
    let first_person = first_person.as_deref().copied().unwrap_or_default();
    let local = mode.is_some_and(|mode| *mode.get() == PlayMode::Local);
    let synced = timeline.local_sync.is_some_and(|sync| sync.is_synced());
    let client = synced.then(|| clients.iter().next()).flatten();
    // Rollback consumes historical ActionState, never the physical queue.
    let rollback = timeline.rollback.is_some();
    // Online: the predicted rider of a synced session. Local: the rider.
    let player = if local {
        players.iter().next()
    } else {
        client.and_then(|_| players.iter().find(|rider| rider.2 && rider.3))
    }
    .map(|(entity, life, ..)| (entity, life));
    if !rollback {
        lifecycle.observe(
            player.map(|(entity, life)| (entity, life.generation.map(|g| g.0))),
            &mut pending,
        );
        let current_life = player.and_then(|(entity, life)| life.generation.map(|g| (entity, g.0)));
        if respawn.life != current_life {
            *respawn = RespawnUi {
                life: current_life,
                ..Default::default()
            };
        }
        if player.is_some_and(|(_, life)| life.alive) {
            respawn.pending_generation = None;
            respawn.outcome = None;
        }
    }
    // Rebind capture eats every physical press; nothing reaches the turn queue.
    if let Some((action, index)) = rebind.capturing {
        for event in key_events.read() {
            if !event.state.is_pressed() || event.repeat {
                continue;
            }
            if event.key_code == KeyCode::Escape {
                rebind.capturing = None;
                rebind.error = None;
            } else {
                let binding = Binding::from_capture(event.key_code, &event.logical_key);
                match bindings.apply_capture(action, index, binding) {
                    Ok(()) => {
                        rebind.capturing = None;
                        rebind.error = None;
                    }
                    Err(message) => {
                        rebind.error = Some(message.to_owned());
                    }
                }
            }
            break;
        }
        pending.0.clear();
        brake.clear();
        key_events.clear();
        focus_lost.clear();
        return;
    }
    // On foot, the keys walk the soldier (`input::soldier`): the dead rider
    // neither turns, spectates nor asks to ride again.
    if menu.captures_input() || chat.captures_input() || first_person.active() {
        pending.0.clear();
        brake.clear();
        key_events.clear();
        focus_lost.clear();
        return;
    }
    if let Some(tutorial) = tutorial.as_deref_mut()
        && let Some(wait) = tutorial.wait()
    {
        pending.0.clear();
        brake.clear();
        for event in key_events.read() {
            if !event.state.is_pressed() || event.repeat {
                continue;
            }
            let turn = match (wait, bindings.riding_action(event.key_code)) {
                (Wait::Space, _) if event.key_code == KeyCode::Space => None,
                (Wait::Turn, Some(KeyAction::Left)) => Some(TurnDirection::Left),
                (Wait::Turn, Some(KeyAction::Right)) => Some(TurnDirection::Right),
                _ => continue,
            };
            if !tutorial.proceed() {
                continue;
            }
            // The turn that ends the freeze is ridden on the next tick.
            if let Some(direction) = turn
                && let Some(generation) = player.and_then(|(_, life)| life.generation)
            {
                pending.0.push_back(PendingPress {
                    direction,
                    generation: generation.0,
                });
            }
            break;
        }
        key_events.clear();
        focus_lost.clear();
        return;
    }
    for event in key_events.read() {
        let key = event.key_code;
        if !event.state.is_pressed() {
            brake.release(key);
            continue;
        }
        if event.repeat {
            continue;
        }
        let action = bindings.riding_action(key);
        if action == Some(KeyAction::Brake) {
            brake.press(key);
        }
        let Some((_, life)) = player else {
            continue;
        };
        let alive = life.alive;
        let generation = life.generation;
        let direction = match action {
            Some(KeyAction::Left) => Some(TurnDirection::Left),
            Some(KeyAction::Right) => Some(TurnDirection::Right),
            _ => None,
        };
        if let Some(direction) = direction {
            if !alive {
                spectate.0 += match direction {
                    TurnDirection::Left => -1,
                    TurnDirection::Right => 1,
                };
            }
            // A rider without a life tag cannot turn authoritatively.
            if let Some(generation) = generation {
                pending.0.push_back(PendingPress {
                    direction,
                    generation: generation.0,
                });
            }
        } else if action == Some(KeyAction::Brake)
            && !rollback
            && !alive
            && respawn.pending_generation.is_none()
            && (local || client.is_some())
            && let Some(generation) = generation
        {
            intents.write(RespawnIntent {
                generation: generation.0,
            });
            respawn.pending_generation = Some(generation.0);
            respawn.outcome = None;
        }
    }
    // Every press above came before the focus went (none arrive without it).
    if focus_lost.read().count() > 0 {
        brake.clear();
    }
}

/// Online: ask the server to place the rider again.
pub fn send_respawn_request(
    mut intents: MessageReader<RespawnIntent>,
    mut senders: Query<&mut MessageSender<RespawnRequest>, (With<Client>, With<Connected>)>,
) {
    for intent in intents.read() {
        for mut sender in &mut senders {
            sender.send::<RespawnChannel>(RespawnRequest {
                generation: intent.generation,
            });
        }
    }
}

pub fn receive_respawn_replies(
    mut clients: Query<&mut MessageReceiver<RespawnReply>, (With<Client>, With<Connected>)>,
    mut respawn: ResMut<RespawnUi>,
    mut refused: MessageWriter<RespawnRefused>,
) {
    for mut receiver in &mut clients {
        for reply in receiver.receive() {
            if respawn.pending_generation != Some(reply.generation) {
                continue;
            }
            respawn.outcome = Some(reply.outcome);
            // Accepted stays pending until the new authoritative life arrives.
            if reply.outcome != RespawnOutcome::Accepted {
                respawn.pending_generation = None;
                refused.write(RespawnRefused);
            }
        }
    }
}

/// Stop repeating the commands the server has decided and record its newest
/// verdict. Prediction and rollback never wait for acks.
pub fn receive_turn_acks(
    mut clients: Query<&mut MessageReceiver<TurnAck>, (With<Client>, With<Connected>)>,
    mut acks: ResMut<TurnAckState>,
    mut outbox: ResMut<TurnOutbox>,
) {
    for mut receiver in &mut clients {
        for ack in receiver.receive() {
            // The verdict may come with (or after) the ack that drops the
            // command from the outbox: keep its stamp first.
            acks.remember(outbox.decided(ack.received_below));
            outbox.acknowledge(ack.received_below);
            apply_turn_ack(&mut acks, ack);
        }
    }
}

/// Pure ack bookkeeping, split out so unit tests don't need Lightyear's
/// `pub(crate)` receiver internals.
fn apply_turn_ack(acks: &mut TurnAckState, ack: TurnAck) {
    // Acks are sequenced, but a stale one must never move the watermark back.
    acks.received_below = acks.received_below.max(ack.received_below);
    let Some(verdict) = ack.newest else {
        return;
    };
    acks.last_seq = Some(verdict.seq);
    acks.last_outcome = Some(verdict.outcome);
    let stamp = acks.take_stamp(verdict.seq);
    match verdict.outcome {
        TurnOutcome::Applied { server_tick } => {
            debug!(seq = verdict.seq, server_tick, "Server applied turn");
            let late = stamp.is_some_and(|stamp| Tick(server_tick) - Tick(stamp) > 0);
            if late {
                acks.tally.applied_late += 1;
            } else {
                acks.tally.on_time += 1;
            }
        }
        TurnOutcome::Rejected { reason } => {
            debug!(seq = verdict.seq, ?reason, "Server rejected turn");
            if reason == TurnRejectReason::TooLate {
                acks.tally.rejected_late += 1;
            } else {
                acks.tally.rejected_other += 1;
            }
        }
    }
}

/// The press that leaves the key queue on this tick, for the rider `entity`:
/// the one decision both consumers (`read_keyboard` online, `local::write_turns`
/// locally) share. Observes the rider's life (a new rider or life drops the
/// queue), empties the queue while the menu or the chat has the keys, keeps a
/// press waiting until `may_turn` (the sim would not execute a turn inside the
/// minimum interval), and never lets a press tagged
/// for a prior life out. A locally dead rider still pops: the death may be a
/// misprediction (see the module docs).
pub fn next_press(
    pending: &mut PendingInput,
    lifecycle: &mut InputLifecycle,
    menu: &MenuState,
    chat: &ChatState,
    entity: Entity,
    life: &Life,
    may_turn: bool,
) -> Option<PendingPress> {
    let generation = life.generation.map(|g| g.0);
    lifecycle.observe(Some((entity, generation)), pending);
    if menu.captures_input() || chat.captures_input() {
        pending.0.clear();
    }
    if !may_turn {
        return None;
    }
    pending
        .0
        .pop_front()
        // A press tagged for a prior life must never leak into the new life,
        // even if the lifecycle clear somehow missed it.
        .filter(|press| Some(press.generation) == generation)
}

/// Write this tick's `ActionState` (prediction): the held brake, and at most
/// one press popped from the queue, whose matching `TurnCommand`, stamped with
/// this very tick, is queued for delivery.
///
/// Skipped during rollback (when [`Rollback`] resource is present), so replays reuse
/// Lightyear's recorded input history and never send or consume anything.
pub fn read_keyboard(
    _client: Single<Entity, (With<Client>, With<Connected>)>,
    local_sync: Option<Res<LocalTimelineSync>>,
    rollback: Option<Res<Rollback>>,
    timeline: Option<Res<LocalTimeline>>,
    mut pending: ResMut<PendingInput>,
    mut lifecycle: ResMut<InputLifecycle>,
    mut turn_seq: ResMut<TurnSeq>,
    mut outbox: ResMut<TurnOutbox>,
    mut played: MessageWriter<TurnPlayed>,
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    brake: Res<BrakeHold>,
    status: Query<&shared::MatchStatus>,
    arena: Query<&TurnInterval, With<Arena>>,
    mut players: Query<
        (
            Entity,
            &mut ActionState<PlayerInput>,
            &NativeBuffer<PlayerInput>,
            &Life,
            &Drive,
        ),
        (With<LocalRider>, With<InputMarker<PlayerInput>>),
    >,
) {
    // Match Lightyear's buffering prerequisites: otherwise a press can be
    // consumed without ever entering the network input history.
    if rollback.is_some() {
        return;
    }
    let Some(local_sync) = local_sync.filter(|sync| sync.is_synced()) else {
        return;
    };
    let Some((entity, mut action, buffer, life, drive)) = players.iter_mut().next() else {
        return;
    };
    // Held, so written on every tick; Lightyear repeats it to the server.
    action.0.brake = brake.held();
    // Same tick (and delay) Lightyear's input buffering stamps this action with.
    let delay = local_sync.input_delay();
    let tick = timeline.map(|t| (t.tick() + i32::from(delay)).0);
    let interval = arena.single().copied().unwrap_or_default().0;
    // The cooldown read here is the one this tick's simulation starts from;
    // the press executes `delay` ticks later.
    let may_turn = drive.cooldown <= delay && tick.is_none_or(|tick| outbox.spaced(tick, interval));
    let tick = tick.unwrap_or(0);
    // A resync can shrink the input delay: `tick` was then buffered already,
    // and a turn stamped with it must stay in the prediction.
    let buffered = buffer
        .get(Tick(tick))
        .map_or(Turn::None, |input| input.0.turn);
    // Always set the value for this tick so lightyear can buffer it and
    // apply_turn reads the correct input. None means "no turn this tick",
    // matching lightyear's continuous-input contract.
    let Some(press) = next_press(
        &mut pending,
        &mut lifecycle,
        &menu,
        &chat,
        entity,
        life,
        may_turn,
    ) else {
        action.0.turn = buffered;
        return;
    };
    // A press for a tick of the countdown turns nothing: the server runs no
    // sim there and would refuse it as late.
    if status.iter().any(|status| crate::frozen(status, tick)) {
        action.0.turn = Turn::None;
        return;
    }
    action.0.turn = press.direction.to_turn(press.generation);
    played.write(TurnPlayed);
    let seq = turn_seq.0;
    turn_seq.0 += 1;
    outbox.push(TurnCommand {
        seq,
        direction: press.direction,
        generation: press.generation,
        tick,
    });
    debug!(seq, ?press.direction, tick, "Turn command queued");
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::input::{ButtonState, keyboard::Key};
    use shared::LifeGeneration;
    use shared::protocol::TurnVerdict;

    fn setup() -> (World, Entity, Entity) {
        let mut world = World::new();
        world.init_resource::<PendingInput>();
        world.init_resource::<InputLifecycle>();
        world.init_resource::<TurnSeq>();
        world.init_resource::<TurnAckState>();
        world.init_resource::<TurnOutbox>();
        world.init_resource::<RespawnUi>();
        world.init_resource::<SpectateSteps>();
        world.init_resource::<Messages<TurnPlayed>>();
        world.init_resource::<ChatState>();
        world.insert_resource(MenuState {
            open: false,
            block_this_frame: false,
            screen: client_core::play::MenuScreen::Main,
        });
        world.init_resource::<KeyBindings>();
        world.init_resource::<RebindState>();
        world.init_resource::<BrakeHold>();
        world.init_resource::<Messages<KeyboardFocusLost>>();
        let mut sync = LocalTimelineSync::default();
        sync.set_synced(true);
        world.insert_resource(sync);
        let client = world
            .spawn((
                Client,
                lightyear::prelude::RemoteId(lightyear::prelude::PeerId::Server),
                Connected,
            ))
            .id();
        let player = world
            .spawn((
                ActionState::<PlayerInput>::default(),
                Life::living(Some(LifeGeneration(1))),
                Drive::default(),
                LocalRider,
                InputMarker::<PlayerInput>::default(),
                NativeBuffer::<PlayerInput>::default(),
            ))
            .id();
        world.resource_mut::<InputLifecycle>().observed = Some((player, Some(1)));
        (world, client, player)
    }

    fn queued(input: Turn) -> PendingPress {
        queued_for(input, 1)
    }

    fn queued_for(input: Turn, generation: u128) -> PendingPress {
        let direction = match input {
            Turn::Left => TurnDirection::Left,
            _ => TurnDirection::Right,
        };
        PendingPress {
            direction,
            generation,
        }
    }

    #[test]
    fn same_frame_presses_preserve_order_without_truncation() {
        let (mut world, _, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        let keys = [
            KeyCode::ArrowLeft,
            KeyCode::KeyA,
            KeyCode::ArrowRight,
            KeyCode::KeyK,
        ];
        let expected = [
            Turn::LeftFor(1),
            Turn::LeftFor(1),
            Turn::RightFor(1),
            Turn::RightFor(1),
        ];
        for key in keys.into_iter().cycle().take(32) {
            world.write_message(KeyboardInput {
                key_code: key,
                logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
        }
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert_eq!(world.resource::<PendingInput>().0.len(), 32);
        for turn in expected.into_iter().cycle().take(32) {
            world.run_system_once(read_keyboard).unwrap();
            assert_eq!(
                world
                    .get::<ActionState<PlayerInput>>(player)
                    .unwrap()
                    .0
                    .turn,
                turn
            );
        }
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
    }

    #[test]
    fn one_turn_played_per_accepted_press_and_none_for_a_held_back_one() {
        let (mut world, _, player) = setup();
        let turns =
            |world: &mut World| world.resource_mut::<Messages<TurnPlayed>>().drain().count();
        for _ in 0..2 {
            world
                .resource_mut::<PendingInput>()
                .0
                .push_back(queued(Turn::Left));
        }
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(turns(&mut world), 1);
        // The cooldown keeps the second press queued: no turn, no click.
        world.get_mut::<Drive>(player).unwrap().cooldown = 3;
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(turns(&mut world), 0);
        world.get_mut::<Drive>(player).unwrap().cooldown = 0;
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(turns(&mut world), 1);
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(turns(&mut world), 0);
    }

    #[test]
    fn rollback_and_unsynced_ticks_preserve_live_input() {
        let (mut world, _client, player) = setup();
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Left));
        world.insert_resource(Rollback::FromState);
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(world.resource::<PendingInput>().0.len(), 1);
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
        world.remove_resource::<Rollback>();
        world.resource_mut::<LocalTimelineSync>().set_synced(false);
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(world.resource::<PendingInput>().0.len(), 1);
        world.resource_mut::<LocalTimelineSync>().set_synced(true);
        world.run_system_once(read_keyboard).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::LeftFor(1)
        );
    }

    #[test]
    fn missing_network_buffer_does_not_consume_turn() {
        let (mut world, _, player) = setup();
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Right));
        world
            .entity_mut(player)
            .remove::<NativeBuffer<PlayerInput>>();
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(world.resource::<PendingInput>().0.len(), 1);
        world
            .entity_mut(player)
            .insert(NativeBuffer::<PlayerInput>::default());
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::RightFor(1)
        );
    }

    #[test]
    fn releases_repeats_and_unbound_keys_do_not_queue_turns() {
        let (mut world, _, _) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        for (key_code, state, repeat) in [
            (KeyCode::KeyA, ButtonState::Released, false),
            (KeyCode::KeyA, ButtonState::Pressed, true),
            (KeyCode::KeyZ, ButtonState::Pressed, false),
        ] {
            world.write_message(KeyboardInput {
                key_code,
                logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
                state,
                text: None,
                repeat,
                window: Entity::PLACEHOLDER,
            });
        }
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
    }

    #[test]
    fn predicted_death_does_not_swallow_presses_but_a_new_life_drops_them() {
        let (mut world, client, player) = setup();
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Left));
        // The prediction says dead (it may be wrong): the press still flows.
        world.get_mut::<Life>(player).unwrap().alive = false;
        world.run_system_once(read_keyboard).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::LeftFor(1)
        );
        assert_eq!(world.resource::<TurnOutbox>().len(), 1);
        // A press from the old life is dropped when the life changes.
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Right));
        world
            .entity_mut(player)
            .insert(Life::living(Some(LifeGeneration(2))));
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
        assert_eq!(world.resource::<TurnOutbox>().len(), 1);
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued_for(Turn::Right, 2));
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::RightFor(2)
        );
        // Disconnect clears the live queue.
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Left));
        world.entity_mut(client).remove::<Connected>();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
    }

    #[test]
    fn presses_while_locally_dead_fire_after_a_misprediction_but_not_in_a_new_life() {
        let (mut world, _, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world.get_mut::<Life>(player).unwrap().alive = false;
        for key_code in [KeyCode::KeyA, KeyCode::KeyK] {
            world.write_message(KeyboardInput {
                key_code,
                logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
        }
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert_eq!(
            world.resource::<PendingInput>().0.len(),
            2,
            "a locally dead rider's presses are kept"
        );
        // The server's state wins: the rider never died, same life.
        world.get_mut::<Life>(player).unwrap().alive = true;
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::LeftFor(1)
        );
        // Whereas a genuine death followed by a respawn is a new life.
        world.get_mut::<Life>(player).unwrap().alive = false;
        world
            .entity_mut(player)
            .insert(Life::living(Some(LifeGeneration(2))));
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
        assert!(world.resource::<PendingInput>().0.is_empty());
    }

    #[test]
    fn respawn_key_requests_only_when_dead_and_never_resets_local_rider() {
        {
            let key_code = KeyCode::Space;
            let (mut world, client, player) = setup();
            world.init_resource::<Messages<KeyboardInput>>();
            world.init_resource::<Messages<RespawnIntent>>();
            world
                .entity_mut(client)
                .insert(MessageSender::<RespawnRequest>::default());
            world.get_mut::<Life>(player).unwrap().generation = Some(shared::LifeGeneration(4));
            let press = KeyboardInput {
                key_code,
                logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            };
            world.write_message(press.clone());
            world.run_system_once(buffer_keyboard_input).unwrap();
            assert!(world.resource::<RespawnUi>().pending_generation.is_none());
            world.get_mut::<Life>(player).unwrap().alive = false;
            world.write_message(press.clone());
            world.run_system_once(buffer_keyboard_input).unwrap();
            assert_eq!(world.resource::<RespawnUi>().pending_generation, Some(4));
            assert!(!world.get::<Life>(player).unwrap().alive);
            assert_eq!(world.get::<Life>(player).unwrap().generation.unwrap().0, 4);
            world.write_message(press);
            world.run_system_once(buffer_keyboard_input).unwrap();
            assert_eq!(world.resource::<RespawnUi>().pending_generation, Some(4));
            // One intent, for the life the rider is dead in; the repeat while
            // the request is pending adds none.
            let intents: Vec<_> = world
                .resource::<Messages<RespawnIntent>>()
                .iter_current_update_messages()
                .copied()
                .collect();
            assert_eq!(intents, [RespawnIntent { generation: 4 }]);
            world
                .entity_mut(player)
                .insert(Life::living(Some(LifeGeneration(5))));
            world.run_system_once(buffer_keyboard_input).unwrap();
            assert!(world.resource::<RespawnUi>().pending_generation.is_none());
        }
    }

    #[test]
    fn keyboard_collection_during_rollback_keeps_fresh_turn_order() {
        let (mut world, _client, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Right));
        world.insert_resource(Rollback::FromState);
        // Rewound dead state must not clear or replace the fresh live queue.
        world.get_mut::<Life>(player).unwrap().alive = false;
        world.write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert_eq!(
            world
                .resource::<PendingInput>()
                .0
                .iter()
                .map(|p| p.direction)
                .collect::<Vec<_>>(),
            vec![TurnDirection::Right, TurnDirection::Left]
        );
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(world.resource::<PendingInput>().0.len(), 2);
    }

    #[test]
    fn menu_consumes_physical_keys_and_neutralizes_fresh_ticks() {
        let (mut world, _, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world.resource_mut::<MenuState>().open = true;
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Right));
        world
            .get_mut::<ActionState<PlayerInput>>(player)
            .unwrap()
            .0
            .turn = Turn::Left;
        world.write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        world.run_system_once(buffer_keyboard_input).unwrap();
        world.run_system_once(read_keyboard).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
    }

    #[test]
    fn enter_is_the_chat_key_and_never_requests_respawn() {
        let (mut world, client, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world
            .entity_mut(client)
            .insert(MessageSender::<RespawnRequest>::default());
        world
            .entity_mut(player)
            .insert(Life::unplaced(Some(LifeGeneration(4))));
        for key_code in [KeyCode::Enter, KeyCode::NumpadEnter] {
            press(&mut world, key_code);
        }
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<RespawnUi>().pending_generation.is_none());
    }

    #[test]
    fn typing_in_chat_swallows_turn_and_respawn_keys() {
        let (mut world, client, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world
            .entity_mut(client)
            .insert(MessageSender::<RespawnRequest>::default());
        world
            .entity_mut(player)
            .insert(Life::unplaced(Some(LifeGeneration(4))));
        world.resource_mut::<ChatState>().typing = true;
        press(&mut world, KeyCode::Space);
        press(&mut world, KeyCode::ArrowLeft);
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<RespawnUi>().pending_generation.is_none());
        assert!(world.resource::<PendingInput>().0.is_empty());
    }

    #[test]
    fn menu_enter_and_space_never_request_respawn_even_on_closing_frame() {
        for open in [true, false] {
            let (mut world, client, player) = setup();
            world.init_resource::<Messages<KeyboardInput>>();
            world.init_resource::<Messages<RespawnIntent>>();
            world.insert_resource(MenuState {
                open,
                block_this_frame: true,
                screen: client_core::play::MenuScreen::Main,
            });
            world
                .entity_mut(client)
                .insert(MessageSender::<RespawnRequest>::default());
            world
                .entity_mut(player)
                .insert(Life::unplaced(Some(LifeGeneration(4))));
            for key_code in [KeyCode::Space, KeyCode::Enter, KeyCode::NumpadEnter] {
                world.write_message(KeyboardInput {
                    key_code,
                    logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
                    state: ButtonState::Pressed,
                    text: None,
                    repeat: false,
                    window: Entity::PLACEHOLDER,
                });
            }
            world.run_system_once(buffer_keyboard_input).unwrap();
            assert!(world.resource::<RespawnUi>().pending_generation.is_none());
            assert!(!world.get::<Life>(player).unwrap().alive);
        }
    }

    fn press(world: &mut World, key: KeyCode) {
        press_logical(
            world,
            key,
            Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
        );
    }

    fn press_logical(world: &mut World, key: KeyCode, logical_key: Key) {
        world.write_message(KeyboardInput {
            key_code: key,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }

    fn release(world: &mut World, key: KeyCode) {
        world.write_message(KeyboardInput {
            key_code: key,
            logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
            state: ButtonState::Released,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }

    /// One frame of key collection, then one fresh tick: the brake it wrote.
    fn collect_and_tick(world: &mut World) -> bool {
        world.run_system_once(buffer_keyboard_input).unwrap();
        // Every run_system_once gets a fresh reader; drop what was read.
        world.resource_mut::<Messages<KeyboardInput>>().clear();
        world.resource_mut::<Messages<KeyboardFocusLost>>().clear();
        world.run_system_once(read_keyboard).unwrap();
        let player = world
            .query_filtered::<Entity, With<LocalRider>>()
            .single(world)
            .unwrap();
        world
            .get::<ActionState<PlayerInput>>(player)
            .unwrap()
            .0
            .brake
    }

    #[test]
    fn the_brake_holds_until_every_brake_key_is_released() {
        let (mut world, _, _) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world
            .resource_mut::<KeyBindings>()
            .add_key(KeyAction::Brake, KeyCode::KeyB, &Key::Character("b".into()))
            .unwrap();
        assert!(!collect_and_tick(&mut world));
        press(&mut world, KeyCode::Space);
        assert!(collect_and_tick(&mut world));
        // Held, so every tick carries it with no new press.
        assert!(collect_and_tick(&mut world));
        press(&mut world, KeyCode::KeyB);
        release(&mut world, KeyCode::Space);
        assert!(collect_and_tick(&mut world), "B is still down");
        release(&mut world, KeyCode::KeyB);
        assert!(!collect_and_tick(&mut world));
        // A brake key never queues a turn.
        assert!(world.resource::<PendingInput>().0.is_empty());
    }

    #[test]
    fn menu_chat_or_focus_loss_stop_the_brake_until_a_new_press() {
        let (mut world, _, _) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        press(&mut world, KeyCode::Space);
        assert!(collect_and_tick(&mut world));
        world.resource_mut::<MenuState>().open = true;
        assert!(!collect_and_tick(&mut world), "the menu took the keys");
        // Pressed again while the menu has the keys, and kept down after.
        release(&mut world, KeyCode::Space);
        press(&mut world, KeyCode::Space);
        assert!(!collect_and_tick(&mut world));
        world.resource_mut::<MenuState>().open = false;
        assert!(!collect_and_tick(&mut world), "went down while not taken");
        release(&mut world, KeyCode::Space);
        press(&mut world, KeyCode::Space);
        assert!(collect_and_tick(&mut world), "pressed again: it brakes");
        world.resource_mut::<ChatState>().typing = true;
        assert!(!collect_and_tick(&mut world), "the chat took the keys");
        world.resource_mut::<ChatState>().typing = false;
        release(&mut world, KeyCode::Space);
        press(&mut world, KeyCode::Space);
        assert!(collect_and_tick(&mut world));
        world.write_message(KeyboardFocusLost);
        assert!(!collect_and_tick(&mut world), "the window lost the focus");
        assert!(!collect_and_tick(&mut world));
    }

    #[test]
    fn a_brake_key_asks_to_respawn_and_only_a_brake_key_does() {
        let (mut world, client, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world
            .entity_mut(client)
            .insert(MessageSender::<RespawnRequest>::default());
        world
            .entity_mut(player)
            .insert(Life::unplaced(Some(LifeGeneration(4))));
        world
            .resource_mut::<KeyBindings>()
            .apply_capture(KeyAction::Brake, 0, Binding::from_code(KeyCode::KeyB))
            .unwrap();
        press(&mut world, KeyCode::Space);
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<RespawnUi>().pending_generation.is_none());
        world.resource_mut::<Messages<KeyboardInput>>().clear();
        press(&mut world, KeyCode::KeyB);
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert_eq!(world.resource::<RespawnUi>().pending_generation, Some(4));
    }

    #[test]
    fn capture_drains_presses_without_queueing_turns() {
        let (mut world, _, _) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world.resource_mut::<RebindState>().capturing = Some((KeyAction::Left, 0));
        // Duplicate of a right-side key: rejected, capture stays open.
        press(&mut world, KeyCode::KeyK);
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(
            world.resource::<RebindState>().capturing,
            Some((KeyAction::Left, 0))
        );
        assert!(world.resource::<RebindState>().error.is_some());
        // Every run_system_once gets a fresh reader; drop the consumed press.
        world.resource_mut::<Messages<KeyboardInput>>().clear();
        // Fresh unbound key: rebinds slot 0 and closes the capture.
        press(&mut world, KeyCode::KeyT);
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert!(world.resource::<RebindState>().capturing.is_none());
        assert!(world.resource::<RebindState>().error.is_none());
        assert_eq!(
            world.resource::<KeyBindings>().keys(KeyAction::Left)[0].code,
            KeyCode::KeyT.into()
        );
        world.resource_mut::<Messages<KeyboardInput>>().clear();
        // AZERTY glyph: physical KeyQ captured with logical "a" shows "A"
        // but still matches the physical code.
        world.resource_mut::<RebindState>().capturing = Some((KeyAction::Left, 0));
        press_logical(&mut world, KeyCode::KeyQ, Key::Character("a".into()));
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<RebindState>().capturing.is_none());
        assert_eq!(
            world.resource::<KeyBindings>().keys(KeyAction::Left)[0].code,
            KeyCode::KeyQ.into()
        );
        assert_eq!(
            client_core::settings::key_label(
                &world.resource::<KeyBindings>().keys(KeyAction::Left)[0]
            ),
            "A"
        );
    }

    #[test]
    fn a_press_teaches_the_letter_its_key_prints() {
        let (mut world, _, _) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<ButtonInput<KeyCode>>();
        let label = |world: &World| {
            let bindings = world.resource::<KeyBindings>();
            bindings.first_label(KeyAction::Left).map(str::to_owned)
        };
        // AltGr first: what it types is not the key's letter.
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::AltRight);
        press_logical(&mut world, KeyCode::KeyA, Key::Character("\u{105}".into()));
        world.run_system_once(learn_key_names).unwrap();
        assert_eq!(label(&world).as_deref(), Some("A"));
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::AltRight);
        world.resource_mut::<Messages<KeyboardInput>>().clear();
        press_logical(&mut world, KeyCode::KeyA, Key::Character("q".into()));
        press_logical(&mut world, KeyCode::KeyS, Key::Dead(None));
        world.run_system_once(learn_key_names).unwrap();
        assert_eq!(label(&world).as_deref(), Some("Q"));
        assert!(!world.resource::<KeyBindings>().misnames(KeyCode::KeyS, "S"));
    }

    #[test]
    fn capture_escape_cancels_without_binding() {
        let (mut world, _, _) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        world.resource_mut::<RebindState>().capturing = Some((KeyAction::Right, 1));
        press(&mut world, KeyCode::Escape);
        world.run_system_once(buffer_keyboard_input).unwrap();
        assert!(world.resource::<RebindState>().capturing.is_none());
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert!(
            !world
                .resource::<KeyBindings>()
                .is(KeyAction::Right, KeyCode::Escape)
        );
    }

    #[test]
    fn presses_pop_in_order_one_per_tick_and_seq_counts_pops() {
        let (mut world, client, player) = setup();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<Messages<RespawnIntent>>();
        let _ = client;
        world.get_mut::<Life>(player).unwrap().generation = Some(shared::LifeGeneration(9));
        world.resource_mut::<InputLifecycle>().observed = Some((player, Some(9)));
        for key in [KeyCode::KeyA, KeyCode::KeyA, KeyCode::KeyK] {
            press(&mut world, key);
        }
        world.run_system_once(buffer_keyboard_input).unwrap();
        // Queueing alone sends nothing and assigns no seq: that happens on pop,
        // at the tick the prediction applies the turn.
        assert_eq!(world.resource::<PendingInput>().0.len(), 3);
        assert_eq!(world.resource::<TurnSeq>().0, 0);
        // Identical consecutive turns stay distinct: Left, Left, Right.
        for (i, expected) in [Turn::LeftFor(9), Turn::LeftFor(9), Turn::RightFor(9)]
            .into_iter()
            .enumerate()
        {
            world.run_system_once(read_keyboard).unwrap();
            assert_eq!(
                world
                    .get::<ActionState<PlayerInput>>(player)
                    .unwrap()
                    .0
                    .turn,
                expected
            );
            assert_eq!(world.resource::<TurnSeq>().0, i as u64 + 1);
        }
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
        assert_eq!(world.resource::<TurnSeq>().0, 3);
        // Each pop became a command waiting in the outbox, in order (this
        // world has no timeline, so they are all stamped tick 0).
        let sent = world.resource_mut::<TurnOutbox>().batch(0).unwrap();
        assert_eq!(
            sent.commands.iter().map(|c| c.seq).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert!(sent.commands.iter().all(|c| c.generation == 9));
    }

    #[test]
    fn presses_wait_in_the_queue_while_the_rider_is_in_its_cooldown() {
        let (mut world, _, player) = setup();
        world.get_mut::<Drive>(player).unwrap().cooldown = 0;
        for _ in 0..4 {
            world
                .resource_mut::<PendingInput>()
                .0
                .push_back(queued(Turn::Left));
        }
        let interval = shared::TurnInterval::default().0;
        let mut popped = Vec::new();
        for tick in 0..4 * u32::from(interval) {
            world.run_system_once(read_keyboard).unwrap();
            // Stand-in for the sim: a turn starts the cooldown, ticks end it.
            let turned = world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn
                != Turn::None;
            let mut drive = world.get_mut::<Drive>(player).unwrap();
            drive.cooldown = if turned {
                popped.push(tick);
                interval - 1
            } else {
                drive.cooldown.saturating_sub(1)
            };
        }
        let n = u32::from(interval);
        assert_eq!(
            popped,
            [0, n, 2 * n, 3 * n],
            "no press lost, one per interval"
        );
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(world.resource::<TurnSeq>().0, 4);
    }

    #[test]
    fn menu_clear_drops_presses_but_never_rewinds_seq() {
        let (mut world, _, player) = setup();
        world.resource_mut::<TurnSeq>().0 = 5;
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Left));
        world.resource_mut::<MenuState>().open = true;
        world.run_system_once(read_keyboard).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(world.resource::<TurnSeq>().0, 5);
        world.resource_mut::<MenuState>().open = false;
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Right));
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::RightFor(1)
        );
        assert_eq!(world.resource::<TurnSeq>().0, 6);
    }

    #[test]
    fn life_change_drops_stale_press_without_consuming_seq() {
        let (mut world, _, player) = setup();
        // A press tagged for the old life sits in the queue...
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued_for(Turn::Left, 7));
        // ...then the rider respawns into a new life.
        world.get_mut::<Life>(player).unwrap().generation = Some(shared::LifeGeneration(8));
        world.run_system_once(read_keyboard).unwrap();
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert_eq!(world.resource::<TurnSeq>().0, 0);
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
        // Even without the lifecycle clear, a stale press never leaks.
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued_for(Turn::Right, 7));
        world.resource_mut::<InputLifecycle>().observed = Some((player, Some(8)));
        world.run_system_once(read_keyboard).unwrap();
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
        assert_eq!(world.resource::<TurnSeq>().0, 0);
    }

    #[test]
    fn turn_acks_record_last_verdict_without_touching_prediction() {
        let (mut world, _, player) = setup();
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(queued(Turn::Left));
        apply_turn_ack(
            &mut world.resource_mut::<TurnAckState>(),
            TurnAck {
                received_below: 5,
                newest: Some(TurnVerdict {
                    seq: 4,
                    outcome: TurnOutcome::Applied { server_tick: 900 },
                }),
            },
        );
        let acks = world.resource::<TurnAckState>();
        assert_eq!(acks.received_below, 5);
        assert_eq!(acks.last_seq, Some(4));
        assert_eq!(
            acks.last_outcome,
            Some(TurnOutcome::Applied { server_tick: 900 })
        );
        assert_eq!(world.resource::<PendingInput>().0.len(), 1);
        assert_eq!(
            world
                .get::<ActionState<PlayerInput>>(player)
                .unwrap()
                .0
                .turn,
            Turn::None
        );
    }

    fn verdict(received_below: u64, seq: u64, outcome: TurnOutcome) -> TurnAck {
        TurnAck {
            received_below,
            newest: Some(TurnVerdict { seq, outcome }),
        }
    }

    #[test]
    fn verdicts_are_tallied_by_outcome_against_the_stamp_sent() {
        let mut acks = TurnAckState::default();
        // Commands 0..3 stamped at ticks 100, 110, 120, 130, all decided by
        // the first ack (queued); their verdicts come later.
        acks.remember([(0, 100), (1, 110), (2, 120), (3, 130)].into_iter());
        let applied = |server_tick| TurnOutcome::Applied { server_tick };
        apply_turn_ack(&mut acks, verdict(4, 0, applied(100)));
        apply_turn_ack(&mut acks, verdict(4, 1, applied(113)));
        apply_turn_ack(
            &mut acks,
            verdict(
                4,
                2,
                TurnOutcome::Rejected {
                    reason: TurnRejectReason::TooLate,
                },
            ),
        );
        apply_turn_ack(
            &mut acks,
            verdict(
                4,
                3,
                TurnOutcome::Rejected {
                    reason: TurnRejectReason::NotAlive,
                },
            ),
        );
        // No verdict: nothing counted.
        apply_turn_ack(
            &mut acks,
            TurnAck {
                received_below: 4,
                newest: None,
            },
        );
        // A verdict whose stamp was never seen counts as on time.
        apply_turn_ack(&mut acks, verdict(5, 4, applied(999)));
        assert_eq!(
            acks.tally,
            TurnTally {
                on_time: 2,
                applied_late: 1,
                rejected_late: 1,
                rejected_other: 1,
            }
        );
        assert_eq!(acks.tally.late(), 2);
        assert_eq!(acks.tally.total(), 5);
        assert!(acks.stamps.is_empty(), "every stamp was consumed");
    }

    #[test]
    fn stamp_memory_is_bounded_and_ignores_repeats() {
        let mut acks = TurnAckState::default();
        let memory = acks.stamp_memory;
        assert_eq!(memory, 2 * NetParams::DEFAULT.batch_max as usize);
        acks.remember((0..memory as u64 + 5).map(|seq| (seq, 0)));
        acks.remember([(memory as u64 + 4, 0)].into_iter());
        assert_eq!(acks.stamps.len(), memory);
        assert_eq!(acks.stamps.front(), Some(&(5, 0)), "the oldest go first");
    }

    #[test]
    fn the_outbox_names_the_commands_an_ack_decides() {
        let mut outbox = TurnOutbox::default();
        for (seq, tick) in [(3, 30), (4, 40), (5, 50)] {
            outbox.push(TurnCommand {
                seq,
                direction: TurnDirection::Left,
                generation: 1,
                tick,
            });
        }
        assert_eq!(
            outbox.decided(5).collect::<Vec<_>>(),
            vec![(3, 30), (4, 40)]
        );
        assert_eq!(outbox.decided(3).count(), 0);
    }
}
