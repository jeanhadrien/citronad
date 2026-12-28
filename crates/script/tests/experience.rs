//! Scripts driven tick by tick through the Engine API.
// Helpers outside `#[test]` fail fast too.
#![allow(clippy::unwrap_used)]

use bevy_math::{Vec2, vec2};
use game::api::{
    BannerKind, DeathView, EngineApi, EngineCommand, EngineView, ModeCue, RiderHandle, RiderView,
    SpawnKind,
};
use game::experience::ExperienceDirector;
use script::ScriptExperience;
use shared::Turn;

const HZ: f64 = 10.0;
const GUIDE: RiderHandle = RiderHandle(1);

struct Run {
    script: ScriptExperience,
    view: EngineView,
    seed: u64,
    next_handle: u32,
}

impl Run {
    fn new(source: &str) -> Self {
        let rider = |handle, name: &str, is_human| RiderView {
            handle,
            name: name.to_owned(),
            is_human,
            alive: true,
            position: vec2(1.0, 2.0),
            ..RiderView::default()
        };
        Self {
            script: ScriptExperience::from_source("test", source).unwrap(),
            view: EngineView {
                hz: HZ,
                riders: vec![
                    rider(RiderHandle::PLAYER, "you", true),
                    rider(GUIDE, "guide", false),
                ],
                ..EngineView::default()
            },
            seed: 1,
            next_handle: 2,
        }
    }

    fn tick(&mut self) -> Vec<EngineCommand> {
        let seed = &mut self.seed;
        let mut rng = || {
            *seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            *seed
        };
        let mut api = EngineApi::new(&self.view, self.next_handle, &mut rng);
        self.script.on_tick(&mut api);
        let (commands, next_handle) = api.finish();
        self.next_handle = next_handle;
        assert_eq!(self.script.last_error(), None);
        commands
    }

    /// The announcements of one tick.
    fn says(&mut self) -> Vec<String> {
        said(self.tick())
    }
}

fn said(commands: Vec<EngineCommand>) -> Vec<String> {
    commands
        .into_iter()
        .filter_map(|command| match command {
            EngineCommand::Announce { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn hooks_run_and_handles_compare() {
    for source in [
        // Globals.
        r#"
        function on_start() hud.announce("start") end
        function on_tick() hud.announce("tick") end
        function on_death(death)
            assert(death.victim == riders.by_name("guide"))
            assert(death.victim ~= riders.player())
            assert(death.killer == riders.player() and not death.is_wall)
            assert(events.deaths()[1].victim == death.victim)
            hud.announce(death.victim_name .. " by " .. death.killer_name)
        end
        "#,
        // A returned table.
        r#"
        local guide
        return {
            on_start = function() guide = riders.by_name("guide"); hud.announce("start") end,
            on_tick = function() hud.announce("tick") end,
            on_death = function(death)
                assert(death.victim == guide)
                hud.announce(death.victim_name .. " by " .. death.killer_name)
            end,
        }
        "#,
    ] {
        let mut run = Run::new(source);
        assert_eq!(run.says(), ["start", "tick"]);
        run.view.deaths = vec![DeathView {
            victim: GUIDE,
            victim_name: "guide".into(),
            killer: Some(RiderHandle::PLAYER),
            killer_name: Some("you".into()),
            is_wall: false,
            is_self: false,
        }];
        assert_eq!(run.says(), ["guide by you", "tick"]);
    }
}

#[test]
fn tasks_wait_in_ticks_seconds_and_on_input() {
    let mut run = Run::new(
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
        run.view.human_input.brake_pressed = tick == 12 || tick == 16;
        run.view.human_input.turn = match tick {
            18 => Turn::Left,
            24 => Turn::RightFor(3),
            _ => Turn::None,
        };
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
    let mut run = Run::new(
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
    run.view.deaths = vec![DeathView {
        victim: RiderHandle::PLAYER,
        victim_name: "you".into(),
        killer: None,
        killer_name: None,
        is_wall: true,
        is_self: false,
    }];
    assert_eq!(run.says(), ["retry"]);
    run.view.deaths.clear();
    assert!(run.says().is_empty());
}

#[test]
fn the_api_reads_the_view_and_queues_commands() {
    let mut run = Run::new(
        r#"
        function on_tick()
            local me = riders.player()
            local x, y = me:pos()
            assert(x == 1 and y == 2 and me:alive() and me:name() == "you")
            assert(#riders.all() == 2 and #arena.riders_in_rect(0, 0, 5, 5) == 2)
            local seen = { [me] = true }
            assert(seen[riders.player()], "handles are table keys")

            local bot = arena.spawn({ name = "b", build = "ace", at = { 3, 4 }, heading = "-y" })
            assert(bot:pos() == nil and not bot:alive(), "not placed yet")
            arena.spawn({ name = "s", script = { "0.5 left", "2 right" } })
            arena.set_physics({ base_speed = 12, own_grind_min_from_head = 3 })
            assert(arena.physics().base_speed == 99)
            arena.set_walls({ { 0, 1, 2, 3 } })
            hud.set({
                step = { 1, 2 }, goal_area = { 5, 6, 1, 2 }, show_keys = true,
                banner = { text = "ok", kind = "pass" },
                counters = { { label = "n", value = 3 } },
            })
            audio.cue("go")
            mode.end_round(me, "won")
        end
        "#,
    );
    run.view.physics.base_speed = 99.0;
    let commands = run.tick();
    let [
        EngineCommand::SpawnRider { spec: bot, .. },
        EngineCommand::SpawnRider { spec: scripted, .. },
        EngineCommand::SetPhysics(physics),
        EngineCommand::SetWalls(walls),
        EngineCommand::SetHud(hud),
        EngineCommand::PlayCue(ModeCue::Go),
        EngineCommand::EndRound { winner, .. },
    ] = &commands[..]
    else {
        panic!("{commands:#?}");
    };
    assert!(matches!(bot.kind, SpawnKind::Bot { .. }));
    assert_eq!(bot.at.map(|(position, _)| position), Some(vec2(3.0, 4.0)));
    let SpawnKind::Scripted { script } = &scripted.kind else {
        panic!("{scripted:?}");
    };
    // Seconds of this session, not of `TICK_HZ`.
    assert_eq!(script.keys().copied().collect::<Vec<_>>(), [5, 20]);
    assert_eq!(physics.base_speed, 12.0);
    assert_eq!(physics.base_rubber, shared::SimParams::DEFAULT.base_rubber);
    assert_eq!(walls, &[[0.0, 1.0, 2.0, 3.0]]);
    assert_eq!(hud.step, Some((1, 2)));
    assert_eq!(hud.goal_area.unwrap().to_rect().min, Vec2::new(1.0, 2.0));
    assert_eq!(hud.counters[0].value, "3");
    assert_eq!(*winner, Some(RiderHandle::PLAYER));
}

/// The HUD error of a script that fails within `ticks`.
fn failure(source: &str, ticks: usize) -> String {
    let mut script = ScriptExperience::from_source("test", source).unwrap();
    let view = EngineView {
        hz: HZ,
        ..EngineView::default()
    };
    let mut rng = || 0;
    for _ in 0..ticks {
        let mut api = EngineApi::new(&view, 1, &mut rng);
        script.on_tick(&mut api);
        let (commands, _) = api.finish();
        let Some(error) = script.last_error().map(str::to_owned) else {
            continue;
        };
        let [EngineCommand::SetPaused(true), EngineCommand::SetHud(hud)] = &commands[..] else {
            panic!("{commands:#?}");
        };
        assert_eq!(hud.error.as_ref(), Some(&error));
        assert_eq!(hud.banner.as_ref().unwrap().kind, BannerKind::Error);
        // Stopped for good.
        let mut api = EngineApi::new(&view, 1, &mut rng);
        script.on_tick(&mut api);
        assert!(api.finish().0.is_empty());
        return error;
    }
    panic!("no error from {source}");
}

#[test]
fn a_failing_script_stops_and_says_why() {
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
        ("on_tick = 4", "must be a function"),
        ("require('x')", "test"),
    ];
    for (source, expected) in cases {
        let error = failure(source, 3);
        assert!(error.contains(expected), "{source}: {error}");
    }
}

#[test]
fn runaway_scripts_are_stopped() {
    for source in [
        "while true do end",
        "function on_tick() while true do end end",
        "function run() while true do end end",
        "function on_tick() while true do hud.announce('x') end end",
        // Swallowing the error does not buy more time.
        "function on_tick() pcall(function() while true do end end) end",
    ] {
        let error = failure(source, 2);
        assert!(error.contains("budget"), "{source}: {error}");
    }
    let hoard = "local t = {} function on_tick() \
                 for i = 1, 64 do table.insert(t, string.rep('x', 2^20) .. i) end end";
    let error = failure(hoard, 2);
    assert!(error.contains("memory"), "{error}");
}

#[test]
fn a_script_that_does_not_compile_is_refused() {
    let error = ScriptExperience::from_source("broken", "function (")
        .err()
        .unwrap();
    assert!(error.contains("broken"), "{error}");
}

#[test]
fn the_same_draws_give_the_same_commands() {
    let source = r#"
        function on_tick()
            local n = rng.int(-3, 3)
            assert(n >= -3 and n <= 3 and rng.int(5, 5) == 5)
            local f = rng.float()
            assert(f >= 0 and f < 1)
            hud.announce(`{n} {f} {rng.bool()}`)
        end
    "#;
    let play = |seed| {
        let mut run = Run::new(source);
        run.seed = seed;
        (0..20).flat_map(|_| run.tick()).collect::<Vec<_>>()
    };
    assert_eq!(play(7), play(7));
    assert_ne!(play(7), play(8));
}

#[test]
fn geom_mitres_a_corridor() {
    Run::new(
        r#"
        local function same(side, expected)
            assert(#side == #expected)
            for i, p in side do
                assert(p[1] == expected[i][1] and p[2] == expected[i][2], `{i}: {p[1]} {p[2]}`)
            end
        end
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
        "#,
    )
    .tick();
}

#[test]
fn a_script_plays_in_a_world() {
    use bevy_app::{App, FixedUpdate};
    use bevy_ecs::schedule::IntoScheduleConfigs;
    use game::GameSet;
    use game::experience::{add_experience_systems, begin_experience};
    use shared::{
        ArenaSize, DeathLog, NetParams, Player, SimParams, Standing, TICK_HZ, TurnInterval,
    };

    let mut app = App::new();
    app.insert_resource(shared::SimulationRole::Server);
    app.insert_resource(DeathLog::default());
    add_experience_systems(&mut app);
    app.add_systems(
        FixedUpdate,
        shared::simulate_riders.in_set(GameSet::Simulate),
    );
    let mut commands = app.world_mut().commands();
    game::spawn_arena(
        &mut commands,
        ArenaSize::default(),
        SimParams::DEFAULT,
        NetParams::DEFAULT,
        TurnInterval::default(),
    );
    app.world_mut().flush();
    game::rider::spawn_player(
        app.world_mut(),
        (Player, game::Human, game::InitialSpawn, Standing::default()),
        None,
    );
    let script = ScriptExperience::from_source(
        "world",
        r#"
        function run()
            arena.spawn({ name = "player", at = { 0, 0 }, heading = "+x" })
            local guide = arena.spawn({ name = "guide", at = { 0, 100 }, heading = "+x" })
            task.wait_tick()
            assert(riders.player():is_human() and guide:alive())
            local x = guide:pos()
            task.wait_secs(0.5)
            assert(guide:pos() > x, "the guide rides")
            guide:set_rubber(0)
            arena.spawn({ name = "wall", at = { 0, -100 }, heading = "+x" })
            task.wait_tick()
            guide:retire()
            task.wait_tick()
            assert(riders.by_name("guide") == nil)
            hud.set({ message = "done" })
        end
        "#,
    )
    .unwrap();
    begin_experience(app.world_mut(), Box::new(script), TICK_HZ);
    for _ in 0..TICK_HZ as usize {
        app.world_mut().run_schedule(FixedUpdate);
    }
    let hud = game::experience::shown_hud(app.world()).unwrap();
    assert_eq!(hud.error, None);
    assert_eq!(hud.message.as_deref(), Some("done"));
}

#[test]
fn a_script_file_is_never_read_as_bytecode() {
    let bytecode = "\u{6}\u{3}\u{7f}\u{7f}\u{7f}\u{7f}";
    assert!(ScriptExperience::from_source("poc", bytecode).is_err());
}

#[test]
fn what_escapes_the_limits_is_gone_and_values_show_no_address() {
    Run::new(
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
    let mut run = Run::new(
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
fn an_oversized_list_stops_the_script() {
    for source in [
        "function on_tick() local t = {} for i = 1, 1000 do t[i] = {0, 0, 1, 1} end arena.set_walls(t) end",
        "function on_tick() local t = {} for i = 1, 100 do t[i] = {label = 'a', value = 1} end hud.set({counters = t}) end",
    ] {
        let mut script = ScriptExperience::from_source("test", source).unwrap();
        let view = EngineView::default();
        let mut rng = || 0;
        script.on_tick(&mut EngineApi::new(&view, 1, &mut rng));
        assert!(
            script.last_error().unwrap().contains("more than"),
            "{source}"
        );
    }
}
