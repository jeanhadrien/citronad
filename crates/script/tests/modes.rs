//! Luau modes played by the real `game::mode` runner.
// Helpers outside `#[test]` fail fast too.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use bevy_math::{DVec2, Vec2};
use game::api::{
    DeathView, HumanInputView, MatchOverrides, ModeApi, ModeCommand, ModeOverrides, ModeSetup,
    ModeView, RiderHandle, RiderView, RoundOverrides, ZoneRole,
};
use game::mode::{ModeController, add_mode_systems, begin_mode};
use game::{Draws, GameSet, JoinOrder, MatchState};
use script::{MODES, ScriptMode, builtin_mode, load_mode};
use shared::{
    ActionState, Announcement, DeathCause, DeathLog, DeathRecord, Life, MatchPhase, ModeHud, Pawn,
    Player, PlayerInput, Pose, Profile, SimulationRole, Standing, TICK_HZ, Turn, Zone, ZoneShape,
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

    fn on_reset(&mut self) {
        self.0.lock().unwrap().on_reset();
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

#[test]
fn every_shipped_mode_sets_up_a_session_can_run() {
    for preset in MODES {
        let (setup, _) = load(preset.id);
        let validated = setup.validate(TICK_HZ).unwrap();
        // Only what a room can play over is listed for one.
        assert_eq!(
            validated.match_rules().is_some(),
            preset.hostable,
            "{}",
            preset.id
        );
    }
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
    std::fs::write(dir.join("huge.luau"), "-".repeat((1 << 20) + 1)).unwrap();
    let huge = load_mode("huge.luau", Some(&dir)).map(|_| ());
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
    assert!(huge.unwrap_err().contains("larger than"));
    for (spec, refused) in outside {
        assert!(refused, "{spec}");
    }
    assert!(load_mode("sub/mine.luau", None).is_err());
    assert!(load_mode("sub/mine.luau", Some(Path::new(""))).is_err());
    assert!(load_mode("sumo", None).is_ok());
    assert!(ScriptMode::load("t", r#"bots.set_roster("../../secrets")"#).is_err());
}

const GUIDE: RiderHandle = RiderHandle(1);

/// A script ticked outside any world, at 10 Hz, with a human and a guide.
struct Alone {
    mode: ScriptMode,
    view: ModeView,
    seed: u64,
}

impl Alone {
    fn new(script: &str) -> Self {
        let rider = |handle, name: &str, is_human| RiderView {
            handle,
            name: name.to_owned(),
            is_human,
            alive: true,
            ..RiderView::default()
        };
        Self {
            mode: source(script).1,
            view: ModeView {
                hz: 10.0,
                riders: vec![
                    rider(RiderHandle::PLAYER, "you", true),
                    rider(GUIDE, "guide", false),
                ],
                ..ModeView::default()
            },
            seed: 1,
        }
    }

    fn tick(&mut self) -> Vec<ModeCommand> {
        let seed = &mut self.seed;
        let mut rng = || {
            *seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            *seed
        };
        let mut api = ModeApi::new(&self.view, 2, &mut rng);
        self.mode.on_tick(&mut api);
        let commands = api.finish_tick().0;
        assert_eq!(self.mode.last_error(), None);
        commands
    }

    /// The announcements of one tick.
    fn says(&mut self) -> Vec<String> {
        self.tick()
            .into_iter()
            .filter_map(|command| match command {
                ModeCommand::Announce { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    fn input(&mut self, turn: Turn, brake_pressed: bool) {
        let input = HumanInputView {
            turn,
            brake: brake_pressed,
            brake_pressed,
        };
        self.view.inputs.insert(RiderHandle::PLAYER, input);
    }
}

fn death(victim: RiderHandle, killer: Option<RiderHandle>) -> DeathView {
    DeathView {
        victim,
        victim_name: "v".into(),
        killer,
        killer_name: killer.map(|_| "k".into()),
        is_wall: killer.is_none(),
        is_self: false,
    }
}

#[test]
fn hooks_run_and_handles_compare() {
    for script in [
        // Globals.
        r#"
        function on_start() hud.announce("start") end
        function on_tick() hud.announce("tick") end
        function on_death(death)
            assert(death.victim == riders.by_name("guide"))
            assert(death.victim ~= riders.player())
            assert(death.killer == riders.player() and not death.is_wall)
            local seen = { [death.killer] = true }
            assert(seen[riders.player()], "handles are table keys")
            hud.announce("died")
        end
        "#,
        // A returned table.
        r#"
        return {
            on_start = function() hud.announce("start") end,
            on_tick = function() hud.announce("tick") end,
            on_death = function(death) hud.announce("died") end,
        }
        "#,
    ] {
        let mut run = Alone::new(script);
        assert_eq!(run.says(), ["start", "tick"]);
        run.view.deaths = vec![death(GUIDE, Some(RiderHandle::PLAYER))];
        assert_eq!(run.says(), ["died", "tick"]);
    }
}

#[test]
fn tasks_wait_in_ticks_seconds_and_on_input() {
    let mut run = Alone::new(
        r#"
        local ready = false
        function run()
            hud.announce("a")
            task.wait_ticks(2)
            hud.announce("b")
            task.wait_secs(0.3)
            hud.announce("c")
            assert(task.wait_until(function() return ready end, 0.2) == false)
            hud.announce("timed out")
            task.spawn(function() task.wait_tick(); ready = true end)
            assert(task.wait_until(function() return ready end))
            hud.announce("ready")
            task.wait_confirm(0.2)
            hud.announce("confirmed")
            hud.announce(task.wait_turn())
        end
        "#,
    );
    let mut log = Vec::new();
    for tick in 1..=30 {
        // Held from before each wait: only a press after the minimum counts.
        let turn = match tick {
            18 => Turn::Left,
            24 => Turn::RightFor(3),
            _ => Turn::None,
        };
        run.input(turn, tick == 12 || tick == 16);
        log.extend(run.says().into_iter().map(|text| (tick, text)));
    }
    let at = |tick, text: &str| (tick, text.to_owned());
    assert_eq!(
        log,
        [
            at(1, "a"),
            at(3, "b"),
            at(6, "c"),
            at(8, "timed out"),
            // The spawned task starts on tick 8 and sets the flag on tick 9;
            // the waiter, resumed first, sees it on tick 10.
            at(10, "ready"),
            at(12, "confirmed"),
            at(18, "left"),
        ]
    );
}

#[test]
fn hooks_and_tasks_run_together_and_tasks_cancel() {
    let mut run = Alone::new(
        r#"
        function attempt()
            while true do
                hud.announce("riding")
                task.wait_tick()
            end
        end
        function on_start() task.spawn(attempt) end
        function on_death()
            task.cancel_all()
            task.spawn(function() hud.announce("retry") end)
        end
        "#,
    );
    assert_eq!(run.says(), ["riding"]);
    assert_eq!(run.says(), ["riding"]);
    run.view.deaths = vec![death(RiderHandle::PLAYER, None)];
    assert_eq!(run.says(), ["retry"]);
    run.view.deaths.clear();
    assert!(run.says().is_empty());
}

#[test]
fn a_failing_script_says_why() {
    let cases = [
        ("function on_tick() error('boom') end", "boom"),
        ("function run() task.wait_tick() error('late') end", "late"),
        (
            "function run() arena.set_physics({ base_sped = 1 }) end",
            "base_sped",
        ),
        ("function run() audio.cue('boing') end", "boing"),
        ("function run() hud.set({ mesage = 'x' }) end", "mesage"),
        (
            "function on_tick() task.wait_tick() end",
            "only works inside",
        ),
        (
            "function on_tick() local t = {} for i = 1, 100 do t[i] = {label = 'a', value = 1} \
             end hud.set({ counters = t }) end",
            "more than",
        ),
    ];
    for (script, expected) in cases {
        let (_, mut mode) = source(script);
        for _ in 0..3 {
            tick_alone(&mut mode, &ModeView::default());
        }
        let error = mode.last_error().unwrap_or_default();
        assert!(error.contains(expected), "{script}: {error}");
    }
    for refused in ["on_tick = 4", "require('x')", "function ("] {
        assert!(ScriptMode::load("broken", refused).is_err(), "{refused}");
    }
}

#[test]
fn the_same_draws_give_the_same_commands() {
    let script = r#"
        function on_tick()
            local n = rng.int(-3, 3)
            assert(n >= -3 and n <= 3 and rng.int(5, 5) == 5)
            local f = rng.float()
            assert(f >= 0 and f < 1)
            hud.announce(`{n} {f} {rng.bool()}`)
        end
    "#;
    let play = |seed| {
        let mut run = Alone::new(script);
        run.seed = seed;
        (0..20).flat_map(|_| run.tick()).collect::<Vec<_>>()
    };
    assert_eq!(play(7), play(7));
    assert_ne!(play(7), play(8));
}

#[test]
fn geom_mitres_a_corridor() {
    Alone::new(
        r#"
        local function same(side, expected)
            assert(#side == #expected)
            for i, p in side do
                assert(p[1] == expected[i][1] and p[2] == expected[i][2], `{i}: {p[1]} {p[2]}`)
            end
        end
        function on_tick()
            -- East, then a left turn north, then a right turn east.
            local points = { { 0, 0 }, { 100, 0 }, { 100, 100 }, { 200, 100 } }
            local even = geom.corridor(points, 10)
            same(even.left, { { 0, 5 }, { 95, 5 }, { 95, 105 }, { 200, 105 } })
            same(even.right, { { 0, -5 }, { 105, -5 }, { 105, 95 }, { 200, 95 } })
            local narrowing = geom.corridor(points, { 30, 16, 10 })
            same(narrowing.left, { { 0, 15 }, { 92, 15 }, { 92, 105 }, { 200, 105 } })
            same(narrowing.right, { { 0, -15 }, { 108, -15 }, { 108, 95 }, { 200, 95 } })

            assert(not pcall(geom.corridor, { { 0, 0 }, { 1, 1 } }, 10))
            assert(not pcall(geom.corridor, { { 0, 0 }, { 1, 0 }, { 2, 0 } }, 10))
            assert(not pcall(geom.corridor, points, { 10 }))
            assert(geom.in_rect(1, 1, { 2, 2, 0, 0 }) and not geom.in_rect(3, 1, geom.rect(1, 1, 2, 2)))
        end
        "#,
    )
    .tick();
}

#[test]
fn what_escapes_the_limits_is_gone_and_values_show_no_address() {
    Alone::new(
        r#"
        function on_tick()
            assert(loadstring == nil and buffer == nil)
            assert(tostring({}) == "<table>")
            assert(tostring(print) == "<function>")
            assert(tostring(coroutine.create(print)) == "<thread>")
            assert(tostring(riders.player()) == "RiderHandle(0)")
            assert(tostring(1.5) == "1.5" and tostring(nil) == "nil")
            assert(tostring(setmetatable({}, { __tostring = function() return "own" end })) == "own")
        end
        "#,
    )
    .tick();
}

#[test]
fn huge_texts_reach_the_host_clipped() {
    let mut run = Alone::new(
        r#"
        function on_tick()
            local huge = string.rep("x", 100000)
            for _ = 1, 100 do hud.announce(huge) end
        end
        "#,
    );
    let said = run.says();
    assert_eq!(said.len(), 100);
    assert!(said.iter().all(|text| text.len() == shared::MAX_HUD_TEXT));
}

#[test]
fn a_script_places_each_human_by_its_handle() {
    let (setup, mode) = source(
        r#"
        function on_tick()
            if session.tick() == 1 then
                for _, human in riders.humans() do
                    arena.spawn({ name = human:name(), rider = human })
                end
            end
        end
        "#,
    );
    let (mut run, humans) = Run::new(&setup, mode, 2, 0);
    run.tick();
    run.tick();
    assert!(humans.iter().all(|&human| run.alive(human)));
}

#[test]
fn players_leaving_an_online_mode_hand_a_fresh_one_to_the_next() {
    for (script, fails) in [
        ("function on_tick() session.finish() end", false),
        ("function on_tick() error('boom') end", true),
    ] {
        let (setup, mode) = source(script);
        let (mut run, humans) = Run::new(&setup, mode, 1, 0);
        let controller = Box::new(run.mode.clone());
        let setup = setup.validate(TICK_HZ).unwrap();
        begin_mode(run.app.world_mut(), setup, controller, TICK_HZ, false, None);
        let mut human = humans[0];
        let mut fresh = 0;
        for order in 1..=8 {
            run.app.world_mut().run_schedule(FixedUpdate);
            assert_eq!(run.mode.error().is_some(), fails);
            run.app.world_mut().despawn(human);
            run.app.world_mut().run_schedule(FixedUpdate);
            fresh += usize::from(run.mode.error().is_none());
            human = run
                .app
                .world_mut()
                .spawn((Player, game::Human, Standing::default(), JoinOrder(order)))
                .id();
        }
        // A script that keeps failing is rebuilt three times, no more.
        assert_eq!(fresh, if fails { 3 } else { 8 }, "{script}");
    }
}

#[test]
fn bulk_work_is_paid_from_the_tick_budget() {
    let setup = "
        local many = table.create(5000, 1)
        local huge = table.create(50000, '')
        local walls = table.create(64, { 0, 0, 1, 1 })
    ";
    // Each call alone fits; few of them do not, far from the loop limit.
    for (work, times) in [
        ("table.sort(many)", 3),
        ("table.move(huge, 1, #huge, 1)", 3),
        ("table.concat(huge)", 3),
        ("pcall(arena.set_walls, walls)", 500),
    ] {
        for (runs, spent) in [(1, false), (times, true)] {
            let (_, mut mode) = source(&format!(
                "{setup} function on_tick() for _ = 1, {runs} do {work} end end"
            ));
            tick_alone(&mut mode, &ModeView::default());
            let error = mode.last_error().unwrap_or_default();
            assert_eq!(
                error.contains("budget spent"),
                spent,
                "{work} x{runs}: {error}"
            );
            assert_eq!(!error.is_empty(), spent, "{work} x{runs}: {error}");
        }
    }
}

#[test]
fn an_overridden_intermission_sets_the_countdown_unless_one_is_given() {
    let countdown = |mut setup: ModeSetup, own: Option<f64>| {
        setup.apply_overrides(&ModeOverrides {
            match_overrides: Some(MatchOverrides {
                intermission_secs: Some(20.0),
                ..MatchOverrides::default()
            }),
            round_overrides: Some(RoundOverrides {
                countdown_secs: own,
                ..RoundOverrides::default()
            }),
            ..ModeOverrides::default()
        });
        let validated = setup.validate(TICK_HZ).unwrap();
        f64::from(validated.match_rules().unwrap().intermission) / TICK_HZ
    };
    let (explicit, _) = source("match.configure({ rounds = 1, countdown_secs = 3 })");
    for setup in [load("fortress").0, explicit] {
        assert_eq!(countdown(setup.clone(), None), 20.0);
        assert_eq!(countdown(setup, Some(5.0)), 5.0);
    }
}
