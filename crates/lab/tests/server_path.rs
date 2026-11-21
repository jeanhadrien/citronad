//! The server's drive path (`drive_with`): parallel looks and the work budget.
//! Decisions must not depend on the thread count.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::collections::BTreeMap;

use bots::config::BotBuild;
use scene::{Rider, Scene};
use shared::{MatchRules, Respawn};
use tron_zero_lab::{Lab, Scenario};

/// `n` bots (the builtin roster, cycled) free for all with respawns.
fn scenario(n: usize, budget: Option<u32>) -> Scenario {
    let roster = bots::roster::builtin().unwrap();
    let riders = (0..n)
        .map(|i| {
            let mut build: BotBuild = roster[i % roster.len()].clone();
            if let Some(units) = budget {
                build.tuning.budget.units = units;
            }
            Rider {
                name: format!("s{i}"),
                at: None,
                speed: 1.0,
                rubber: shared::BASE_RUBBER,
                trail: Vec::new(),
                script: BTreeMap::new(),
                bot: Some(build),
            }
        })
        .collect::<Vec<_>>();
    Scenario {
        until: 1500,
        arena: None,
        physics: None,
        seed: 7,
        rules: Some(MatchRules {
            respawn: Respawn::After(240),
            ..MatchRules::default()
        }),
        tier: None,
        respawn_after: vec![None; riders.len()],
        scene: Scene {
            walls: Vec::new(),
            riders,
        },
    }
}

/// (decision hash, looks per level) of a run on `threads` look threads.
fn play(scenario: &Scenario, threads: usize) -> (u64, [u64; 4]) {
    let mut lab = Lab::with_seed(scenario, scenario.seed).with_server_path(threads);
    lab.run(scenario.until, 0);
    (lab.decision_hash().value(), *lab.looks_by_level())
}

#[test]
fn decisions_do_not_depend_on_the_look_threads() {
    let scenario = scenario(12, None);
    let sequential = play(&scenario, 1);
    assert!(sequential.1.iter().sum::<u64>() > 1000, "the bots looked");
    for threads in [2, 5] {
        assert_eq!(play(&scenario, threads), sequential, "{threads} threads");
    }
}

#[test]
fn the_server_path_decides_like_drive() {
    let scenario = scenario(8, None);
    let mut lab = Lab::with_seed(&scenario, scenario.seed);
    lab.run(scenario.until, 0);
    assert_eq!(play(&scenario, 1).0, lab.decision_hash().value());
}

#[test]
fn a_work_budget_defers_looks_deterministically() {
    let off = play(&scenario(12, None), 1);
    // 1 unit: smaller than any look, so every cadence look waits its 2 ticks.
    let tight = scenario(12, Some(1));
    let on = play(&tight, 1);
    assert_ne!(on.0, off.0, "the budget changed when bots look");
    assert_eq!(play(&tight, 4), on, "and not with the threads");
    // Looks are held back, not dropped.
    let (looks_on, looks_off) = (on.1.iter().sum::<u64>(), off.1.iter().sum::<u64>());
    assert!(
        looks_on * 10 >= looks_off * 8,
        "{looks_on} looks with a budget, {looks_off} without"
    );
}

/// The server's `bot_plan` figure at 8 and 32 bots, on this machine: the whole
/// `drive_with` call of a tick that has looks (snapshot, atlas, looks), looks in
/// order and on 2 and 4 threads. Not a test: `cargo nextest run -p tron-zero-lab
/// --release --run-ignored only server_path_timing --no-capture`.
#[test]
#[ignore = "timing, prints a table"]
fn server_path_timing() {
    println!(
        "| bots | budget | look threads | ticks with looks | mean us | p50 us | p99 us | p99.9 us | worst us |"
    );
    println!("|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for (bots, budget, threads) in [
        (8, None, 1),
        (8, None, 2),
        (8, None, 4),
        (8, None, 1),
        (8, None, 2),
        (8, None, 4),
        (32, None, 1),
        (32, None, 2),
        (32, None, 4),
        (32, None, 1),
        (32, None, 2),
        (32, None, 4),
        (32, Some(80), 1),
        (32, Some(40), 1),
    ] {
        let mut scenario = scenario(bots, budget);
        scenario.until = 3600;
        let mut lab = Lab::with_seed(&scenario, scenario.seed).with_server_path(threads);
        lab.run(scenario.until, 0);
        let mut us: Vec<f64> = lab
            .tick_nanos()
            .iter()
            .skip(20)
            .filter(|&&n| n > 0)
            .map(|&n| f64::from(n) / 1000.0)
            .collect();
        us.sort_by(f64::total_cmp);
        let at = |q: f64| us[((us.len() as f64 * q) as usize).min(us.len() - 1)];
        println!(
            "| {bots} | {} | {threads} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
            budget.map_or("off".to_string(), |b| b.to_string()),
            us.len(),
            us.iter().sum::<f64>() / us.len() as f64,
            at(0.5),
            at(0.99),
            at(0.999),
            us[us.len() - 1]
        );
    }
}
