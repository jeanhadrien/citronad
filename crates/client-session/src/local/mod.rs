//! A local game: a mode (the tutorial, a match against bots) running in the
//! client's own world, with no server. The online client predicts one rider and
//! shows what a server replicates; here the client is the runner, so
//! [`start_mode`] sets up what a server would (the simulation role, the death
//! log, seeded draws, the mode, the bots, the human) and [`stop`] puts the
//! world back as it was.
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
use game::api::ModeOverrides;
use game::{GameSet, RoomOverrides};
use shared::{
    Arena, DeathLog, Drive, LifeGeneration, MatchStatus, PawnOf, Player, PlayerColor, PlayerId,
    Profile, ShotLog, ShotOrders, SimulationRole, SoldierOf, SpeedMult, Standing, WorldStatus,
};

use crate::input::{InputLifecycle, PendingInput, RespawnUi, SpectateSteps};
use crate::look::Look;
use client_core::play::{
    FirstPerson, LocalRider, LocalSession, LocalSoldier, MenuState, PlayMode, RespawnRefused,
    ShotSeen, StopLocalGame,
};
use client_core::settings::PlayerName;
use tracing::info;

/// On every entity spawned while a local game runs (riders, the arena, the
/// mode's status): [`stop`] despawns them all.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct LocalGame;

/// Wire a local game into the app, once at build; nothing runs until
/// [`start_mode`]. Call after `add_input_and_prediction` (the shared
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
        game::GameRules.run_if(in_state(PlayMode::Local).and_then(resource_exists::<LocalSession>)),
    );
    // The mode's systems and the roster's respawns, each gated by its resource.
    // Bots run on this thread (no `BotFan`), under the `BotValve`.
    game::mode::add_mode_systems(app);
    game::bot::add_bots_systems(app);
    app.add_systems(
        FixedUpdate,
        (
            // The turn that ended a pause rides on the tick after it.
            (
                write_turns.before(game::mode::replay_resume_turn),
                write_soldier,
            )
                .in_set(GameSet::Input),
            // Humans are placed before the bots, as the server does.
            spawn_humans
                .in_set(GameSet::Spawn)
                .before(game::bot::respawn_bots),
            // A mode without a match says what happened in its own HUD: no feed.
            feed::kill_feed
                .in_set(GameSet::Observe)
                .run_if(resource_exists::<game::MatchState>),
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
    if world.contains_resource::<LocalSession>() {
        stop(world);
    }
}

/// Tags what the game spawns (players, the arena, the mode's status) so `stop`
/// despawns it; a player's rider goes with it. An entity it misses is caught by the entity count of the
/// "left clean" tests in `tests/local_tutorial.rs` (`snapshot`).
fn tag_local_game(
    add: On<Add<(Player, Arena, MatchStatus, WorldStatus)>>,
    local: Option<Res<LocalSession>>,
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
    local: Option<Res<LocalSession>>,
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

/// [`start_mode`] a shipped mode (`script::MODES`).
pub fn start_builtin(world: &mut World, id: &str, hz: f64) -> Result<(), String> {
    let preset = script::builtin_mode(id).ok_or_else(|| format!("no mode {id:?}"))?;
    // The tutorial's steps are tuned at the compiled rate.
    let hz = if id == "tutorial" {
        shared::TICK_HZ
    } else {
        hz
    };
    start_mode(world, preset.id, preset.source, None, hz)
}

/// Start the Luau mode `source` on this offline client at `hz` ticks per second
/// (a server may have left it at another rate), with `overrides` over its
/// setup; `name` is what its error traces call it. A match mode gets the bots of
/// its roster, waits for the human and is recorded. Errors (nothing changed)
/// when a local game already runs or the mode cannot run. Spots and bot brains
/// of a match come from entropy (`rand`, outside the sim; the only use of it by
/// the client's local game). On success the next frame is `PlayMode::Local`.
pub fn start_mode(
    world: &mut World,
    name: &str,
    source: &str,
    overrides: Option<&ModeOverrides>,
    hz: f64,
) -> Result<(), String> {
    if world.contains_resource::<LocalSession>() {
        return Err("A local game is already running.".to_owned());
    }
    let (mut setup, mode) = script::ScriptMode::load(name, source)?;
    if let Some(overrides) = overrides {
        setup.apply_overrides(overrides);
    }
    if let Some(config) = &mut setup.match_config {
        config.needs_human = true;
    }
    let setup = setup.validate(hz)?;
    // Only a match has a roster: a mode without one seats its own riders.
    let roster = match setup.match_rules() {
        Some(_) => Some(RoomOverrides::resolve_roster(&setup.setup().bots.roster, None)?.0),
        None => None,
    };
    let matched = roster.is_some();

    if world
        .get_resource::<shared::TickRate>()
        .is_some_and(|rate| rate.hz() != hz)
    {
        crate::set_tick_rate(world, hz);
    }
    // Before any spawn: the observer tags what it sees only while this is set.
    world.insert_resource(LocalSession);
    // This client is the server of the game: it steps every rider and holds
    // the deaths (a predicting client never holds either).
    world.insert_resource(SimulationRole::Server);
    world.insert_resource(DeathLog::default());
    // The soldiers' shots, as a server holds them: the input orders them, the
    // sim fires them into the log, the match drains it (soldier.md).
    world.insert_resource(ShotOrders::default());
    world.insert_resource(ShotLog::default());
    if matched {
        world.insert_resource(game::Draws::Entropy(rand::random));
    }
    game::mode::begin_mode(world, setup, Box::new(mode), hz, true, None);
    if let Some(roster) = roster {
        game::bot::seat_roster(world, roster);
    }
    spawn_human(world);
    if matched {
        replay::begin(world, hz);
    }
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Local);
    }
    info!(mode = name, "Local game started");
    Ok(())
}

/// The local player, with the name and look from the settings, and its
/// rider: dead until the mode places it.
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

/// End the local game: the mode and every `LocalGame` entity go, the
/// server-side resources with them, the role is `Client`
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
    game::mode::end_mode(world);
    game::bot::unseat_roster(world);
    let entities: Vec<Entity> = world
        .query_filtered::<Entity, With<LocalGame>>()
        .iter(world)
        .collect();
    for entity in entities {
        world.despawn(entity);
    }
    world.remove_resource::<DeathLog>();
    world.remove_resource::<ShotOrders>();
    world.remove_resource::<ShotLog>();
    world.remove_resource::<game::Draws>();
    world.insert_resource(SimulationRole::Client);
    world.remove_resource::<LocalSession>();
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
