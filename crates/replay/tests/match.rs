//! A real match of `game` with ten bots and a human, recorded and played back.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use citronad_replay::*;
use game::api::{MatchSetup, ModeApi, ModeSetup};
use game::mode::{ModeController, add_mode_systems, begin_mode};
use game::{Draws, GameSet};
use shared::{
    DeathLog, Life, Pawn, Player, PlayerId, Pose, Profile, ShotLog, ShotOrders, SimulationRole,
    SoldierState, Standing, TickRate, Trail,
};

const HZ: f64 = 60.0;
const RIDERS: usize = 10;

/// Each player's rider by its label.
type Riders = BTreeMap<String, (Pose, Life, Trail)>;

fn riders(world: &mut World) -> Riders {
    let mut players = world.query_filtered::<(&PlayerId, &Pawn), With<Player>>();
    let pawns: Vec<(String, Entity)> = players
        .iter(world)
        .map(|(id, pawn)| (id.0.clone(), pawn.get()))
        .collect();
    pawns
        .into_iter()
        .map(|(id, rider)| {
            let rider = world.entity(rider);
            let state = (
                *rider.get::<Pose>().unwrap(),
                *rider.get::<Life>().unwrap(),
                rider.get::<Trail>().unwrap().clone(),
            );
            (id, state)
        })
        .collect()
}

#[derive(Resource, Default)]
struct Cost(Vec<Duration>);

fn record(world: &mut World) {
    let start = Instant::now();
    let tick = world.resource_mut::<Tick>().0;
    world.resource_mut::<Tick>().0 = tick.wrapping_add(1);
    world.resource_scope(|world, mut recorder: Mut<TruthRecorder>| recorder.record(world, tick));
    let spent = start.elapsed();
    world.resource_mut::<Cost>().0.push(spent);
}

fn observe(world: &mut World) {
    world.resource_scope(|world, mut recorder: Mut<TruthRecorder>| recorder.observe(world));
}

/// Starts near the wrap of the tick counter.
#[derive(Resource)]
struct Tick(u32);

/// The runner judges nothing: the match plays its own rules.
#[derive(Debug)]
struct NoMode;

impl ModeController for NoMode {
    fn on_tick(&mut self, _: &mut ModeApi) {}
}

/// The practice match with `rounds` rounds of `secs`, its riders on foot after a
/// crash.
fn room(rounds: u32, secs: u32) -> ModeSetup {
    let mut setup = ModeSetup {
        match_config: Some(MatchSetup {
            rounds,
            round_secs: f64::from(secs),
            last_standing: true,
            ..MatchSetup::default()
        }),
        ..ModeSetup::default()
    };
    setup.arena.turn_interval_secs = 0.03;
    setup.arena.physics.on_foot = true;
    setup
}

fn app(room: ModeSetup) -> App {
    let mut app = App::new();
    app.insert_resource(Draws::Seeded(7));
    app.insert_resource(TickRate::new(HZ).unwrap());
    app.insert_resource(SimulationRole::Server);
    app.init_resource::<DeathLog>();
    app.init_resource::<ShotLog>();
    app.init_resource::<ShotOrders>();
    app.init_resource::<Cost>();
    app.insert_resource(Tick(u32::MAX - 100));
    app.insert_resource(TruthRecorder::new(
        || MatchStamp {
            match_id: 42,
            date: 1000,
        },
        "Test room".into(),
        "0".into(),
        HZ,
    ));
    add_mode_systems(&mut app);
    game::bot::add_bots_systems(&mut app);
    app.add_systems(
        FixedUpdate,
        (
            (
                shared::simulate_riders,
                shared::simulate_soldiers.after(shared::simulate_riders),
            )
                .in_set(GameSet::Simulate),
            observe.in_set(GameSet::Observe),
            record.after(GameSet::Publish),
        ),
    );
    let setup = room.validate(HZ).unwrap();
    begin_mode(app.world_mut(), setup, Box::new(NoMode), HZ, true, None);

    // Ten riders: the roster cycled.
    let builtin = bots::roster::builtin().unwrap();
    let roster = builtin.iter().cycle().take(RIDERS - 1).cloned().collect();
    game::bot::seat_roster(app.world_mut(), roster);
    game::rider::spawn_player(
        app.world_mut(),
        (
            Player,
            game::Human,
            game::InitialSpawn,
            game::JoinOrder(0),
            PlayerId("human-1".into()),
            Profile::named("Neo"),
            Standing::default(),
        ),
        Some(shared::LifeGeneration::for_session(1)),
    );
    app
}

/// Run the match until its file is out, keeping what the world held on each
/// recorded tick.
fn play(app: &mut App, max_ticks: u32) -> (Vec<u8>, Vec<Riders>) {
    let mut seen = Vec::new();
    let mut recording = false;
    for _ in 0..max_ticks {
        app.world_mut().run_schedule(FixedUpdate);
        let mut files = app
            .world_mut()
            .resource_mut::<TruthRecorder>()
            .take_finished();
        if let Some(file) = files.pop() {
            return (file, seen);
        }
        let phase = app
            .world_mut()
            .query::<&shared::MatchStatus>()
            .iter(app.world())
            .next()
            .map(|s| s.phase);
        recording |= phase.is_some_and(|p| p != shared::MatchPhase::Free);
        if recording {
            seen.push(riders(app.world_mut()));
        }
    }
    let mut recorder = app.world_mut().resource_mut::<TruthRecorder>();
    recorder.finish();
    (recorder.take_finished().pop().expect("a file"), seen)
}

fn assert_same(world: &mut World, expected: &Riders, at: u32) {
    let shown = riders(world);
    assert_eq!(&shown, expected, "tick {at}");
}

#[test]
fn a_recorded_match_plays_back_as_it_ran_and_seeking_equals_playing() {
    let mut app = app(room(2, 8));
    let (file, seen) = play(&mut app, 8_000);
    let replay = Replay::open(file).unwrap();
    let summary = replay.summary().clone();
    assert_eq!(read_summary(replay.bytes()).unwrap(), summary);
    assert_eq!(summary.match_id, 42);
    assert_eq!(summary.room, "Test room");
    assert_eq!(summary.riders.len(), RIDERS);
    assert!(summary.complete);
    assert_eq!(replay.len() as usize, seen.len());
    let markers = replay.markers();
    assert!(markers.iter().any(|m| m.kind == MarkerKind::RoundStart(2)));
    assert!(
        markers
            .iter()
            .any(|m| matches!(m.kind, MarkerKind::Death(_)))
    );

    // Played forward into a world, every tick.
    let mut playback = Playback::new(replay);
    let mut shown = World::new();
    let mut soldiers = 0;
    for (index, expected) in seen.iter().enumerate() {
        playback.show(&mut shown, index as u32);
        assert_same(&mut shown, expected, index as u32);
        soldiers += shown.query::<&SoldierState>().iter(&shown).count();
    }
    assert!(soldiers > 0, "somebody went on foot");
    // Jumps, backwards and across keyframes.
    let last = seen.len() as u32 - 1;
    for index in [0, last, last / 2, last / 2 - 1, 61, 59, 60, 0] {
        playback.show(&mut shown, index);
        assert_same(&mut shown, &seen[index as usize], index);
        let first = playback.replay().cursor().tick();
        assert_eq!(playback.cursor().tick(), first.wrapping_add(index));
        let mut fresh = playback.replay().cursor();
        fresh.seek(playback.replay(), index);
        assert_eq!(fresh.frame(), playback.cursor().frame());
    }
    playback.clear(&mut shown);
    assert_eq!(shown.query::<&ReplayEntity>().iter(&shown).count(), 0);
}

#[test]
fn a_damaged_file_is_an_error_never_a_panic() {
    let mut app = app(room(1, 2));
    let (file, _) = play(&mut app, 2_000);
    assert!(Replay::open(file.clone()).is_ok());
    for cut in (0..file.len()).step_by(97) {
        assert!(Replay::open(file[..cut].to_vec()).is_err(), "cut at {cut}");
    }
    assert!(matches!(
        Replay::open(b"not a replay".to_vec()),
        Err(Error::NotAReplay)
    ));
    let mut other = file.clone();
    other[4] = 0xff;
    assert!(matches!(Replay::open(other), Err(Error::Version(_))));
    // Any byte flipped: an error or another replay, but no panic.
    for at in (6..file.len()).step_by(13) {
        let mut bytes = file.clone();
        bytes[at] ^= 0xff;
        let _ = Replay::open(bytes);
    }
    // Lengths that lie about the size do not allocate it.
    let mut huge = file.clone();
    let summary = u32::from_le_bytes(huge[6..10].try_into().unwrap()) as usize;
    huge[10 + summary + 4..10 + summary + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Replay::open(huge).is_err());
}

#[test]
fn an_endless_recording_drops_its_oldest_ticks() {
    let mut writer = Writer::with_limit(HZ, 4_000);
    let mut frame = Frame::default();
    for tick in 0..6_000u32 {
        frame.players.entry(PlayerKey(0)).or_default().rider = Some(RiderState {
            x: f64::from(tick).sqrt(),
            ..RiderState::default()
        });
        writer.push(tick, 0, frame.clone(), Vec::new(), Vec::new());
    }
    let replay = Replay::open(writer.finish(Summary {
        tick_hz: HZ,
        ..Summary::default()
    }))
    .unwrap();
    assert!(replay.summary().trimmed);
    assert!(replay.len() < 6_000);
    let mut cursor = replay.cursor();
    let first = cursor.tick();
    assert_eq!(first + replay.len(), 6_000, "the newest ticks stay");
    cursor.seek(&replay, replay.len() - 1);
    let x = cursor.frame().players[&PlayerKey(0)]
        .rider
        .as_ref()
        .unwrap()
        .x;
    assert_eq!(x, 5_999f64.sqrt());
}

/// `cargo test -p citronad-replay --release -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn measure_a_full_match() {
    let mut app = app(room(5, 90));
    let (file, seen) = play(&mut app, 60 * 60 * 10);
    let mut cost = std::mem::take(&mut app.world_mut().resource_mut::<Cost>().0);
    cost.sort();
    let total: Duration = cost.iter().sum();
    let replay = Replay::open(file).unwrap();
    let mut cursor = replay.cursor();
    let mut alive = 0;
    for index in 0..replay.len() {
        cursor.seek(&replay, index);
        alive += cursor
            .frame()
            .players
            .values()
            .filter(|p| p.rider.as_ref().is_some_and(|r| r.alive))
            .count();
    }
    let secs = f64::from(replay.len()) / HZ;
    let start = Instant::now();
    Replay::open(replay.bytes().to_vec()).unwrap();
    eprintln!(
        "{} ticks ({secs:.0} s), {:.1} riders alive on average, file {:.2} MB, \
         record per tick: mean {:?}, p99 {:?}, max {:?}; open {:?}; {} markers",
        seen.len(),
        alive as f64 / f64::from(replay.len()),
        replay.bytes().len() as f64 / 1e6,
        total / cost.len() as u32,
        cost[cost.len() * 99 / 100],
        cost[cost.len() - 1],
        start.elapsed(),
        replay.markers().len(),
    );
}
