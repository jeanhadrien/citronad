//! The tutorial director: plays steps one attempt at a time for one human, on
//! the real sim. It replaces the match ([`crate::round`]): nobody respawns, the
//! director places riders itself, and the `MatchStatus` is a constant (a plain
//! entity; the runner adds replication to it, if it replicates).
//!
//! An attempt: retire everyone, set the step's walls and physics, seat its
//! other players and apply the scene (every rider placed where the scene says,
//! the player in a new life so stale turns die, the bot and script clock back to
//! 0), all in one tick. The sim then stands still under the step's message until
//! the player goes on ([`resume`]), and every tick is judged after
//! its deaths are resolved: pass or fail, show the result for a moment, then the
//! next step or the same step again. The status is the [`TutorialStatus`]
//! resource, rewritten each tick.
//!
//! A step with a `pause` is ridden twice: guided, where the sim freezes once in
//! the middle of the ride until the player turns, then solo, without the freeze.
//!
//! Scene riders play as in any runner of a step: the same placements
//! (`scene::Scene::place`, seed `scene::step::SEED`), scripts and bot
//! seeds from placement tick 0, and the same `scene::step::Judge` fed with
//! scene names.

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use bevy_math::{Rect, Vec2};
use scene::step::{Area, Death, Judge, PLAYER, RiderState};
use shared::spawn::{SpawnField, placed_at};
use shared::{
    ActionState, Arena, ArenaSize, DeathLog, DeathRecord, IsColliding, Life, LifeGeneration,
    MatchPhase, MatchStatus, Pawn, PlayerInput, Pose, Rider, SimParams, TICK_HZ, Turn,
    WallSegments,
};
use tracing::{info, warn};

/// `Action` (a scripted move), `SEED` (the seed a step is placed with) and
/// `Step` are re-exported for the runners, which name no `scene` type of their own.
pub use scene::Action;
pub use scene::step::{BUILTIN as TUTORIAL, Fail, SEED, Step};

use crate::GameSet;
use crate::bot::{BotBrain, BotDrive, DriveTick};
use crate::player::{Human, InitialSpawn, Respawns};
use crate::rider::{deaths_by_player, player_of, rider_of};
use crate::round::drain_deaths;
use crate::script::Script;

/// How long a message ignores the input: a player about to crash is already
/// pressing them.
pub const READ_TICKS: u32 = TICK_HZ as u32 / 2;
/// How long a pass or a fail is shown before the next attempt.
pub const RESULT_TICKS: u32 = TICK_HZ as u32;
/// Failed solo rides before the guided one comes back.
pub const SOLO_TRIES: u32 = 3;

/// Parse a step file and check it is playable here: on top of
/// `scene::step::parse`, every step's riders can be placed on its arena.
pub fn load(text: &str) -> Result<Vec<Step>, String> {
    let steps = scene::step::parse(text)?;
    for (i, step) in steps.iter().enumerate() {
        let mut world = World::new();
        let size = ArenaSize::default();
        world.spawn((
            Arena,
            size,
            step.physics,
            WallSegments(step_walls(step, size)),
        ));
        let mut field = SpawnField::walls(&mut world).ok_or("no arena")?;
        step.scene
            .place(&mut field, scene::step::SEED, shared::TICK_HZ)
            .map_err(|e| format!("step {}: {e}", i + 1))?;
    }
    Ok(steps)
}

/// A player the scene seats besides the human, by its index in the step's
/// scene. Lives for one attempt, with its rider.
#[derive(Component)]
struct SceneRider(usize);

/// This tick's deaths, copied for the judge before `resolve_deaths` drains
/// the log.
#[derive(Resource, Default)]
struct TickDeaths(Vec<DeathRecord>);

/// Make the app play the tutorial `steps` (not empty; [`load`] checks it): the
/// director resource, nobody respawns ([`Respawns::Never`]), the bots driven
/// ([`crate::bot::add_drive`]; a runner that adds its own figures to the drive
/// does so after this call), scripts, the deaths copied for the judge and the
/// director itself. The runner has configured the sets
/// ([`crate::configure_sets`]) and puts `simulate_riders` in `Simulate`.
pub fn add_tutorial(app: &mut App, steps: Vec<Step>) {
    add_tutorial_systems(app);
    begin_tutorial(app.world_mut(), steps);
}

/// The tutorial's systems, each running only while the [`Tutorial`] resource
/// exists, so a runner that plays the tutorial on demand (the client's local
/// game) registers them once at build and starts and ends a tutorial with
/// [`begin_tutorial`] / [`end_tutorial`]. Sets are configured and the bots
/// driven ([`crate::bot::add_drive`]; a runner that adds its own figures to the
/// drive does so after this call).
pub fn add_tutorial_systems(app: &mut App) {
    crate::configure_sets(app);
    // The tutorial seats its own bots and scripted riders, per step.
    crate::bot::add_drive(app, crate::bot::BotDebugConfig::default());
    // The scene riders' scripts: `Input`, before `BotDrive`, on the bots' clock.
    crate::script::add_script_systems(app);
    // A message holds the sim, and the clock of the bots and scripts with it.
    app.configure_sets(FixedUpdate, GameSet::Simulate.run_if(riding));
    app.configure_sets(FixedUpdate, BotDrive.run_if(riding));
    let running = resource_exists::<Tutorial>;
    app.add_systems(
        FixedUpdate,
        (
            resume
                .in_set(GameSet::Input)
                .before(BotDrive)
                .run_if(running),
            // The sim fills the log (`Simulate` comes before `Observe`); the
            // log is drained at the end of the tick (`Publish`).
            copy_deaths.in_set(GameSet::Observe).run_if(running),
            advance_tutorial.in_set(GameSet::Direct).run_if(running),
            // No match here to drain the log.
            drain_deaths.in_set(GameSet::Publish).run_if(running),
        ),
    );
}

/// Start playing `steps` in `world`: the director resource and nobody
/// respawns ([`Respawns::Never`]). The world's runner has inserted the
/// `DeathLog`, the draws and the arena.
pub fn begin_tutorial(world: &mut World, steps: Vec<Step>) {
    world.insert_resource(Respawns::Never);
    world.insert_resource(Tutorial::new(steps));
    world.init_resource::<TickDeaths>();
    world.init_resource::<DriveTick>();
}

/// Stop the tutorial: the director, its status and the bot clock go. The
/// players and the status entity are the runner's to despawn.
pub fn end_tutorial(world: &mut World) {
    world.remove_resource::<Tutorial>();
    world.remove_resource::<TutorialStatus>();
    world.remove_resource::<TickDeaths>();
    world.remove_resource::<Respawns>();
    world.insert_resource(DriveTick::default());
    world.insert_resource(crate::bot::BotMemory::default());
}

/// Whether the sim runs: not under a message.
fn riding(tutorial: Option<Res<Tutorial>>) -> bool {
    tutorial.is_none_or(|tutorial| !matches!(tutorial.phase, Phase::Message | Phase::Paused))
}

/// Ride on when the player's input is what the message waits for: a fresh brake
/// press (it also respawns in a match), or a turn, ridden this same tick. In
/// `Input`, after the runner's human input and before the bots, so the first
/// tick is whole.
pub fn resume(
    mut tutorial: ResMut<Tutorial>,
    humans: Query<&Pawn, With<Human>>,
    inputs: Query<&ActionState<PlayerInput>>,
    mut braking: Local<bool>,
) {
    let Some(input) = humans.iter().next().and_then(|p| inputs.get(p.get()).ok()) else {
        return;
    };
    let pressed = input.0.brake && !*braking;
    *braking = input.0.brake;
    let answered = match tutorial.phase {
        Phase::Message => pressed,
        Phase::Paused => input.0.turn != Turn::None,
        _ => false,
    };
    if answered && tutorial.ticks >= READ_TICKS {
        tutorial.fail = None;
        tutorial.enter(Phase::Playing);
    }
}

fn copy_deaths(log: Res<DeathLog>, mut out: ResMut<TickDeaths>) {
    out.0.clone_from(&log.0);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// No player yet.
    #[default]
    Waiting,
    /// The scene is placed and stands still under the message.
    Message,
    Playing,
    /// The freeze in the middle of a guided ride.
    Paused,
    Passed,
    Failed,
    /// Every step passed.
    Done,
}

/// What the client shows of the tutorial: a resource, rewritten each tick by
/// [`advance_tutorial`].
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct TutorialStatus {
    /// Index of the current step, and how many there are.
    pub step: usize,
    pub steps: usize,
    /// Attempts started so far (1 for the first).
    pub attempt: u32,
    pub phase: Phase,
    /// Ticks left in the attempt or the result, or until a message listens.
    pub ticks_left: u32,
    pub message: String,
    pub objective: String,
    pub show_keys: bool,
    /// The area to go to now, if the goal has one.
    pub goal_area: Option<Rect>,
    /// Why the last attempt failed, until the next ride starts.
    pub fail: Option<Fail>,
}

#[derive(Resource)]
pub struct Tutorial {
    steps: Vec<Step>,
    step: usize,
    attempt: u32,
    phase: Phase,
    /// Ticks spent in the current phase.
    ticks: u32,
    fail: Option<Fail>,
    /// The step's guided ride is done: ride without the freeze.
    solo: bool,
    /// Solo rides failed in a row.
    solo_fails: u32,
    /// This attempt's freeze has happened.
    paused: bool,
    /// Decides the attempt while `Playing`; a new one at each placement.
    judge: Judge,
    /// The constant `MatchStatus` entity, spawned on first use.
    status: Option<Entity>,
}

impl Tutorial {
    /// `steps` must not be empty (`load` checks it).
    pub fn new(steps: Vec<Step>) -> Self {
        Self {
            judge: Judge::new(&steps[0]),
            steps,
            step: 0,
            attempt: 0,
            phase: Phase::Waiting,
            ticks: 0,
            fail: None,
            solo: false,
            solo_fails: 0,
            paused: false,
            status: None,
        }
    }

    fn current(&self) -> &Step {
        &self.steps[self.step]
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.ticks = 0;
    }

    /// Keep the score of a decided attempt: which ride comes next.
    fn settle(&mut self, outcome: Result<(), Fail>) {
        match outcome {
            Ok(()) => self.enter(Phase::Passed),
            Err(fail) => {
                self.fail = Some(fail);
                if self.solo {
                    self.solo_fails += 1;
                    self.solo = self.solo_fails < SOLO_TRIES;
                }
                self.enter(Phase::Failed);
            }
        }
    }

    /// Move on after a pass: the solo ride of a step with a freeze, or the next
    /// step. `false` after the last one.
    fn advance(&mut self) -> bool {
        self.solo_fails = 0;
        self.solo = !self.solo && self.current().pause.is_some();
        if self.solo {
            return true;
        }
        if self.step + 1 == self.steps.len() {
            return false;
        }
        self.step += 1;
        true
    }

    fn message(&self) -> &str {
        let step = self.current();
        let pause = step.pause.as_ref();
        if self.phase == Phase::Paused
            && let Some(pause) = pause
        {
            return &pause.message;
        }
        if let Some(hint) = self.fail.as_ref().and_then(|fail| step.hint(fail)) {
            return hint;
        }
        match pause {
            Some(pause) if self.solo => &pause.solo,
            _ => &step.message,
        }
    }

    fn view(&self) -> TutorialStatus {
        let step = self.current();
        let ticks_left = match self.phase {
            Phase::Playing => self.judge.ticks_left(),
            Phase::Message | Phase::Paused => READ_TICKS.saturating_sub(self.ticks),
            Phase::Passed | Phase::Failed => RESULT_TICKS.saturating_sub(self.ticks),
            Phase::Waiting | Phase::Done => 0,
        };
        TutorialStatus {
            step: self.step,
            steps: self.steps.len(),
            attempt: self.attempt,
            phase: self.phase,
            ticks_left,
            message: self.message().to_owned(),
            objective: match &step.pause {
                Some(pause) if self.paused => pause.after.clone(),
                _ => step.objective.clone(),
            },
            show_keys: step.show_keys,
            goal_area: self.judge.area().map(rect),
            fail: self.fail.clone(),
        }
    }
}

fn rect(area: Area) -> Rect {
    Rect::from_corners(area.min, area.max)
}

/// Run the tutorial one tick. Runs where `advance_match` runs in a match: in
/// `Direct`, after the tick's simulation and the readers of its deaths.
pub fn advance_tutorial(world: &mut World) {
    let human = world
        .query_filtered::<(Entity, &Pawn), With<Human>>()
        .iter(world)
        .next()
        .map(|(entity, pawn)| (entity, pawn.get()));
    let human = human.map(|(entity, rider)| {
        let alive = world.get::<Life>(rider).is_some_and(|life| life.alive);
        (entity, alive)
    });
    let (phase, ticks) = {
        let mut tutorial = world.resource_mut::<Tutorial>();
        tutorial.ticks += 1;
        (tutorial.phase, tutorial.ticks)
    };
    match (human, phase) {
        (None, Phase::Waiting) => {}
        // The player left: wait for the next one, from the same step.
        (None, _) => {
            clear_scene(world);
            world.resource_mut::<Tutorial>().enter(Phase::Waiting);
        }
        (Some((entity, _)), Phase::Waiting) => start_attempt(world, entity),
        (Some((entity, alive)), Phase::Playing) => judge(world, entity, alive),
        (Some((entity, _)), Phase::Failed) if ticks >= RESULT_TICKS => {
            start_attempt(world, entity);
        }
        (Some((entity, _)), Phase::Passed) if ticks >= RESULT_TICKS => {
            let mut tutorial = world.resource_mut::<Tutorial>();
            if tutorial.advance() {
                start_attempt(world, entity);
            } else {
                info!("Tutorial: every step passed");
                tutorial.enter(Phase::Done);
            }
        }
        _ => {}
    }
    publish(world);
}

/// Retire every rider, set the step's arena, seat its other players, place
/// everyone and hold them under the message of a new attempt.
fn start_attempt(world: &mut World, human: Entity) {
    clear_scene(world);
    set_arena(world);
    let step = world.resource::<Tutorial>().current().clone();
    for (index, rider) in step.scene.riders.iter().enumerate() {
        if index == step.player {
            continue;
        }
        let seat = crate::bot::seat(format!("scene-{index}"), rider.name.clone(), index);
        let (_, pawn) = crate::rider::spawn_player(world, (seat, SceneRider(index)), None);
        // A bot gets its brain when placed; any other rider rides its script.
        if rider.bot.is_none() {
            world.entity_mut(pawn).insert(Script(rider.script.clone()));
        }
    }
    apply_scene(world, human);
    let mut tutorial = world.resource_mut::<Tutorial>();
    tutorial.attempt += 1;
    tutorial.paused = false;
    tutorial.enter(Phase::Message);
    info!(
        step = tutorial.step,
        attempt = tutorial.attempt,
        solo = tutorial.solo,
        "Tutorial: attempt starts"
    );
}

/// The current step's walls and physics. Called only while every rider is
/// retired, before a message holds the sim: no simulated tick sees a rider and
/// an arena change together.
fn set_arena(world: &mut World) {
    let step = world.resource::<Tutorial>().current().clone();
    let mut arena =
        world.query_filtered::<(&ArenaSize, &mut WallSegments, &mut SimParams), With<Arena>>();
    let Ok((size, mut walls, mut physics)) = arena.single_mut(world) else {
        warn!("Tutorial: no arena to set the step on");
        return;
    };
    let next = step_walls(&step, *size);
    walls.set_if_neq(WallSegments(next));
    physics.set_if_neq(step.physics);
}

/// The arena boundary of `size` plus the step's own walls.
fn step_walls(step: &Step, size: ArenaSize) -> Vec<[f32; 4]> {
    let mut walls = shared::arena_walls(size.width, size.height);
    walls.extend(step.scene.walls.iter().copied());
    walls
}

/// Retire every living rider and remove the players the scene seated (their
/// riders go with them).
fn clear_scene(world: &mut World) {
    retire_all(world);
    let seated: Vec<Entity> = world
        .query_filtered::<Entity, With<SceneRider>>()
        .iter(world)
        .collect();
    for entity in seated {
        world.despawn(entity);
    }
}

fn retire_all(world: &mut World) {
    let alive: Vec<Entity> = world
        .query_filtered::<(Entity, &Life), With<Rider>>()
        .iter(world)
        .filter(|(_, life)| life.alive)
        .map(|(entity, _)| entity)
        .collect();
    crate::rider::stop(world, &alive);
}

/// Place every rider of the step where the scene says: the human player's
/// (`human`) in a new life, so turns sent for an earlier attempt are stale;
/// the seated players', bots with a fresh brain. Restart the bot and script clock and the
/// judge. The first tick of the ride is placement tick 0.
fn apply_scene(world: &mut World, human: Entity) {
    let step = world.resource::<Tutorial>().current().clone();
    world.resource_mut::<Tutorial>().judge = Judge::new(&step);
    world.resource_mut::<DriveTick>().0 = 0;
    let placements = SpawnField::walls(world)
        .ok_or_else(|| "no arena".to_owned())
        .and_then(|mut field| {
            step.scene
                .place(&mut field, scene::step::SEED, shared::TICK_HZ)
        });
    let placements = match placements {
        Ok(placements) => placements,
        // `load` placed every step already: only a broken arena gets here.
        Err(e) => {
            warn!("Tutorial: cannot place the scene: {e}");
            return;
        }
    };
    let seated: Vec<(Entity, usize)> = world
        .query::<(Entity, &SceneRider)>()
        .iter(world)
        .map(|(entity, rider)| (entity, rider.0))
        .collect();
    for (index, placement) in placements.into_iter().enumerate() {
        let entity = if index == step.player {
            Some(human)
        } else {
            seated.iter().find(|(_, i)| *i == index).map(|(e, _)| *e)
        };
        let Some((entity, pawn)) = entity.and_then(|e| Some((e, rider_of(world, e)?))) else {
            warn!(index, "Tutorial: a scene rider was not seated");
            continue;
        };
        if index == step.player {
            world.entity_mut(entity).remove::<InitialSpawn>();
        }
        if let Some(brain) = placement.brain {
            world.entity_mut(entity).insert(BotBrain { brain });
        }
        let mut rider = world.entity_mut(pawn);
        // The scene's player starts a new life; scripted riders have none.
        let mut generation = rider.get::<Life>().and_then(|life| life.generation);
        if index == step.player
            && let Some(next) = generation.and_then(LifeGeneration::next)
        {
            generation = Some(next);
        }
        rider.insert(placed_at(&placement.start, generation));
    }
}

/// The scene name of the player `entity`: the scene's player for `human`, a
/// seated player's own name, `None` for anything else.
fn scene_name<'a>(world: &World, step: &'a Step, human: Entity, entity: Entity) -> Option<&'a str> {
    if entity == human {
        return Some(PLAYER);
    }
    let index = world.get::<SceneRider>(entity)?.0;
    step.scene.riders.get(index).map(|r| r.name.as_str())
}

/// Pass or fail the attempt on this tick's state: the human player `entity`'s
/// rider and the tick's deaths.
fn judge(world: &mut World, entity: Entity, alive: bool) {
    let rider = rider_of(world, entity).unwrap_or(entity);
    let player = world.entity(rider);
    let state = RiderState {
        alive,
        position: player.get::<Pose>().map_or(Vec2::ZERO, |p| p.pos_f32()),
        colliding: player.get::<IsColliding>().is_some_and(|c| c.0),
        rubber: player.get::<shared::Drive>().map_or(0.0, |d| d.rubber),
    };
    // Not while a turn has to wait: the turn that ends the freeze never could.
    let may_turn = player
        .get::<shared::Drive>()
        .is_some_and(|d| d.cooldown == 0);
    let outcome = world.resource_scope(|world, mut tutorial: Mut<Tutorial>| {
        let tutorial = &mut *tutorial;
        let step = &tutorial.steps[tutorial.step];
        let deaths = deaths_by_player(&world.resource::<TickDeaths>().0, |rider| {
            player_of(world, rider)
        });
        let deaths: Vec<Death> = deaths
            .iter()
            .filter_map(|death| {
                let victim = scene_name(world, step, entity, death.victim)?;
                let killer = death
                    .cause
                    .killer()
                    .and_then(|owner| scene_name(world, step, entity, owner));
                Some(Death { victim, killer })
            })
            .collect();
        tutorial.judge.observe(&state, &deaths)
    });
    let mut tutorial = world.resource_mut::<Tutorial>();
    let Some(outcome) = outcome else {
        let step = tutorial.current();
        let freeze = step
            .pause
            .as_ref()
            .is_some_and(|pause| pause.due(&state, &step.physics));
        if freeze && may_turn && !tutorial.solo && !tutorial.paused {
            tutorial.paused = true;
            tutorial.enter(Phase::Paused);
        }
        return;
    };
    info!(step = tutorial.step, ?outcome, "Tutorial: attempt decided");
    tutorial.settle(outcome);
    // Nobody rides while the result is shown.
    retire_all(world);
}

/// Write the [`TutorialStatus`] resource, and keep the `MatchStatus` a
/// constant "playing, no respawn".
fn publish(world: &mut World) {
    let view = world.resource::<Tutorial>().view();
    world.insert_resource(view);
    if world.resource::<Tutorial>().status.is_none() {
        let status = MatchStatus {
            rounds: 1,
            round: 1,
            phase: MatchPhase::Playing,
            secs_left: None,
            winner: None,
            respawn_now: false,
            ..MatchStatus::default()
        };
        let entity = world.spawn(status).id();
        world.resource_mut::<Tutorial>().status = Some(entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use bevy_ecs::schedule::Schedule;
    use bevy_ecs::system::RunSystemOnce;

    const RIDERS: &str = include_str!("../../scene/fixtures/riders.toml");

    /// A tutorial of the first shipped step only (reach), a human not placed.
    fn setup() -> (World, Entity) {
        let mut world = World::new();
        let mut steps = load(scene::step::BUILTIN).unwrap();
        steps.truncate(1);
        world.insert_resource(Tutorial::new(steps));
        world.init_resource::<DriveTick>();
        world.init_resource::<crate::bot::BotMemory>();
        world.init_resource::<crate::bot::BotTickCost>();
        world.init_resource::<TickDeaths>();
        world.spawn((
            shared::Arena,
            shared::ArenaSize::default(),
            shared::WallSegments(shared::arena_walls(
                shared::ARENA_WIDTH,
                shared::ARENA_HEIGHT,
            )),
        ));
        let (human, _) = crate::rider::spawn_player(
            &mut world,
            (shared::Player, Human, InitialSpawn),
            Some(LifeGeneration(7)),
        );
        (world, human)
    }

    /// The rider of the player `entity`.
    fn pawn(world: &World, player: Entity) -> Entity {
        rider_of(world, player).unwrap()
    }

    fn status(world: &World) -> TutorialStatus {
        world.resource::<TutorialStatus>().clone()
    }

    fn run(world: &mut World, ticks: u32) {
        for _ in 0..ticks {
            advance_tutorial(world);
        }
    }

    /// Read the message on screen and go on.
    fn go(world: &mut World) {
        run(world, READ_TICKS);
        brake(world, true);
        world.run_system_once(resume).unwrap();
        brake(world, false);
        assert_eq!(world.resource::<Tutorial>().phase, Phase::Playing);
    }

    fn brake(world: &mut World, held: bool) {
        let human = world
            .query_filtered::<&Pawn, With<Human>>()
            .single(world)
            .unwrap()
            .get();
        world.entity_mut(human).insert(ActionState(PlayerInput {
            brake: held,
            ..PlayerInput::default()
        }));
    }

    #[test]
    fn a_message_waits_for_a_fresh_brake_press() {
        let (mut world, _) = setup();
        let mut schedule = Schedule::default();
        schedule.add_systems((resume, advance_tutorial).chain());
        // Held from before the message, and pressed before it can be read.
        for held in [true, false, true] {
            brake(&mut world, held);
            schedule.run(&mut world);
        }
        for _ in 0..2 * READ_TICKS {
            schedule.run(&mut world);
        }
        assert_eq!(status(&world).phase, Phase::Message);
        brake(&mut world, false);
        schedule.run(&mut world);
        brake(&mut world, true);
        schedule.run(&mut world);
        assert_eq!(status(&world).phase, Phase::Playing);
    }

    #[test]
    fn an_attempt_places_the_player_in_a_new_life_and_waits_for_the_message() {
        let (mut world, human) = setup();
        run(&mut world, 1);
        assert_eq!(status(&world).phase, Phase::Message);
        assert_eq!(status(&world).attempt, 1);
        let rider = pawn(&world, human);
        assert!(world.get::<Life>(rider).unwrap().alive);
        assert!(world.get::<InitialSpawn>(human).is_none());
        assert_eq!(world.get::<Life>(rider).unwrap().generation.unwrap().0, 8);
        let tutorial = world.resource::<Tutorial>();
        let (start, physics) = (
            tutorial.current().scene.riders[0].at.unwrap(),
            tutorial.current().physics,
        );
        assert_eq!(world.get::<Pose>(rider).unwrap().pos_f32(), start.position);
        let on_arena = *world.query::<&SimParams>().single(&world).unwrap();
        assert_eq!(on_arena, physics, "the step's physics");
        // Time does not skip the message.
        run(&mut world, 10 * READ_TICKS);
        assert_eq!(status(&world).phase, Phase::Message);
        go(&mut world);
        run(&mut world, 1);
        assert_eq!(status(&world).phase, Phase::Playing);
        // The match status says: playing, nobody respawns.
        let match_status = world.query::<&MatchStatus>().single(&world).unwrap();
        assert!(!match_status.respawn_now);
    }

    #[test]
    fn a_death_fails_and_restarts_the_same_step_in_another_life() {
        let (mut world, human) = setup();
        let human = pawn(&world, human);
        run(&mut world, 1);
        go(&mut world);
        world.get_mut::<Life>(human).unwrap().alive = false;
        run(&mut world, 1);
        assert_eq!(status(&world).phase, Phase::Failed);
        assert_eq!(status(&world).fail, Some(Fail::Crash));
        run(&mut world, RESULT_TICKS);
        let now = status(&world);
        assert_eq!((now.phase, now.attempt, now.step), (Phase::Message, 2, 0));
        assert_eq!(now.fail, Some(Fail::Crash), "the message says why");
        assert_eq!(world.get::<Life>(human).unwrap().generation.unwrap().0, 9);
        go(&mut world);
        run(&mut world, 1);
        assert_eq!(status(&world).fail, None);
    }

    #[test]
    fn reaching_every_area_passes_and_idling_times_out() {
        let (mut world, human) = setup();
        let human = pawn(&world, human);
        run(&mut world, 1);
        go(&mut world);
        while let Some(area) = world.resource::<Tutorial>().judge.area() {
            assert_ne!(status(&world).phase, Phase::Passed);
            let center = rect(area).center().as_dvec2();
            world.entity_mut(human).insert(Pose::new(center, Vec2::X));
            run(&mut world, 1);
        }
        assert_eq!(status(&world).phase, Phase::Passed);
        assert!(!world.get::<Life>(human).unwrap().alive, "retired");
        run(&mut world, RESULT_TICKS);
        assert_eq!(status(&world).phase, Phase::Done);

        let (mut world, _) = setup();
        run(&mut world, 1);
        go(&mut world);
        let timeout = world.resource::<Tutorial>().current().timeout;
        run(&mut world, timeout);
        assert_eq!(status(&world).fail, Some(Fail::Timeout));
    }

    #[test]
    fn a_step_with_a_freeze_is_ridden_guided_then_solo() {
        let steps = load(scene::step::BUILTIN).unwrap();
        let step = steps.iter().find(|s| s.pause.is_some()).unwrap().clone();
        let pause = step.pause.clone().unwrap();
        let crash = || Err(Fail::Crash);
        let mut tutorial = Tutorial::new(vec![step]);
        // Guided fails never change the ride.
        for _ in 0..2 * SOLO_TRIES {
            tutorial.settle(crash());
            assert!(!tutorial.solo);
        }
        tutorial.settle(Ok(()));
        assert!(tutorial.advance(), "the solo ride comes next");
        tutorial.fail = None;
        tutorial.enter(Phase::Message);
        assert_eq!(tutorial.view().message, pause.solo);
        for _ in 1..SOLO_TRIES {
            tutorial.settle(crash());
            assert!(tutorial.solo);
        }
        tutorial.settle(crash());
        assert!(!tutorial.solo, "help comes back");
        tutorial.settle(Ok(()));
        assert!(tutorial.advance());
        tutorial.settle(Ok(()));
        assert!(!tutorial.advance(), "no step left");
    }

    #[test]
    fn the_shipped_tutorial_and_steps_with_riders_load_here() {
        assert!(!load(scene::step::BUILTIN).unwrap().is_empty());
        assert_eq!(load(RIDERS).unwrap().len(), 4);
    }

    /// The tick as `add_tutorial` and a runner order it, without the network:
    /// scripts and bots, the sim, the deaths for the judge, the director.
    fn tick_schedule() -> Schedule {
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                crate::script::script_input,
                crate::bot::bot_brain_input.run_if(riding),
                shared::simulate_riders.run_if(riding),
                copy_deaths,
                // `drain_deaths` empties the log at the end of the tick.
                |mut log: ResMut<DeathLog>| log.0.clear(),
                advance_tutorial,
            )
                .chain(),
        );
        schedule
    }

    /// The world of `setup` playing step `index` of the rider fixtures, run up
    /// to the tick that places the scene. The next tick is placement tick 0.
    fn placed(index: usize) -> (World, Schedule, Entity) {
        let (mut world, human) = setup();
        let mut tutorial = Tutorial::new(load(RIDERS).unwrap());
        tutorial.step = index;
        world.insert_resource(tutorial);
        world.insert_resource(shared::SimulationRole::Server);
        world.init_resource::<DeathLog>();
        world.init_resource::<crate::bot::SchedulerConfig>();
        world.init_resource::<crate::bot::BotDebugConfig>();
        world.init_resource::<crate::bot::BotTickCost>();
        let mut schedule = tick_schedule();
        schedule.run(&mut world);
        go(&mut world);
        (world, schedule, human)
    }

    /// The player named `name`.
    fn rider(world: &mut World, name: &str) -> Entity {
        world
            .query::<(Entity, &shared::Profile)>()
            .iter(world)
            .find(|(_, p)| p.name == name)
            .map(|(e, _)| e)
            .unwrap()
    }

    #[test]
    fn a_scripted_rider_follows_its_script_from_the_placement_tick() {
        let (mut world, mut schedule, _) = placed(0);
        let guide = rider(&mut world, "guide");
        let guide = pawn(&world, guide);
        assert_eq!(
            world.get::<Pose>(guide).unwrap().pos_f32(),
            Vec2::new(0.0, 400.0)
        );
        let mut turned = None;
        for tick in 0..120 {
            schedule.run(&mut world);
            let heading = world.get::<Pose>(guide).unwrap().heading;
            if heading != Vec2::X && turned.is_none() {
                turned = Some((tick, heading));
            }
        }
        // As in the lab (`crates/lab/tests/tutorial.rs`): tick 60, left of +x.
        assert_eq!(turned, Some((60, Vec2::Y)));
    }

    #[test]
    fn deaths_reach_the_judge_by_scene_name() {
        let (mut world, mut schedule, _) = placed(1);
        let mut tutorial = world.resource_mut::<Tutorial>();
        assert_eq!(tutorial.attempt, 1);
        tutorial.steps.truncate(2);
        while world.resource::<Tutorial>().phase == Phase::Playing {
            schedule.run(&mut world);
        }
        assert_eq!(
            status(&world).phase,
            Phase::Passed,
            "{:?}",
            status(&world).fail
        );
        let alive = world
            .query::<&Life>()
            .iter(&world)
            .filter(|l| l.alive)
            .count();
        assert_eq!(alive, 0, "nobody rides while the result shows");

        let (mut world, mut schedule, _) = placed(2);
        while world.resource::<Tutorial>().phase == Phase::Playing {
            schedule.run(&mut world);
        }
        assert_eq!(status(&world).fail, Some(Fail::RiderDead("victim".into())));
    }

    #[test]
    fn a_scene_bot_is_placed_with_a_brain_and_rides() {
        let (mut world, mut schedule, _) = placed(3);
        let bot = rider(&mut world, "rival");
        let ridden = pawn(&world, bot);
        assert!(world.get::<BotBrain>(bot).is_some());
        assert!(world.get::<Script>(ridden).is_none());
        for _ in 0..60 {
            schedule.run(&mut world);
        }
        assert!(world.get::<Life>(ridden).unwrap().alive);
    }

    #[test]
    fn a_tutorial_leaves_the_world_as_before_it_began() {
        let mut app = App::new();
        app.insert_resource(shared::SimulationRole::Server);
        app.insert_resource(DeathLog::default());
        app.insert_resource(crate::Draws::Seeded(SEED));
        add_tutorial_systems(&mut app);
        for _ in 0..2 {
            app.world_mut().run_schedule(FixedUpdate);
        }
        let resources = testing::resource_names(app.world());
        let entities = testing::entity_set(app.world_mut());

        begin_tutorial(app.world_mut(), load(scene::step::BUILTIN).unwrap());
        let mut commands = app.world_mut().commands();
        crate::arena::spawn_arena(
            &mut commands,
            shared::ArenaSize::default(),
            shared::SimParams::DEFAULT,
            shared::NetParams::DEFAULT,
            shared::TurnInterval::default(),
        );
        app.world_mut().flush();
        crate::rider::spawn_player(
            app.world_mut(),
            (shared::Player, Human, InitialSpawn),
            Some(LifeGeneration(7)),
        );
        // Long enough for the director to publish its status and place the scene.
        for _ in 0..5 {
            app.world_mut().run_schedule(FixedUpdate);
        }
        assert!(app.world().contains_resource::<TutorialStatus>());
        end_tutorial(app.world_mut());
        assert_eq!(app.world().resource::<DriveTick>().0, 0);
        assert_eq!(
            format!("{:?}", app.world().resource::<crate::bot::BotMemory>().0),
            format!("{:?}", crate::bot::BotMemory::default().0)
        );
        for _ in 0..2 {
            app.world_mut().run_schedule(FixedUpdate);
        }

        testing::assert_same_resources(&resources, &testing::resource_names(app.world()));
        // The players (the human, the scene's) with their riders, the arena
        // and the status entity are the runner's to despawn: they are all
        // that is left.
        let left: Vec<Entity> = testing::entity_set(app.world_mut())
            .difference(&entities)
            .copied()
            .collect();
        assert!(!left.is_empty());
        for entity in left {
            let e = app.world().entity(entity);
            assert!(
                e.contains::<shared::Player>()
                    || e.contains::<Rider>()
                    || e.contains::<shared::Arena>()
                    || e.contains::<MatchStatus>(),
                "an entity the end leaves that is not a rider, the arena or the status"
            );
        }
    }

    #[test]
    fn an_attempt_sets_the_steps_walls_on_the_arena() {
        let text = scene::step::BUILTIN.replacen(
            "[step.scene]",
            "[step.scene]\nwalls = [[0, -100, 0, 100]]",
            1,
        );
        let (mut world, _) = setup();
        world.insert_resource(Tutorial::new(load(&text).unwrap()));
        run(&mut world, 1);
        let walls = world.query::<&WallSegments>().single(&world).unwrap();
        assert_eq!(walls.0.len(), 5);
        assert_eq!(walls.0[4], [0.0, -100.0, 0.0, 100.0]);
    }
}
