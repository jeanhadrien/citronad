//! A local game: the `game` crate running in the client's own world, with no
//! server (a scripted experience, such as the tutorial, and a practice match). The online client
//! predicts one rider and shows what a server replicates; here the client is
//! the runner, so [`start_experience`] and [`start_practice`] set up what a server would (the
//! simulation role, the death log, seeded draws, the director, the arena, the
//! human) and [`stop`] puts the world back as it was.
//!
//! Wiring, once at build ([`add_local`]): the rules of `game` (`GameRules`)
//! run only while `PlayMode::Local` holds; `simulate_riders` sits outside
//! them (`add_input_and_prediction`) and runs in both modes. This module
//! knows `game` and the client's key queue; the render code reads
//! `GameView` and `LocalRider` only.

mod feed;
mod input;
mod replay;

use input::{shot_tracers, spawn_humans, write_soldier, write_turns};

use bevy::prelude::*;
use game::GameSet;
use shared::{
    Arena, ArenaSize, DeathLog, Drive, LifeGeneration, MatchStatus, NetParams, PawnOf, Player,
    PlayerColor, PlayerId, Profile, ShotLog, ShotOrders, SimParams, SimulationRole, SoldierOf,
    SpeedMult, Standing, TurnInterval,
};

use crate::input::{InputLifecycle, PendingInput, RespawnUi, SpectateSteps};
use crate::look::Look;
use client_core::play::{
    FirstPerson, LocalKind, LocalRider, LocalSoldier, MenuState, PlayMode, RespawnRefused,
    ShotSeen, StopLocalGame,
};
use client_core::settings::PlayerName;
use tracing::info;

/// On every entity spawned while a local game runs (riders, the arena, the
/// match status): [`stop`] despawns them all.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct LocalGame;

/// Wire a local game into the app, once at build; nothing runs until
/// [`start_experience`]. Call after `add_input_and_prediction` (the shared
/// resources, the simulation in `GameSet::Simulate`).
pub fn add_local(app: &mut App) {
    client_core::play::add_play_mode(app);
    app.add_message::<crate::input::RespawnIntent>();
    app.add_message::<RespawnRefused>();
    app.init_resource::<PendingInput>();
    app.init_resource::<InputLifecycle>();
    app.init_resource::<RespawnUi>();
    app.init_resource::<SpectateSteps>();
    app.init_resource::<crate::input::BrakeHold>();
    app.init_resource::<FirstPerson>();
    app.init_resource::<crate::input::SoldierHold>();
    app.add_message::<ShotSeen>();
    game::configure_sets(app);
    // The game's rules are the local game's; online they stay off while the
    // simulation still predicts.
    app.configure_sets(
        FixedUpdate,
        game::GameRules.run_if(in_state(PlayMode::Local).and_then(resource_exists::<LocalKind>)),
    );
    // An experience's systems run while its resource exists.
    game::experience::add_experience_systems(app);
    // The practice match's, gated by the match and roster resources. Bots run
    // on this thread (no `BotFan`), under the `BotValve`.
    game::practice::add_practice_systems(app);
    // (Set conditions do not shield a system's own: no `resource_equals`.)
    let practice =
        |kind: Option<Res<LocalKind>>| kind.is_some_and(|kind| *kind == LocalKind::Practice);
    app.add_systems(
        FixedUpdate,
        (
            // The turn that ended a pause rides on the tick after it.
            (
                write_turns.before(game::experience::replay_resume_turn),
                write_soldier,
            )
                .in_set(GameSet::Input),
            // Humans are placed before the bots, as the server does.
            spawn_humans
                .in_set(GameSet::Spawn)
                .before(game::bot::respawn_bots),
            // An experience says what happened in its own HUD: no feed.
            feed::kill_feed.in_set(GameSet::Observe).run_if(practice),
            shot_tracers.in_set(GameSet::Observe),
        ),
    );
    app.add_systems(
        FixedUpdate,
        (
            // Before the tick.s death and shot logs are drained.
            replay::observe.in_set(GameSet::Observe),
            // The whole tick is what gets recorded.
            replay::record.after(GameSet::Publish),
        )
            .run_if(resource_exists::<citronad_replay::TruthRecorder>),
    );
    app.add_systems(
        Update,
        replay::save.run_if(resource_exists::<citronad_replay::TruthRecorder>),
    );
    app.add_observer(tag_local_game);
    app.add_observer(tag_local_soldier);
    app.add_observer(on_stop_local_game);
    app.add_systems(Update, pause_with_menu);
    app.add_systems(Last, stop_at_exit);
}

fn on_stop_local_game(_: On<StopLocalGame>, mut commands: Commands) {
    commands.queue(stop_if_running);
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

/// Tags what the game spawns (players, the arena, the match status) so `stop`
/// despawns it; a player's rider goes with it. An entity it misses is caught by the entity count of the
/// "left clean" tests in `tests/local_tutorial.rs` (`snapshot`).
fn tag_local_game(
    add: On<Add<(Player, Arena, MatchStatus)>>,
    local: Option<Res<LocalKind>>,
    mut commands: Commands,
) {
    if local.is_some() {
        commands.entity(add.entity).insert(LocalGame);
    }
}

/// The local human went on foot: its soldier is "mine" (the online client
/// learns it from `Controlled`).
fn tag_local_soldier(
    add: On<Add<SoldierOf>>,
    local: Option<Res<LocalKind>>,
    soldiers: Query<&SoldierOf>,
    mine: Query<&PawnOf, With<LocalRider>>,
    mut commands: Commands,
) {
    if local.is_none() {
        return;
    }
    let Ok(of) = soldiers.get(add.entity) else {
        return;
    };
    if mine.iter().any(|rider| rider.0 == of.0) {
        commands.entity(add.entity).insert(LocalSoldier);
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

/// Compile the Luau `source` (the tutorial, or a script of the player's) and
/// [`start_experience`] it; `name` is what its error traces call it.
pub fn start_script(world: &mut World, name: &str, source: &str) -> Result<(), String> {
    let script = script::ScriptExperience::from_source(name, source)?;
    start_experience(world, Box::new(script))
}

/// Start an experience on this offline client, switched to the compiled rate
/// its scripts are written for (a server may have left it at another). Errors
/// (nothing changed) when a local game already runs. On success the next frame
/// is `PlayMode::Local`.
pub fn start_experience(
    world: &mut World,
    director: Box<dyn game::experience::ExperienceDirector>,
) -> Result<(), String> {
    if world.contains_resource::<LocalKind>() {
        return Err("A local game is already running.".to_owned());
    }
    if world
        .get_resource::<shared::TickRate>()
        .is_some_and(|rate| *rate != shared::TickRate::DEFAULT)
    {
        crate::set_tick_rate(world, shared::TICK_HZ);
    }
    // Before any spawn: the observer tags what it sees only while this is set.
    world.insert_resource(LocalKind::Tutorial);
    // This client is the server of the game: it steps every rider and holds
    // the deaths (a predicting client never holds either).
    world.insert_resource(SimulationRole::Server);
    world.insert_resource(DeathLog::default());
    // No shot resources: soldiers live only in a match, and only the match
    // drains the shot log (`game::round::drain_deaths`).
    let mut commands = world.commands();
    game::spawn_arena(
        &mut commands,
        ArenaSize::default(),
        SimParams::DEFAULT,
        NetParams::DEFAULT,
        TurnInterval::default(),
    );
    world.flush();
    spawn_human(world);
    game::experience::begin_experience(world, director, shared::TICK_HZ);

    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Local);
    }
    info!("Local experience started");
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
    insert_shots(world);
    world.insert_resource(game::Draws::Entropy(rand::random));
    let mode = |config: &game::GameConfig| script::room_mode(config, rand::random());
    if let Err(error) = game::practice::begin_practice_with(world, room, hz, mode) {
        stop(world);
        return Err(error);
    }
    spawn_human(world);
    replay::begin(world, hz);
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Local);
    }
    info!("Local practice started");
    Ok(())
}

/// The soldiers' shots, as a server holds them: the input orders them, the
/// sim fires them into the log, the match drains it (soldier.md). A practice
/// only: an experience has no match, so no soldier.
fn insert_shots(world: &mut World) {
    world.insert_resource(ShotOrders::default());
    world.insert_resource(ShotLog::default());
}

/// The local player, with the name and look from the settings, and its
/// rider: dead until the director places it.
fn spawn_human(world: &mut World) {
    let name = world
        .get_resource::<PlayerName>()
        .map_or_else(|| PlayerName::default().0, |name| name.0.clone());
    let look = world.get_resource::<Look>().copied().unwrap_or_default();
    let (_, rider) = game::rider::spawn_player(
        world,
        (
            Player,
            game::Human,
            game::InitialSpawn,
            game::JoinOrder(0),
            PlayerId("local".to_owned()),
            Profile {
                name,
                color: PlayerColor(look.color),
            },
            // The local player has a link to measure, like a hosted human.
            Standing {
                round_trip: Some(0),
                ..Standing::default()
            },
        ),
        // A constant: nothing here needs a nonce, and the sim has no rand.
        Some(LifeGeneration::for_session(0)),
    );
    world
        .entity_mut(rider)
        .insert((SpeedMult(0.0), Drive::DEAD, LocalRider));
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
    // Before its world goes: the recorder has what it needs already.
    replay::end(world);
    let entities: Vec<Entity> = world
        .query_filtered::<Entity, With<LocalGame>>()
        .iter(world)
        .collect();
    for entity in entities {
        world.despawn(entity);
    }
    game::experience::end_experience(world);
    game::practice::end_practice(world);
    world.remove_resource::<DeathLog>();
    world.remove_resource::<ShotOrders>();
    world.remove_resource::<ShotLog>();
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
