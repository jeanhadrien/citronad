//! The one mode runner: it shows a [`ModeController`] each tick as a
//! [`ModeView`] and applies the [`ModeCommand`]s it queues. A setup with a
//! match plays it through [`crate::round`] (the controller then judges the
//! rounds); one without leaves the riders, pauses and the end to the
//! controller.

use std::collections::{BTreeMap, BTreeSet};

use bevy_app::{App, FixedUpdate};
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::SystemCondition;
use bots::Brain;
use bots::config::Personality;
use bots::spec::{BuildSpec, DEFAULT_DIFFICULTY};
use bots::zones::ZoneRole;
use scene::room::ZoneSetup;
use scene::{MAX_RIDERS, Scene};
use serde::Deserialize;
use serde::de::IntoDeserializer;
use shared::spawn::{SafeSpawn, SpawnField, placed_at};
use shared::{
    ActionState, Announcement, Arena, ArenaSize, DeathLog, DeathRecord, FogRules, Life,
    LifeGeneration, MatchPhase, MatchStep, NetParams, Player, PlayerInput, Rider, RoundCall,
    RoundEnd, Score, ShotLog, Side, SimParams, Standing, TeamId, Turn, WallSegments, WorldStatus,
    ZoneEvent, ZoneOwner, arena_walls, clip_text,
};
use tracing::{info, warn};

use crate::api::{
    HumanInputView, MatchPhaseView, ModeApi, ModeCommand, ModeCue, ModeHud, ModeView, RiderHandle,
    RiderView, RoundWinner, SpawnKind, SpawnRiderSpec, ValidatedSetup, ZoneEventKind,
    ZoneEventView, ZoneHandle, ZoneSpec, check_walls, physics_is_sane,
};
use crate::bot::{BotBrain, BotDrive, BotMemory, DriveTick};
use crate::director::{DirectorAction, MatchView, ModeDirector, RoomMode, TickSnapshot};
use crate::draws::{Draw, Draws, JoinOrder, RiderIndex};
use crate::experience::{arena_params, death_views, rider_view, zone_views};
use crate::player::{Human, InitialSpawn, Players, Respawns, retire};
use crate::rider::{LeftPawns, player_of, rider_of};
use crate::round::{
    self, ANNOUNCE_RATE, CUE_RATE, HUD_PER_SEC, MatchState, Throttle, ticks_between,
};
use crate::script::Script;
use crate::zone::{self, ZoneLog};
use crate::{GameSet, configure_sets};

/// The seed a mode's riders are placed with, and of its draws unless the runner
/// brings others.
pub const SEED: u64 = 0;

/// The rules of a mode. Deterministic: its view and [`ModeApi::draw_u64`] are
/// all it reads.
pub trait ModeController: core::fmt::Debug + Send + Sync {
    /// The match begins a new match, before its first round.
    fn on_match_start(&mut self) {}

    /// The match begins a round's countdown.
    fn on_round_start(&mut self) {}

    /// In a match, every `Playing` tick. Without one, every tick, paused or
    /// not, from the first tick a human is there (at once after
    /// [`ModeState::run_headless`]), until the mode finishes.
    fn on_tick(&mut self, api: &mut ModeApi);
}

#[derive(Resource, Debug)]
pub struct ModeState {
    controller: Box<dyn ModeController>,
    hz: f64,
    is_local: bool,
    has_match: bool,
    status: Entity,
    name: String,
    teams: usize,
    score_target: Option<i32>,
    /// Draws taken so far.
    draws: u64,
    /// Ticks run without a match, paused ones included.
    tick: u64,
    /// Humans that held the brake on the last tick.
    braking: BTreeSet<Entity>,
    /// Commands refused once already, so each is logged once.
    refused: BTreeSet<&'static str>,

    // Without a match only.
    paused: bool,
    finished: bool,
    /// Handle to player entity.
    riders: BTreeMap<RiderHandle, Entity>,
    next_handle: u32,
    /// A human was there on the last tick.
    present: bool,
    /// The controller ticks.
    started: bool,
    headless: bool,
    /// The turn that ended a pause, to ride on the next tick.
    resume_turn: Turn,
    /// The HUD to show, sanitized.
    hud: Option<ModeHud>,
    /// Ticks published, the clock of the limits below.
    clock: u64,
    hud_due: u64,
    announces: Throttle,
    cues: Throttle,
}

impl ModeState {
    /// The entity carrying [`WorldStatus`] and [`ModeHud`]; the runner despawns
    /// it.
    pub fn status_entity(&self) -> Option<Entity> {
        Some(self.status)
    }

    pub fn has_match(&self) -> bool {
        self.has_match
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Tick the controller without waiting for a human.
    pub fn run_headless(&mut self) {
        self.headless = true;
    }

    fn warn_once(&mut self, command: &'static str, why: &str) {
        if self.refused.insert(command) {
            warn!(command, "Mode: {why}");
        }
    }
}

/// What the match asks of its director that the controller does not decide
/// tick by tick. The controller itself judges through [`judge`].
#[derive(Debug)]
struct MatchScoring {
    roles: Vec<ZoneRole>,
    awards_points: bool,
    round_win_points: i32,
    score_target: Option<i32>,
}

impl ModeDirector for MatchScoring {
    fn on_round_start(&mut self) {}

    fn on_tick(&mut self, _: &TickSnapshot, _: Option<&MatchView>) -> Vec<DirectorAction> {
        Vec::new()
    }

    fn zone_roles(&self, _: &[ZoneSetup]) -> Vec<ZoneRole> {
        self.roles.clone()
    }

    fn round_win_points(&self) -> i32 {
        self.round_win_points
    }

    fn awards_points(&self) -> bool {
        self.awards_points
    }

    fn score_target_reached(&self, points: i32) -> bool {
        self.score_target.is_some_and(|target| points >= target)
    }
}

fn zone_setup(spec: &ZoneSpec) -> ZoneSetup {
    ZoneSetup {
        zone: spec.zone,
        behavior: spec.behavior,
        style: spec.style,
    }
}

/// Marks an app whose mode systems are registered.
#[derive(Resource)]
struct ModeAdded;

/// The mode's systems, once at build, each running only while a [`ModeState`]
/// exists ([`begin_mode`]). The runner puts `simulate_riders` in `Simulate`,
/// inserts the `DeathLog` and orders its human input before
/// [`replay_resume_turn`].
pub fn add_mode_systems(app: &mut App) {
    if app.world().contains_resource::<ModeAdded>() {
        return;
    }
    app.insert_resource(ModeAdded);
    configure_sets(app);
    crate::bot::add_drive(app, crate::bot::BotDebugConfig::default());
    crate::script::add_script_systems(app);
    // The match half: its zones, scores, status and messages.
    round::add_match_systems(app);
    app.configure_sets(FixedUpdate, GameSet::Simulate.run_if(mode_sim_running));
    app.configure_sets(FixedUpdate, BotDrive.run_if(mode_sim_running));
    let running = resource_exists::<ModeState>;
    let freeform = resource_exists::<ModeState>.and_then(not(resource_exists::<MatchState>));
    app.add_systems(
        FixedUpdate,
        (
            // After the runner's human input, before the sim reads it.
            replay_resume_turn
                .in_set(GameSet::Input)
                .before(BotDrive)
                .run_if(running),
            // A match steps its own.
            step_mode_zones
                .in_set(GameSet::Observe)
                .run_if(freeform.clone()),
            // After the soldiers, so who went on foot is alive (SOL-11).
            advance_mode
                .in_set(GameSet::Direct)
                .after(crate::soldier::step_soldiers)
                .run_if(running),
            publish_mode_status.in_set(GameSet::Publish).run_if(running),
            // A match drains its own.
            drain_mode_deaths.in_set(GameSet::Publish).run_if(freeform),
        ),
    );
}

/// Start a mode in a session running at `hz` ticks per second; `is_local`: no
/// client is sent anything, so nothing is rate limited. An arena already there
/// takes the setup's size, physics and walls; else one is spawned. Returns the
/// status entity ([`ModeState::status_entity`]).
///
/// The runner has inserted the `DeathLog` (and the [`Draws`] for other than the
/// default seed), adds the humans and seats the bots of `setup.bots`; it
/// despawns the humans, the arena and the status entity after [`end_mode`].
pub fn begin_mode(
    world: &mut World,
    setup: ValidatedSetup,
    controller: Box<dyn ModeController>,
    hz: f64,
    is_local: bool,
    fog: Option<FogRules>,
) -> Entity {
    end_mode(world);
    // A match the mode does not drive would hold back its systems.
    if world.contains_resource::<MatchState>() {
        round::end_match(world);
    }
    let ValidatedSetup {
        setup,
        rules,
        interval,
    } = setup;
    let mut name = setup.name;
    clip_text(&mut name, shared::MAX_HUD_TEXT);
    let riding = living_pawns(world);
    crate::rider::stop(world, &riding);
    set_arena(world, &setup.arena, interval);

    let zones: Vec<ZoneSetup> = setup.zones.iter().map(zone_setup).collect();
    let roles: Vec<ZoneRole> = (0..=u8::MAX)
        .zip(&setup.zones)
        .map(|(index, spec)| spec.role_at(index))
        .collect();
    let has_match = rules.is_some();
    let (mut teams, mut score_target) = (0, None);
    let status = world
        .spawn((
            WorldStatus {
                mode_name: name.clone(),
                ..WorldStatus::default()
            },
            ModeHud::default(),
        ))
        .id();
    if let (Some(rules), Some(config)) = (rules, setup.match_config) {
        teams = config.teams.0.len();
        score_target = config.score_target;
        let mode = RoomMode {
            name: name.clone(),
            teams: config.teams,
            layout: config.spawns,
            zones,
            walls: setup.arena.walls,
            director: Box::new(MatchScoring {
                roles,
                awards_points: config.awards_points,
                round_win_points: config.round_win_points,
                score_target,
            }),
        };
        let mut state = MatchState::new(rules).at_rate(hz).with_mode(mode);
        state.fog = fog;
        state.set_local(is_local);
        state.set_status_entity(status);
        let shown = state.initial_status();
        let shown_teams = (teams > 0).then(|| state.teams().clone());
        let mut entity = world.entity_mut(status);
        entity.insert((shown, Announcement::default()));
        if let Some(teams) = shown_teams {
            entity.insert(teams);
        }
        round::begin_match(world, state);
        round::sync_walls(world);
    } else {
        world.entity_mut(status).insert(Announcement::default());
        world.insert_resource(Respawns::Never);
        world.insert_resource(ZoneLog::default());
        for (spec, role) in zones.iter().zip(roles) {
            zone::add_zone(world, spec, role);
        }
    }
    if let Some(fog) = fog {
        world.entity_mut(status).insert(fog);
    }
    world.insert_resource(DriveTick::default());
    world.insert_resource(BotMemory::default());
    world.insert_resource(ModeState {
        controller,
        hz,
        is_local,
        has_match,
        status,
        name,
        teams,
        score_target,
        draws: 0,
        tick: 0,
        braking: BTreeSet::new(),
        refused: BTreeSet::new(),
        paused: false,
        finished: false,
        riders: BTreeMap::new(),
        next_handle: RiderHandle::PLAYER.0 + 1,
        present: false,
        started: false,
        headless: false,
        resume_turn: Turn::None,
        hud: None,
        clock: 0,
        hud_due: 0,
        announces: Throttle::default(),
        cues: Throttle::default(),
    });
    status
}

/// End the mode, if one runs: its state, zones and the riders it spawned go,
/// and the status entity loses its [`WorldStatus`] and HUD.
pub fn end_mode(world: &mut World) {
    let Some(mut state) = world.remove_resource::<ModeState>() else {
        return;
    };
    if state.has_match {
        round::end_match(world);
    } else {
        clear_riders(world, &mut state);
        zone::despawn_zones(world);
        world.remove_resource::<ZoneLog>();
        world.remove_resource::<Respawns>();
    }
    if let Ok(mut status) = world.get_entity_mut(state.status) {
        status.remove::<(WorldStatus, ModeHud)>();
    }
    world.insert_resource(DriveTick::default());
    world.insert_resource(BotMemory::default());
}

/// Give the arena the setup's size, physics, turn interval and walls.
fn set_arena(world: &mut World, setup: &crate::api::ArenaSetup, interval: shared::TurnInterval) {
    let existing = world
        .query_filtered::<Entity, With<Arena>>()
        .iter(world)
        .next();
    let arena = match existing {
        Some(arena) => arena,
        None => {
            let arena = crate::arena::spawn_arena(
                &mut world.commands(),
                setup.size,
                setup.physics,
                NetParams::DEFAULT,
                interval,
            );
            world.flush();
            arena
        }
    };
    let mut walls = arena_walls(setup.size.width, setup.size.height);
    walls.extend(&setup.walls);
    world
        .entity_mut(arena)
        .insert((setup.size, setup.physics, interval, WallSegments(walls)));
}

/// Whether the sim runs as far as the mode goes: not while one without a match
/// is paused (a match pauses it itself, [`round::sim_running`]).
fn mode_sim_running(state: Option<Res<ModeState>>) -> bool {
    state.is_none_or(|state| state.has_match || !state.paused)
}

/// Give the human back the turn that ended a pause: inputs last one tick, and
/// the mode saw this one after the sim's turn to take it had passed.
pub fn replay_resume_turn(
    mut state: ResMut<ModeState>,
    humans: Query<&shared::Pawn, With<Human>>,
    mut inputs: Query<&mut ActionState<PlayerInput>>,
) {
    if state.resume_turn == Turn::None {
        return;
    }
    let turn = std::mem::take(&mut state.resume_turn);
    let first = state.riders.get(&RiderHandle::PLAYER).copied();
    if let Some(mut input) = first
        .and_then(|player| humans.get(player).ok())
        .and_then(|pawn| inputs.get_mut(pawn.get()).ok())
        && input.0.turn == Turn::None
    {
        input.0.turn = turn;
    }
}

/// The zones of a mode without a match, while it runs.
fn step_mode_zones(world: &mut World) {
    let state = world.resource::<ModeState>();
    if !state.paused && state.started {
        let hz = state.hz;
        zone::step_world_zones(world, hz);
    }
}

fn drain_mode_deaths(
    deaths: ResMut<DeathLog>,
    zones: Option<ResMut<ZoneLog>>,
    shots: Option<ResMut<ShotLog>>,
    left: Option<ResMut<LeftPawns>>,
) {
    round::drain_deaths(deaths, zones, shots, left);
}

/// Run the mode one tick.
pub fn advance_mode(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<ModeState>| {
        let inputs = read_inputs(world);
        if state.has_match {
            step_match(world, &mut state, &inputs);
        } else {
            step_freeform(world, &mut state, &inputs);
        }
    });
}

/// Every human's input, by player.
fn read_inputs(world: &mut World) -> BTreeMap<Entity, PlayerInput> {
    world
        .query_filtered::<Entity, (With<Human>, With<Player>)>()
        .iter(world)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|player| {
            let input = rider_of(world, player)
                .and_then(|pawn| world.get::<ActionState<PlayerInput>>(pawn))
                .map_or_else(PlayerInput::default, |input| input.0);
            (player, input)
        })
        .collect()
}

/// The inputs as the mode reads them, under `handle`'s names; remembers who
/// holds the brake.
fn input_views(
    state: &mut ModeState,
    inputs: &BTreeMap<Entity, PlayerInput>,
    handle: impl Fn(Entity) -> Option<RiderHandle>,
) -> BTreeMap<RiderHandle, HumanInputView> {
    let views = inputs
        .iter()
        .filter_map(|(&player, input)| {
            let view = HumanInputView {
                turn: input.turn,
                brake: input.brake,
                brake_pressed: input.brake && !state.braking.contains(&player),
            };
            Some((handle(player)?, view))
        })
        .collect();
    remember_brakes(state, inputs);
    views
}

fn remember_brakes(state: &mut ModeState, inputs: &BTreeMap<Entity, PlayerInput>) {
    state.braking = inputs
        .iter()
        .filter(|(_, input)| input.brake)
        .map(|(&player, _)| player)
        .collect();
}

/// One call of the controller on `view`: its commands.
fn ask(
    world: &World,
    state: &mut ModeState,
    view: &ModeView,
    next_handle: u32,
) -> (Vec<ModeCommand>, u32) {
    let draws = world
        .get_resource::<Draws>()
        .copied()
        .unwrap_or(Draws::Seeded(SEED));
    let mut count = state.draws;
    let mut rng = || {
        count += 1;
        draws.pick(Draw::Experience, count, RiderIndex::Seat(0))
    };
    let mut api = ModeApi::new(view, next_handle, &mut rng);
    state.controller.on_tick(&mut api);
    let asked = api.finish_tick();
    state.draws = count;
    asked
}

fn zone_events(
    log: &[(u8, ZoneOwner, ZoneEvent)],
    team_of: impl Fn(Entity) -> Option<u8>,
    handle: impl Fn(Entity) -> Option<RiderHandle>,
) -> Vec<ZoneEventView> {
    log.iter()
        .map(|&(index, _, event)| {
            let (kind, rider, team) = match event {
                ZoneEvent::Entered(r) => (ZoneEventKind::Entered, handle(r), team_of(r)),
                ZoneEvent::Exited(r) => (ZoneEventKind::Exited, handle(r), team_of(r)),
                ZoneEvent::Conquered { by } => {
                    let (rider, team) = match by {
                        Some(Side::Rider(r)) => (handle(r), team_of(r)),
                        Some(Side::Team(team)) => (None, Some(team.0)),
                        None => (None, None),
                    };
                    (ZoneEventKind::Conquered, rider, team)
                }
            };
            ZoneEventView {
                zone: ZoneHandle(u32::from(index)),
                kind,
                rider,
                team,
            }
        })
        .collect()
}

fn team_number(world: &World, player: Entity) -> Option<u8> {
    Some(world.get::<Standing>(player)?.team?.0)
}

fn step_match(world: &mut World, state: &mut ModeState, inputs: &BTreeMap<Entity, PlayerInput>) {
    let mut judged = false;
    let step = round::advance_match_with(world, |world, players| {
        judged = true;
        judge(world, state, players, inputs)
    });
    if !judged {
        remember_brakes(state, inputs);
    }
    match step {
        MatchStep::Break { new_match: true } => state.controller.on_match_start(),
        MatchStep::Countdown { .. } => state.controller.on_round_start(),
        _ => {}
    }
}

/// One `Playing` tick of a match: ask the controller, apply what it may do and
/// return its call to end the round.
fn judge(
    world: &mut World,
    state: &mut ModeState,
    players: &Players,
    inputs: &BTreeMap<Entity, PlayerInput>,
) -> Option<RoundCall> {
    let facts = round::tick_facts(world, players);
    let shown = round::match_view(world, players, &facts.riders, &facts.deaths);
    let handles: BTreeMap<Entity, RiderHandle> =
        shown.players.iter().map(|(&h, &p)| (p, h)).collect();
    let handle = |player| handles.get(&player).copied();
    let matched = world.resource::<MatchState>();
    let phase = MatchPhaseView {
        phase: matched.phase(),
        round: matched.round(),
        rounds: matched.rules().rounds,
        secs_left: matched.secs_left(),
        time_up: matched.time_up(),
    };
    let engine = shown.engine;
    let view = ModeView {
        tick: engine.tick,
        hz: engine.hz,
        dt: engine.dt,
        is_local: state.is_local,
        arena_size: engine.arena_size,
        physics: engine.physics,
        paused: false,
        finished: false,
        riders: engine.riders,
        inputs: input_views(state, inputs, handle),
        deaths: engine.deaths,
        zones: engine.zones,
        zone_events: zone_events(&facts.zones, |p| team_number(world, p), handle),
        match_view: Some(phase),
        no_humans: facts.no_humans,
    };
    let next = view
        .riders
        .iter()
        .map(|r| r.handle.0 + 1)
        .max()
        .unwrap_or(1);
    let (commands, _) = ask(world, state, &view, next);

    let mut cued = Vec::new();
    let mut call: Option<RoundCall> = None;
    for command in commands {
        match command {
            ModeCommand::AddScore { handle: who, delta } => {
                if let Some(&player) = shown.players.get(&who) {
                    let team = team_number(world, player).map(TeamId);
                    round::add_points(world, Some(player), team, delta);
                }
            }
            ModeCommand::AddTeamScore { team, delta } => {
                round::add_points(world, None, Some(TeamId(team)), delta);
            }
            ModeCommand::RetireRider(who) => {
                if let Some(&player) = shown.players.get(&who) {
                    retire(world, &[player]);
                }
            }
            ModeCommand::EndRound {
                winner,
                reason,
                end_match,
            } => {
                let call = call.get_or_insert_with(|| {
                    let mut reason = reason.unwrap_or_else(|| RoundEnd::Rule.label().to_owned());
                    clip_text(&mut reason, shared::MAX_HUD_TEXT);
                    RoundCall {
                        winners: Vec::new(),
                        reason,
                        end_match: false,
                    }
                });
                call.end_match |= end_match;
                let side = match winner {
                    Some(RoundWinner::Rider(who)) => shown
                        .players
                        .get(&who)
                        .map(|&p| Side::of(p, team_number(world, p).map(TeamId))),
                    Some(RoundWinner::Team(team)) => {
                        (usize::from(team) < state.teams).then_some(Side::Team(TeamId(team)))
                    }
                    None => None,
                };
                if winner.is_some() && side.is_none() {
                    warn!(?winner, "Mode: no such winner");
                }
                if let Some(side) = side {
                    call.claim(side);
                }
            }
            ModeCommand::SetHud(hud) => {
                world.resource_mut::<MatchState>().show_hud(hud.sanitized());
            }
            ModeCommand::Announce { text, color } => {
                world.resource_mut::<MatchState>().announce(text, color);
            }
            ModeCommand::PlayCue(cue) => {
                if !cued.contains(&cue) {
                    cued.push(cue);
                    if world.resource_mut::<MatchState>().take_cue() {
                        play(world, cue);
                    }
                }
            }
            ModeCommand::SetPhysics(physics) => set_physics(world, *physics),
            ModeCommand::AddZone(spec) => add_zone(world, state, &spec),
            ModeCommand::ClearZones => zone::despawn_zones(world),
            ModeCommand::SetPaused(_) => state.warn_once("set_paused", "a match pauses itself"),
            ModeCommand::SpawnRider { .. } => {
                state.warn_once("spawn_rider", "a match places its riders");
            }
            ModeCommand::RetireAll => state.warn_once("retire_all", "a match retires itself"),
            ModeCommand::SetWalls(_) => {
                state.warn_once("set_walls", "a match keeps its walls");
            }
            ModeCommand::Finish => state.warn_once("finish", "a match ends by its rounds"),
        }
    }
    if let Some(target) = state.score_target {
        let reached: Vec<Side> = round::sides(world)
            .into_iter()
            .filter(|(_, score)| score.points >= target)
            .map(|(side, _)| side)
            .collect();
        if !reached.is_empty() {
            let call = call.get_or_insert_with(|| RoundCall {
                winners: Vec::new(),
                reason: "Score reached".to_owned(),
                end_match: false,
            });
            call.end_match = true;
            // The mode's own winner stands.
            if call.winners.is_empty() {
                call.winners = reached;
            }
        }
    }
    call
}

fn step_freeform(world: &mut World, state: &mut ModeState, inputs: &BTreeMap<Entity, PlayerInput>) {
    let humans = seat_humans(world, state);
    if humans.is_empty() && state.present {
        info!("Mode: the player left");
        clear_riders(world, state);
        state.paused = false;
    }
    state.present = !humans.is_empty();
    state.started |= state.present || state.headless;
    if state.finished || !state.started {
        remember_brakes(state, inputs);
        return;
    }
    state.tick += 1;

    let deaths = world
        .get_resource::<DeathLog>()
        .map_or_else(Vec::new, |log| {
            crate::rider::deaths_by_player(&log.0, |pawn| player_of(world, pawn))
        });
    count_scores(world, &deaths);
    let view = freeform_view(world, state, inputs, &deaths);

    let was_paused = state.paused;
    let (commands, next_handle) = ask(world, state, &view, state.next_handle);
    state.next_handle = next_handle;
    apply(world, state, commands);

    if was_paused && !state.paused {
        state.resume_turn = humans
            .first()
            .and_then(|human| inputs.get(human))
            .map_or(Turn::None, |input| input.turn);
    }
}

fn freeform_view(
    world: &mut World,
    state: &mut ModeState,
    inputs: &BTreeMap<Entity, PlayerInput>,
    deaths: &[DeathRecord],
) -> ModeView {
    let (arena_size, physics) = arena_params(world);
    let zones = zone_views(world);
    let log = world
        .get_resource::<ZoneLog>()
        .map_or_else(Vec::new, |log| log.0.clone());
    let handles: BTreeMap<Entity, RiderHandle> =
        state.riders.iter().map(|(&h, &p)| (p, h)).collect();
    let handle = |player| handles.get(&player).copied();
    let inputs = input_views(state, inputs, handle);
    let riders: Vec<RiderView> = {
        let mut seated: Vec<(bool, Option<u64>, RiderHandle, Entity)> = state
            .riders
            .iter()
            .map(|(&handle, &player)| {
                let human = world.get::<Human>(player).is_some();
                let order = world.get::<JoinOrder>(player).map(|order| order.0);
                (!human, order.filter(|_| human), handle, player)
            })
            .collect();
        seated.sort();
        seated
            .into_iter()
            .filter_map(|(scripted, _, handle, player)| {
                rider_view(world, handle, player, !scripted, &physics)
            })
            .collect()
    };
    ModeView {
        tick: state.tick,
        hz: state.hz,
        dt: (1.0 / state.hz) as f32,
        is_local: state.is_local,
        arena_size,
        physics,
        paused: state.paused,
        finished: state.finished,
        riders,
        inputs,
        deaths: death_views(world, deaths, handle),
        zones,
        zone_events: zone_events(&log, |p| team_number(world, p), handle),
        match_view: None,
        no_humans: !state.present,
    }
}

/// The humans by join order, each with a handle; the first one is
/// [`RiderHandle::PLAYER`].
fn seat_humans(world: &mut World, state: &mut ModeState) -> Vec<Entity> {
    let mut humans: Vec<(Option<u64>, Entity)> = world
        .query_filtered::<(Entity, Option<&JoinOrder>), (With<Human>, With<Player>)>()
        .iter(world)
        .map(|(entity, order)| (order.map(|order| order.0), entity))
        .collect();
    humans.sort();
    // Forget who left.
    state
        .riders
        .retain(|_, &mut player| world.get_entity(player).is_ok());
    for &(_, human) in &humans {
        if state.riders.values().any(|&seated| seated == human) {
            continue;
        }
        let handle = if state.riders.contains_key(&RiderHandle::PLAYER) {
            let handle = RiderHandle(state.next_handle);
            state.next_handle = state.next_handle.saturating_add(1);
            handle
        } else {
            RiderHandle::PLAYER
        };
        state.riders.insert(handle, human);
    }
    humans.into_iter().map(|(_, entity)| entity).collect()
}

/// Credit the tick's deaths to the players, as a match does.
fn count_scores(world: &mut World, deaths: &[DeathRecord]) {
    let team_of = |player| world.get::<Standing>(player).and_then(|s| s.team);
    let credits: Vec<_> = Score::credits(deaths, team_of).collect();
    for (player, credit) in credits {
        if let Some(mut standing) = world.get_mut::<Standing>(player) {
            standing.score.add(credit);
        }
    }
}

/// Apply the commands in order. Consecutive spawns are placed together, so a
/// safe spawn stays clear of the fixed starts that come with it.
fn apply(world: &mut World, state: &mut ModeState, commands: Vec<ModeCommand>) {
    let mut spawns = Vec::new();
    // Each sound once a tick, however often the mode asks.
    let mut cued = Vec::new();
    for command in commands {
        if let ModeCommand::SpawnRider { handle, spec } = command {
            spawns.push((handle, spec));
            continue;
        }
        spawn_riders(world, state, std::mem::take(&mut spawns));
        match command {
            // Batched above.
            ModeCommand::SpawnRider { .. } => {}
            ModeCommand::SetWalls(inner) => set_walls(world, inner),
            ModeCommand::SetPhysics(next) => set_physics(world, *next),
            ModeCommand::SetPaused(paused) => state.paused = paused,
            ModeCommand::RetireRider(handle) => retire_rider(world, state, handle),
            ModeCommand::RetireAll => {
                clear_riders(world, state);
                world.insert_resource(DriveTick::default());
                world.insert_resource(BotMemory::default());
            }
            ModeCommand::AddZone(spec) => add_zone(world, state, &spec),
            ModeCommand::ClearZones => zone::despawn_zones(world),
            ModeCommand::AddScore { handle, delta } => {
                if let Some(mut standing) = state
                    .riders
                    .get(&handle)
                    .and_then(|&player| world.get_mut::<Standing>(player))
                {
                    standing.score.points = standing.score.points.saturating_add(delta);
                }
            }
            ModeCommand::AddTeamScore { .. } => {
                state.warn_once("add_team_score", "there are no teams without a match");
            }
            ModeCommand::EndRound { winner, .. } => end_round(world, state, winner),
            ModeCommand::SetHud(hud) => state.hud = Some(hud.sanitized()),
            ModeCommand::Announce { mut text, color } => {
                let allowed =
                    state.is_local || state.announces.take(state.clock, state.hz, ANNOUNCE_RATE);
                if allowed && let Some(mut shown) = world.get_mut::<Announcement>(state.status) {
                    clip_text(&mut text, shared::MAX_HUD_TEXT);
                    *shown = Announcement {
                        seq: shown.seq.wrapping_add(1),
                        text,
                        color,
                    };
                }
            }
            ModeCommand::PlayCue(cue) => {
                if !cued.contains(&cue) {
                    cued.push(cue);
                    if state.is_local || state.cues.take(state.clock, state.hz, CUE_RATE) {
                        play(world, cue);
                    }
                }
            }
            ModeCommand::Finish => {
                info!(mode = %state.name, "Mode: finished");
                state.finished = true;
            }
        }
    }
    spawn_riders(world, state, spawns);
}

fn play(world: &mut World, cue: ModeCue) {
    if let Some(mut cues) = world.get_resource_mut::<Messages<ModeCue>>() {
        cues.write(cue);
    }
}

fn add_zone(world: &mut World, state: &ModeState, spec: &ZoneSpec) {
    if let Err(e) = spec.check(state.teams) {
        warn!("Mode: {e}");
    } else if !zone::add_zone(world, &zone_setup(spec), spec.role_at(0)) {
        warn!("Mode: no room for another zone");
    }
}

fn set_physics(world: &mut World, next: SimParams) {
    if !physics_is_sane(&next) {
        warn!("Mode: physics refused");
        return;
    }
    let mut arena = world.query_filtered::<&mut SimParams, With<Arena>>();
    if let Ok(mut physics) = arena.single_mut(world) {
        physics.set_if_neq(next);
    }
}

fn set_walls(world: &mut World, inner: Vec<[f32; 4]>) {
    if !living_pawns(world).is_empty() {
        warn!("Mode: walls only change while nobody rides");
        return;
    }
    let mut arena = world.query_filtered::<(&ArenaSize, &mut WallSegments), With<Arena>>();
    let Ok((size, mut walls)) = arena.single_mut(world) else {
        warn!("Mode: no arena");
        return;
    };
    if let Err(e) = check_walls(&inner, *size) {
        warn!("Mode: walls refused: {e}");
        return;
    }
    let mut next = arena_walls(size.width, size.height);
    next.extend(inner);
    walls.set_if_neq(WallSegments(next));
}

fn living_pawns(world: &mut World) -> Vec<Entity> {
    world
        .query_filtered::<(Entity, &Life), With<Rider>>()
        .iter(world)
        .filter(|(_, life)| life.alive)
        .map(|(entity, _)| entity)
        .collect()
}

/// Stop every rider and remove the ones the mode spawned.
fn clear_riders(world: &mut World, state: &mut ModeState) {
    let alive = living_pawns(world);
    crate::rider::stop(world, &alive);
    state.riders.retain(|_, &mut player| {
        if world.get::<Human>(player).is_some() {
            return true;
        }
        world.try_despawn(player).ok();
        false
    });
}

fn retire_rider(world: &mut World, state: &mut ModeState, handle: RiderHandle) {
    let Some(&player) = state.riders.get(&handle) else {
        warn!(?handle, "Mode: no such rider");
        return;
    };
    if world.get::<Human>(player).is_some() {
        if let Some(pawn) = rider_of(world, player) {
            crate::rider::stop(world, &[pawn]);
        }
    } else {
        state.riders.remove(&handle);
        world.try_despawn(player).ok();
    }
}

/// Without a match, a round's end is a win to the rider and everybody stopped.
fn end_round(world: &mut World, state: &ModeState, winner: Option<RoundWinner>) {
    if let Some(RoundWinner::Rider(handle)) = winner
        && let Some(&player) = state.riders.get(&handle)
        && let Some(mut standing) = world.get_mut::<Standing>(player)
    {
        standing.score.wins += 1;
    }
    let alive = living_pawns(world);
    crate::rider::stop(world, &alive);
}

/// The scene rider of `spec`, held to a hosted scene's limits.
fn scene_rider(
    spec: &SpawnRiderSpec,
    size: ArenaSize,
    physics: &SimParams,
) -> Result<scene::Rider, String> {
    if spec.at.is_none() && !spec.trail.is_empty() {
        return Err("a trail needs a fixed start".to_owned());
    }
    let finite = [spec.speed, spec.rubber]
        .into_iter()
        .flatten()
        .all(f32::is_finite);
    if !finite {
        return Err("speed or rubber is not a number".to_owned());
    }
    let (script, bot) = match &spec.kind {
        SpawnKind::Human => (BTreeMap::new(), None),
        SpawnKind::Scripted { script } => (script.clone(), None),
        SpawnKind::Bot { build, difficulty } => {
            let bot: Personality = Deserialize::deserialize(build.as_str().into_deserializer())
                .map_err(|e: serde::de::value::Error| e.to_string())?;
            let build = BuildSpec {
                name: spec.name.clone(),
                bot,
                difficulty: difficulty.unwrap_or(DEFAULT_DIFFICULTY),
                knobs: Default::default(),
                weights: Default::default(),
            };
            (BTreeMap::new(), Some(build.build()?))
        }
    };
    let rider = scene::Rider {
        name: spec.name.clone(),
        at: spec.at.map(|(position, heading)| SafeSpawn {
            position,
            direction: heading.vector(),
        }),
        speed: spec
            .speed
            .unwrap_or(1.0)
            .max(physics.min_speed_mult)
            .min(physics.max_speed_mult),
        rubber: spec
            .rubber
            .unwrap_or(physics.base_rubber)
            .min(physics.base_rubber),
        trail: spec.trail.clone(),
        script,
        bot,
    };
    Scene {
        walls: Vec::new(),
        riders: vec![rider.clone()],
    }
    .check_limits(size, physics)?;
    Ok(rider)
}

/// Place a batch of riders: the human's rider in a new life, the others seated
/// anew.
fn spawn_riders(
    world: &mut World,
    state: &mut ModeState,
    spawns: Vec<(RiderHandle, SpawnRiderSpec)>,
) {
    if spawns.is_empty() {
        return;
    }
    let (size, physics) = arena_params(world);
    let mut scene = Scene {
        walls: Vec::new(),
        riders: Vec::new(),
    };
    // Each scene rider's handle, and whether it is the human's.
    let mut seats = Vec::new();
    let mut taken = state.riders.len();
    for (handle, spec) in spawns {
        let human = spec.kind == SpawnKind::Human;
        if human && !state.riders.contains_key(&handle) {
            warn!("Mode: no human to place");
            continue;
        }
        if !human && taken >= MAX_RIDERS {
            warn!(?handle, "Mode: no more than {MAX_RIDERS} riders");
            continue;
        }
        match scene_rider(&spec, size, &physics) {
            Ok(rider) => {
                taken += usize::from(!human);
                scene.riders.push(rider);
                seats.push((handle, human));
            }
            Err(e) => warn!(?handle, "Mode: spawn refused: {e}"),
        }
    }
    // A human placed again leaves its old trail before the spots are chosen.
    let replaced: Vec<Entity> = seats
        .iter()
        .filter(|(_, human)| *human)
        .filter_map(|&(handle, _)| rider_of(world, *state.riders.get(&handle)?))
        .collect();
    crate::rider::stop(world, &replaced);

    let placements = SpawnField::with_living(world)
        .ok_or_else(|| "no arena".to_owned())
        .and_then(|mut field| scene.place(&mut field, SEED, state.hz));
    let placements = match placements {
        Ok(placements) => placements,
        Err(e) => {
            warn!("Mode: cannot place the riders: {e}");
            return;
        }
    };
    let clock = world.get_resource::<DriveTick>().map_or(0, |tick| tick.0);
    for ((rider, (handle, human)), placement) in scene.riders.into_iter().zip(seats).zip(placements)
    {
        let player = if human {
            let Some(&player) = state.riders.get(&handle) else {
                continue;
            };
            world.entity_mut(player).remove::<InitialSpawn>();
            player
        } else {
            let slot = free_brain_slot(world);
            let seat = crate::bot::seat(
                format!("mode-{}", handle.0),
                rider.name.clone(),
                handle.0 as usize,
            );
            let (player, _) = crate::rider::spawn_player(world, seat, None);
            if let Some(build) = rider.bot {
                let seed = scene::brain_seed(placement.seed, placement.lives);
                world.entity_mut(player).insert(BotBrain {
                    brain: Brain::new(build, seed, slot, state.hz),
                });
            }
            state.riders.insert(handle, player);
            player
        };
        let Some(pawn) = rider_of(world, player) else {
            warn!(?handle, "Mode: a player without a rider");
            continue;
        };
        // The script counts from this placement, on the shared clock.
        if !human && world.get::<BotBrain>(player).is_none() {
            let script = rider
                .script
                .into_iter()
                .map(|(tick, action)| (tick.saturating_add(clock), action))
                .collect();
            world.entity_mut(pawn).insert(Script(script));
        }
        let mut pawn = world.entity_mut(pawn);
        let mut generation = pawn.get::<Life>().and_then(|life| life.generation);
        if human && let Some(next) = generation.and_then(LifeGeneration::next) {
            generation = Some(next);
        }
        pawn.insert(placed_at(&placement.start, generation));
    }
}

/// The lowest planning slot no bot holds.
fn free_brain_slot(world: &mut World) -> usize {
    let used: BTreeSet<usize> = world
        .query::<&BotBrain>()
        .iter(world)
        .map(|bot| bot.brain.slot())
        .collect();
    (0..)
        .find(|slot| !used.contains(slot))
        .unwrap_or(used.len())
}

/// Mirror the mode into its status entity: [`WorldStatus`], and without a match
/// the HUD, [`HUD_PER_SEC`] times a second at most unless local or an error (a
/// match publishes its own).
fn publish_mode_status(world: &mut World) {
    let matched = world
        .get_resource::<MatchState>()
        .map(|m| (m.phase() == MatchPhase::Countdown, m.unfreeze_tick()));
    let mut state = world.resource_mut::<ModeState>();
    state.clock += 1;
    let (paused, unfreeze_tick) = matched.unwrap_or((state.paused, None));
    let next = WorldStatus {
        mode_name: state.name.clone(),
        paused,
        unfreeze_tick,
        finished: state.finished,
    };
    let status = state.status;
    let gap = if state.is_local {
        0
    } else {
        ticks_between(HUD_PER_SEC, state.hz)
    };
    let (clock, due) = (state.clock, state.hud_due);
    let hud = state.hud.clone();
    if let Some(mut shown) = world.get_mut::<WorldStatus>(status) {
        shown.set_if_neq(next);
    }
    if let Some(hud) = hud
        && let Some(mut shown) = world.get_mut::<ModeHud>(status)
        && (hud.error.is_some() || clock >= due)
        && shown.set_if_neq(hud)
    {
        world.resource_mut::<ModeState>().hud_due = clock + gap;
    }
}

#[cfg(test)]
#[path = "mode_tests.rs"]
mod tests;
