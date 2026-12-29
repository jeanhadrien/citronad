//! A short match over a lossy link: the client ends up with the server's
//! replay, whose states are the server's, and with its own track of what it
//! predicted, received and rolled back. A client that leaves keeps its own.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use citronad_client_core::replays::{ReplayEntry, ReplayStore};
use citronad_nettest::{Impairment, Net, serial};
use citronad_replay::{Compare, Kind, NetEntry, ProblemKind, Replay};
use citronad_server::replay::ReplaySink;
use glam::Vec2;
use shared::MatchPhase;

const WAIT: Duration = Duration::from_secs(30);

/// One short timed round.
const ROOM: &str = r#"
mode = "rounds"

[server]
name = "Replay test"
max_players = 4

[match]
rounds = 1
intermission_secs = 1
end_screen_secs = 6

[round]
secs = 14
respawn = "anytime"
last_standing = false
end_without_humans_secs = 2
wind_down_secs = 0

[bots]
roster = "builtin"
"#;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "citronad-nettest-replay-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn saved(dir: &Path) -> Vec<ReplayEntry> {
    ReplayStore::new(dir.to_path_buf()).list()
}

#[test]
fn a_client_gets_the_servers_replay_and_keeps_its_own_track() {
    let _serial = serial();
    let (stays, leaves) = (folder("stays"), folder("leaves"));
    let mut net = Net::in_room_over(ROOM, Impairment::new(60, 10, 0.03));
    let truth_files: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let sink_files = Arc::clone(&truth_files);
    net.server
        .app
        .insert_resource(ReplaySink(Arc::new(move |bytes| {
            sink_files.lock().unwrap().push(bytes);
        })));
    for dir in [&stays, &leaves] {
        let store = ReplayStore::new(dir.clone());
        net.add_client_with("Player", |client| {
            client.app.insert_resource(store);
        });
    }
    assert!(net.run_until(WAIT, |net| {
        net.clients.iter_mut().all(|c| {
            c.rider_alive()
                && c.match_status()
                    .is_some_and(|s| s.phase == MatchPhase::Playing)
        })
    }));

    // The server moves a rider its client did not expect to move: a rollback.
    let id = net.clients[0].player_id().unwrap();
    net.run_server_ticks(60);
    net.server
        .place_rider(&id, Vec2::new(-500.0, -300.0), Vec2::X);
    net.run_server_ticks(120);

    // Long enough for a recording to be kept.
    net.run_server_ticks(1_100);
    net.clients[1].disconnect();
    assert!(
        net.run_until(WAIT, |_| saved(&leaves).len() == 1),
        "a leaver keeps what it saw"
    );
    let left = &saved(&leaves)[0];
    assert!(left.truth.is_none() && left.client.is_some());
    assert!(!left.summary.as_ref().unwrap().complete);

    assert!(
        net.run_until(WAIT, |_| saved(&stays)
            .first()
            .is_some_and(|e| e.client.is_some())
            && !truth_files.lock().unwrap().is_empty()),
        "the server's file and the client's own: {:?}",
        saved(&stays)
    );
    let entry = saved(&stays).remove(0);
    assert_eq!(entry.match_id, left.match_id);
    // Simulate on-demand download of the server truth file into the store.
    let truth_bytes = truth_files.lock().unwrap().remove(0);
    let stays_store = ReplayStore::new(stays.clone());
    stays_store.save_received(truth_bytes, entry.match_id);
    stays_store.flush();
    let entry = saved(&stays).remove(0);
    assert!(entry.truth.is_some() && entry.client.is_some());
    let truth = ReplayStore::open(entry.truth.as_ref().unwrap()).unwrap();
    assert_eq!(truth.summary().kind, Kind::Truth);
    assert_eq!(truth.summary().room, "Replay test");
    assert!(truth.summary().complete);
    assert_is_the_servers(&truth, &net);

    let client = ReplayStore::open(entry.client.as_ref().unwrap()).unwrap();
    let mut cursor = client.cursor();
    let (mut received, mut replayed, mut rollbacks, mut clocks) = (0, 0, 0, 0);
    let (mut predicted, mut watched) = (0, 0);
    for index in 0..client.len() {
        cursor.seek(&client, index);
        for player in cursor.frame().players.values() {
            let Some(rider) = player.rider.as_ref() else {
                continue;
            };
            if player.info.id == id {
                predicted += u32::from(rider.drive.is_some() && rider.alive);
            } else {
                // Another's rubber and input are never known here.
                assert!(rider.drive.is_none() && rider.input.is_none());
                watched += 1;
            }
        }
        for entry in cursor.net() {
            match entry {
                NetEntry::Received { .. } => received += 1,
                NetEntry::Replayed { .. } => replayed += 1,
                NetEntry::Rollback { from, to, .. } => {
                    assert!(to.wrapping_add(1).wrapping_sub(*from) < 1_000);
                    rollbacks += 1;
                }
                NetEntry::Clock { .. } => clocks += 1,
                _ => {}
            }
        }
    }
    assert!(predicted > 0 && watched > 0, "{predicted} {watched}");
    assert!(received > 0 && clocks > 0, "{received} {clocks}");
    assert!(
        rollbacks > 0 && replayed > 0,
        "{rollbacks} rollbacks, {replayed} replayed ticks"
    );
    let _ = std::fs::remove_dir_all(&stays);
    let _ = std::fs::remove_dir_all(&leaves);
}

/// Every tick of the truth file is what the server's sim held on it.
fn assert_is_the_servers(truth: &Replay, net: &Net) {
    let trace = &net.server.trace().0;
    let mut cursor = truth.cursor();
    let mut compared = 0;
    for index in 0..truth.len() {
        cursor.seek(truth, index);
        for player in cursor.frame().players.values() {
            let Some(rider) = player.rider.as_ref() else {
                continue;
            };
            let Some(server) = trace.get(&(player.info.id.clone(), cursor.tick())) else {
                continue;
            };
            assert_eq!(
                (rider.x, rider.y, rider.alive),
                (server.position.x, server.position.y, server.alive),
                "{} at tick {}",
                player.info.id,
                cursor.tick()
            );
            compared += 1;
        }
    }
    assert!(compared > 500, "{compared} rider ticks compared");
}

/// Forced jumps of the own rider in the slow-link test.
const JUMPS: usize = 8;

/// On a slow link the client simulates behind the server, so most corrections
/// replace its current tick and simulate nothing again. They count all the
/// same.
#[test]
fn every_correction_of_a_slow_link_is_in_the_replay() {
    let _serial = serial();
    let dir = folder("slow");
    let mut net = Net::in_room_over(ROOM, Impairment::new(200, 0, 0.0));
    let truth_files: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let sink_files = Arc::clone(&truth_files);
    net.server
        .app
        .insert_resource(ReplaySink(Arc::new(move |bytes| {
            sink_files.lock().unwrap().push(bytes);
        })));
    let store = ReplayStore::new(dir.clone());
    net.add_client_with("Player", |client| {
        client.app.insert_resource(store);
    });
    assert!(net.run_until(WAIT, |net| {
        net.clients[0].rider_alive()
            && net.clients[0]
                .match_status()
                .is_some_and(|s| s.phase == MatchPhase::Playing)
    }));
    net.run_server_ticks(240);

    // The corrections of a window that holds every jump and nothing near its
    // edges.
    let id = net.clients[0].player_id().unwrap();
    let from = (net.clients[0].tick(), net.clients[0].rollbacks());
    let jumps: Vec<Vec2> = (0..JUMPS)
        .map(|i| Vec2::new(-500.0, -300.0 + (i % 4) as f32 * 150.0))
        .collect();
    for &to in &jumps {
        net.server.place_rider(&id, to, Vec2::X);
        net.run_server_ticks(90);
    }
    net.run_server_ticks(120);
    let to = (net.clients[0].tick(), net.clients[0].rollbacks());
    let counted = (to.1 - from.1) as usize;
    assert!(counted >= JUMPS, "{counted}");

    assert!(
        net.run_until(WAIT, |_| saved(&dir)
            .first()
            .is_some_and(|e| e.client.is_some())
            && !truth_files.lock().unwrap().is_empty()),
        "both files: {:?}",
        saved(&dir)
    );
    let entry = saved(&dir).remove(0);
    let truth_bytes = truth_files.lock().unwrap().remove(0);
    let dir_store = ReplayStore::new(dir.clone());
    dir_store.save_received(truth_bytes, entry.match_id);
    dir_store.flush();
    let entry = saved(&dir).remove(0);
    let client = ReplayStore::open(entry.client.as_ref().unwrap()).unwrap();
    let truth = ReplayStore::open(entry.truth.as_ref().unwrap()).unwrap();
    let compare = Compare::new(client, Some(&truth)).unwrap();
    let corrections: Vec<_> = compare
        .problems()
        .iter()
        .filter_map(|p| match p.kind {
            ProblemKind::Rollback { to: tick, own, .. } if tick >= from.0 && tick < to.0 => {
                Some(own)
            }
            _ => None,
        })
        .collect();
    assert_eq!(corrections.len(), counted, "{corrections:?}");
    for jump in jumps {
        // The rider goes on a little before the client hears of it.
        assert!(
            corrections.iter().flatten().any(|own| {
                let after = Vec2::new(own.after.x as f32, own.after.y as f32);
                let before = Vec2::new(own.before.x as f32, own.before.y as f32);
                after.distance(jump) < 150.0 && before.distance(after) > 50.0
            }),
            "no problem for the jump to {jump}: {corrections:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
