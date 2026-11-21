//! Tron Zero — client library.
//!
//! Everything the native client is made of, so integration tests can drive the
//! real connection, input and prediction systems without a window
//! (`tron-zero-nettest`). `main.rs` only adds windowing, menus and rendering.

pub mod account;
pub mod browser;
pub mod chat;
pub mod config;
pub mod connection;
#[cfg(not(target_family = "wasm"))]
pub mod draft;
pub mod host;
pub mod input;
pub mod local_scan;
pub mod look;
pub mod menu;
pub mod platform;
pub mod render;
pub mod settings;
pub mod sim;
pub mod stats;
pub mod telemetry;
pub mod theme;
pub mod tui;
pub mod tutorial;
#[cfg(all(feature = "workbench", target_family = "wasm"))]
compile_error!("the `workbench` feature is desktop only; the web build never enables it");
#[cfg(feature = "workbench")]
pub mod workbench;

use bevy::prelude::*;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::InputMarker;
use lightyear::prelude::*;

/// Lightyear client plugins at the shared tick rate, plus the protocol
/// registration that must match the server's.
pub fn add_network(app: &mut App) {
    app.add_plugins(ClientPlugins {
        tick_duration: core::time::Duration::from_secs_f64(1.0 / shared::TICK_HZ),
    });
    shared::protocol::register_protocol(app);
}

/// Keyboard → turn commands and local prediction: input resources, the
/// receive/buffer systems, the fixed-tick writer and the shared simulation.
pub fn add_input_and_prediction(app: &mut App) {
    app.init_resource::<input::PendingInput>();
    app.init_resource::<input::InputLifecycle>();
    app.init_resource::<input::TurnSeq>();
    app.init_resource::<input::TurnAckState>();
    app.init_resource::<input::TurnOutbox>();
    app.init_resource::<input::RespawnUi>();
    app.init_resource::<chat::ChatState>();
    app.init_resource::<chat::ChatLog>();
    // receive_chat reads it; `add_chat` inits it too.
    app.init_resource::<chat::ChatParams>();
    // receive_chat reads it; the real app also inits it in `add_tutorial`.
    app.init_resource::<tutorial::TutorialState>();
    app.add_systems(
        PreUpdate,
        (
            input::follow_room_net,
            chat::receive_chat,
            input::receive_respawn_replies,
            input::receive_turn_acks,
            input::buffer_keyboard_input,
        )
            .chain()
            .after(bevy::input::InputSystems)
            .after(MessageSystems::Receive),
    );
    // The outbox leaves in this frame's packet: after the fixed ticks that
    // filled it, before Lightyear serializes the messages.
    app.add_systems(
        PostUpdate,
        input::send_turn_batch.before(MessageSystems::Send),
    );
    app.add_observer(input::follow_timeline_resync);
    app.add_systems(
        FixedPreUpdate,
        input::read_keyboard
            .in_set(lightyear::prelude::client::input::InputSystems::WriteClientInputs),
    );

    // Simulation: same systems as the server, running on the predicted entity.
    // Runs in FixedUpdate, which is strictly after FixedPreUpdate (where
    // lightyear's WriteClientInputs → BufferClientInputs chains), so ActionState
    // is already populated for this tick.
    app.insert_resource(shared::SimulationRole::Client);
    app.add_systems(FixedUpdate, shared::simulate_players);
}

/// Reconcile after replication, regardless of Player/Controlled arrival order.
pub fn attach_local_input(
    mut commands: Commands,
    players: Query<
        (Entity, Option<&ControlledBy>),
        (
            With<shared::Player>,
            With<Controlled>,
            Without<InputMarker<shared::PlayerInput>>,
        ),
    >,
    clients: Query<Entity, (With<Client>, With<Connected>)>,
) {
    let Ok(client) = clients.single() else {
        return;
    };
    for (entity, owner) in &players {
        if owner.is_none_or(|owner| owner.owner == client) {
            commands
                .entity(entity)
                .insert(InputMarker::<shared::PlayerInput>::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn local_input_setup_handles_both_replication_orders() {
        for control_first in [true, false] {
            let mut world = World::new();
            world.spawn((Client::default(), RemoteId(PeerId::Server), Connected));
            let player = world.spawn_empty().id();
            if control_first {
                world.entity_mut(player).insert(Controlled);
            } else {
                world.entity_mut(player).insert(shared::Player);
            }
            world.run_system_once(attach_local_input).unwrap();
            assert!(
                world
                    .get::<InputMarker<shared::PlayerInput>>(player)
                    .is_none()
            );
            if control_first {
                world.entity_mut(player).insert(shared::Player);
            } else {
                world.entity_mut(player).insert(Controlled);
            }
            world.run_system_once(attach_local_input).unwrap();
            assert!(
                world
                    .get::<InputMarker<shared::PlayerInput>>(player)
                    .is_some()
            );
            assert!(world.get::<ControlledBy>(player).is_none());
        }
    }
}
