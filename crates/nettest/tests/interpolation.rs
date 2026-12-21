//! Opponents slide between snapshots on a link with real latency.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use glam::Vec2;

use citronad_nettest::{Impairment, Net, lane_start, serial};

/// Share of frames that must have a snapshot to slide towards. Not all of
/// them: the harness runs on wall-clock time with random jitter.
const MIN_SLIDING: f32 = 0.9;

#[test]
fn an_opponent_has_a_next_snapshot_to_slide_towards_at_60_ms_rtt() {
    let _guard = serial();
    let mut net = Net::new(Impairment::new(60, 2, 0.0));
    net.add_client();
    net.add_client();
    let ids = net.join_and_settle();
    // Let the clock follow the measured round trip, then ride from the start.
    net.run_server_ticks(240);
    for (lane, id) in ids.iter().enumerate() {
        net.server.place_rider(id, lane_start(lane), Vec2::X);
    }
    net.run_server_ticks(60);

    let (mut frames, mut sliding) = (0u32, 0u32);
    let end = net.server.tick() + 240;
    while net.server.tick() < end {
        net.step();
        let lead = net.clients[0]
            .snapshot_lead(&ids[1])
            .expect("the opponent has confirmed snapshots");
        frames += 1;
        sliding += u32::from(lead > 0.0);
    }
    let share = sliding as f32 / frames as f32;
    println!("sliding on {:.1}% of {frames} frames", share * 100.0);
    assert!(
        share >= MIN_SLIDING,
        "the opponent held still on {:.1}% of frames",
        (1.0 - share) * 100.0
    );
}
