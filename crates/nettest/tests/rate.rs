//! A session at another tick rate: a 60 Hz server and client agree without
//! corrections, and a client at another rate is refused with the reason.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::Duration;

use tron_zero_client::connection::ConnectionPhase;
use tron_zero_nettest::{Net, serial, staircase};

const WAIT: Duration = Duration::from_secs(20);
const SIXTY: f64 = 60.0;
/// Ticks between two scripted turns at 60 Hz (a second).
const SPACING: u32 = 60;
const TURNS: usize = 4;

#[test]
fn a_60_hz_session_plays_without_corrections() {
    let _guard = serial();
    let mut net = Net::at_rate(SIXTY);
    net.add_client_at_rate(SIXTY);
    let ids = net.join_and_settle();
    let id = ids[0].clone();
    // Settling took 3 s here (180 ticks): ride from the start again.
    net.server
        .place_rider(&id, glam::Vec2::new(-1000.0, -1000.0), glam::Vec2::X);
    net.run_server_ticks(30);
    let from_tick = net.clients[0].tick();
    let rollbacks = net.clients[0].rollbacks();

    staircase(&mut net.clients[0], from_tick + 30, TURNS, SPACING);
    let done = net.run_until(Duration::from_secs(60), |net| {
        net.clients[0].scripted_remaining() == 0 && net.clients[0].pending_presses() == 0
    });
    assert!(done, "script did not finish");
    net.run_server_ticks(60);

    assert!(net.clients[0].rider_alive(), "the rider survived");
    assert_eq!(
        net.clients[0].rollbacks(),
        rollbacks,
        "turns on time at 60 Hz need no correction"
    );
    let mut compared = 0;
    for (tick, predicted) in net.clients[0].trace().history.range(from_tick..) {
        let Some(authoritative) = net.server.trace().0.get(&(id.clone(), *tick)) else {
            continue;
        };
        assert!(
            predicted.position.distance(authoritative.position) < 1e-2,
            "tick {tick}: client {:?} vs server {:?}",
            predicted.position,
            authoritative.position
        );
        compared += 1;
    }
    assert!(compared > 100, "compared only {compared} ticks");
}

#[test]
fn a_client_at_another_rate_is_refused_with_the_servers_rate() {
    let _guard = serial();
    let mut net = Net::at_rate(SIXTY);
    let stale = net.add_client_at_rate(shared::TICK_HZ);
    let refused = net.run_until(WAIT, |net| {
        net.clients[stale].session().status.contains("60 Hz")
    });
    assert!(
        refused,
        "no explicit refusal; status: {}",
        net.clients[stale].session().status
    );
    assert!(net.server.player_ids().is_empty(), "no rider for it");
    assert!(net.run_until(WAIT, |net| {
        net.clients[stale].phase() == ConnectionPhase::Offline && net.server.link_count() == 0
    }));
}

#[test]
fn a_client_switched_to_60_hz_before_connecting_joins_a_60_hz_room() {
    let _guard = serial();
    let mut net = Net::at_rate(SIXTY);
    // Built at the compiled rate, then switched as "Restart room" does.
    let client = net.add_client_with("Player", |client| {
        let rate = tron_zero_client::set_tick_rate(client.app.world_mut(), SIXTY);
        assert_eq!(rate.hz(), SIXTY);
    });
    let ids = net.join_and_settle();
    assert_eq!(ids.len(), 1);
    let rollbacks = net.clients[client].rollbacks();
    net.run_server_ticks(120);
    assert!(net.clients[client].rider_alive() || net.clients[client].is_playing());
    assert!(
        net.clients[client].rollbacks() <= rollbacks + 1,
        "a rider on its own needs no corrections"
    );
}
