//! Per-client ownership markers: whatever the join order, each client sees
//! exactly its own rider as `Predicted` + `Controlled` and every other rider
//! (human or bot) as `Interpolated` only.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::Duration;

use glam::Vec2;
use shared::Contact;

use citronad_nettest::client::RiderRole;
use citronad_nettest::{Impairment, Net, serial};

const WAIT: Duration = Duration::from_secs(15);

fn playing(net: &mut Net, clients: &[usize]) -> bool {
    net.run_until(WAIT, |net| {
        clients
            .iter()
            .all(|&i| net.clients[i].is_playing() && net.clients[i].rider_alive())
    })
}

/// The roles every client should see once `names` are all connected.
fn expected(own: &str, names: &[&str]) -> Vec<RiderRole> {
    let mut roles: Vec<RiderRole> = names
        .iter()
        .map(|&name| {
            let mine = name == own;
            RiderRole {
                name: name.to_owned(),
                predicted: mine,
                controlled: mine,
                interpolated: !mine,
            }
        })
        .collect();
    roles.sort_by(|a, b| a.name.cmp(&b.name));
    roles
}

/// Wait until each listed client sees the expected roles, then check once more
/// after a settling period that nothing flips.
fn assert_roles(net: &mut Net, clients: &[(usize, &str)], names: &[&str]) {
    let settled = net.run_until(WAIT, |net| {
        clients
            .iter()
            .all(|&(i, own)| net.clients[i].rider_roles() == expected(own, names))
    });
    let seen: Vec<_> = clients
        .iter()
        .map(|&(i, own)| (own, net.clients[i].rider_roles()))
        .collect();
    assert!(settled, "roles never settled: {seen:#?}");
    net.run_server_ticks(120);
    for &(i, own) in clients {
        assert_eq!(net.clients[i].rider_roles(), expected(own, names));
        let id = net.clients[i].player_id().expect("own rider");
        assert_eq!(Some(id), net.server.player_id_named(own), "{own}'s id");
    }
}

#[test]
fn staggered_joins_rejoin_and_respawn_keep_ownership_per_client() {
    let _guard = serial();
    let mut net = Net::new(Impairment::NONE);

    let a = net.add_client_with("Ann", |_| {});
    assert!(playing(&mut net, &[a]));
    assert_roles(&mut net, &[(a, "Ann")], &["Ann"]);

    // Joins after Ann's rider already exists.
    net.run_server_ticks(60);
    let b = net.add_client_with("Bob", |_| {});
    assert!(playing(&mut net, &[b]));
    assert_roles(&mut net, &[(a, "Ann"), (b, "Bob")], &["Ann", "Bob"]);

    net.run_server_ticks(60);
    let c = net.add_client_with("Cy", |_| {});
    assert!(playing(&mut net, &[c]));
    let all = [(a, "Ann"), (b, "Bob"), (c, "Cy")];
    assert_roles(&mut net, &all, &["Ann", "Bob", "Cy"]);

    // The first joiner leaves and comes back: it is a late joiner now.
    net.clients[a].disconnect();
    assert!(net.run_until(WAIT, |net| net.server.human_names() == ["Bob", "Cy"]));
    assert_roles(&mut net, &[(b, "Bob"), (c, "Cy")], &["Bob", "Cy"]);
    let port = net.port();
    net.clients[a].connect_as(port, "Ann");
    assert!(playing(&mut net, &[a]));
    assert_roles(&mut net, &all, &["Ann", "Bob", "Cy"]);

    // A death and respawn changes nobody's role.
    let bob = net.server.player_id_named("Bob").expect("Bob's rider");
    net.server.kill_rider(&bob);
    assert!(net.run_until(WAIT, |net| !net.clients[b].rider_alive()));
    assert_roles(&mut net, &all, &["Ann", "Bob", "Cy"]);
}

/// A rider grinding another's trail names that rider in `Grinding`, and each
/// client reads it as its own entity for that rider: the grinder's client
/// (predicted) and the trail owner's (replicated, entity-mapped) alike.
#[test]
fn grinding_names_the_trail_owner_in_each_clients_world() {
    let _guard = serial();
    let mut net = Net::new(Impairment::NONE);
    let a = net.add_client_with("Ann", |_| {});
    let b = net.add_client_with("Bob", |_| {});
    assert!(playing(&mut net, &[a, b]));
    let ann = net.server.player_id_named("Ann").expect("Ann's rider");
    let bob = net.server.player_id_named("Bob").expect("Bob's rider");
    // Ann's trail runs along y = 0; Bob rides beside it, inside the grind range.
    net.server.place_rider(&ann, Vec2::new(0.0, 0.0), Vec2::X);
    net.server.set_trail(&ann, vec![Vec2::new(-700.0, 0.0)]);
    net.server
        .place_rider(&bob, Vec2::new(-600.0, 0.5 * shared::GRIND_RANGE), Vec2::X);

    let grinds_ann = |net: &mut Net, i: usize| {
        let ann_here = net.clients[i].rider_entity(&ann).expect("Ann seen");
        let grinding = net.clients[i].grinding_of(&bob).unwrap_or_default();
        grinding.right == Some(Contact::Trail(ann_here))
    };
    let seen = net.run_until(WAIT, |net| grinds_ann(net, a) && grinds_ann(net, b));
    let views: Vec<_> = [a, b]
        .iter()
        .map(|&i| net.clients[i].grinding_of(&bob))
        .collect();
    assert!(seen, "Bob's grind as Ann and Bob see it: {views:?}");
}

/// A rider's `Drive` reaches its owner only; its tick outputs (here the speed
/// multiplier) reach the others. Bob grinds Ann's trail, so his target speed
/// and speed multiplier rise above the defaults; Cy joins late.
#[test]
fn drive_goes_to_the_owner_and_tick_outputs_to_the_others() {
    let _guard = serial();
    let mut net = Net::new(Impairment::NONE);
    let a = net.add_client_with("Ann", |_| {});
    let b = net.add_client_with("Bob", |_| {});
    assert!(playing(&mut net, &[a, b]));
    let ann = net.server.player_id_named("Ann").expect("Ann's rider");
    let bob = net.server.player_id_named("Bob").expect("Bob's rider");
    net.server.place_rider(&ann, Vec2::new(0.0, 0.0), Vec2::X);
    net.server.set_trail(&ann, vec![Vec2::new(-700.0, 0.0)]);
    net.server
        .place_rider(&bob, Vec2::new(-600.0, 0.5 * shared::GRIND_RANGE), Vec2::X);

    let fast = shared::Drive::default().target_speed;
    let c = net.add_client_with("Cy", |_| {});
    assert!(playing(&mut net, &[c]));
    let sped_up = |net: &mut Net| {
        net.clients[b]
            .drive_of(&bob)
            .is_some_and(|d| d.target_speed > fast)
            && [a, c].iter().all(|&i| {
                net.clients[i]
                    .speed_of(&bob)
                    .is_some_and(|s| s.0 > shared::SpeedMult::base().0)
            })
    };
    assert!(
        net.run_until(WAIT, sped_up),
        "Bob's speed-up never showed on his client (Drive) and on the others (SpeedMult)"
    );
    // Settled: the others never got Bob's Drive, so they still read the default.
    net.run_server_ticks(30);
    for i in [a, c] {
        assert_eq!(
            net.clients[i].drive_of(&bob),
            Some(shared::Drive::default()),
            "client {i} must not receive Bob's Drive"
        );
    }
}

#[test]
fn simultaneous_udp_joins_keep_ownership() {
    let _guard = serial();
    let mut net = Net::new(Impairment::NONE);
    let a = net.add_client_with("Ann", |_| {});
    let b = net.add_client_with("Bob", |_| {});
    let c = net.add_client_with("Cy", |_| {});
    assert!(playing(&mut net, &[a, b, c]));
    assert_roles(
        &mut net,
        &[(a, "Ann"), (b, "Bob"), (c, "Cy")],
        &["Ann", "Bob", "Cy"],
    );
}

#[test]
fn simultaneous_joins_over_both_transports_keep_ownership() {
    for web_first in [false, true] {
        let _guard = serial();
        let mut net = Net::new_with_web(Impairment::NONE);
        let (udp, web) = if web_first {
            let web = net.add_web_client("Web");
            (net.add_client_with("Udp", |_| {}), web)
        } else {
            let udp = net.add_client_with("Udp", |_| {});
            (udp, net.add_web_client("Web"))
        };
        assert!(playing(&mut net, &[udp, web]));
        assert_roles(&mut net, &[(udp, "Udp"), (web, "Web")], &["Udp", "Web"]);
    }
}

#[test]
fn udp_and_webtransport_clients_each_own_only_their_rider() {
    let _guard = serial();
    let mut net = Net::new_with_web(Impairment::NONE);
    let udp = net.add_client_with("Udp", |_| {});
    assert!(playing(&mut net, &[udp]));
    let web = net.add_web_client("Web");
    assert!(playing(&mut net, &[web]));
    assert_roles(&mut net, &[(udp, "Udp"), (web, "Web")], &["Udp", "Web"]);
}
