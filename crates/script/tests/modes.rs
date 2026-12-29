//! Luau modes played by the real `game::mode` runner.
// Helpers outside `#[test]` fail fast too.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use bevy_math::{DVec2, Vec2};
use game::api::{
    MatchOverrides, ModeApi, ModeCommand, ModeOverrides, ModeSetup, ModeView, ZoneRole,
};
use game::mode::{ModeController, add_mode_systems, begin_mode};
use game::{Draws, GameConfig, GameSet, JoinOrder, MatchState};
use script::{MODES, ScriptMode, builtin_mode, load_mode};
use shared::{
    ActionState, Announcement, DeathCause, DeathLog, DeathRecord, Life, MatchPhase, ModeHud, Pawn,
    Player, PlayerInput, Pose, Profile, SimulationRole, Standing, TICK_HZ, Zone, ZoneShape,
};

fn load(id: &str) -> (ModeSetup, ScriptMode) {
    let preset = builtin_mode(id).unwrap();
    ScriptMode::load(preset.id, preset.source).unwrap()
}

/// The controller the runner plays, still readable by the test.
#[derive(Debug, Clone)]
struct Shown(Arc<Mutex<ScriptMode>>);

impl Shown {
    fn error(&self) -> Option<String> {
        self.0.lock().unwrap().last_error().map(str::to_owned)
    }
}

impl ModeController for Shown {
    fn on_match_start(&mut self) {
        self.0.lock().unwrap().on_match_start();
    }

    fn on_round_start(&mut self) {
        self.0.lock().unwrap().on_round_start();
    }

    fn on_tick(&mut self, api: &mut ModeApi) {
        self.0.lock().unwrap().on_tick(api);
    }
}

struct Run {
    app: App,
    mode: Shown,
    status: Entity,
}

impl Run {
    /// `humans` join, then `bots` seats, all before the mode begins.
    fn new(setup: &ModeSetup, mode: ScriptMode, humans: u64, bots: u64) -> (Self, Vec<Entity>) {
        let mut app = App::new();
        app.insert_resource(SimulationRole::Server);
        app.insert_resource(DeathLog::default());
        app.insert_resource(Draws::Seeded(1));
        add_mode_systems(&mut app);
        app.add_systems(
            FixedUpdate,
            shared::simulate_riders.in_set(GameSet::Simulate),
        );
        let players = (0..humans + bots)
            .map(|order| {
                let world = app.world_mut();
                let (player, _) = game::rider::spawn_player(
                    world,
                    (
                        Player,
                        Standing::default(),
                        Profile::named(format!("r{order}")),
                        JoinOrder(order),
                    ),
                    None,
                );
                let mut entity = world.entity_mut(player);
                if order < humans {
                    entity.insert((game::Human, game::InitialSpawn));
                } else {
                    entity.insert(game::Seated);
                }
                player
            })
            .collect();
        let mode = Shown(Arc::new(Mutex::new(mode)));
        let setup = setup.validate(TICK_HZ).unwrap();
        let controller = Box::new(mode.clone());
        let status = begin_mode(app.world_mut(), setup, controller, TICK_HZ, true, None);
        (Self { app, mode, status }, players)
    }

    fn tick(&mut self) {
        self.app.world_mut().run_schedule(FixedUpdate);
        assert_eq!(self.mode.error(), None);
    }

    fn playing(&mut self) {
        for _ in 0..10_000 {
            if self.matched().phase() == MatchPhase::Playing {
                self.tick();
                return;
            }
            self.tick();
        }
        panic!("never played");
    }

    fn matched(&self) -> &MatchState {
        self.app.world().resource::<MatchState>()
    }

    fn pawn(&self, player: Entity) -> Entity {
        self.app.world().get::<Pawn>(player).unwrap().get()
    }

    fn alive(&self, player: Entity) -> bool {
        self.app
            .world()
            .get::<Life>(self.pawn(player))
            .unwrap()
            .alive
    }

    fn teleport(&mut self, player: Entity, at: Vec2) {
        let pawn = self.pawn(player);
        self.app.world_mut().get_mut::<Pose>(pawn).unwrap().position =
            DVec2::new(f64::from(at.x), f64::from(at.y));
    }

    fn brake(&mut self, player: Entity, brake: bool) {
        let pawn = self.pawn(player);
        self.app
            .world_mut()
            .entity_mut(pawn)
            .insert(ActionState(PlayerInput {
                brake,
                ..PlayerInput::default()
            }));
    }

    fn hud(&self) -> ModeHud {
        self.app
            .world()
            .get::<ModeHud>(self.status)
            .cloned()
            .unwrap_or_default()
    }

    fn zone_centers(&mut self) -> Vec<(Vec2, Option<u8>, ZoneRole)> {
        let world = self.app.world_mut();
        let mut zones: Vec<_> = world
            .query::<(&Zone, &ZoneRole)>()
            .iter(world)
            .map(|(zone, role)| {
                let ZoneShape::Circle { center, .. } = zone.shape else {
                    panic!("not a circle");
                };
                let team = match zone.owner {
                    shared::ZoneOwner::Team(team) => Some(team.0),
                    _ => None,
                };
                (center, team, *role)
            })
            .collect();
        zones.sort_by_key(|(_, _, role)| role.index);
        zones
    }
}

/// The shipped room files are what the modes must play like.
#[test]
fn every_official_mode_sets_up_what_its_room_file_does() {
    let rooms = scene::room::PRESETS;
    let hostable: Vec<&str> = MODES.iter().filter(|m| m.hostable).map(|m| m.id).collect();
    assert_eq!(hostable, rooms.map(|room| room.id));
    for room in rooms {
        let (config, _) = GameConfig::parse(room.text, Path::new("")).unwrap();
        let (setup, _) = load(room.id);
        assert_eq!(builtin_mode(room.id).unwrap().label, room.label);
        let validated = setup.validate(TICK_HZ).unwrap();
        let rules = config.rules(TICK_HZ, true).unwrap();
        assert_eq!(validated.match_rules(), Some(&rules), "{}", room.id);

        assert_eq!(setup.name, config.mode_name(), "{}", room.id);
        assert_eq!(setup.arena.size, config.arena_size(), "{}", room.id);
        assert_eq!(setup.arena.walls, config.walls(), "{}", room.id);
        assert_eq!(setup.arena.physics, config.physics, "{}", room.id);
        assert_eq!(
            setup.arena.turn_interval_secs, config.round.turn_interval_secs,
            "{}",
            room.id
        );
        assert_eq!(setup.bots.roster, config.bots.roster, "{}", room.id);

        let zones: Vec<_> = setup
            .zones
            .iter()
            .map(|z| (z.zone, z.behavior, z.style))
            .collect();
        let expected: Vec<_> = config
            .zones()
            .iter()
            .map(|z| (z.zone, z.behavior, z.style))
            .collect();
        assert_eq!(zones, expected, "{}", room.id);

        let matched = setup.match_config.unwrap();
        assert_eq!(matched.teams, config.teams(), "{}", room.id);
        assert_eq!(matched.spawns, config.spawn_layout(), "{}", room.id);
        let scoring = config.mode_rules();
        assert_eq!(
            matched.awards_points,
            scoring.awards_points(),
            "{}",
            room.id
        );
        assert_eq!(matched.round_win_points, scoring.scoring.round_win);
        assert_eq!(matched.score_target, config.scoring.target);
    }
    let (tutorial, _) = load("tutorial");
    assert!(tutorial.match_config.is_none());
    assert!(tutorial.validate(TICK_HZ).is_ok());
}

/// Fortress with bases that fall in one tick, two riders in opposing teams.
fn fortress() -> (Run, [(Entity, Vec2); 2]) {
    let (mut setup, mode) = load("fortress");
    for zone in &mut setup.zones {
        if let shared::ZoneBehavior::Conquest { attack_rate, .. } = &mut zone.behavior {
            *attack_rate = TICK_HZ as f32 * 2.0;
        }
        if let shared::ZoneBehavior::Conquest { max_rate, .. } = &mut zone.behavior {
            *max_rate = None;
        }
    }
    let (mut run, players) = Run::new(&setup, mode, 1, 1);
    run.playing();
    let zones = run.zone_centers();
    assert!(zones.iter().all(|(_, _, role)| role.base));
    // Each rider with the base of the other team.
    let targets = [players[0], players[1]].map(|player| {
        let team = run.app.world().get::<Standing>(player).unwrap().team;
        let (center, ..) = zones
            .iter()
            .find(|(_, owner, _)| *owner != team.map(|t| t.0))
            .unwrap();
        (player, *center)
    });
    (run, targets)
}

#[test]
fn conquering_the_enemy_base_wins_the_round_for_the_conqueror() {
    let (mut run, [(human, base), _]) = fortress();
    let team = run
        .app
        .world()
        .get::<Standing>(human)
        .unwrap()
        .team
        .unwrap();
    let name = run.matched().teams().0[usize::from(team.0)].name.clone();
    run.teleport(human, base);
    run.tick();
    let shown = run.app.world().get::<Announcement>(run.status).unwrap();
    assert_eq!(shown.text, "Fortress conquered!");
    assert_eq!(run.matched().winner(), Some(name.as_str()));
}

#[test]
fn both_bases_falling_on_one_tick_is_a_draw() {
    let (mut run, targets) = fortress();
    for (player, base) in targets {
        run.teleport(player, base);
    }
    run.tick();
    assert_ne!(run.matched().phase(), MatchPhase::Playing);
    assert_eq!(run.matched().winner(), None);
}

#[test]
fn leaving_the_sumo_ring_retires_the_rider() {
    let (mut setup, mode) = load("sumo");
    // A still ring well inside the arena, so there is an outside to ride to.
    let zone = &mut setup.zones[0];
    zone.zone.shape = ZoneShape::Circle {
        center: Vec2::ZERO,
        radius: 200.0,
    };
    zone.behavior = shared::ZoneBehavior::Trigger;
    let (mut run, players) = Run::new(&setup, mode, 1, 1);
    run.playing();
    assert!(run.zone_centers()[0].2.lethal_edge);
    run.teleport(players[0], Vec2::ZERO);
    run.teleport(players[1], Vec2::new(0.0, 50.0));
    run.tick();
    assert!(run.alive(players[0]));
    run.teleport(players[0], Vec2::new(300.0, 0.0));
    run.tick();
    assert!(!run.alive(players[0]));
    assert_eq!(run.matched().winner(), Some("r1"));
}

#[test]
fn a_free_for_all_point_goes_to_a_killer_only() {
    let (setup, mode) = load("ffa");
    let (mut run, players) = Run::new(&setup, mode, 1, 1);
    run.playing();
    let [victim, killer] = [run.pawn(players[0]), run.pawn(players[1])];
    let points = |run: &Run, player| {
        run.app
            .world()
            .get::<Standing>(player)
            .unwrap()
            .score
            .points
    };
    for (cause, earned) in [
        (DeathCause::Wall, 0),
        (DeathCause::OwnTrail, 0),
        (DeathCause::Trail(killer), 1),
    ] {
        let death = DeathRecord {
            tick: None,
            victim,
            cause,
        };
        run.app.world_mut().resource_mut::<DeathLog>().0.push(death);
        run.tick();
        assert_eq!(points(&run, players[1]), earned, "{cause:?}");
        assert_eq!(points(&run, players[0]), 0, "{cause:?}");
    }
}

#[test]
fn the_tutorial_pauses_on_its_card_rides_on_brake_and_passes_step_one() {
    let (setup, mode) = load("tutorial");
    let (mut run, players) = Run::new(&setup, mode, 1, 0);
    let player = players[0];
    let paused = |run: &Run| {
        run.app
            .world()
            .get::<shared::WorldStatus>(run.status)
            .unwrap()
            .paused
    };
    for _ in 0..TICK_HZ as usize {
        run.tick();
    }
    assert!(paused(&run));
    let card = run.hud();
    assert_eq!(card.step.map(|(step, _)| step), Some(1));
    assert!(card.input_ready && card.message.is_some());

    run.brake(player, true);
    run.tick();
    run.brake(player, false);
    run.tick();
    assert!(!paused(&run));

    // Through both squares of the step.
    let mut passed = false;
    for _ in 0..2 {
        let area = run.hud().goal_area.unwrap();
        run.teleport(player, (Vec2::from(area.min) + Vec2::from(area.max)) * 0.5);
        run.tick();
        run.tick();
        passed = run.hud().banner.is_some();
    }
    assert!(passed);
    assert_eq!(
        run.hud().banner.unwrap().kind,
        shared::BannerKind::Pass,
        "{:?}",
        run.hud()
    );
}

#[test]
fn overrides_keep_what_the_mode_set_up() {
    let (mut setup, _) = load("sumo");
    let own = setup.clone();
    setup.apply_overrides(&ModeOverrides {
        match_overrides: Some(MatchOverrides {
            rounds: Some(10),
            ..MatchOverrides::default()
        }),
        ..ModeOverrides::default()
    });
    assert_eq!(setup.match_config.as_ref().unwrap().rounds, 10);
    assert_eq!(setup.arena, own.arena);
    assert_eq!(setup.zones, own.zones);
}

/// The commands of one tick of `mode`, outside any world.
fn tick_alone(mode: &mut ScriptMode, view: &ModeView) -> Vec<ModeCommand> {
    let mut rng = || 0;
    let mut api = ModeApi::new(view, 1, &mut rng);
    mode.on_tick(&mut api);
    api.finish_tick().0
}

fn source(source: &str) -> (ModeSetup, ScriptMode) {
    ScriptMode::load("test", source).unwrap()
}

fn error_of(commands: &[ModeCommand]) -> Option<&str> {
    commands.iter().find_map(|command| match command {
        ModeCommand::SetHud(hud) => hud.error.as_deref(),
        _ => None,
    })
}

#[test]
fn the_limits_hold_at_init_and_on_a_tick() {
    let runaway = "pcall(function() while true do end end)";
    let greedy = "local s = string.rep('x', 8 * 1024 * 1024)";
    for bad in [runaway, greedy] {
        assert!(ScriptMode::load("bad", bad).is_err(), "{bad}");
        let (_, mut mode) = source(&format!("function on_tick() {bad} end"));
        tick_alone(&mut mode, &ModeView::default());
        assert!(mode.last_error().is_some(), "{bad}");
    }
    let bytecode = "\u{6}\u{3}\u{7f}\u{7f}\u{7f}\u{7f}";
    assert!(ScriptMode::load("poc", bytecode).is_err());
}

#[test]
fn a_call_in_the_wrong_phase_says_so() {
    for call in ["hud.clear()", "session.hz()", "riders.all()", "rng.float()"] {
        let error = ScriptMode::load("test", call).map(|_| ()).unwrap_err();
        assert!(error.contains("only available during a tick"), "{error}");
    }
    let (_, mut mode) = source("function on_tick() match.configure({}) end");
    tick_alone(&mut mode, &ModeView::default());
    let error = mode.last_error().unwrap();
    assert!(error.contains("can only be called during init"), "{error}");
}

#[test]
fn a_failed_tick_is_dropped_scrubbed_online_and_retried_on_later_rounds() {
    let broken = r#"function on_tick() hud.announce("half") error("secret path") end"#;
    let local = ModeView {
        is_local: true,
        ..ModeView::default()
    };

    let (_, mut mode) = source(broken);
    let commands = tick_alone(&mut mode, &local);
    assert!(error_of(&commands).unwrap().contains("secret path"));
    // A mode without a match stops the world, and keeps only the report.
    assert!(matches!(
        commands[..],
        [ModeCommand::SetPaused(true), ModeCommand::SetHud(_)]
    ));

    let (_, mut mode) = source(broken);
    let online = ModeView::default();
    let mut rebuilt = 0;
    for _ in 0..10 {
        mode.on_round_start();
        rebuilt += usize::from(mode.last_error().is_none());
        let commands = tick_alone(&mut mode, &online);
        assert_eq!(error_of(&commands), Some("Mode script error"));
    }
    // The first round, then three recoveries.
    assert_eq!(rebuilt, 4);
}

#[test]
fn a_mode_file_stays_inside_its_folder() {
    let dir = std::env::temp_dir().join(format!("citronad-modes-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/mine.luau"), "session.name('mine')").unwrap();
    let inside = load_mode("sub/mine.luau", Some(&dir)).map(|(setup, _)| setup.name);
    let outside = [
        "../mine.luau",
        "sub/../../mine.luau",
        "/etc/mine.luau",
        "C:/mine.luau",
        r"\\host\share\mine.luau",
        "//host/share/mine.luau",
        "sub/mine.txt",
    ]
    .map(|spec| (spec, load_mode(spec, Some(&dir.join("sub"))).is_err()));
    std::fs::remove_dir_all(&dir).unwrap();

    assert_eq!(inside.as_deref(), Ok("mine"));
    for (spec, refused) in outside {
        assert!(refused, "{spec}");
    }
    assert!(load_mode("sub/mine.luau", None).is_err());
    assert!(load_mode("sub/mine.luau", Some(Path::new(""))).is_err());
    assert!(load_mode("sumo", None).is_ok());
    assert!(ScriptMode::load("t", r#"bots.set_roster("../../secrets")"#).is_err());
}
