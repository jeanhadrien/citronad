//! Headless client runtime: network, connection lifecycle, input & turn
//! outbox, local prediction, look replication, local games (tutorial and
//! practice), headless chat and frame/network stats.
//!
//! Target-neutral (desktop + wasm32) with no GPU, windowing, audio, TUI, egui,
//! HTTP or server dependencies. Used by both `citronad-client` and
//! `citronad-nettest`.

pub mod chat;
pub mod connection;
pub mod input;
pub mod local;
pub mod look;
mod replay;
pub mod sim;
pub mod stats;
pub mod viewer;

use bevy::prelude::*;
use client_core::play;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::InputMarker;
use lightyear::prelude::*;
use tracing::{info, warn};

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
    app.add_message::<play::RespawnRefused>();
    app.add_message::<chat::KillNotice>();
    app.add_message::<chat::ChatReceived>();
    app.add_message::<shared::ModeCue>();
    app.init_resource::<chat::ChatState>();
    app.init_resource::<chat::ChatLog>();
    // receive_chat reads it; `add_chat` inits it too.
    app.init_resource::<chat::ChatParams>();
    // On foot: the view, the held walk and the tracers (`input::soldier`).
    app.init_resource::<play::FirstPerson>();
    app.init_resource::<input::SoldierHold>();
    app.init_resource::<input::AimParams>();
    app.init_resource::<client_core::settings::AimSettings>();
    app.init_resource::<client_core::settings::KeyBindings>();
    app.add_message::<play::ShotSeen>();
    app.add_systems(
        PreUpdate,
        (
            input::follow_room_net,
            chat::receive_chat,
            chat::receive_cues,
            input::receive_shots,
            input::receive_respawn_replies,
            input::receive_turn_acks,
            // Before the rider's keys: they stand aside while a soldier lives.
            input::follow_soldier,
            input::buffer_keyboard_input,
            // A brake key on a dead rider: online, the server places it again.
            input::send_respawn_request.run_if(in_state(play::PlayMode::Online)),
        )
            .chain()
            .in_set(input::ClientInputSet)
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
        (input::read_keyboard, input::write_soldier_input)
            .in_set(lightyear::prelude::client::input::InputSystems::WriteClientInputs),
    );

    // Simulation: same systems as the server, running on the predicted entity.
    // Runs in FixedUpdate, which is strictly after FixedPreUpdate (where
    // lightyear's WriteClientInputs → BufferClientInputs chains), so ActionState
    // is already populated for this tick.
    replay::add_replay(app);
    viewer::add_viewer(app);
    app.insert_resource(shared::SimulationRole::Client);
    // In `GameSet::Simulate`, outside `GameRules`: it predicts online and
    // steps every rider in a local game (`local::start_*` sets the role).
    // The soldiers' sim right after: online it walks the own predicted
    // soldier only (shots and splats are the server's); a local game runs it
    // whole.
    app.add_systems(
        FixedUpdate,
        (
            shared::simulate_riders,
            shared::simulate_soldiers.after(shared::simulate_riders),
        )
            .in_set(game::GameSet::Simulate)
            .run_if(prediction_running)
            // A replay writes the world: nothing is simulated over it.
            .run_if(not(resource_exists::<play::ReplayView>)),
    );
}

/// Whether an online client's countdown still holds `tick`: no sim runs for it
/// (MATCH-11), and the sim resumes on the server's tick even while the status
/// still says `Countdown` (MATCH-12).
pub fn frozen(status: &shared::MatchStatus, tick: u32) -> bool {
    // Ticks wrap: "before" is a negative signed distance. Keeping `unfreeze_tick`
    // through `Playing` also guards rollbacks back into countdown ticks.
    status
        .unfreeze_tick
        .is_some_and(|resume| (tick.wrapping_sub(resume) as i32) < 0)
        || (status.phase == shared::MatchPhase::Countdown && status.unfreeze_tick.is_none())
}

/// The online gate of the simulation. A local game has its own (`game`).
fn prediction_running(
    role: Res<shared::SimulationRole>,
    status: Query<&shared::MatchStatus>,
    timeline: Option<Res<LocalTimeline>>,
) -> bool {
    if *role == shared::SimulationRole::Server {
        return true;
    }
    let (Some(status), Some(timeline)) = (status.iter().next(), timeline) else {
        return true;
    };
    !frozen(status, timeline.tick().0)
}

/// Reconcile after replication, regardless of pawn/Controlled arrival order.
/// The player entity is controlled too (it is this client's seat) but takes no
/// input: only its pawns do, the rider and, while on foot, the soldier.
pub fn attach_local_input(
    mut commands: Commands,
    players: Query<
        (Entity, Option<&ControlledBy>, Has<shared::Soldier>),
        (
            Or<(With<shared::Rider>, With<shared::Soldier>)>,
            With<Controlled>,
            Without<InputMarker<shared::PlayerInput>>,
        ),
    >,
    clients: Query<Entity, (With<Client>, With<Connected>)>,
) {
    let Ok(client) = clients.single() else {
        return;
    };
    for (entity, owner, soldier) in &players {
        if owner.is_none_or(|owner| owner.owner == client) {
            let mut pawn = commands.entity(entity);
            pawn.insert(InputMarker::<shared::PlayerInput>::default());
            if soldier {
                pawn.insert(play::LocalSoldier);
            } else {
                pawn.insert(play::LocalRider);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn a_countdown_holds_the_prediction_until_the_servers_tick() {
        let status = |phase, unfreeze_tick| shared::MatchStatus {
            phase,
            unfreeze_tick,
            ..shared::MatchStatus::default()
        };
        let countdown = status(shared::MatchPhase::Countdown, Some(5));
        assert!(frozen(&countdown, 4));
        assert!(
            !frozen(&countdown, 5),
            "even before the status says Playing"
        );
        // Across the wrap of the tick counter.
        assert!(frozen(&countdown, u32::MAX));
        assert!(frozen(&status(shared::MatchPhase::Countdown, None), 9));
        assert!(!frozen(&status(shared::MatchPhase::Playing, None), 0));
    }

    #[test]
    fn local_input_setup_handles_both_replication_orders() {
        for control_first in [true, false] {
            let mut world = World::new();
            world.spawn((Client, RemoteId(PeerId::Server), Connected));
            let player = world.spawn_empty().id();
            if control_first {
                world.entity_mut(player).insert(Controlled);
            } else {
                world.entity_mut(player).insert(shared::Rider);
            }
            world.run_system_once(attach_local_input).unwrap();
            assert!(
                world
                    .get::<InputMarker<shared::PlayerInput>>(player)
                    .is_none()
            );
            if control_first {
                world.entity_mut(player).insert(shared::Rider);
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
