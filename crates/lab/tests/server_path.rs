//! The server's drive path (`drive_with`): parallel looks and the work budget.
//! Decisions must not depend on the thread count.

#![allow(clippy::unwrap_used, clippy::expect_used)]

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
