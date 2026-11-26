//! A local game's input: the key queue's presses become the rider's turns, and
//! Space places a dead rider again. The queue is the one online play fills
//! (`input::buffer_keyboard_input`); only its consumer differs.

use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use game::{Draw, Draws, RiderIndex};
use shared::protocol::RespawnOutcome;
use shared::{ActionState, LifeGeneration, PlayerInput, TurnCooldown};

use crate::chat::ChatState;
use crate::input::{
    InputLifecycle, PendingInput, RespawnIntent, RespawnUi, TurnPlayed, next_press,
};
use crate::menu::MenuState;
use crate::play::{LocalKind, LocalRider};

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
    mut played: MessageWriter<TurnPlayed>,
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
    let press = next_press(
        &mut pending,
        &mut lifecycle,
        &menu,
        &chat,
        entity,
        life,
        cooldown,
    );
    if press.is_some() {
        played.write(TurnPlayed);
    }
    action.0 = press.map_or(PlayerInput::None, |press| {
        press.direction.to_input(press.generation)
    });
}

/// Place the local humans, as the server's `handle_respawns` does: one
/// evaluation of what the match allows per tick, then a human nobody has
/// placed yet (practice only: the tutorial's director places its own; a
/// practice match with no bots has no round start to place it) and each
/// `RespawnIntent` through the game's own placement rule, telling the death
/// panel the outcome as the server's reply does online. In `GameSet::Spawn`,
/// before the bots (`game::bot::respawn_bots`).
pub fn spawn_humans(world: &mut World, mut intents: Local<MessageCursor<RespawnIntent>>) {
    // Every intent is read once, whatever the tick does with it.
    let generations: Vec<u128> = intents
        .read(world.resource::<Messages<RespawnIntent>>())
        .map(|intent| intent.generation)
        .collect();
    let practice = world
        .get_resource::<LocalKind>()
        .is_some_and(|kind| *kind == LocalKind::Practice);
    if !practice && generations.is_empty() {
        return;
    }
    let allowed = game::respawn::allowed(world);
    if practice {
        let attempts = game::respawn::place_waiting(world, allowed, |world, entity, generation| {
            let base = spot_base(world, generation);
            Some(game::respawn::request(
                world, entity, generation, base, true,
            ))
        });
        for (_, outcome) in attempts {
            debug!(?outcome, "Local first placement");
        }
    }
    for generation in generations {
        let Ok(rider) = world
            .query_filtered::<Entity, With<LocalRider>>()
            .single(world)
        else {
            continue;
        };
        let base = spot_base(world, generation);
        let outcome = game::respawn::request(world, rider, generation, base, allowed);
        debug!(?outcome, generation, "Local respawn");
        let mut ui = world.resource_mut::<RespawnUi>();
        if ui.pending_generation != Some(generation) {
            continue;
        }
        ui.outcome = Some(outcome);
        // Accepted stays pending until the new life arrives.
        if outcome != RespawnOutcome::Accepted {
            ui.pending_generation = None;
        }
    }
}

/// Without a seed the spot still varies from life to life: the game's own
/// entropy source decides.
fn spot_base(world: &World, generation: u128) -> u64 {
    world.get_resource::<Draws>().map_or(0, |draws| {
        draws.pick(Draw::HumanSpot, generation as u64, RiderIndex::Admitted(0))
    })
}
