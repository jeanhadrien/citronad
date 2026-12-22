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
use std::time::Duration;

use citronad_client_core::replays::{ReplayEntry, ReplayStore};
use citronad_nettest::{Impairment, Net, serial};
use citronad_replay::{Kind, NetEntry, Replay};
use glam::Vec2;
use shared::MatchPhase;

const WAIT: Duration = Duration::from_secs(30);

/// One short timed round.
const ROOM: &str = r#"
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
            .is_some_and(|e| e.truth.is_some() && e.client.is_some())),
        "the server's file and the client's own: {:?}",
        saved(&stays)
    );
    let entry = saved(&stays).remove(0);
    assert_eq!(entry.match_id, left.match_id);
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
                NetEntry::Rollback { from, to } => {
                    assert!(to.wrapping_sub(*from) < 1_000);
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
