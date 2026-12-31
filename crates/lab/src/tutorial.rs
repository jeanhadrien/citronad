//! Play the shipped tutorial headlessly: the real script runner
//! (`game::mode`) and sim, the test standing in for the human's keys.

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use game::GameSet;
use game::api::{BannerKind, ModeHud};
use game::bot::DriveTick;
use game::mode::{add_mode_systems, begin_mode};
use game::player::{Human, InitialSpawn};
use shared::{
    ActionState, DeathLog, Life, LifeGeneration, Pawn, Player, PlayerInput, Pose, Profile,
    SimulationRole, Standing, TICK_HZ, Turn,
};

/// The tutorial running for one human.
pub struct Tutorial {
    app: App,
    human: Entity,
    /// The mode's status entity: its HUD.
    status: Entity,
}

impl Default for Tutorial {
    fn default() -> Self {
        Self::new()
    }
}

impl Tutorial {
    pub fn new() -> Self {
        let mut app = App::new();
        app.insert_resource(SimulationRole::Server);
        app.insert_resource(DeathLog::default());
        add_mode_systems(&mut app);
        app.add_systems(
            FixedUpdate,
            shared::simulate_riders.in_set(GameSet::Simulate),
        );
        let world = app.world_mut();
        let (human, _) = game::rider::spawn_player(
            world,
            (
                Player,
                Human,
                InitialSpawn,
                Profile {
                    name: "you".into(),
                    ..Profile::default()
                },
                Standing::default(),
            ),
            Some(LifeGeneration::for_session(0)),
        );
        let (setup, script) =
            script::load_mode("tutorial", None).expect("the shipped tutorial compiles");
        let setup = setup.validate(TICK_HZ).expect("the shipped tutorial runs");
        let status = begin_mode(world, setup, Box::new(script), TICK_HZ, true, None);
        Self { app, human, status }
    }

    /// One tick with `input` held by the human; a turn is of its current life,
    /// as a pressed key's is.
    pub fn tick(&mut self, mut input: PlayerInput) {
        let world = self.app.world_mut();
        let pawn = world.get::<Pawn>(self.human).expect("a rider").get();
        let life = world.get::<Life>(pawn).and_then(|life| life.generation);
        if let Some(LifeGeneration(life)) = life {
            input.turn = match input.turn {
                Turn::Left => Turn::LeftFor(life),
                Turn::Right => Turn::RightFor(life),
                turn => turn,
            };
        }
        world.entity_mut(pawn).insert(ActionState(input));
        world.run_schedule(FixedUpdate);
    }

    pub fn hud(&self) -> &ModeHud {
        static EMPTY: std::sync::LazyLock<ModeHud> = std::sync::LazyLock::new(ModeHud::default);
        self.app.world().get(self.status).unwrap_or(&EMPTY)
    }

    /// Ticks ridden since the placement: the clock the scripts run on.
    pub fn ride_tick(&self) -> u32 {
        self.app.world().resource::<DriveTick>().0
    }

    /// The result on screen, if one is.
    pub fn result(&self) -> Option<BannerKind> {
        let hud = self.hud();
        hud.banner
            .as_ref()
            .filter(|_| hud.message.is_none())
            .map(|banner| banner.kind)
    }

    /// Every rider's pose, in entity order.
    pub fn poses(&mut self) -> Vec<Pose> {
        let world = self.app.world_mut();
        let mut poses: Vec<(Entity, Pose)> = world
            .query::<(Entity, &Pose)>()
            .iter(world)
            .map(|(entity, pose)| (entity, *pose))
            .collect();
        poses.sort_by_key(|(entity, _)| *entity);
        poses.into_iter().map(|(_, pose)| pose).collect()
    }
}
