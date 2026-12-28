pub mod keyboard;
pub mod outbox;
pub mod soldier;

pub use client_core::play::{RespawnRefused, TurnPlayed};
pub use keyboard::{
    BrakeHold, InputLifecycle, PendingInput, PendingPress, RespawnIntent, RespawnUi, SpectateSteps,
    TurnAckState, TurnSeq, TurnTally, buffer_keyboard_input, learn_key_names, next_press,
    read_keyboard, receive_respawn_replies, receive_turn_acks, send_respawn_request,
};
pub use outbox::{TurnOutbox, follow_room_net, follow_timeline_resync, send_turn_batch};
pub use soldier::{
    AimParams, SoldierHold, follow_soldier, receive_shots, walk_toward, write_soldier_input,
};

/// PreUpdate set for client keyboard/message input ingestion, ordered after
/// `EguiPreUpdateSet::ProcessInput` by `main.rs` so `input` stays free of
/// `bevy_egui`.
#[derive(bevy::prelude::SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientInputSet;
