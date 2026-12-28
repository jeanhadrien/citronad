//! The runner of a scripted experience: it shows an [`ExperienceDirector`] each
//! tick as an [`EngineView`] and applies the commands it queues. It replaces the match: nobody respawns, the director places riders
//! itself, and the `MatchStatus` is a plain entity the runner despawns (it adds
//! replication to it, if it replicates).
//!
//! The director runs in `Direct`, after the tick's simulation and deaths. A
//! paused experience holds the sim and the bot and script clock.

use std::collections::BTreeMap;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
use bevy_math::Vec2;
use bots::Brain;
use bots::config::Personality;
use bots::spec::{BuildSpec, DEFAULT_DIFFICULTY};
use scene::{MAX_RIDERS, MAX_WALLS, Scene};
use serde::Deserialize;
use serde::de::IntoDeserializer;
use shared::spawn::{SafeSpawn, SpawnField, placed_at};
use shared::{
    ActionState, Announcement, Arena, ArenaSize, Braking, DeathCause, DeathLog, DeathRecord, Drive,
    IsColliding, Life, LifeGeneration, MatchPhase, MatchStatus, Pawn, Player, PlayerInput, Pose,
    Profile, Rider, Score, SimParams, SpeedMult, Standing, Turn, WallSegments, Zone, ZoneMeter,
    ZoneOwner, ZoneShape, ZoneState, arena_walls, clip_text,
};
use tracing::{info, warn};

use crate::GameSet;
use crate::api::{
    DeathView, EngineApi, EngineCommand, EngineView, HumanInputView, ModeCue, ModeHud, RiderHandle,
    RiderView, SpawnKind, SpawnRiderSpec, ZoneHandle, ZoneView,
};
use crate::bot::{BotBrain, BotDrive, BotMemory, DriveTick};
use crate::draws::{Draw, Draws, JoinOrder, RiderIndex};
use crate::player::{Human, InitialSpawn, Respawns, is_alive};
use crate::rider::{deaths_by_player, player_of, rider_of, set_rubber, set_speed_mult};
use crate::round::drain_deaths;
use crate::script::Script;
use crate::zone::ZoneIndex;

/// The seed an experience's riders are placed with, and of its draws unless the
/// runner brings others.
pub const SEED: u64 = 0;

/// What plays an experience. Deterministic: no clock and no randomness but the
/// draws of the [`EngineApi`].
pub trait ExperienceDirector: Send + Sync {
    /// One tick, paused or not, from the first tick a human is there. When the
    /// human leaves the scene is cleared and `no_humans` is set.
    fn on_tick(&mut self, api: &mut EngineApi);
}

#[derive(Resource)]
pub struct ExperienceState {
    director: Box<dyn ExperienceDirector>,
    paused: bool,
    done: bool,
    tick: u64,
    hz: f64,
    prev_brake: bool,
    next_handle: u32,
    /// Handle to player entity.
    riders: BTreeMap<RiderHandle, Entity>,
    /// Draws taken so far.
    draws: u64,
    /// A human was there on the last tick.
    present: bool,
    /// A human has been there.
    started: bool,
    /// The turn that ended a pause, to ride on the next tick.
    resume_turn: Turn,
    status: Option<Entity>,
}

impl ExperienceState {
    fn new(director: Box<dyn ExperienceDirector>, hz: f64) -> Self {
        Self {
            director,
            paused: false,
            done: false,
            tick: 0,
            hz,
            prev_brake: false,
            next_handle: RiderHandle::PLAYER.0 + 1,
            riders: BTreeMap::new(),
            draws: 0,
            present: false,
            started: false,
            resume_turn: Turn::None,
            status: None,
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// The director ended the experience: the runner calls [`end_experience`]
    /// when it has shown what it wants to.
    pub fn done(&self) -> bool {
        self.done
    }

    /// The `MatchStatus` entity, once a tick has run with a human.
    pub fn status_entity(&self) -> Option<Entity> {
        self.status
    }
}

/// The HUD the running experience shows, once it has ticked.
pub fn shown_hud(world: &World) -> Option<&ModeHud> {
    world.get(world.get_resource::<ExperienceState>()?.status?)
}

/// This tick's deaths, copied before the log is drained.
#[derive(Resource, Default)]
struct ExperienceDeaths(Vec<DeathRecord>);

/// Marks an app whose experience systems are registered.
#[derive(Resource)]
struct ExperienceAdded;

/// The experience's systems, once at build, each running only while an
/// [`ExperienceState`] exists ([`begin_experience`]). The runner puts
/// `simulate_riders` in `Simulate` and orders its human input before
/// [`replay_resume_turn`].
pub fn add_experience_systems(app: &mut App) {
    if app.world().contains_resource::<ExperienceAdded>() {
        return;
    }
    app.insert_resource(ExperienceAdded);
    crate::configure_sets(app);
    crate::bot::add_drive(app, crate::bot::BotDebugConfig::default());
    crate::script::add_script_systems(app);
    app.add_message::<ModeCue>();
    app.configure_sets(FixedUpdate, GameSet::Simulate.run_if(experience_running));
    app.configure_sets(FixedUpdate, BotDrive.run_if(experience_running));
    let running = resource_exists::<ExperienceState>;
    app.add_systems(
        FixedUpdate,
        (
            // After the runner's human input, before the sim reads it.
            replay_resume_turn
                .in_set(GameSet::Input)
                .before(BotDrive)
                .run_if(running),
            // After `Simulate` filled the log, before `Publish` drains it.
            copy_experience_deaths
                .in_set(GameSet::Observe)
                .run_if(running),
            advance_experience.in_set(GameSet::Direct).run_if(running),
            // No match here to drain the log.
            drain_deaths.in_set(GameSet::Publish).run_if(running),
        ),
    );
}

/// Start an experience in a session running at `hz` ticks per second. The
/// runner has inserted the `DeathLog`, the arena and the human, and the
/// [`Draws`] if it wants other than the default seed.
pub fn begin_experience(world: &mut World, director: Box<dyn ExperienceDirector>, hz: f64) {
    world.insert_resource(Respawns::Never);
    world.insert_resource(ExperienceState::new(director, hz));
    world.insert_resource(ExperienceDeaths::default());
    world.insert_resource(DriveTick::default());
    world.insert_resource(BotMemory::default());
}

/// End the experience: the riders it spawned, its state and its HUD go, the
/// bots' clock starts over. The humans, the arena and the status entity are the
/// runner's to despawn.
pub fn end_experience(world: &mut World) {
    if let Some(mut state) = world.remove_resource::<ExperienceState>() {
        clear_riders(world, &mut state);
        if let Some(mut status) = state.status.and_then(|e| world.get_entity_mut(e).ok()) {
            status.remove::<ModeHud>();
        }
    }
    world.remove_resource::<ExperienceDeaths>();
    world.remove_resource::<Respawns>();
    world.insert_resource(DriveTick::default());
    world.insert_resource(BotMemory::default());
}

/// Whether the sim runs: not while an experience is paused.
fn experience_running(state: Option<Res<ExperienceState>>) -> bool {
    state.is_none_or(|state| !state.paused)
}

/// Give the human back the turn that ended a pause: inputs last one tick, and
/// the director saw this one after the sim's turn to take it had passed.
pub fn replay_resume_turn(
    mut state: ResMut<ExperienceState>,
    humans: Query<&Pawn, With<Human>>,
    mut inputs: Query<&mut ActionState<PlayerInput>>,
) {
    if state.resume_turn == Turn::None {
        return;
    }
    let turn = std::mem::take(&mut state.resume_turn);
    if let Some(mut input) = humans
        .iter()
        .next()
        .and_then(|pawn| inputs.get_mut(pawn.get()).ok())
        && input.0.turn == Turn::None
    {
        input.0.turn = turn;
    }
}

fn copy_experience_deaths(log: Res<DeathLog>, mut out: ResMut<ExperienceDeaths>) {
    out.0.clone_from(&log.0);
}

/// Run the experience one tick.
pub fn advance_experience(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<ExperienceState>| step(world, &mut state));
}

fn step(world: &mut World, state: &mut ExperienceState) {
    let deaths = world
        .get_resource_mut::<ExperienceDeaths>()
        .map_or_else(Vec::new, |mut deaths| std::mem::take(&mut deaths.0));
    if state.done {
        return;
    }
    let humans = seat_humans(world, state);
    if humans.is_empty() && state.present {
        info!("Experience: the player left");
        clear_riders(world, state);
        state.paused = false;
    }
    state.present = !humans.is_empty();
    state.started |= state.present;
    if !state.started {
        return;
    }
    state.tick += 1;
    spawn_status(world, state);

    let input = humans
        .first()
        .and_then(|&human| rider_of(world, human))
        .and_then(|pawn| world.get::<ActionState<PlayerInput>>(pawn))
        .map_or_else(PlayerInput::default, |input| input.0);
    let human_input = HumanInputView {
        turn: input.turn,
        brake: input.brake,
        brake_pressed: input.brake && !state.prev_brake,
    };
    state.prev_brake = input.brake;

    let deaths = deaths_by_player(&deaths, |pawn| player_of(world, pawn));
    count_scores(world, &deaths);
    let view = view(world, state, human_input, &deaths);

    let was_paused = state.paused;
    let draws = world
        .get_resource::<Draws>()
        .copied()
        .unwrap_or(Draws::Seeded(SEED));
    let mut count = state.draws;
    let mut rng = || {
        count += 1;
        draws.pick(Draw::Experience, count, RiderIndex::Seat(0))
    };
    let mut api = EngineApi::new(&view, state.next_handle, &mut rng);
    state.director.on_tick(&mut api);
    let (commands, next_handle) = api.finish();
    state.draws = count;
    state.next_handle = next_handle;
    apply(world, state, commands);

    if was_paused && !state.paused {
        state.resume_turn = input.turn;
    }
}

/// The humans by join order, each with a handle; the first one is
/// [`RiderHandle::PLAYER`].
fn seat_humans(world: &mut World, state: &mut ExperienceState) -> Vec<Entity> {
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

/// Credit the tick's deaths to the riders, as a match does.
fn count_scores(world: &mut World, deaths: &[DeathRecord]) {
    let team_of = |player| world.get::<Standing>(player).and_then(|s| s.team);
    let credits: Vec<_> = Score::credits(deaths, team_of).collect();
    for (player, credit) in credits {
        if let Some(mut standing) = world.get_mut::<Standing>(player) {
            standing.score.add(credit);
        }
    }
}

pub(crate) fn arena_params(world: &mut World) -> (ArenaSize, SimParams) {
    world
        .query_filtered::<(&ArenaSize, &SimParams), With<Arena>>()
        .iter(world)
        .next()
        .map_or_else(Default::default, |(size, params)| (*size, *params))
}

fn view(
    world: &mut World,
    state: &ExperienceState,
    human_input: HumanInputView,
    deaths: &[DeathRecord],
) -> EngineView {
    let (arena_size, physics) = arena_params(world);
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
    let deaths = death_views(world, deaths, |player| {
        state
            .riders
            .iter()
            .find_map(|(&handle, &seated)| (seated == player).then_some(handle))
    });
    EngineView {
        tick: state.tick,
        hz: state.hz,
        dt: (1.0 / state.hz) as f32,
        arena_size,
        physics,
        paused: state.paused,
        no_humans: !state.present,
        time_up: false,
        riders,
        human_input,
        deaths,
        zones: zone_views(world),
    }
}

/// The tick's deaths of the players `handle` knows.
pub(crate) fn death_views(
    world: &World,
    deaths: &[DeathRecord],
    handle: impl Fn(Entity) -> Option<RiderHandle>,
) -> Vec<DeathView> {
    let name = |player: Entity| {
        world
            .get::<Profile>(player)
            .map_or_else(String::new, |profile| profile.name.clone())
    };
    deaths
        .iter()
        .filter_map(|death| {
            let victim = handle(death.victim)?;
            let owner = death.cause.killer();
            let killer = owner.and_then(&handle);
            Some(DeathView {
                victim,
                victim_name: name(death.victim),
                killer,
                killer_name: killer.and(owner).map(name),
                is_wall: death.cause == DeathCause::Wall,
                is_self: death.cause == DeathCause::OwnTrail,
            })
        })
        .collect()
}

pub(crate) fn rider_view(
    world: &World,
    handle: RiderHandle,
    player: Entity,
    is_human: bool,
    physics: &SimParams,
) -> Option<RiderView> {
    let pawn = world.get_entity(rider_of(world, player)?).ok()?;
    let pose = pawn.get::<Pose>().copied().unwrap_or_default();
    let drive = pawn.get::<Drive>().copied().unwrap_or_default();
    let standing = world.get::<Standing>(player);
    let score = standing.map_or_else(Score::default, |s| s.score);
    Some(RiderView {
        handle,
        name: world
            .get::<Profile>(player)
            .map_or_else(String::new, |profile| profile.name.clone()),
        is_human,
        alive: is_alive(world, player),
        position: pose.pos_f32(),
        heading: pose.heading,
        speed: pawn.get::<SpeedMult>().map_or(0.0, |s| s.0) * physics.base_speed,
        speed_mult: drive.target_speed,
        rubber: drive.rubber,
        rubber_ratio: if physics.base_rubber > 0.0 {
            drive.rubber / physics.base_rubber
        } else {
            0.0
        },
        colliding: pawn.get::<IsColliding>().is_some_and(|c| c.0),
        braking: pawn.get::<Braking>().is_some_and(|b| b.0),
        may_turn: drive.cooldown == 0,
        team: standing.and_then(|s| s.team).map(|team| team.0),
        score: score.points,
        kills: score.kills,
        deaths: score.deaths,
    })
}

pub(crate) fn zone_views(world: &mut World) -> Vec<ZoneView> {
    let mut zones: Vec<ZoneView> = world
        .query::<(&ZoneIndex, &Zone, &ZoneMeter)>()
        .iter(world)
        .map(|(index, zone, meter)| {
            let (center, radius) = match zone.shape {
                ZoneShape::Circle { center, radius } => (center, radius),
                ZoneShape::Rect { a, b } => ((a + b) * 0.5, a.distance(b) * 0.5),
            };
            ZoneView {
                handle: ZoneHandle(u32::from(index.0)),
                name: format!("zone-{}", index.0),
                center,
                radius,
                team: match zone.owner {
                    ZoneOwner::Team(team) => Some(team.0),
                    ZoneOwner::Neutral | ZoneOwner::Rider(_) => None,
                },
                progress: meter.progress,
                captured: meter.state == ZoneState::Collapsed,
            }
        })
        .collect();
    zones.sort_by_key(|zone| zone.handle);
    zones
}

fn spawn_status(world: &mut World, state: &mut ExperienceState) {
    if state.status.is_some_and(|e| world.get_entity(e).is_ok()) {
        return;
    }
    let status = MatchStatus {
        rounds: 1,
        round: 1,
        phase: MatchPhase::Playing,
        respawn_now: false,
        ..MatchStatus::default()
    };
    let shown = (status, Announcement::default(), ModeHud::default());
    state.status = Some(world.spawn(shown).id());
}

/// The pawn of the seated rider `handle`.
fn pawn(world: &World, state: &ExperienceState, handle: RiderHandle) -> Option<Entity> {
    let pawn = state
        .riders
        .get(&handle)
        .and_then(|&player| rider_of(world, player));
    if pawn.is_none() {
        warn!(?handle, "Experience: no such rider");
    }
    pawn
}

/// Apply the commands in order. Consecutive spawns are placed together, so a
/// safe spawn stays clear of the fixed starts that come with it.
fn apply(world: &mut World, state: &mut ExperienceState, commands: Vec<EngineCommand>) {
    let mut spawns = Vec::new();
    // Each sound once a tick, however often the script asks.
    let mut cued = Vec::new();
    for command in commands {
        if let EngineCommand::PlayCue(cue) = command {
            if cued.contains(&cue) {
                continue;
            }
            cued.push(cue);
        }
        if let EngineCommand::SpawnRider { handle, spec } = command {
            spawns.push((handle, spec));
            continue;
        }
        spawn_riders(world, state, std::mem::take(&mut spawns));
        apply_one(world, state, command);
    }
    spawn_riders(world, state, spawns);
}

fn apply_one(world: &mut World, state: &mut ExperienceState, command: EngineCommand) {
    match command {
        // Batched by `apply`.
        EngineCommand::SpawnRider { .. } => {}
        EngineCommand::SetWalls(inner) => set_walls(world, inner),
        EngineCommand::SetPhysics(next) => set_physics(world, *next),
        EngineCommand::SetPaused(paused) => state.paused = paused,
        EngineCommand::RetireRider(handle) => retire_rider(world, state, handle),
        EngineCommand::RetireAll => {
            clear_riders(world, state);
            world.insert_resource(DriveTick::default());
            world.insert_resource(BotMemory::default());
        }
        EngineCommand::SetSpeedMult { handle, mult } => {
            if let Some(pawn) = pawn(world, state, handle) {
                set_speed_mult(world, pawn, mult);
            }
        }
        EngineCommand::SetRubber { handle, rubber } => {
            if let Some(pawn) = pawn(world, state, handle) {
                set_rubber(world, pawn, rubber);
            }
        }
        EngineCommand::AddScore { handle, delta } => {
            if let Some(mut standing) = state
                .riders
                .get(&handle)
                .and_then(|&player| world.get_mut::<Standing>(player))
            {
                standing.score.points = standing.score.points.saturating_add(delta);
            }
        }
        EngineCommand::Announce { mut text, color } => {
            clip_text(&mut text, shared::MAX_HUD_TEXT);
            if let Some(mut announcement) = state
                .status
                .and_then(|status| world.get_mut::<Announcement>(status))
            {
                *announcement = Announcement {
                    seq: announcement.seq.wrapping_add(1),
                    text,
                    color,
                };
            }
        }
        EngineCommand::SetHud(hud) => {
            if let Some(mut shown) = state
                .status
                .and_then(|status| world.get_mut::<ModeHud>(status))
            {
                shown.set_if_neq(hud.sanitized());
            }
        }
        EngineCommand::PlayCue(cue) => {
            if let Some(mut cues) = world.get_resource_mut::<Messages<ModeCue>>() {
                cues.write(cue);
            }
        }
        EngineCommand::EndRound { winner, reason } => end_round(world, state, winner, reason),
        EngineCommand::EndExperience => {
            info!("Experience: over");
            clear_riders(world, state);
            state.paused = false;
            state.done = true;
        }
    }
}

fn living_pawns(world: &mut World) -> Vec<Entity> {
    world
        .query_filtered::<(Entity, &Life), With<Rider>>()
        .iter(world)
        .filter(|(_, life)| life.alive)
        .map(|(entity, _)| entity)
        .collect()
}

/// Stop every rider and remove the ones the experience spawned.
fn clear_riders(world: &mut World, state: &mut ExperienceState) {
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

fn retire_rider(world: &mut World, state: &mut ExperienceState, handle: RiderHandle) {
    let Some(&player) = state.riders.get(&handle) else {
        warn!(?handle, "Experience: no such rider");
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

fn end_round(
    world: &mut World,
    state: &mut ExperienceState,
    winner: Option<RiderHandle>,
    reason: Option<String>,
) {
    let winner = winner.and_then(|handle| state.riders.get(&handle).copied());
    if let Some(mut standing) = winner.and_then(|player| world.get_mut::<Standing>(player)) {
        standing.score.wins += 1;
    }
    let name = winner
        .and_then(|player| world.get::<Profile>(player))
        .map(|profile| profile.name.clone());
    if let Some(mut status) = state
        .status
        .and_then(|status| world.get_mut::<MatchStatus>(status))
    {
        status.winner = name;
        status.round_end_reason = reason;
    }
    let alive = living_pawns(world);
    crate::rider::stop(world, &alive);
}

fn set_walls(world: &mut World, inner: Vec<[f32; 4]>) {
    if !living_pawns(world).is_empty() {
        warn!("Experience: walls only change while nobody rides");
        return;
    }
    let mut arena = world.query_filtered::<(&ArenaSize, &mut WallSegments), With<Arena>>();
    let Ok((size, mut walls)) = arena.single_mut(world) else {
        warn!("Experience: no arena");
        return;
    };
    let half = Vec2::new(size.width, size.height) * 0.5;
    let inside = |x: f32, y: f32| x.abs() <= half.x && y.abs() <= half.y;
    if inner.len() > MAX_WALLS
        || !inner
            .iter()
            .all(|&[x1, y1, x2, y2]| inside(x1, y1) && inside(x2, y2))
    {
        warn!("Experience: walls refused (too many, or out of the arena)");
        return;
    }
    let mut next = arena_walls(size.width, size.height);
    next.extend(inner);
    walls.set_if_neq(WallSegments(next));
}

/// Whether every number of `p` is one the sim can run on.
fn physics_is_sane(p: &SimParams) -> bool {
    // Spelled out in full, so a new field has to be sorted here.
    let SimParams {
        base_speed,
        max_speed_mult,
        min_speed_mult,
        turn_speed_factor,
        speed_decay_per_sec,
        speed_recover_per_sec,
        grind_range,
        arena_wall_grind,
        grind_accel_per_sec,
        own_grind_min_from_head: _,
        base_rubber,
        rubber_cost,
        rubber_regen_per_sec,
        rubber_regen_floor,
        rubber_regen_delay_secs,
        rubber_approach_per_sec,
        slow_down_distance,
        trail_max_length,
        spawn_clearance,
        spawn_forward_secs,
        spawn_wall_margin,
        brake_decel_per_sec,
        brake_drain_per_sec,
        brake_refill_per_sec,
        on_foot: _,
        raygun: _,
        walk_speed,
        reload_duration_secs,
        soldier_radius,
        rider_radius,
        trail_height,
        rider_height,
        soldier_height,
        eye_height,
    } = *p;
    [
        base_speed,
        max_speed_mult,
        min_speed_mult,
        turn_speed_factor,
        speed_decay_per_sec,
        speed_recover_per_sec,
        grind_range,
        arena_wall_grind,
        grind_accel_per_sec,
        base_rubber,
        rubber_cost,
        rubber_regen_per_sec,
        rubber_regen_floor,
        rubber_regen_delay_secs,
        rubber_approach_per_sec,
        slow_down_distance,
        trail_max_length,
        spawn_clearance,
        spawn_forward_secs,
        spawn_wall_margin,
        brake_decel_per_sec,
        brake_drain_per_sec,
        brake_refill_per_sec,
        walk_speed,
        reload_duration_secs,
        soldier_radius,
        rider_radius,
        trail_height,
        rider_height,
        soldier_height,
        eye_height,
    ]
    .iter()
    .all(|v| v.is_finite() && *v >= 0.0)
        && min_speed_mult <= max_speed_mult
}

fn set_physics(world: &mut World, next: SimParams) {
    if !physics_is_sane(&next) {
        warn!("Experience: physics refused");
        return;
    }
    let mut arena = world.query_filtered::<&mut SimParams, With<Arena>>();
    if let Ok(mut physics) = arena.single_mut(world) {
        physics.set_if_neq(next);
    }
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
    state: &mut ExperienceState,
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
            warn!("Experience: no human to place");
            continue;
        }
        if !human && taken >= MAX_RIDERS {
            warn!(?handle, "Experience: no more than {MAX_RIDERS} riders");
            continue;
        }
        match scene_rider(&spec, size, &physics) {
            Ok(rider) => {
                taken += usize::from(!human);
                scene.riders.push(rider);
                seats.push((handle, human));
            }
            Err(e) => warn!(?handle, "Experience: spawn refused: {e}"),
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
            warn!("Experience: cannot place the riders: {e}");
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
                format!("experience-{}", handle.0),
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
            warn!(?handle, "Experience: a player without a rider");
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
    let mut used: Vec<usize> = world
        .query::<&BotBrain>()
        .iter(world)
        .map(|bot| bot.brain.slot())
        .collect();
    used.sort_unstable();
    used.dedup();
    used.iter()
        .enumerate()
        .find(|&(free, &slot)| free != slot)
        .map_or(used.len(), |(free, _)| free)
}

#[cfg(test)]
#[path = "experience_tests.rs"]
mod tests;
