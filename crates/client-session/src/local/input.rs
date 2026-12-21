//! A local game's input: the key queue's presses become the rider's turns, the
//! held brake its brake, and a brake key places a dead rider again. The queue
//! and the hold are the ones online play fills (`input::buffer_keyboard_input`);
//! only their consumer differs.

use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use game::{Draw, Draws, RiderIndex};
use shared::protocol::RespawnOutcome;
use shared::{ActionState, Drive, Life, PlayerInput, Profile, ShotLog, SoldierOf, Turn};

use crate::input::{
    BrakeHold, InputLifecycle, PendingInput, RespawnIntent, RespawnUi, SoldierHold, TurnPlayed,
    next_press,
};
use client_core::play::{
    ChatState, FirstPerson, LocalKind, LocalRider, LocalSoldier, MenuState, RespawnRefused,
    ShotSeen,
};
use tracing::debug;

/// Pop at most one queued press into this tick's `ActionState` of the local
/// rider, tagged with its life (`Turn::LeftFor(gen)`): the rule the online
/// writer follows (`input::next_press`), with no sequence number, outbox or
/// acknowledgement, since nothing travels; and the held brake, as online. In
/// `GameSet::Input`: the input is applied by this tick's simulation.
pub fn write_turns(
    mut pending: ResMut<PendingInput>,
    mut lifecycle: ResMut<InputLifecycle>,
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    brake: Res<BrakeHold>,
    mut played: MessageWriter<TurnPlayed>,
    mut riders: Query<(Entity, &mut ActionState<PlayerInput>, &Life, &Drive), With<LocalRider>>,
) {
    let Some((entity, mut action, life, drive)) = riders.iter_mut().next() else {
        return;
    };
    let press = next_press(
        &mut pending,
        &mut lifecycle,
        &menu,
        &chat,
        entity,
        life,
        // The cooldown this tick's simulation starts from.
        drive.cooldown == 0,
    );
    if press.is_some() {
        played.write(TurnPlayed);
    }
    action.0.turn = press.map_or(Turn::None, |press| {
        press.direction.to_turn(press.generation)
    });
    action.0.brake = brake.held();
}

/// This tick's walk and aim of the local soldier, as online
/// (`input::soldier::apply`). In `GameSet::Input`.
pub fn write_soldier(
    view: Res<FirstPerson>,
    hold: Res<SoldierHold>,
    mut soldiers: Query<&mut ActionState<PlayerInput>, With<LocalSoldier>>,
) {
    for mut action in &mut soldiers {
        crate::input::soldier::apply(&mut action, &view, &hold);
    }
}

/// The game's shots of this tick, for their tracers: in the shooter's color,
/// as the server tells its clients. In `GameSet::Observe`, before the log is
/// drained.
pub fn shot_tracers(
    shots: Option<Res<ShotLog>>,
    soldiers: Query<&SoldierOf>,
    profiles: Query<&Profile>,
    mut seen: MessageWriter<ShotSeen>,
) {
    let Some(shots) = shots else {
        return;
    };
    for shot in game::soldier::shots_fired(&shots.0, &soldiers, &profiles) {
        seen.write(ShotSeen(shot));
    }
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
            if let Some(mut refused) = world.get_resource_mut::<Messages<RespawnRefused>>() {
                refused.write(RespawnRefused);
            }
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
