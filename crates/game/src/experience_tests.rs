use std::sync::{Arc, Mutex};

use bevy_ecs::system::RunSystemOnce;
use shared::{NetParams, TICK_HZ, TurnInterval};

use super::*;
use crate::api::{Action, Heading, HudBar};
use crate::testing;

/// What the test tells the director to do on its next tick, and what the
/// director saw.
#[derive(Default)]
struct Shared {
    next: Vec<EngineCommand>,
    spawns: Vec<SpawnRiderSpec>,
    seen: Vec<EngineView>,
}

struct Mock(Arc<Mutex<Shared>>);

impl ExperienceDirector for Mock {
    fn on_tick(&mut self, api: &mut EngineApi) {
        let mut shared = self.0.lock().unwrap();
        shared.seen.push(api.view().clone());
        for command in shared.next.drain(..) {
            api.push(command);
        }
        for spec in shared.spawns.drain(..) {
            api.spawn_rider(spec);
        }
    }
}

struct Run {
    app: App,
    shared: Arc<Mutex<Shared>>,
    human: Entity,
}

const START: Vec2 = Vec2::new(0.0, 0.0);
const RIVAL: RiderHandle = RiderHandle(1);

impl Run {
    fn new() -> Self {
        let mut app = App::new();
        app.insert_resource(shared::SimulationRole::Server);
        app.insert_resource(DeathLog::default());
        add_experience_systems(&mut app);
        app.add_systems(
            FixedUpdate,
            shared::simulate_riders.in_set(GameSet::Simulate),
        );
        let mut commands = app.world_mut().commands();
        crate::arena::spawn_arena(
            &mut commands,
            ArenaSize::default(),
            SimParams::DEFAULT,
            NetParams::DEFAULT,
            TurnInterval::default(),
        );
        app.world_mut().flush();
        let (human, _) = crate::rider::spawn_player(
            app.world_mut(),
            (Player, Human, InitialSpawn, Standing::default()),
            Some(LifeGeneration(7)),
        );
        let shared = Arc::new(Mutex::new(Shared::default()));
        Self { app, shared, human }
    }

    fn begin(&mut self) {
        let mock = Mock(self.shared.clone());
        begin_experience(self.app.world_mut(), Box::new(mock), TICK_HZ);
    }

    fn tick(&mut self) {
        self.app.world_mut().run_schedule(FixedUpdate);
    }

    /// Queue `commands` and `spawns` and run the tick that applies them.
    fn send(&mut self, commands: Vec<EngineCommand>, spawns: Vec<SpawnRiderSpec>) {
        {
            let mut shared = self.shared.lock().unwrap();
            shared.next = commands;
            shared.spawns = spawns;
        }
        self.tick();
    }

    fn seen(&self) -> EngineView {
        self.shared.lock().unwrap().seen.last().unwrap().clone()
    }

    fn press(&mut self, turn: Turn, brake: bool) {
        let pawn = rider_of(self.app.world(), self.human).unwrap();
        self.app
            .world_mut()
            .entity_mut(pawn)
            .insert(ActionState(PlayerInput {
                turn,
                brake,
                ..PlayerInput::default()
            }));
    }

    /// The human and a scripted rival ahead of it, both fixed.
    fn spawn_both(&mut self, script: BTreeMap<u32, Action>) {
        let mut human = SpawnRiderSpec::new("you", SpawnKind::Human);
        human.at = Some((START, Heading::PosX));
        let mut rival = SpawnRiderSpec::new("rival", SpawnKind::Scripted { script });
        rival.at = Some((Vec2::new(0.0, 300.0), Heading::PosX));
        rival.trail = vec![Vec2::new(-200.0, 300.0)];
        self.send(Vec::new(), vec![human, rival]);
    }
}

#[test]
fn an_experience_leaves_the_world_as_before_it_began() {
    let mut run = Run::new();
    for _ in 0..2 {
        run.tick();
    }
    let resources = testing::resource_names(run.app.world());
    let entities = testing::entity_set(run.app.world_mut());

    run.begin();
    run.tick();
    run.spawn_both(BTreeMap::new());
    for _ in 0..5 {
        run.tick();
    }
    assert!(run.seen().rider(RIVAL).unwrap().alive);
    let status = run
        .app
        .world()
        .resource::<ExperienceState>()
        .status_entity()
        .unwrap();
    end_experience(run.app.world_mut());
    for _ in 0..2 {
        run.tick();
    }

    testing::assert_same_resources(&resources, &testing::resource_names(run.app.world()));
    // Only the status entity is new, and it is the runner's to despawn.
    let left: Vec<Entity> = testing::entity_set(run.app.world_mut())
        .difference(&entities)
        .copied()
        .collect();
    assert_eq!(left, [status]);
}

#[test]
fn a_director_sets_up_a_scene_pauses_it_and_rides_on_the_players_turn() {
    let mut run = Run::new();
    run.begin();
    let wall = [-500.0, -200.0, 500.0, -200.0];
    let physics = SimParams {
        base_speed: SimParams::DEFAULT.base_speed * 0.5,
        ..SimParams::DEFAULT
    };
    run.send(
        vec![
            EngineCommand::SetWalls(vec![wall]),
            EngineCommand::SetPhysics(Box::new(physics)),
            EngineCommand::SetPaused(true),
        ],
        Vec::new(),
    );
    run.spawn_both(BTreeMap::from([(2, Action::Left)]));
    let walls = |world: &mut World| {
        world
            .query::<&WallSegments>()
            .single(world)
            .unwrap()
            .clone()
    };
    assert_eq!(walls(run.app.world_mut()).0.last(), Some(&wall));

    // Paused: nobody moves and the script clock holds.
    for _ in 0..10 {
        run.tick();
    }
    let view = run.seen();
    assert!(view.paused);
    assert_eq!(view.physics, physics);
    assert_eq!(view.player().unwrap().position, START);
    let rival = view.rider_by_name("rival").unwrap();
    assert_eq!((rival.handle, rival.heading), (RIVAL, Vec2::X));

    // A held brake is one press.
    run.press(Turn::None, true);
    run.tick();
    assert!(run.seen().human_input.brake_pressed);
    run.tick();
    assert!(!run.seen().human_input.brake_pressed);

    // The turn that ends the pause is ridden, one tick late.
    run.press(Turn::LeftFor(8), false);
    run.send(vec![EngineCommand::SetPaused(false)], Vec::new());
    run.press(Turn::None, false);
    run.tick();
    let view = run.seen();
    assert_eq!(view.player().unwrap().heading, Vec2::Y);
    assert!(view.player().unwrap().position.y > 0.0);
    for _ in 0..3 {
        run.tick();
    }
    assert_eq!(
        run.seen().rider(RIVAL).unwrap().heading,
        Vec2::Y,
        "scripted"
    );
}

#[test]
fn a_director_tunes_riders_and_sees_their_deaths() {
    let mut run = Run::new();
    run.begin();
    run.spawn_both(BTreeMap::new());
    let physics = SimParams::DEFAULT;
    run.send(
        vec![
            EngineCommand::SetPaused(true),
            EngineCommand::SetSpeedMult {
                handle: RIVAL,
                mult: 1e9,
            },
            EngineCommand::SetRubber {
                handle: RIVAL,
                rubber: 1e9,
            },
            // Ignored: not a number, and nobody.
            EngineCommand::SetSpeedMult {
                handle: RiderHandle::PLAYER,
                mult: f32::NAN,
            },
            EngineCommand::SetRubber {
                handle: RiderHandle(99),
                rubber: 0.0,
            },
            EngineCommand::SetHud(Box::new(ModeHud {
                bars: vec![HudBar {
                    label: "x".into(),
                    fraction: 7.0,
                }],
                ..ModeHud::default()
            })),
            EngineCommand::PlayCue(ModeCue::Pass),
        ],
        Vec::new(),
    );
    run.tick();
    let view = run.seen();
    let rival = view.rider(RIVAL).unwrap();
    assert_eq!(rival.speed_mult, physics.max_speed_mult);
    assert_eq!(rival.rubber, physics.base_rubber);
    assert_eq!(view.player().unwrap().speed_mult, 1.0);
    assert_eq!(run.app.world().resource::<ModeHud>().bars[0].fraction, 1.0);
    let cues = run
        .app
        .world_mut()
        .run_system_once(|mut cues: MessageReader<ModeCue>| {
            cues.read().copied().collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(cues, [ModeCue::Pass]);

    // The player crashes into the arena's edge.
    run.send(vec![EngineCommand::SetPaused(false)], Vec::new());
    let death = (0..100_000)
        .find_map(|_| {
            run.tick();
            run.seen()
                .deaths
                .iter()
                .find(|d| d.victim == RiderHandle::PLAYER)
                .cloned()
        })
        .unwrap();
    assert!(death.is_wall && death.killer.is_none() && !death.is_self);
    assert_eq!(run.seen().player().unwrap().deaths, 1);

    run.send(vec![EngineCommand::EndExperience], Vec::new());
    assert!(run.app.world().resource::<ExperienceState>().done());
    let ticks = run.shared.lock().unwrap().seen.len();
    run.tick();
    assert_eq!(run.shared.lock().unwrap().seen.len(), ticks);
}
