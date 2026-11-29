//! Citronad — client library.
//!
//! Everything the native client is made of, so integration tests can drive the
//! real connection, input and prediction systems without a window
//! (`citronad-nettest`). `main.rs` only adds windowing, menus and rendering.

pub mod account;
pub mod audio;
// Benchmark mode (`CITRONAD_BENCH_BMF`): desktop only, it writes a file.
#[cfg(not(target_family = "wasm"))]
pub mod bench;
pub mod browser;
pub mod chat;
pub mod config;
pub mod connection;
#[cfg(not(target_family = "wasm"))]
pub mod draft;
pub mod host;
pub mod input;
pub mod local;
pub mod local_scan;
pub mod look;
pub mod menu;
pub mod platform;
pub mod play;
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

/// Lightyear client plugins at the session's tick rate, plus the protocol
/// registration that must match the server's.
///
/// The rate is the [`shared::TickRate`] already on the app (a test or the
/// workbench set it), else `CITRONAD_TICK_HZ`, else the compiled 120 Hz. It must
/// equal the server's: the hello carries it and a server at another rate
/// refuses the join (see `shared::protocol::session_protocol_id`).
pub fn add_network(app: &mut App) {
    let rate = match app.world().get_resource::<shared::TickRate>() {
        Some(rate) => *rate,
        None => rate_from_env(),
    };
    app.insert_resource(rate);
    app.add_plugins(ClientPlugins {
        tick_duration: rate.duration(),
    });
    shared::protocol::register_protocol(app);
}

/// The rate `CITRONAD_TICK_HZ` asks for, the compiled one without it. A value that
/// is not a number or not a rate keeps the compiled rate, with a warning.
fn rate_from_env() -> shared::TickRate {
    let default = shared::TickRate::DEFAULT;
    match shared::TickRate::from_env() {
        Ok(None) => default,
        Ok(Some(hz)) => {
            let (rate, taken) = default.or_keep(hz);
            if !taken {
                warn!(
                    hz,
                    "CITRONAD_TICK_HZ is not a rate; keeping {}",
                    default.hz()
                );
            }
            rate
        }
        Err(e) => {
            warn!("{e}; keeping {}", default.hz());
            default
        }
    }
}

/// Switch the client to `hz` ticks per second, before it connects: Bevy's
/// fixed timestep, Lightyear's tick duration and the hello's id follow. A rate
/// no timestep can be made of keeps the current one (`warn!`). Returns the rate
/// in force.
///
/// Lightyear's `SetTickDuration` retimes only `Time<Fixed>`; every timeline,
/// ping and input system reads the global `TickDuration` resource instead
/// (checked in `lightyear_*-0.28.0`), which the event leaves alone, so both are
/// set here. A rate is a property of a session: never call this while
/// connected (the histories are counted in ticks of one length).
pub fn set_tick_rate(world: &mut World, hz: f64) -> shared::TickRate {
    let current = world
        .get_resource::<shared::TickRate>()
        .copied()
        .unwrap_or_default();
    let (rate, taken) = current.or_keep(hz);
    if !taken {
        warn!(hz, "Not a tick rate; keeping {}", current.hz());
    }
    world.insert_resource(rate);
    world.trigger(lightyear::core::timeline::SetTickDuration(rate.duration()));
    world.insert_resource(lightyear::core::tick::TickDuration(rate.duration()));
    if let Some(mut session) = world.get_resource_mut::<connection::Session>() {
        session.set_rate(rate.hz());
    }
    info!(hz = rate.hz(), "Tick rate set");
    rate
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
    app.init_resource::<input::BrakeHold>();
    // The turn keys also switch the spectated rider while dead.
    app.init_resource::<input::SpectateSteps>();
    // What feeds the game (a session or a local game), and the ordered sets
    // the simulation sits in (a local game puts its rules in the others).
    play::add_play_mode(app);
    game::configure_sets(app);
    app.add_message::<input::RespawnIntent>();
    app.add_message::<input::TurnPlayed>();
    app.add_message::<chat::KillNotice>();
    app.init_resource::<chat::ChatState>();
    app.init_resource::<chat::ChatLog>();
    // receive_chat reads it; `add_chat` inits it too.
    app.init_resource::<chat::ChatParams>();
    app.add_systems(
        PreUpdate,
        (
            input::follow_room_net,
            chat::receive_chat,
            input::receive_respawn_replies,
            input::receive_turn_acks,
            input::buffer_keyboard_input,
            // A brake key on a dead rider: online, the server places it again.
            input::send_respawn_request.run_if(in_state(play::PlayMode::Online)),
        )
            .chain()
            .after(bevy_egui::EguiPreUpdateSet::ProcessInput)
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
    // In `GameSet::Simulate`, outside `GameRules`: it predicts online and
    // steps every rider in a local game (`local::start_*` sets the role).
    app.add_systems(
        FixedUpdate,
        shared::simulate_players.in_set(game::GameSet::Simulate),
    );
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
            commands.entity(entity).insert((
                play::LocalRider,
                InputMarker::<shared::PlayerInput>::default(),
            ));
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
            assert!(world.get::<play::LocalRider>(player).is_some());
            assert!(world.get::<ControlledBy>(player).is_none());
        }
    }
}
