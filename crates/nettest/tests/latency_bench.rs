//! Frame-paced real-time UDP latency benchmark across realistic link profiles.
//!
//! Run with:
//! `cargo test -p citronad-nettest --test latency_bench -- --ignored --nocapture`

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::{Duration, Instant};

use glam::Vec2;
use shared::protocol::TurnRejectReason;

use citronad_nettest::analysis::{Fate, deliveries};
use citronad_nettest::{Impairment, LEFT, Net, ProxyConfig, RIGHT, TestClient, serial};

/// Odd turn spacing so turns sample both ticks of 60 fps double-tick frames
/// and all phases of 144 fps frames without aliasing.
const TURN_SPACING_TICKS: u32 = 17;
/// 22 horizontal waves (88 turns) + corner (1) + 10 vertical waves (40) + exit turn (1) = 130 turns (~19 s).
const HORIZONTAL_WAVES: usize = 22;
const VERTICAL_WAVES: usize = 10;
const EXPECTED_TURNS: usize = HORIZONTAL_WAVES * 4 + 1 + VERTICAL_WAVES * 4 + 1;

const SEED_A_BASE: u64 = 0xA11C_E000_0001;
const SEED_B_BASE: u64 = 0xB0B0_0000_0002;

struct Profile {
    label: &'static str,
    impairment: Impairment,
    seed_offset: u64,
}

const PROFILES: &[Profile] = &[
    Profile {
        label: "60ms ±2ms 0%",
        impairment: Impairment::new(60, 2, 0.0),
        seed_offset: 1,
    },
    Profile {
        label: "60ms ±10ms 0%",
        impairment: Impairment::new(60, 10, 0.0),
        seed_offset: 2,
    },
    Profile {
        label: "100ms ±20ms 1%",
        impairment: Impairment::new(100, 20, 0.01),
        seed_offset: 3,
    },
];

const FPS_LIST: &[f64] = &[144.0, 60.0];

struct BenchRow {
    profile: &'static str,
    fps: f64,
    gap_mean_ms: f64,
    gap_p95_ms: f64,
    lead_p50: i64,
    lead_p05: i64,
    late: usize,
    total: usize,
    b_starved: u64,
    b_frames: u64,
    delay_join: u16,
    delay_end: u16,
}

/// Schedule 130 turns for Client A starting from `(-650, -420)` heading `+X`.
/// Uses non-intersecting square waves (`L, R, R, L` east, then `R, L, L, R`
/// north) with >= 21 units between parallel legs (above `GRIND_RANGE`) and
/// >= 130 units clearance from all walls and Rider B's north lane.
fn schedule_rider_a(client: &mut TestClient, first_tick: u32) {
    let mut tick = first_tick;
    for _ in 0..HORIZONTAL_WAVES {
        for key in [LEFT, RIGHT, RIGHT, LEFT] {
            client.schedule(tick, key);
            tick += TURN_SPACING_TICKS;
        }
    }
    // Clear the final east wave before turning north.
    tick += TURN_SPACING_TICKS;
    client.schedule(tick, LEFT);
    tick += TURN_SPACING_TICKS * 2;
    for _ in 0..VERTICAL_WAVES {
        for key in [RIGHT, LEFT, LEFT, RIGHT] {
            client.schedule(tick, key);
            tick += TURN_SPACING_TICKS;
        }
    }
    // Turn east for the tail drain so A never enters B's north lane.
    tick += TURN_SPACING_TICKS;
    client.schedule(tick, RIGHT);
}

/// Schedule a clockwise rectangle in the north strip (`y ∈ [280, 460]`) with
/// perimeter ~2660 units (> `TRAIL_MAX_LENGTH`), keeping Rider B alive and
/// completely clear of Rider A for > 25 s.
fn schedule_rider_b(client: &mut TestClient, start_tick: u32) {
    let t1 = start_tick + 920;
    let t2 = t1 + 144;
    let t3 = t2 + 920;
    let t4 = t3 + 144;
    for tick in [t1, t2, t3, t4] {
        client.schedule(tick, RIGHT);
    }
}

/// Record any newly rendered 90° corners from B's `interpolated_points`.
fn record_new_corners(points: &[Vec2], now: Instant, seen: &mut Vec<(Vec2, Instant)>) {
    if points.len() < 3 {
        return;
    }
    for i in 1..points.len() - 1 {
        let prev = points[i - 1];
        let curr = points[i];
        let next = points[i + 1];
        let v_in = curr - prev;
        let v_out = next - curr;
        if v_in.length_squared() < 1e-6 || v_out.length_squared() < 1e-6 {
            continue;
        }
        if v_in.normalize().dot(v_out.normalize()).abs() > 0.1 {
            continue;
        }
        if seen.iter().any(|(p, _)| p.distance(curr) < 0.25) {
            continue;
        }
        seen.push((curr, now));
    }
}

fn percentile_f64(values: &[f64], q: f64) -> f64 {
    assert!(!values.is_empty());
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let idx = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[idx]
}

fn percentile_i64(values: &[i64], q: f64) -> i64 {
    assert!(!values.is_empty());
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[idx]
}

fn run_case(profile: &Profile, fps: f64) -> BenchRow {
    let mut net = Net::new(Impairment::NONE);
    let proxy = ProxyConfig::symmetric(profile.impairment);
    net.add_proxied_client("A", proxy, SEED_A_BASE + profile.seed_offset, Some(fps));
    net.add_proxied_client("B", proxy, SEED_B_BASE + profile.seed_offset, Some(fps));

    let joined = net.run_until(Duration::from_secs(15), |net| {
        net.clients
            .iter_mut()
            .all(|c| c.is_playing() && c.player_id().is_some() && c.rider_alive())
    });
    assert!(
        joined,
        "clients did not join for {} @ {fps} fps",
        profile.label
    );

    let delay_join = net.clients[0].input_delay();
    let id_a = net.clients[0].player_id().expect("A player id");
    let id_b = net.clients[1].player_id().expect("B player id");
    let link_a = net.server.rider(&id_a).expect("server rider A").1;

    // Settle link clocks and replication before starting the timed run.
    let start_a = Vec2::new(-650.0, -420.0);
    let start_b = Vec2::new(-650.0, 460.0);
    net.server.place_rider(&id_a, start_a, Vec2::X);
    net.server.place_rider(&id_b, start_b, Vec2::X);
    net.run_server_ticks(180);

    // Reset to clean straight trails and let B's interpolation catch up.
    net.server.place_rider(&id_a, start_a, Vec2::X);
    net.server.place_rider(&id_b, start_b, Vec2::X);
    net.run_server_ticks(40);

    let a_turn_offset = net.clients[0].trace().turn_times.len();
    let first_tick_a = net.clients[0].tick() + 10;
    let first_tick_b = net.clients[1].tick() + 10;
    schedule_rider_a(&mut net.clients[0], first_tick_a);
    schedule_rider_b(&mut net.clients[1], first_tick_b);

    let mut prev_b_frames = net.clients[1].frames();
    let mut b_frames = 0u64;
    let mut b_starved = 0u64;
    let mut b_corners: Vec<(Vec2, Instant)> = Vec::new();
    if let Some(points) = net.clients[1].interpolated_points(&id_a) {
        record_new_corners(&points, Instant::now(), &mut b_corners);
    }
    let baseline_corners = b_corners.len();

    let mut drain_until: Option<u32> = None;
    let finished = net.run_until(Duration::from_secs(45), |net| {
        if net.clients[1].frames() != prev_b_frames {
            prev_b_frames = net.clients[1].frames();
            let now = Instant::now();
            b_frames += 1;
            if net.clients[1]
                .snapshot_lead(&id_a)
                .is_none_or(|lead| lead <= 0.0)
            {
                b_starved += 1;
            }
            if let Some(points) = net.clients[1].interpolated_points(&id_a) {
                record_new_corners(&points, now, &mut b_corners);
            }
        }
        match drain_until {
            None => {
                if net.clients[0].scripted_remaining() == 0 && net.clients[0].pending_presses() == 0
                {
                    drain_until = Some(net.server.tick() + 120);
                }
                false
            }
            Some(target) => net.server.tick() >= target,
        }
    });
    assert!(
        finished,
        "run did not finish in time for {} @ {fps} fps",
        profile.label
    );

    let delay_end = net.clients[0].input_delay();
    assert!(
        net.server.rider_alive(&id_a),
        "rider A died during {} @ {fps} fps",
        profile.label
    );
    assert!(
        net.server.rider_alive(&id_b),
        "rider B died during {} @ {fps} fps",
        profile.label
    );

    let log = deliveries(&net.server, Some(link_a));
    assert_eq!(
        log.len(),
        EXPECTED_TURNS,
        "expected {EXPECTED_TURNS} logged turns for A on {} @ {fps} fps, got {}",
        profile.label,
        log.len()
    );

    let leads: Vec<i64> = log
        .iter()
        .filter_map(|d| d.arrival_offset().map(|offset| -offset))
        .collect();
    let late = log
        .iter()
        .filter(|d| {
            d.lateness().is_some_and(|l| l > 0)
                || matches!(d.fate, Fate::Rejected(TurnRejectReason::TooLate))
        })
        .count();

    let a_turn_times = &net.clients[0].trace().turn_times[a_turn_offset..];
    let rendered_corners = &b_corners[baseline_corners..];
    let applied: Vec<(usize, u32)> = log
        .iter()
        .filter_map(|d| match d.fate {
            Fate::Applied { tick } => Some((d.seq as usize, tick)),
            _ => None,
        })
        .collect();
    assert_eq!(
        rendered_corners.len(),
        applied.len(),
        "B rendered {} corners vs {} applied on server ({} @ {fps} fps)",
        rendered_corners.len(),
        applied.len(),
        profile.label
    );

    let mut gaps_ms = Vec::with_capacity(applied.len());
    for (&(seq_idx, server_tick), &(b_pos, b_time)) in applied.iter().zip(rendered_corners) {
        let server_pos = net
            .server
            .trace()
            .0
            .get(&(id_a.clone(), server_tick))
            .expect("server tick recorded")
            .position
            .as_vec2();
        assert!(
            b_pos.distance(server_pos) < 5.0,
            "corner mismatch at seq {seq_idx}: B={b_pos:?}, server={server_pos:?}"
        );
        let a_time = a_turn_times
            .get(seq_idx)
            .expect("local turn time recorded")
            .1;
        gaps_ms.push(b_time.saturating_duration_since(a_time).as_secs_f64() * 1000.0);
    }

    let gap_mean_ms = gaps_ms.iter().sum::<f64>() / gaps_ms.len() as f64;
    let gap_p95_ms = percentile_f64(&gaps_ms, 0.95);
    let lead_p50 = percentile_i64(&leads, 0.50);
    let lead_p05 = percentile_i64(&leads, 0.05);

    let row = BenchRow {
        profile: profile.label,
        fps,
        gap_mean_ms,
        gap_p95_ms,
        lead_p50,
        lead_p05,
        late,
        total: log.len(),
        b_starved,
        b_frames,
        delay_join,
        delay_end,
    };
    println!(
        "[done] {:<14} @ {:>3.0} fps | A->B gap mean={:>5.1}ms p95={:>5.1}ms | A lead p50={:>+3}tk p05={:>+3}tk | late={:>5.1}% ({:>3}/{}) | B starve={:>5.2}% ({}/{}) | input_delay={}->{}",
        row.profile,
        row.fps,
        row.gap_mean_ms,
        row.gap_p95_ms,
        row.lead_p50,
        row.lead_p05,
        100.0 * row.late as f64 / row.total as f64,
        row.late,
        row.total,
        100.0 * row.b_starved as f64 / row.b_frames as f64,
        row.b_starved,
        row.b_frames,
        row.delay_join,
        row.delay_end,
    );
    row
}

#[test]
#[ignore = "real-time frame-paced UDP latency benchmark; takes about two minutes"]
fn frame_paced_udp_latency_benchmark() {
    let _guard = serial();
    let mut rows = Vec::new();
    for profile in PROFILES {
        for &fps in FPS_LIST {
            rows.push(run_case(profile, fps));
        }
    }

    println!();
    println!(
        "| Profile | FPS | A->B gap mean (ms) | A->B gap p95 (ms) | A lead p50 (tk) | A lead p05 (tk) | A late | B starve | A input_delay (join->end) |"
    );
    println!("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |");
    for r in &rows {
        let late_pct = 100.0 * r.late as f64 / r.total as f64;
        let starve_pct = 100.0 * r.b_starved as f64 / r.b_frames as f64;
        println!(
            "| {} | {:.0} | {:.1} | {:.1} | {:+} | {:+} | {:.1}% ({}/{}) | {:.2}% | {} -> {} |",
            r.profile,
            r.fps,
            r.gap_mean_ms,
            r.gap_p95_ms,
            r.lead_p50,
            r.lead_p05,
            late_pct,
            r.late,
            r.total,
            starve_pct,
            r.delay_join,
            r.delay_end,
        );
    }
}
