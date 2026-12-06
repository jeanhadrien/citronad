//! Server figures for the performance overlay over real UDP loopback: a
//! client at the `Full` level subscribes (on connect, or when it reaches the
//! level) and gets `ServerFigures` about once a second; leaving the level
//! unsubscribes and they stop; a client that never subscribes gets none.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::{Duration, Instant};

use citronad_client_core::settings::OverlayLevel;
use citronad_nettest::{Impairment, Net, serial};

const WAIT: Duration = Duration::from_secs(15);
/// Long enough to count a few one-second periods.
const WINDOW: Duration = Duration::from_secs(4);
/// A figure already in flight when the client unsubscribes may still land.
const GRACE: Duration = Duration::from_millis(500);

/// Step the net for `span` regardless of state.
fn run_for(net: &mut Net, span: Duration) {
    let start = Instant::now();
    net.run_until(span + Duration::from_secs(1), |_| start.elapsed() >= span);
}

#[test]
fn full_overlay_gets_figures_about_once_a_second_until_it_leaves() {
    let _guard = serial();
    let mut net = Net::new(Impairment::NONE);
    let ann = net.add_client_with("Ann", |c| c.set_overlay(OverlayLevel::Full));
    let bob = net.add_client_with("Bob", |_| {});
    let ready = net.run_until(WAIT, |net| {
        net.clients
            .iter_mut()
            .all(|c| c.is_playing() && c.rider_alive())
    });
    assert!(ready, "both clients join");

    // Subscribed on connect: figures arrive and describe this server.
    assert!(
        net.run_until(WAIT, |net| net.clients[ann].server_figures().is_some()),
        "no figures for the subscribed client"
    );
    assert_eq!(net.server.figure_subscribers(), 1);
    let before = net.clients[ann].figure_arrivals();
    run_for(&mut net, WINDOW);
    let arrived = net.clients[ann].figure_arrivals() - before;
    assert!(
        (2..=6).contains(&arrived),
        "{arrived} figures in {WINDOW:?}, expected about one a second"
    );
    let figures = net.clients[ann].server_figures().unwrap();
    assert_eq!(figures.humans, 2, "{figures:?}");
    assert!(figures.loss_bp <= 10_000, "{figures:?}");
    assert!(figures.tick_p99_us >= figures.tick_p50_us, "{figures:?}");
    assert!(
        figures.bytes_out_per_sec > 0 && figures.packets_out_per_sec > 0,
        "replication counted: {figures:?}"
    );
    assert!(
        figures.bytes_in_per_sec > 0,
        "heartbeats counted: {figures:?}"
    );
    assert_eq!(
        net.clients[bob].figure_arrivals(),
        0,
        "Bob never subscribed"
    );

    // Leaving Full unsubscribes: the figures disappear at once and stop.
    net.clients[ann].set_overlay(OverlayLevel::Net);
    net.step();
    assert_eq!(net.clients[ann].server_figures(), None);
    assert!(
        net.run_until(WAIT, |net| net.server.figure_subscribers() == 0),
        "the server still has a subscriber"
    );
    run_for(&mut net, GRACE);
    let stopped = net.clients[ann].figure_arrivals();
    run_for(&mut net, WINDOW);
    assert_eq!(
        net.clients[ann].figure_arrivals(),
        stopped,
        "figures kept coming after the unsubscribe"
    );

    // Reaching Full again while connected subscribes again.
    net.clients[ann].set_overlay(OverlayLevel::Full);
    assert!(
        net.run_until(WAIT, |net| net.clients[ann].server_figures().is_some()),
        "no figures after subscribing again"
    );
    assert_eq!(
        net.clients[bob].figure_arrivals(),
        0,
        "Bob never subscribed"
    );
}
