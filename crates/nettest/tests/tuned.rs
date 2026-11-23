//! A room whose physics, arena and turn timing are not the defaults: the
//! client's sim runs with the server's values from its first tick, and its
//! predicted rider agrees with the server's through a round without extra
//! corrections.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::Duration;

use glam::Vec2;
use shared::protocol::TurnRejectReason;
use shared::{ArenaSize, NetParams, SimParams};
use tron_zero_nettest::analysis::{Fate, deliveries};
use tron_zero_nettest::server::TestServer;
use tron_zero_nettest::{LEFT, Net, RIGHT, serial, staircase};
use tron_zero_server::tuning::{MatchRulesDraft, MatchTuning};

const WAIT: Duration = Duration::from_secs(20);
/// Ticks between two scripted turns: 160 units at the tuned speed.
const SPACING: u32 = 40;
/// Even, so the staircase ends heading +x with the whole arena ahead of it.
const TURNS: usize = 6;

fn tuning() -> MatchTuning {
    let rules = TestServer::endless();
    MatchTuning {
        physics: SimParams {
            base_speed: 480.0,
            max_speed_mult: 2.5,
            grind_range: 60.0,
            base_rubber: 90.0,
            trail_max_length: 500.0,
            ..SimParams::DEFAULT
        },
        arena: ArenaSize {
            width: 3000.0,
            height: 2400.0,
        },
        turn_interval_secs: shared::MIN_TURN_INTERVAL_SECS,
        rules: MatchRulesDraft::from_rules(&rules, shared::TICK_HZ),
        fog: None,
        net: NetParams {
            queue_cap: 24,
            ..NetParams::DEFAULT
        },
    }
}

#[test]
fn a_client_runs_the_rooms_physics_from_its_first_tick_and_agrees_with_the_server() {
    let _guard = serial();
    let want = tuning();
    let values = (want.physics, want.arena, want.net);
    let mut net = Net::with_tuning(TestServer::endless(), want);
    assert_eq!(net.server.arena_values(), values);
    net.add_client();
    let ready = net.run_until(WAIT, |net| {
        let client = &mut net.clients[0];
        client.is_playing() && client.player_id().is_some() && client.rider_alive()
    });
    assert!(ready, "the client reaches Playing");
    let id = net.clients[0].player_id().unwrap();

    // The tick the client first simulated was already on the room's values:
    // it never ran on the defaults the arena is created with.
    assert_eq!(
        net.clients[0].arena_seen(),
        [values],
        "the client's sim saw other values than the server's"
    );

    // Lower left of the larger arena, heading +x, then settle (180 ticks of
    // riding are 720 units at the tuned speed).
    net.server
        .place_rider(&id, Vec2::new(-1400.0, -1000.0), Vec2::X);
    net.run_server_ticks(180);
    let from_tick = net.clients[0].tick();
    let rollbacks = net.clients[0].rollbacks();

    staircase(&mut net.clients[0], from_tick + 30, TURNS, SPACING);
    let done = net.run_until(Duration::from_secs(60), |net| {
        net.clients[0].scripted_remaining() == 0 && net.clients[0].pending_presses() == 0
    });
    assert!(done, "script did not finish");
    // Long enough for the last turn to be decided and acknowledged, far from
    // any wall.
    net.run_server_ticks(60);

    assert!(net.clients[0].rider_alive(), "the rider survived the round");
    assert_eq!(
        net.clients[0].rollbacks(),
        rollbacks,
        "turns on time under the room's physics need no correction"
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
        assert_eq!(predicted.direction, authoritative.direction, "tick {tick}");
        compared += 1;
    }
    assert!(compared > 100, "compared only {compared} ticks");

    // The trail cap is the room's: the same short trail on both sides.
    let server_trail = net.server.trail_of(&id).unwrap();
    let client_trail = net.clients[0].trail_of(&id).unwrap();
    assert_eq!(client_trail, server_trail);
    let head = net.clients[0].rider_position().unwrap();
    let mut points = Vec::new();
    server_trail.points_f32_into(head, values.0.trail_max_length, &mut points);
    let length = shared::polyline::length(&points);
    assert!(
        length <= values.0.trail_max_length + 1e-2 && length > 400.0,
        "{length}"
    );
    // And the walls are the room's arena's.
    assert_eq!(net.clients[0].walls(), shared::arena_walls(3000.0, 2400.0));
    assert_eq!(net.clients[0].arena_seen().len(), 1);
}

/// Two last-standing rounds with a 100-tick break, so a proposal made during
/// round 1 lands in the break before round 2.
fn two_rounds() -> shared::MatchRules {
    shared::MatchRules {
        respawn: shared::Respawn::Never,
        end: shared::EndRules {
            time_limit: None,
            last_standing: true,
            no_human_left: Some(0),
        },
        rounds: 2,
        intermission: 100,
        final_intermission: 100,
        needs_human: true,
    }
}

#[test]
fn nonsense_values_apply_at_the_break_and_the_server_keeps_running() {
    use shared::MatchPhase;

    let _guard = serial();
    let rules = two_rounds();
    let base = MatchTuning {
        rules: MatchRulesDraft::from_rules(&rules, shared::TICK_HZ),
        ..MatchTuning::default()
    };
    let mut net = Net::with_tuning(rules, base.clone());
    let ann = net.add_client_with("Ann", |_| {});
    let bob = net.add_client_with("Bob", |_| {});
    let started = net.run_until(WAIT, |net| {
        [ann, bob].iter().all(|&i| {
            net.clients[i].rider_alive()
                && net.clients[i]
                    .match_status()
                    .is_some_and(|s| s.phase == MatchPhase::Playing && s.round == 1)
        })
    });
    assert!(started, "round 1 starts with both riders alive");

    // A zero rubber approach (riders stall at once), no spawn clearance, a
    // 10 x 10 arena.
    let mut nonsense = base.clone();
    nonsense.physics.rubber_approach_per_sec = 0.0;
    nonsense.physics.spawn_clearance = 0.0;
    nonsense.arena = ArenaSize {
        width: 10.0,
        height: 10.0,
    };
    net.server.propose(nonsense.clone());
    net.run_server_ticks(10);
    assert_eq!(
        net.server.arena_values().0,
        SimParams::DEFAULT,
        "a round is never retuned under its riders"
    );

    // The round ends; the break applies the values as given.
    let bob_id = net.clients[bob].player_id().unwrap();
    net.server.kill_rider(&bob_id);
    let landed = net.run_until(WAIT, |net| net.server.arena_values().1 == nonsense.arena);
    assert!(landed, "the break applies the proposal");
    let (sim, size, _) = net.server.arena_values();
    assert_eq!((sim, size), (nonsense.physics, nonsense.arena));

    // The next round runs on them, and the server and the links outlive it.
    let from = net.server.tick();
    net.run_server_ticks(400);
    assert!(net.server.tick() >= from + 400, "the server keeps ticking");
    assert_eq!(net.server.link_count(), 2);
    assert!(net.clients[ann].is_playing() && net.clients[bob].is_playing());
    // Both clients saw the nonsense arrive on the Arena.
    assert_eq!(
        net.clients[ann].arena_seen().last().map(|v| v.1),
        Some(nonsense.arena)
    );
}

/// The turn queue reads the room's late window: a turn that the default
/// window of 12 ticks would still run is rejected under 6, and what runs is
/// never later than 6.
#[test]
fn the_turn_verdicts_follow_the_rooms_late_window() {
    const WINDOW: u32 = 6;
    let _guard = serial();
    let rules = TestServer::endless();
    let tuning = MatchTuning {
        rules: MatchRulesDraft::from_rules(&rules, shared::TICK_HZ),
        net: NetParams {
            late_window_ticks: WINDOW,
            ..NetParams::DEFAULT
        },
        ..MatchTuning::default()
    };
    let mut net = Net::with_tuning(rules, tuning);
    net.add_client();
    let ids = net.join_and_settle();
    assert_eq!(net.server.arena_values().2.late_window_ticks, WINDOW);
    assert_eq!(
        net.clients[0]
            .arena_seen()
            .last()
            .map(|v| v.2.late_window_ticks),
        Some(WINDOW),
        "the client reads the same room value"
    );

    let t0 = net.clients[0].tick() + 30;
    for (i, key) in [LEFT, RIGHT, LEFT].into_iter().enumerate() {
        net.clients[0].schedule(t0 + 80 * i as u32, key);
    }
    // Press 1 arrives about 9 ticks late: inside the default window, past 6.
    for (tick, extra_ms) in [(t0 + 70, 95), (t0 + 150, 0)] {
        net.run_until(WAIT, |net| net.clients[0].tick() >= tick);
        net.set_uplink_latency(Duration::from_millis(extra_ms));
    }
    let done = net.run_until(Duration::from_secs(60), |net| {
        net.clients[0].scripted_remaining() == 0 && net.clients[0].pending_presses() == 0
    });
    assert!(done, "script did not finish");
    net.run_server_ticks(150);

    let (_, link) = net.server.rider(&ids[0]).expect("rider");
    let log = deliveries(&net.server, Some(link));
    let fates: Vec<_> = log.iter().map(|d| (d.fate, d.lateness())).collect();
    assert_eq!(log.len(), 3, "{fates:?}");
    assert_eq!(
        log[1].fate,
        Fate::Rejected(TurnRejectReason::TooLate),
        "{fates:?}"
    );
    for delivery in [&log[0], &log[2]] {
        let lateness = delivery.lateness().expect("applied");
        assert!(
            matches!(delivery.fate, Fate::Applied { .. }) && lateness <= i64::from(WINDOW),
            "{fates:?}"
        );
    }
}
