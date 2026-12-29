//! The client plays the shipped tutorial by itself: no server, no session.
//!
//! A headless app (`MinimalPlugins`, Lightyear's `ClientPlugins` running with
//! no `Client` entity, as in the real client) with the client's input and
//! local-game wiring. The moves that pass each step are pressed as real
//! `KeyboardInput` messages, at the ticks counted from placement. Then the game
//! is stopped and nothing of it may remain.

use std::collections::BTreeSet;

use bevy::ecs::resource::IsResource;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use citronad_client_session as tc;
use client_core::play::{LocalRider, LocalSession, MenuState, PlayMode};
use client_core::settings::{KeyBindings, RebindState};
use game::RoomOverrides;
use game::api::{BannerKind, ModeHud, ModeOverrides};
use game::bot::{BotMemory, BotValve, DriveTick};
use game::mode::ModeState;
use shared::{Arena, Life, Player, SimulationRole};
use tc::connection::Session;
use tc::input::{PendingInput, RespawnUi};
use tc::local::{self, LocalGame};

/// Fixed ticks run so far.
#[derive(Resource, Default)]
struct Ticks(u32);

fn count_tick(mut ticks: ResMut<Ticks>) {
    ticks.0 += 1;
}

fn client() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.add_plugins(StatesPlugin);
    app.add_plugins(bevy::input::InputPlugin);
    // Lightyear's client plugins run, with no `Client` entity: the spike.
    tc::add_network(&mut app);
    app.init_resource::<Session>();
    app.init_resource::<MenuState>();
    app.init_resource::<KeyBindings>();
    app.init_resource::<RebindState>();
    tc::add_input_and_prediction(&mut app);
    tc::local::add_local(&mut app);
    // Every player of a local game is a human or seated (panics in debug builds).
    app.add_observer(game::player::assert_player_is_classified);
    app.init_resource::<Ticks>();
    app.add_systems(FixedLast, count_tick);
    // One update is exactly one fixed tick.
    let tick = app.world().resource::<shared::TickRate>().duration();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(tick));
    // No menu in the way of the keys.
    {
        let mut menu = app.world_mut().resource_mut::<MenuState>();
        menu.open = false;
        menu.block_this_frame = false;
    }
    app.finish();
    app.cleanup();
    // The time starts at the first update.
    app.update();
    app
}

/// Run until one more fixed tick has been simulated.
fn tick(app: &mut App) {
    let before = app.world().resource::<Ticks>().0;
    for _ in 0..4 {
        app.update();
        let ran = app.world().resource::<Ticks>().0 - before;
        if ran > 0 {
            assert_eq!(ran, 1, "one update is one tick");
            return;
        }
    }
    panic!("no fixed tick ran");
}

fn press(app: &mut App, key_code: KeyCode) {
    key(app, key_code, ButtonState::Pressed);
}

fn key(app: &mut App, key_code: KeyCode, state: ButtonState) {
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key: Key::Unidentified(NativeKey::Unidentified),
        state,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
}

fn hud(app: &App) -> ModeHud {
    let world = app.world();
    world
        .get_resource::<ModeState>()
        .and_then(ModeState::status_entity)
        .and_then(|status| world.get::<ModeHud>(status))
        .cloned()
        .unwrap_or_default()
}

fn start(app: &mut App) -> Result<(), String> {
    local::start_builtin(app.world_mut(), "tutorial", shared::TICK_HZ)
}

fn mode(app: &App) -> PlayMode {
    *app.world().resource::<State<PlayMode>>().get()
}

/// What a world holds that a local game must not leave behind: the type names
/// of its resources (sorted, so a failure shows the difference) and the number
/// of entities that are not resources. Non-send resources have no iterator in
/// Bevy 0.20 and are not listed. The allowlist of things that legitimately
/// appear with the first local game is `LAZY`.
type Snapshot = (BTreeSet<String>, usize);

/// Resources that appear with the first local game and are not its own. Each
/// entry needs a reason; never list a real leak here.
fn is_lazy(name: &str) -> bool {
    use bevy::state::state::PreviousState;
    use client_core::play::OnScreen;
    // Bevy's state machinery inserts these at a state's first transition
    // (Idle to Local, Nothing to Game) and keeps them for good; no warm-up in
    // `Idle` can create them.
    name == std::any::type_name::<PreviousState<PlayMode>>()
        || name == std::any::type_name::<PreviousState<OnScreen>>()
}

fn snapshot(app: &mut App) -> Snapshot {
    let world = app.world_mut();
    let resources = world
        .iter_resources()
        .map(|(_, info, _)| info.name().to_string())
        .filter(|name| !is_lazy(name))
        .collect();
    let entities = world
        .query_filtered::<Entity, Without<IsResource>>()
        .iter(world)
        .count();
    (resources, entities)
}

#[track_caller]
fn assert_same_snapshot(before: &Snapshot, after: &Snapshot) {
    let added: Vec<_> = after.0.difference(&before.0).collect();
    let removed: Vec<_> = before.0.difference(&after.0).collect();
    assert!(
        added.is_empty() && removed.is_empty(),
        "resources left by the local game: {added:#?}; resources it removed: {removed:#?}"
    );
    assert_eq!(before.1, after.1, "entities left by the local game");
}

/// The resources `stop` overwrites rather than removes are back to what a
/// fresh one holds.
fn assert_overwritten_back(app: &App) {
    let world = app.world();
    assert_eq!(*world.resource::<SimulationRole>(), SimulationRole::Client);
    assert!(!world.resource::<Time<Virtual>>().is_paused());
    assert_eq!(world.resource::<DriveTick>().0, DriveTick::default().0);
    assert!(world.resource::<PendingInput>().0.is_empty());
    assert_eq!(world.resource::<RespawnUi>().pending_generation, None);
    let (valve, fresh) = (world.resource::<BotValve>(), BotValve::default());
    assert_eq!(valve.cap(), fresh.cap());
    assert_eq!(valve.capped_ticks(), fresh.capped_ticks());
    assert_eq!(valve.enabled(), fresh.enabled());
    assert_eq!(valve.average_ms(), fresh.average_ms());
    assert_eq!(
        format!("{:?}", world.resource::<BotMemory>().0),
        format!("{:?}", BotMemory::default().0)
    );
}

fn entities_with<C: Component>(app: &mut App) -> usize {
    app.world_mut()
        .query_filtered::<Entity, With<C>>()
        .iter(app.world())
        .count()
}

/// The moves that pass, in ticks from the placement: steps 1, 2 (guided, then
/// alone) and 3. The last step is tuned by hand: nothing here can play it.
fn solutions() -> [Vec<(u32, KeyCode)>; 4] {
    let at = |secs: f64| (secs * shared::TICK_HZ).round() as u32;
    [
        vec![
            (at(2.0), KeyCode::ArrowLeft),
            (at(4.67), KeyCode::ArrowRight),
        ],
        Vec::new(),
        vec![(at(2.2), KeyCode::ArrowLeft)],
        vec![(at(4.3), KeyCode::ArrowLeft)],
    ]
}

#[test]
fn the_shipped_tutorial_is_played_through_the_key_queue_and_left_clean() {
    let mut app = client();
    assert_eq!(mode(&app), PlayMode::Idle);
    assert_eq!(
        *app.world().resource::<SimulationRole>(),
        SimulationRole::Client
    );
    // The warm-up: whatever the plugins create lazily exists before the snapshot.
    for _ in 0..3 {
        app.update();
    }
    let before = snapshot(&mut app);

    start(&mut app).unwrap();
    // A second start is refused and changes nothing.
    assert!(start(&mut app).is_err());
    app.update();
    assert_eq!(mode(&app), PlayMode::Local);
    assert_eq!(
        *app.world().resource::<SimulationRole>(),
        SimulationRole::Server
    );
    assert_eq!(entities_with::<LocalRider>(&mut app), 1);
    assert_eq!(entities_with::<Arena>(&mut app), 1);

    for (ride, moves) in solutions().into_iter().enumerate() {
        let mut held = false;
        let mut result = None;
        for guard in 0.. {
            assert!(
                guard < 20_000,
                "ride {ride} is not decided: {:?}",
                hud(&app)
            );
            let now = hud(&app);
            let shown = now.banner.as_ref().map(|b| b.kind);
            if now.message.is_some() {
                if result.is_some() {
                    break;
                }
                if now.input_ready && now.prompt.is_some() {
                    press(&mut app, KeyCode::Space);
                    held = true;
                } else if now.input_ready {
                    // The freeze: any turn leaves it.
                    press(&mut app, KeyCode::ArrowLeft);
                }
            } else if shown.is_some() {
                result = shown;
            } else {
                if held {
                    key(&mut app, KeyCode::Space, ButtonState::Released);
                    held = false;
                }
                // Placement tick `d` is the next one: the press leaves the
                // queue this tick.
                let at = app.world().resource::<DriveTick>().0;
                for &(_, code) in moves.iter().filter(|(tick, _)| *tick == at) {
                    press(&mut app, code);
                }
            }
            tick(&mut app);
        }
        assert_eq!(result, Some(BannerKind::Pass), "ride {ride}");
    }
    assert_eq!(hud(&app).step, Some((4, 4)), "{:?}", hud(&app));

    // Leaving: nothing of the game remains and the client predicts again.
    local::stop(app.world_mut());
    app.update();
    assert_eq!(mode(&app), PlayMode::Idle);
    assert_eq!(entities_with::<Player>(&mut app), 0);
    assert_eq!(entities_with::<shared::Rider>(&mut app), 0);
    assert_eq!(entities_with::<Arena>(&mut app), 0);
    assert_eq!(entities_with::<LocalGame>(&mut app), 0);
    assert_eq!(entities_with::<shared::MatchStatus>(&mut app), 0);
    let after = snapshot(&mut app);
    assert_same_snapshot(&before, &after);
    assert_overwritten_back(&app);

    // The game runs again from clean: a second start shows the first step.
    start(&mut app).unwrap();
    app.update();
    for _ in 0..shared::TICK_HZ as u32 {
        tick(&mut app);
    }
    assert!(app.world().contains_resource::<ModeState>());
    assert_eq!(hud(&app).step, Some((1, 4)));
    assert!(hud(&app).message.is_some());
    assert!(
        app.world_mut()
            .query_filtered::<&Life, With<LocalRider>>()
            .single(app.world())
            .unwrap()
            .alive
    );
    local::stop(app.world_mut());
}

/// A server at another rate leaves the client at it; a script switches it back.
#[test]
fn a_tutorial_switches_the_client_back_to_its_rate() {
    let mut app = client();
    tc::set_tick_rate(app.world_mut(), shared::TICK_HZ / 2.0);
    start(&mut app).unwrap();
    assert_eq!(
        *app.world().resource::<shared::TickRate>(),
        shared::TickRate::DEFAULT
    );
    assert_eq!(
        app.world().resource::<Session>().protocol,
        shared::protocol::PROTOCOL_ID
    );
    local::stop(app.world_mut());
}

/// A script that does not compile starts nothing.
#[test]
fn a_broken_script_is_refused_and_leaves_the_client_idle() {
    let mut app = client();
    let before = snapshot(&mut app);
    assert!(
        local::start_mode(app.world_mut(), "broken", "return {", None, shared::TICK_HZ).is_err()
    );
    assert_same_snapshot(&before, &snapshot(&mut app));
}

/// Practice with short rounds: two of two seconds, a break of one.
const SHORT_ROOM: &str = "mode = \"practice\"
[match]
rounds = 2
intermission_secs = 1
end_screen_secs = 1
[round]
secs = 2
";

fn start_practice(app: &mut App, room: &str) -> Result<(), String> {
    let (room, _) = RoomOverrides::parse(room, std::path::Path::new(""))?;
    let overrides = ModeOverrides::from_room(&room)?;
    let source = script::builtin_mode(&room.mode)
        .ok_or("no such mode")?
        .source;
    local::start_mode(
        app.world_mut(),
        &room.mode,
        source,
        Some(&overrides),
        shared::TICK_HZ,
    )
}

#[allow(clippy::unwrap_used, reason = "a test helper")]
fn match_status(app: &mut App) -> shared::MatchStatus {
    app.world_mut()
        .query::<&shared::MatchStatus>()
        .single(app.world())
        .unwrap()
        .clone()
}

#[test]
fn a_practice_match_runs_its_bots_and_rounds_and_is_left_clean() {
    let mut app = client();
    for _ in 0..3 {
        app.update();
    }
    let before = snapshot(&mut app);
    // A refused room changes nothing.
    assert!(start_practice(&mut app, "mode = \"practice\"\n[match]\nrounds = 0").is_err());
    assert!(!app.world().contains_resource::<LocalSession>());
    assert_eq!(
        *app.world().resource::<SimulationRole>(),
        SimulationRole::Client
    );

    start_practice(&mut app, SHORT_ROOM).unwrap();
    assert!(local::start_builtin(app.world_mut(), "practice", shared::TICK_HZ).is_err());
    app.update();
    assert_eq!(mode(&app), PlayMode::Local);
    assert!(app.world().contains_resource::<LocalSession>());
    assert_eq!(entities_with::<LocalRider>(&mut app), 1);
    let seats = app.world().resource::<game::bot::BotRoster>().0.len();
    assert!(seats > 0);
    assert_eq!(entities_with::<game::bot::BotBrain>(&mut app), seats);

    // Idle input: the countdown, a round, a break, the second round. Bots ride.
    let mut rounds: Vec<(u32, shared::MatchPhase)> = Vec::new();
    let mut moved = false;
    let mut last_heads: Option<Vec<Vec2>> = None;
    for _ in 0..3000 {
        tick(&mut app);
        let now = match_status(&mut app);
        rounds.push((now.round, now.phase));
        if now.phase == shared::MatchPhase::MatchOver {
            break;
        }
        if now.phase == shared::MatchPhase::Playing {
            let mut heads: Vec<Vec2> = app
                .world_mut()
                .query_filtered::<(&shared::Pose, &Life), (With<shared::Rider>, Without<LocalRider>)>()
                .iter(app.world())
                .filter(|(_, life)| life.alive)
                .map(|(pos, _)| pos.pos_f32())
                .collect();
            heads.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
            if let Some(before) = &last_heads
                && before.len() == heads.len()
                && before != &heads
            {
                moved = true;
            }
            last_heads = Some(heads);
        }
    }
    assert!(moved, "the bots ride during a round");
    assert!(
        rounds
            .iter()
            .any(|(_, p)| *p == shared::MatchPhase::Playing),
        "{rounds:?}"
    );
    assert!(
        rounds.iter().any(|(round, _)| *round == 2),
        "the second round began: {rounds:?}"
    );
    assert_eq!(match_status(&mut app).phase, shared::MatchPhase::MatchOver);

    local::stop(app.world_mut());
    app.update();
    assert_eq!(mode(&app), PlayMode::Idle);
    assert_eq!(entities_with::<Player>(&mut app), 0);
    assert_eq!(entities_with::<shared::Rider>(&mut app), 0);
    assert_eq!(entities_with::<Arena>(&mut app), 0);
    assert_eq!(entities_with::<LocalGame>(&mut app), 0);
    assert_eq!(entities_with::<shared::MatchStatus>(&mut app), 0);
    let after = snapshot(&mut app);
    assert_same_snapshot(&before, &after);
    assert_overwritten_back(&app);
}

/// Measurement, not a check: what one local practice tick costs on one thread
/// with the full roster (`cargo test --release -p citronad-client --test
/// local_tutorial -- --ignored --nocapture`). Prints the mean and worst whole
/// tick and the bots' share of it, over the first 30 seconds of a match.
#[test]
#[ignore = "a measurement; run it in release"]
#[allow(clippy::print_stderr, reason = "the measurement is the output")]
fn practice_tick_cost_with_the_full_roster() {
    let mut app = client();
    local::start_builtin(app.world_mut(), "practice", shared::TICK_HZ).unwrap();
    app.update();
    let ticks = (30.0 * shared::TICK_HZ) as u32;
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    let (mut bots, mut bots_worst, mut looking) = (0.0f64, 0.0f64, 0u32);
    for _ in 0..ticks {
        let started = std::time::Instant::now();
        tick(&mut app);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        worst = worst.max(ms);
        let cost = *app.world().resource::<game::bot::BotTickCost>();
        if cost.looked > 0 {
            looking += 1;
            bots += f64::from(cost.ms);
            bots_worst = bots_worst.max(f64::from(cost.ms));
        }
    }
    eprintln!(
        "practice tick: mean {:.3} ms, worst {worst:.3} ms over {ticks} ticks; bots: mean {:.3} ms \
         over the {looking} ticks that looked, worst {bots_worst:.3} ms; budget {:.2} ms",
        total / f64::from(ticks),
        bots / f64::from(looking.max(1)),
        1000.0 / shared::TICK_HZ,
    );
    local::stop(app.world_mut());
}

#[test]
fn a_practice_match_is_recorded_and_saved_when_it_stops() {
    use client_core::replays::ReplayStore;
    let dir = std::env::temp_dir().join(format!("citronad-practice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = client();
    let store = ReplayStore::new(dir.clone());
    app.insert_resource(store.clone());
    local::start_builtin(app.world_mut(), "practice", shared::TICK_HZ).unwrap();
    // Past the countdown, into the round.
    for _ in 0..600 {
        tick(&mut app);
    }
    local::stop(app.world_mut());
    store.flush();

    let list = store.list();
    assert_eq!(list.len(), 1, "{list:?}");
    let replay = store.load(&list[0]).unwrap();
    assert!(list[0].client.is_none() && !replay.summary().complete);
    let mut cursor = replay.cursor();
    cursor.seek(&replay, replay.len() - 1);
    let mine = cursor
        .frame()
        .players
        .values()
        .find(|p| p.info.id == "local")
        .expect("the local player");
    assert!(mine.rider.as_ref().is_some_and(|r| r.drive.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
}
