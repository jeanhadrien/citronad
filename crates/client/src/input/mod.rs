pub mod keyboard;
pub mod outbox;

pub use keyboard::{
    BrakeHold, InputLifecycle, PendingInput, PendingPress, RespawnIntent, RespawnUi, SpectateSteps,
    TurnAckState, TurnSeq, TurnTally, buffer_keyboard_input, next_press, read_keyboard,
    receive_respawn_replies, receive_turn_acks, send_respawn_request,
};
pub use outbox::{TurnOutbox, follow_room_net, follow_timeline_resync, send_turn_batch};

/// The own rider's turn just taken from the key queue, once per accepted press
/// (never from a rollback replay). Audio's click reads it.
#[derive(bevy::prelude::Message)]
pub struct TurnPlayed;
