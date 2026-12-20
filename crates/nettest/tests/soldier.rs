//! On foot online (`docs/specs/gameplay/soldier.md`): a human whose rider dies
//! goes on as a soldier its client predicts and steers, fires through the
//! server, and rides again from a wall. A link fires only its own soldier, and
//! a soldier leaves with its player's link.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::Duration;

use bevy::input::keyboard::KeyCode;
use citronad_nettest::client::RiderRole;
use citronad_nettest::server::TestServer;
use citronad_nettest::{Net, serial};
use citronad_server::tuning::{MatchRulesDraft, MatchTuning};
use glam::Vec2;
use shared::protocol::ShotHitKind;
use shared::{Aim, SimParams};

const WAIT: Duration = Duration::from_secs(15);

/// The test rules in a room where dead humans go on foot, with the raygun.
fn on_foot() -> MatchTuning {
    MatchTuning {
        physics: SimParams {
            on_foot: true,
            ..SimParams::DEFAULT
        },
        rules: MatchRulesDraft::from_rules(&TestServer::endless(), shared::TICK_HZ),
        ..MatchTuning::default()
    }
}

fn role(name: &str, mine: bool) -> RiderRole {
    RiderRole {
        name: name.to_owned(),
        predicted: mine,
        controlled: mine,
        interpolated: !mine,
    }
}

#[test]
fn a_dead_human_walks_fires_and_rides_again_and_only_its_link_fires_it() {
    let _guard = serial();
    let mut net = Net::with_tuning(TestServer::endless(), on_foot());
    let ann = net.add_client_with("Ann", |_| {});
    let bob = net.add_client_with("Bob", |_| {});
    let ready = net.run_until(WAIT, |net| {
        [ann, bob].iter().all(|&i| {
            let client = &mut net.clients[i];
            client.is_playing() && client.player_id().is_some() && client.rider_alive()
        })
    });
    assert!(ready, "both ride");
    let ann_id = net.server.player_id_named("Ann").unwrap();
    let bob_id = net.server.player_id_named("Bob").unwrap();
    // Bob rides the long way along the south side, clear of Ann's wall.
    let half = Vec2::new(shared::ARENA_WIDTH, shared::ARENA_HEIGHT) * 0.5;
    net.server
        .place_rider(&bob_id, Vec2::new(-half.x + 50.0, -half.y + 50.0), Vec2::X);

    // Ann's rider crashes 60 units short of the east wall, riding east: she
    // stands there, looking east, with one shot (SOL-1, GUN-1).
    let east = Vec2::new(half.x - 60.0, 300.0);
    net.server.crash_rider(&ann_id, east, Vec2::X);
    let on_foot = net.run_until(WAIT, |net| {
        net.clients[ann].first_person().active()
            && net.clients[ann].own_soldier().is_some()
            && net.clients[bob].soldier_roles().len() == 1
    });
    assert!(on_foot, "Ann's client sees her soldier");
    let (soldier, _, state) = net.server.soldier_of(&ann_id).unwrap();
    assert_eq!(state, shared::SoldierState::armed(1));
    // Her client predicts and steers it; Bob's interpolates it.
    assert_eq!(net.clients[ann].soldier_roles(), [role("Ann", true)]);
    assert_eq!(net.clients[bob].soldier_roles(), [role("Ann", false)]);
    assert!(!net.server.rider_alive(&ann_id));

    // Bob, on his cycle, sends a shot: no soldier of his link, so nothing
    // fires, and never Ann's.
    net.clients[bob].send_raw_fire(Aim::along(Vec2::NEG_X));
    net.run_server_ticks(60);
    let (_, _, state) = net.server.soldier_of(&ann_id).unwrap();
    assert_eq!(state.ammo, 1, "Bob's link fired Ann's soldier");
    assert!(net.clients[bob].shots_seen().is_empty());
    assert!(net.clients[ann].shots_seen().is_empty());

    // Ann looks down and clicks: the shot leaves her eye along her pitch and
    // meets the floor ahead, a miss that spends her shot (GUN-5, GUN-6).
    net.clients[ann].look(0.0, -0.6);
    net.clients[ann].click();
    let told = net.run_until(WAIT, |net| {
        [ann, bob]
            .iter()
            .all(|&i| !net.clients[i].shots_seen().is_empty())
    });
    assert!(told, "both clients get the tracer");
    for i in [ann, bob] {
        let shots = net.clients[i].shots_seen();
        assert_eq!(shots.len(), 1, "{shots:?}");
        let shot = shots[0];
        assert_eq!(shot.hit, ShotHitKind::Floor, "{shot:?}");
        let eye = SimParams::DEFAULT.eye_height;
        assert!((shot.origin.z - eye).abs() < 1e-3, "{shot:?}");
        assert!(
            shot.end.z.abs() < 1e-3 && shot.end.x > shot.origin.x,
            "{shot:?}"
        );
        assert_eq!(Some(shot.color), net.server.look_of("Ann").map(|l| l.0));
    }
    let (still, _, state) = net.server.soldier_of(&ann_id).unwrap();
    assert_eq!((still, state.ammo), (soldier, 0));

    // She walks east: her client predicts it, and the server's soldier walks
    // on her input until the wall puts her back on her cycle (SOL-8).
    let from = net.clients[ann].own_soldier().unwrap().0.position.x;
    net.clients[ann].hold(KeyCode::KeyW);
    let walked = net.run_until(WAIT, |net| {
        net.clients[ann]
            .own_soldier()
            .is_some_and(|(footing, _)| footing.position.x > from + 10.0)
    });
    assert!(walked, "Ann's client predicts her walk");
    let back = net.run_until(WAIT, |net| {
        net.server.rider_alive(&ann_id)
            && net.clients[ann].rider_alive()
            && !net.clients[ann].first_person().active()
    });
    net.clients[ann].release(KeyCode::KeyW);
    assert!(back, "Ann rides again from the east wall");
    assert!(net.server.soldier_of(&ann_id).is_none());
    let gone = net.run_until(WAIT, |net| {
        net.clients[ann].soldier_roles().is_empty() && net.clients[bob].soldier_roles().is_empty()
    });
    assert!(gone, "her soldier leaves every client");

    // Bob goes on foot and leaves: his soldier goes with his link.
    net.server.crash_rider(&bob_id, Vec2::ZERO, Vec2::Y);
    assert!(net.run_until(WAIT, |net| net.server.soldier_of(&bob_id).is_some()));
    net.clients[bob].disconnect();
    let left = net.run_until(WAIT, |net| {
        net.server.human_names() == ["Ann"] && net.server.soldier_count() == 0
    });
    assert!(left, "Bob's soldier left with him");
}
