//! The replay viewer headlessly: a hand-written file opened in the client's
//! world, driven by its commands, then closed with nothing left behind.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use bevy::ecs::resource::IsResource;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use citronad_client_session as tc;
use citronad_replay::{
    ArenaState, Cause, Drive, Event, Frame, Hit, Kind, LaneKind, Net, NetEntry, Physics,
    PlayerInfo, PlayerKey, PlayerState, Replay, RiderState, Summary, View, Writer,
};
use client_core::play::{
    KillNotice, MenuState, PlayMode, Rendered, ReplayGhosts, ReplayView, ShotSeen, StopLocalGame,
};
use client_core::settings::{KeyBindings, RebindState};
use tc::connection::Session;
use tc::viewer::{self, NetDebug, Pov, Viewer, ViewerCommand};

/// Ticks per second of the file and of the app: one update is one tick.
const HZ: f64 = 128.0;
const TICKS: u32 = 600;
/// The tick on which the second rider dies and a shot is fired.
const DEATH: u32 = 300;

#[derive(Resource, Default)]
struct Seen {
    kills: usize,
    shots: usize,
}

fn count(
    mut kills: MessageReader<KillNotice>,
    mut shots: MessageReader<ShotSeen>,
    mut seen: ResMut<Seen>,
) {
    seen.kills += kills.read().count();
    seen.shots += shots.read().count();
}

fn rider(x: f64, y: f64, alive: bool) -> RiderState {
    RiderState {
        x,
        y,
        alive,
        speed: 1.0,
        trail: vec![[0.0, y]],
        ..RiderState::default()
    }
}

/// Two riders riding +X, one unit a tick; the second dies at [`DEATH`].
fn replay() -> Replay {
    let mut writer = Writer::new(HZ);
    let physics = Physics {
        base_speed: 100.0,
        max_speed_mult: 3.0,
        min_speed_mult: 0.5,
        turn_speed_factor: 1.0,
        speed_decay_per_sec: 0.0,
        speed_recover_per_sec: 0.0,
        grind_range: 5.0,
        arena_wall_grind: 0.0,
        grind_accel_per_sec: 0.0,
        own_grind_min_from_head: 0,
        base_rubber: 10.0,
        rubber_cost: 1.0,
        rubber_regen_per_sec: 1.0,
        rubber_regen_floor: 0.0,
        rubber_regen_delay_secs: 0.0,
        rubber_approach_per_sec: 0.0,
        slow_down_distance: 0.0,
        trail_max_length: 10_000.0,
        spawn_clearance: 10.0,
        spawn_forward_secs: 1.0,
        spawn_wall_margin: 10.0,
        brake_decel_per_sec: 0.0,
        brake_drain_per_sec: 0.0,
        brake_refill_per_sec: 0.0,
        on_foot: false,
        raygun: false,
        walk_speed: 10.0,
        reload_duration_secs: 1.0,
        soldier_radius: 1.0,
        rider_radius: 1.0,
        trail_height: 5.0,
        rider_height: 3.0,
        soldier_height: 8.0,
        eye_height: 7.0,
    };
    for tick in 0..TICKS {
        let mut frame = Frame {
            arena: Some(ArenaState {
                width: 1000.0,
                height: 1000.0,
                walls: Vec::new(),
                sim: physics,
                net: Net {
                    late_window_ticks: 1,
                    max_lead_ticks: 1,
                    queue_cap: 1,
                    batch_max: 1,
                    resend_ticks: 1,
                },
                turn_interval: 1,
            }),
            ..Frame::default()
        };
        for (key, y) in [(0, 0.0), (1, 50.0)] {
            let dead = key == 1 && tick >= DEATH;
            let x = f64::from(if dead { DEATH } else { tick });
            frame.players.insert(
                PlayerKey(key),
                PlayerState {
                    info: PlayerInfo {
                        id: format!("human-{key}"),
                        name: format!("rider-{key}"),
                        ..PlayerInfo::default()
                    },
                    rider: Some(rider(x, y, !dead)),
                    ..PlayerState::default()
                },
            );
        }
        let events = if tick == DEATH {
            vec![
                Event::Kill {
                    victim: Some(PlayerKey(1)),
                    killer: None,
                    name: "rider-1".to_owned(),
                    color: 0xAA_BB_CC,
                    cause: Cause::Wall,
                },
                Event::Shot {
                    origin: [0.0; 3],
                    end: [1.0; 3],
                    color: 1,
                    hit: Hit::Nothing,
                },
            ]
        } else {
            Vec::new()
        };
        writer.push(tick, 0, frame, events, Vec::new());
    }
    Replay::open(writer.finish(Summary {
        kind: Kind::Truth,
        tick_hz: HZ,
        ..Summary::default()
    }))
    .expect("a file the writer made")
}

fn client() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.add_plugins(StatesPlugin);
    app.add_plugins(bevy::input::InputPlugin);
    tc::add_network(&mut app);
    app.init_resource::<Session>();
    app.init_resource::<MenuState>();
    app.init_resource::<KeyBindings>();
    app.init_resource::<RebindState>();
    tc::add_input_and_prediction(&mut app);
    tc::local::add_local(&mut app);
    app.init_resource::<Seen>();
    app.add_systems(Update, count);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / HZ,
    )));
    app.world_mut().resource_mut::<MenuState>().open = false;
    app.finish();
    app.cleanup();
    app.update();
    app
}

/// A replay opened and past its opening frame.
fn opened() -> App {
    let mut app = client();
    viewer::open(app.world_mut(), replay(), None).expect("an idle client opens");
    app.update();
    // Entering the screen closes the menu only where the menu follows it.
    app.world_mut().resource_mut::<MenuState>().open = false;
    app
}

fn send(app: &mut App, command: ViewerCommand) {
    app.world_mut().write_message(command);
    app.update();
}

fn viewer(app: &App) -> &Viewer {
    app.world().resource::<Viewer>()
}

fn view(app: &App) -> ReplayView {
    *app.world().resource::<ReplayView>()
}

fn drawn(app: &App) -> Vec2 {
    let rider = view(app).follow.expect("a followed rider");
    app.world().get::<Rendered>(rider).expect("drawn").head
}

fn snapshot(app: &mut App) -> (BTreeSet<String>, usize) {
    use bevy::state::state::PreviousState;
    use client_core::play::OnScreen;
    let lazy = [
        std::any::type_name::<PreviousState<PlayMode>>(),
        std::any::type_name::<PreviousState<OnScreen>>(),
    ];
    let world = app.world_mut();
    let resources = world
        .iter_resources()
        .map(|(_, info, _)| info.name().to_string())
        .filter(|name| !lazy.contains(&name.as_str()))
        .collect();
    let entities = world
        .query_filtered::<Entity, Without<IsResource>>()
        .iter(world)
        .count();
    (resources, entities)
}

#[test]
fn opening_plays_from_the_start_and_closing_leaves_the_world_clean() {
    let mut app = client();
    let before = snapshot(&mut app);
    viewer::open(app.world_mut(), replay(), None).unwrap();
    assert!(
        viewer::open(app.world_mut(), replay(), None).is_err(),
        "one at a time"
    );
    app.update();
    app.world_mut().resource_mut::<MenuState>().open = false;
    assert_eq!(viewer(&app).position(), 0);
    assert!(viewer(&app).playing());
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(viewer(&app).position(), 10);
    assert_eq!(
        *app.world().resource::<State<PlayMode>>().get(),
        PlayMode::Replay
    );
    app.world_mut().trigger(StopLocalGame);
    app.update();
    app.update();
    assert_eq!(snapshot(&mut app), before);
}

#[test]
fn a_game_in_progress_refuses_a_replay() {
    let mut app = client();
    tc::local::start_builtin(app.world_mut(), "practice", HZ).unwrap();
    assert!(viewer::open(app.world_mut(), replay(), None).is_err());
}

#[test]
fn steps_stop_at_both_ends_and_play_restarts_from_the_first_tick() {
    let mut app = opened();
    send(&mut app, ViewerCommand::TogglePlay);
    send(&mut app, ViewerCommand::Seek(0));
    send(&mut app, ViewerCommand::Nudge(-1));
    assert_eq!(viewer(&app).position(), 0);
    send(&mut app, ViewerCommand::Nudge(1));
    assert_eq!(viewer(&app).position(), 1);
    assert_eq!(viewer(&app).tick(), 1);
    send(&mut app, ViewerCommand::Seek(u32::MAX));
    send(&mut app, ViewerCommand::Nudge(1));
    assert_eq!(viewer(&app).position(), TICKS - 1);
    send(&mut app, ViewerCommand::TogglePlay);
    assert_eq!(viewer(&app).position(), 0);
    assert!(viewer(&app).playing());
    // Playing to the end pauses there.
    send(&mut app, ViewerCommand::Seek(TICKS - 3));
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(viewer(&app).position(), TICKS - 1);
    assert!(!viewer(&app).playing());
}

#[test]
fn slow_motion_draws_between_ticks_and_a_seek_snaps() {
    let mut app = opened();
    for _ in 0..3 {
        send(&mut app, ViewerCommand::Speed(-1));
    }
    assert_eq!(viewer(&app).speed(), viewer::SPEEDS[0]);
    let start = drawn(&app).x;
    let at = viewer(&app).position();
    app.update();
    let next = drawn(&app).x;
    assert!(next > start && next - start < 1.0, "{start} to {next}");
    assert_eq!(viewer(&app).position(), at);
    assert!(view(&app).quiet, "no sound outside normal speed");

    send(&mut app, ViewerCommand::Seek(100));
    assert!(view(&app).jumped);
    assert_eq!(drawn(&app).x, 100.0);
}

#[test]
fn one_off_events_fire_once_in_playback_and_never_on_a_jump() {
    let mut app = opened();
    send(&mut app, ViewerCommand::Seek(DEATH));
    send(&mut app, ViewerCommand::Seek(DEATH + 50));
    send(&mut app, ViewerCommand::Seek(DEATH - 1));
    send(&mut app, ViewerCommand::TogglePlay);
    send(&mut app, ViewerCommand::Nudge(1));
    assert_eq!(viewer(&app).position(), DEATH);
    app.update();
    assert_eq!(
        (
            app.world().resource::<Seen>().kills,
            app.world().resource::<Seen>().shots
        ),
        (0, 0)
    );

    send(&mut app, ViewerCommand::Seek(DEATH - 5));
    send(&mut app, ViewerCommand::TogglePlay);
    for _ in 0..40 {
        app.update();
    }
    let seen = app.world().resource::<Seen>();
    assert_eq!((seen.kills, seen.shots), (1, 1));
}

#[test]
fn events_and_riders_are_stepped_through_and_the_menu_pauses() {
    let mut app = opened();
    send(&mut app, ViewerCommand::Event(1));
    assert_eq!(viewer(&app).position(), DEATH);
    // Playing again for a moment: "previous" goes past the event just crossed.
    app.update();
    send(&mut app, ViewerCommand::Event(-1));
    assert!(viewer(&app).position() > DEATH);
    send(&mut app, ViewerCommand::TogglePlay);
    send(&mut app, ViewerCommand::Event(-1));
    assert_eq!(viewer(&app).position(), DEATH);

    let first = view(&app).follow;
    send(&mut app, ViewerCommand::Follow(1));
    assert_ne!(view(&app).follow, first);
    send(&mut app, ViewerCommand::Follow(1));
    assert_eq!(view(&app).follow, first);

    send(&mut app, ViewerCommand::TogglePlay);
    app.world_mut().resource_mut::<MenuState>().open = true;
    app.update();
    assert!(!viewer(&app).playing());
}

fn scenario_track(
    kind: Kind,
    match_id: u64,
    tick_hz: f64,
    own: Option<(&str, &str)>,
    clocks: &[u32],
) -> Replay {
    let mut writer = Writer::new(tick_hz);
    for (index, &clock) in clocks.iter().enumerate() {
        let mut frame = Frame::default();
        for (slot, name, id) in [(0, "A", "human-a"), (1, "B", "human-b")] {
            let is_own = own.is_some_and(|(recorded, _)| recorded == name);
            let id = if let Some((_, own_id)) = own.filter(|_| is_own) {
                own_id
            } else {
                id
            };
            let key = match kind {
                Kind::Truth => PlayerKey(slot),
                Kind::Client => PlayerKey(slot + 10),
            };
            let base = match (kind, own.map(|(name, _)| name)) {
                (Kind::Truth, _) => 0.0,
                (_, Some("A")) => 200.0,
                _ => 400.0,
            };
            frame.players.insert(
                key,
                PlayerState {
                    info: PlayerInfo {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        ..PlayerInfo::default()
                    },
                    rider: Some(RiderState {
                        drive: is_own.then(Drive::default),
                        ..rider(base + index as f64, f64::from(slot), true)
                    }),
                    ..PlayerState::default()
                },
            );
        }
        let tick = if kind == Kind::Client && clock == 105 {
            103
        } else if kind == Kind::Client {
            500 + index as u32
        } else {
            clock
        };
        let mut net = Vec::new();
        if kind == Kind::Client && clock != 0 {
            net.push(NetEntry::Clock {
                server_tick: clock,
                interpolation_tick: clock - 1,
                overstep: 0.0,
            });
            if clock == 105 {
                net.push(NetEntry::Rollback {
                    from: 103,
                    to: 103,
                    own: None,
                });
            }
        }
        writer.push(tick, 0, frame, Vec::new(), net);
    }
    Replay::open(writer.finish(Summary {
        kind,
        match_id,
        tick_hz,
        ..Summary::default()
    }))
    .unwrap()
}

fn scenario_truth() -> Replay {
    scenario_track(
        Kind::Truth,
        42,
        HZ,
        None,
        &[100, 101, 102, 103, 104, 105, 106],
    )
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn opening_a_scenario_from_disk_keeps_the_readable_viewpoints() {
    use std::fs;
    use tc::replay_file::ReplayFile;

    let dir = std::env::temp_dir().join(format!("citronad-pov-{}", rand::random::<u64>()));
    fs::create_dir(&dir).unwrap();
    let server = dir.join("server.ctrp");
    let b = dir.join("B.ctrp");
    fs::write(&server, scenario_truth().bytes()).unwrap();
    let track = scenario_track(Kind::Client, 42, HZ, Some(("B", "human-b")), &[102]);
    fs::write(&b, track.bytes()).unwrap();
    let mut app = client();
    for damaged in [false, true] {
        if damaged {
            fs::write(dir.join("A.ctrp"), b"broken").unwrap();
        }
        let warnings = ReplayFile::read(&server)
            .unwrap()
            .open(app.world_mut())
            .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("POV A"));
        assert!(!viewer(&app).has_pov(Pov::A));
        assert!(viewer(&app).has_pov(Pov::B));
        viewer::close(app.world_mut());
    }
    ReplayFile::read(&b).unwrap().open(app.world_mut()).unwrap();
    assert!(!viewer(&app).scenario());
    assert_eq!(viewer(&app).replay().summary().kind, Kind::Client);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scenario_pov_switches_the_recorded_world_without_changing_the_server_playhead() {
    let mut app = client();
    let before = snapshot(&mut app);
    let a = scenario_track(
        Kind::Client,
        42,
        HZ,
        Some(("A", "human-a")),
        &[0, 102, 102, 0, 103, 105],
    );
    let b = scenario_track(
        Kind::Client,
        42,
        HZ,
        Some(("B", "human-b")),
        &[101, 102, 103],
    );
    assert!(
        viewer::open_scenario(app.world_mut(), scenario_truth(), [Some(a), Some(b)])
            .unwrap()
            .is_empty()
    );
    app.update();
    assert_eq!(viewer(&app).pov(), Pov::Server);
    send(&mut app, ViewerCommand::TogglePlay);
    send(&mut app, ViewerCommand::Speed(-1));
    let speed = viewer(&app).speed();
    send(&mut app, ViewerCommand::Seek(2));
    assert_eq!(drawn(&app), Vec2::new(2.0, 0.0));
    send(&mut app, ViewerCommand::Follow(1));

    send(&mut app, ViewerCommand::Pov(Pov::A));
    assert_eq!(drawn(&app), Vec2::new(202.0, 0.0));
    assert_eq!(
        viewer(&app).frame().players[&PlayerKey(11)]
            .rider
            .as_ref()
            .unwrap()
            .x,
        202.0
    );
    assert_eq!(viewer(&app).tick(), 102);
    assert_eq!(viewer(&app).position(), 2);
    assert_eq!(viewer(&app).speed(), speed);
    assert!(!viewer(&app).playing());
    send(&mut app, ViewerCommand::Follow(1));
    assert_eq!(drawn(&app), Vec2::new(202.0, 0.0));

    send(&mut app, ViewerCommand::Debug);
    let debug = app.world().resource::<NetDebug>();
    assert_eq!(debug.compare().unwrap().own(), Some(PlayerKey(0)));
    assert_eq!(debug.sample().lane(LaneKind::Predicted).tick, Some(502));
    send(&mut app, ViewerCommand::Problem(1));
    assert_eq!(viewer(&app).tick(), 105);
    assert!(
        app.world()
            .resource::<NetDebug>()
            .selected(viewer(&app))
            .is_some()
    );
    send(&mut app, ViewerCommand::DebugView);
    assert_eq!(viewer(&app).tick(), 103);
    assert_eq!(app.world().resource::<NetDebug>().view(), View::Tick);
    assert!(
        app.world()
            .resource::<ReplayGhosts>()
            .0
            .iter()
            .any(|shown| {
                shown.ghost.player == PlayerKey(0)
                    && shown.ghost.head == Vec2::new(205.0, 0.0)
                    && shown.server == Some(Vec2::new(3.0, 0.0))
            }),
        "the comparison links to the truth rider, not the client world"
    );

    send(&mut app, ViewerCommand::Pov(Pov::B));
    assert_eq!(drawn(&app), Vec2::new(402.0, 1.0));
    let debug = app.world().resource::<NetDebug>();
    assert_eq!(debug.compare().unwrap().own(), Some(PlayerKey(1)));
    assert_eq!(debug.view(), View::Tick);
    assert!(debug.selected(viewer(&app)).is_none());

    send(&mut app, ViewerCommand::Pov(Pov::A));
    send(&mut app, ViewerCommand::Nudge(1));
    assert_eq!(viewer(&app).tick(), 104);
    assert_eq!(viewer(&app).pov_clock(), Some(103));
    assert_eq!(drawn(&app), Vec2::new(204.0, 0.0));
    let removed = view(&app).follow.unwrap();
    send(&mut app, ViewerCommand::Seek(6));
    assert!(!viewer(&app).pov_available());
    assert!(viewer(&app).frame().players.is_empty());
    assert!(view(&app).follow.is_none());
    assert!(app.world().get_entity(removed).is_err());
    send(&mut app, ViewerCommand::Seek(4));
    send(&mut app, ViewerCommand::TogglePlay);
    send(&mut app, ViewerCommand::Pov(Pov::Server));
    assert!(viewer(&app).playing());
    assert_eq!(viewer(&app).position(), 4);
    assert_eq!(viewer(&app).speed(), speed);
    assert_eq!(drawn(&app), Vec2::new(4.5, 1.0));
    send(&mut app, ViewerCommand::Seek(5));
    send(&mut app, ViewerCommand::Pov(Pov::A));
    assert_eq!(drawn(&app), Vec2::new(205.0, 0.0));
    viewer::close(app.world_mut());
    app.update();
    assert_eq!(snapshot(&mut app), before);
}

#[test]
fn scenario_rejects_invalid_companions_without_losing_valid_views() {
    let mut app = client();
    let tracks = [
        (scenario_truth(), "not a client track"),
        (
            scenario_track(Kind::Client, 43, HZ, Some(("A", "human-a")), &[101]),
            "another match",
        ),
        (
            scenario_track(Kind::Client, 42, HZ + 1.0, Some(("A", "human-a")), &[101]),
            "tick rate",
        ),
        (
            scenario_track(Kind::Client, 42, HZ, Some(("B", "human-b")), &[101]),
            "own rider does not match",
        ),
        (
            scenario_track(Kind::Client, 42, HZ, Some(("A", "human-b")), &[101]),
            "own rider does not match",
        ),
        (
            scenario_track(Kind::Client, 42, HZ, None, &[101]),
            "no recorded own rider",
        ),
    ];
    for (bad, reason) in tracks {
        let b = scenario_track(Kind::Client, 42, HZ, Some(("B", "human-b")), &[101]);
        let warnings =
            viewer::open_scenario(app.world_mut(), scenario_truth(), [Some(bad), Some(b)]).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Client A:") && warnings[0].contains(reason));
        send(&mut app, ViewerCommand::Pov(Pov::A));
        assert_eq!(viewer(&app).pov(), Pov::Server);
        assert!(!viewer(&app).has_pov(Pov::A));
        assert!(viewer(&app).has_pov(Pov::B));
        viewer::close(app.world_mut());
        app.update();
    }
    assert!(
        viewer::open_scenario(app.world_mut(), scenario_truth(), [None, None])
            .unwrap()
            .is_empty()
    );
    assert!(!viewer(&app).has_pov(Pov::A) && !viewer(&app).has_pov(Pov::B));
}
