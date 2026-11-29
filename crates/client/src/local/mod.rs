//! A local game: the `game` crate running in the client's own world, with no
//! server (the tutorial and a practice match). The online client
//! predicts one rider and shows what a server replicates; here the client is
//! the runner, so [`start_tutorial`] and [`start_practice`] set up what a server would (the
//! simulation role, the death log, seeded draws, the director, the arena, the
//! human) and [`stop`] puts the world back as it was.
//!
//! Wiring, once at build ([`add_local`]): the rules of `game` (`GameRules`)
//! run only while `PlayMode::Local` holds; `simulate_players` sits outside
//! them (`add_input_and_prediction`) and runs in both modes. This module
//! knows `game` and the client's key queue; the render code reads
//! `GameView` and `LocalRider` only.

mod feed;
mod input;

use input::{spawn_humans, write_turns};

use bevy::prelude::*;
use game::GameSet;
use shared::{
    Arena, ArenaSize, DeathLog, DisplayName, IsAlive, LifeGeneration, MatchStatus, NetParams,
    Player, PlayerColor, PlayerId, Rubber, Score, SimParams, SimulationRole, SpeedMult,
    TargetSpeedMult,
};

use crate::input::{InputLifecycle, PendingInput, RespawnUi, SpectateSteps};
use crate::look::Look;
use crate::menu::MenuState;
use crate::play::{LocalKind, LocalRider, PlayMode};
use crate::settings::PlayerName;

/// On every entity spawned while a local game runs (riders, the arena, the
/// match status): [`stop`] despawns them all.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct LocalGame;

/// Wire a local game into the app, once at build; nothing runs until
/// [`start_tutorial`]. Call after `add_input_and_prediction` (the shared
/// resources, the simulation in `GameSet::Simulate`).
pub fn add_local(app: &mut App) {
    crate::play::add_play_mode(app);
    app.add_message::<crate::input::RespawnIntent>();
    app.init_resource::<PendingInput>();
    app.init_resource::<InputLifecycle>();
    app.init_resource::<RespawnUi>();
    app.init_resource::<SpectateSteps>();
    app.init_resource::<crate::input::BrakeHold>();
    game::configure_sets(app);
    // The game's rules are the local game's; online they stay off while the
    // simulation still predicts.
    app.configure_sets(
        FixedUpdate,
        game::GameRules.run_if(in_state(PlayMode::Local).and_then(resource_exists::<LocalKind>)),
    );
    // The tutorial director's systems run while its resource exists.
    game::tutorial::add_tutorial_systems(app);
    // The practice match's, gated by the match and roster resources. Bots run
    // on this thread (no `BotFan`), under the `BotValve`.
    game::practice::add_practice_systems(app);
    // The practice room's turn interval (a no-op online: no `TurnRules`).
    app.add_observer(game::stamp_turn_interval);
    // (Set conditions do not shield a system's own: no `resource_equals`.)
    let practice =
        |kind: Option<Res<LocalKind>>| kind.is_some_and(|kind| *kind == LocalKind::Practice);
    app.add_systems(
        FixedUpdate,
        (
            write_turns.in_set(GameSet::Input),
            // Humans are placed before the bots, as the server does.
            spawn_humans
                .in_set(GameSet::Spawn)
                .before(game::bot::respawn_bots),
            // The tutorial fails often and says so in its panel: no feed.
            feed::kill_feed.in_set(GameSet::Observe).run_if(practice),
        ),
    );
    app.add_observer(tag_local_game);
    app.add_systems(Update, pause_with_menu);
    app.add_systems(Last, stop_at_exit);
}

/// The client is quitting: end the local game with the rest of the world.
fn stop_at_exit(mut exits: MessageReader<AppExit>, mut commands: Commands) {
    if exits.read().count() > 0 {
        commands.queue(stop_if_running);
    }
}

/// [`stop`] when a local game runs, else nothing.
pub fn stop_if_running(world: &mut World) {
    if world.contains_resource::<LocalKind>() {
        stop(world);
    }
}

/// Tags what the game spawns (riders, the arena, the match status) so `stop`
/// despawns it. An entity it misses is caught by the entity count of the
/// "left clean" tests in `tests/local_tutorial.rs` (`snapshot`).
fn tag_local_game(
    add: On<Add, (Player, Arena, MatchStatus)>,
    local: Option<Res<LocalKind>>,
    mut commands: Commands,
) {
    if local.is_some() {
        commands.entity(add.entity).insert(LocalGame);
    }
}

/// While a local game's menu is open its clock stops (`Time<Virtual>`, which
/// drives the fixed ticks); UI motion reads `Time<Real>`. Online never pauses.
fn pause_with_menu(
    menu: Res<MenuState>,
    mode: Res<State<PlayMode>>,
    mut time: ResMut<Time<Virtual>>,
    mut by_us: Local<bool>,
) {
    let want = *mode.get() == PlayMode::Local && menu.open;
    if want && !time.is_paused() {
        time.pause();
        *by_us = true;
    } else if !want && *by_us {
        time.unpause();
        *by_us = false;
    }
}

/// Why a tutorial cannot start at `hz` ticks per second: its scripts and judge
/// are written for the compiled rate.
fn refuse_rate(hz: f64) -> Result<(), String> {
    if (hz - shared::TICK_HZ).abs() > f64::EPSILON {
        return Err(format!(
            "The tutorial runs at {} Hz and this client at {hz} Hz: restart the client \
             without CITRONAD_TICK_HZ (or Restart room at {} Hz) to play it.",
            shared::TICK_HZ,
            shared::TICK_HZ
        ));
    }
    Ok(())
}

/// Start the tutorial `steps` (`game::tutorial::load` checks them) on this client, which
/// runs at `hz`. Errors (nothing changed) when `hz` is not the tutorial's
/// rate or a local game already runs. On success the next frame is
/// `PlayMode::Local`.
pub fn start_tutorial(
    world: &mut World,
    steps: Vec<game::tutorial::Step>,
    hz: f64,
) -> Result<(), String> {
    refuse_rate(hz)?;
    if world.contains_resource::<LocalKind>() {
        return Err("A local game is already running.".to_owned());
    }
    // Before any spawn: the observer tags what it sees only while this is set.
    world.insert_resource(LocalKind::Tutorial);
    // This client is the server of the game: it steps every rider and holds
    // the deaths (a predicting client never holds either).
    world.insert_resource(SimulationRole::Server);
    world.insert_resource(DeathLog::default());
    world.insert_resource(game::Draws::Seeded(game::tutorial::SEED));
    game::tutorial::begin_tutorial(world, steps);

    let mut commands = world.commands();
    game::spawn_arena(
        &mut commands,
        ArenaSize::default(),
        SimParams::DEFAULT,
        NetParams::DEFAULT,
    );
    world.flush();
    spawn_human(world);

    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Local);
    }
    info!("Local tutorial started");
    Ok(())
}

/// Start a practice match on this client, which runs at `hz`: the shipped
/// room (`game::practice::PRACTICE`), the roster's bots on this thread, the
/// match placing everyone. Errors (nothing changed) when a local game already
/// runs. Spots and bot brains come from entropy (`rand`, outside the sim; the
/// only use of it by the client's local game). On success the next frame is
/// `PlayMode::Local`.
pub fn start_practice(world: &mut World, hz: f64) -> Result<(), String> {
    start_practice_with(world, game::practice::PRACTICE, hz)
}

/// [`start_practice`] with another room text (its game tables; tests play a
/// short round).
pub fn start_practice_with(world: &mut World, room: &str, hz: f64) -> Result<(), String> {
    if world.contains_resource::<LocalKind>() {
        return Err("A local game is already running.".to_owned());
    }
    // Before any spawn: the observer tags what it sees only while this is set.
    world.insert_resource(LocalKind::Practice);
    world.insert_resource(SimulationRole::Server);
    world.insert_resource(DeathLog::default());
    world.insert_resource(game::Draws::Entropy(rand::random));
    if let Err(error) = game::practice::begin_practice(world, room, hz) {
        stop(world);
        return Err(error);
    }
    spawn_human(world);
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Local);
    }
    info!("Local practice started");
    Ok(())
}

/// The player's rider: dead until the director places it, with the name and
/// look from the settings.
fn spawn_human(world: &mut World) {
    let name = world
        .get_resource::<PlayerName>()
        .map_or_else(|| PlayerName::default().0, |name| name.0.clone());
    let look = world.get_resource::<Look>().copied().unwrap_or_default();
    // (Split insert: the tuple Bundle limit.)
    world
        .spawn((
            Player,
            game::Human,
            game::InitialSpawn,
            // A constant: nothing here needs a nonce, and the sim has no rand.
            LifeGeneration::for_session(0),
            game::JoinOrder(0),
            PlayerId("local".to_owned()),
            SpeedMult(0.0),
            TargetSpeedMult(0.0),
            Rubber(0.0),
            IsAlive(false),
            LocalRider,
        ))
        .insert((
            DisplayName(name),
            PlayerColor(look.color),
            look.shape,
            Score::default(),
            shared::RoundTrip::default(),
        ));
}

/// End the local game, whatever its kind: every `LocalGame` entity goes, the
/// director and the server-side resources with them, the role is `Client`
/// again and the mode `Idle`. The world is as before the start (the next
/// frame's `follow_session` moves `Idle` to `Online` if a session exists).
///
/// The contract is a test, not this list: `tests/local_tutorial.rs` snapshots
/// the world's resources and entity count in `Idle`, then starts, plays and
/// stops, and expects the same snapshot (plus the values `stop` overwrites:
/// role, `Time<Virtual>`, `DriveTick`, `BotValve`, `BotMemory`, the input
/// queue). A new resource a start adds must be removed here (or in an
/// `end_*`) or that test fails.
pub fn stop(world: &mut World) {
    let entities: Vec<Entity> = world
        .query_filtered::<Entity, With<LocalGame>>()
        .iter(world)
        .collect();
    for entity in entities {
        world.despawn(entity);
    }
    game::tutorial::end_tutorial(world);
    game::practice::end_practice(world);
    world.remove_resource::<DeathLog>();
    world.remove_resource::<game::Draws>();
    world.insert_resource(SimulationRole::Client);
    world.remove_resource::<LocalKind>();
    // The queue and the life it was read for belong to the rider that is gone.
    world.insert_resource(PendingInput::default());
    world.insert_resource(InputLifecycle::default());
    world.insert_resource(RespawnUi::default());
    world.insert_resource(SpectateSteps::default());
    if let Some(mut time) = world.get_resource_mut::<Time<Virtual>>()
        && time.is_paused()
    {
        time.unpause();
    }
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Idle);
    }
    info!("Local game stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tutorial_refuses_another_tick_rate() {
        assert!(refuse_rate(shared::TICK_HZ).is_ok());
        assert!(refuse_rate(shared::TICK_HZ * 2.0).is_err());
    }
}
