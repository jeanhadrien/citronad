//! A local game's input: the key queue's presses become the rider's turns, and
//! Space places a dead rider again. The queue is the one online play fills
//! (`input::buffer_keyboard_input`); only its consumer differs.

use bevy::prelude::*;
use game::{Draw, Draws, RiderIndex, Riders};
use shared::protocol::RespawnOutcome;
use shared::{ActionState, LifeGeneration, PlayerInput, TurnCooldown};

use crate::chat::ChatState;
use crate::input::{InputLifecycle, PendingInput, RespawnIntent, RespawnUi, next_press};
use crate::menu::MenuState;
use crate::play::LocalRider;

/// Pop at most one queued press into this tick's `ActionState` of the local
/// rider, tagged with its life (`TurnLeftFor(gen)`): the rule the online
/// writer follows (`input::next_press`), with no sequence number, outbox or
/// acknowledgement, since nothing travels. In `GameSet::Input`: the turn is
/// applied by this tick's simulation.
pub fn write_turns(
    mut pending: ResMut<PendingInput>,
    mut lifecycle: ResMut<InputLifecycle>,
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    mut riders: Query<
        (
            Entity,
            &mut ActionState<PlayerInput>,
            Option<&LifeGeneration>,
            Option<&TurnCooldown>,
        ),
        With<LocalRider>,
    >,
) {
    let Some((entity, mut action, life, cooldown)) = riders.iter_mut().next() else {
        return;
    };
    action.0 = next_press(
        &mut pending,
        &mut lifecycle,
        &menu,
        &chat,
        entity,
        life,
        cooldown,
    )
    .map_or(PlayerInput::None, |press| {
        press.direction.to_input(press.generation)
    });
}

/// Turn each `RespawnIntent` into the game's own placement rule and tell the
/// death panel the outcome, as the server's reply does online. In
/// `GameSet::Spawn`. The placement needs the world: it runs as a command.
pub fn respawn(
    mut intents: MessageReader<RespawnIntent>,
    riders: Query<Entity, With<LocalRider>>,
    mut commands: Commands,
) {
    for intent in intents.read() {
        let Ok(rider) = riders.single() else {
            continue;
        };
        let generation = intent.generation;
        commands.queue(move |world: &mut World| place(world, rider, generation));
    }
}

/// A human nobody has placed yet is placed as soon as the match lets a human
/// ride (a practice match with no bots: the round start places everyone else).
/// In `GameSet::Spawn`, practice only: the tutorial's director places its own.
pub fn place_first_spawn(world: &mut World) {
    let waiting = game::respawn::waiting_for_first_spawn(world);
    if waiting.is_empty() {
        return;
    }
    let riders = Riders::of(world);
    if !game::round::may_spawn(world, true, &riders) {
        return;
    }
    for (entity, generation) in waiting {
        world.entity_mut(entity).remove::<game::InitialSpawn>();
        let outcome =
            game::respawn::place_human(world, entity, generation, spot_base(world, generation));
        debug!(?outcome, "Local first placement");
    }
}

/// Without a seed the spot still varies from life to life: the game's own
/// entropy source decides.
fn spot_base(world: &World, generation: u128) -> u64 {
    world.get_resource::<Draws>().map_or(0, |draws| {
        draws.pick(Draw::HumanSpot, generation as u64, RiderIndex::Admitted(0))
    })
}

fn place(world: &mut World, rider: Entity, generation: u128) {
    let riders = Riders::of(world);
    let outcome = if game::round::may_spawn(world, true, &riders) {
        game::respawn::place_human(world, rider, generation, spot_base(world, generation))
    } else {
        RespawnOutcome::WaitForNextRound
    };
    debug!(?outcome, generation, "Local respawn");
    let mut ui = world.resource_mut::<RespawnUi>();
    if ui.pending_generation != Some(generation) {
        return;
    }
    ui.outcome = Some(outcome);
    // Accepted stays pending until the new life arrives.
    if outcome != RespawnOutcome::Accepted {
        ui.pending_generation = None;
    }
}
