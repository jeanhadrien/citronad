//! Arenas of any size: the bots' grid follows the arena (`bots::space::Grid`),
//! so bots play in large and non-square arenas, with the physics a scenario's
//! `[physics]` table sets, without panics and with rounds that end sensibly.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::collections::BTreeMap;

use bots::config::BotBuild;
use citronad_lab::{Lab, Scenario};
use scene::{Rider, Scene};
use shared::{EndRules, MatchRules, Respawn, RoundEnd, SimParams};

const TIME_LIMIT: u32 = 1800;
const ROUNDS: u32 = 2;

/// `n` bots (the builtin roster, cycled) playing last rider standing in
/// `arena`, with `physics`.
fn scenario(n: usize, arena: [f32; 2], physics: Option<SimParams>) -> Scenario {
    let roster = bots::roster::builtin().unwrap();
    let riders = (0..n)
        .map(|i| {
            let build: BotBuild = roster[i % roster.len()].clone();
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
        // Between two rounds: a break, a placement and a one-tick countdown.
        until: ROUNDS * (TIME_LIMIT + 3),
        arena: Some(arena),
        physics,
        seed: 11,
        rules: Some(MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: Some(TIME_LIMIT),
                last_standing: true,
                no_human_left: None,
            },
            rounds: ROUNDS,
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

/// Run `scenario` and check its rounds: all played, each between a moment and
/// its time limit, and the riders alive somewhere inside the arena.
fn play(scenario: &Scenario) -> Lab {
    let mut lab = Lab::new(scenario);
    lab.run(scenario.until, 0);
    assert_eq!(lab.rounds().len() as u32, ROUNDS, "{:?}", lab.rounds());
    for round in lab.rounds() {
        let length = round.end - round.start + 1;
        assert!(
            (120..=TIME_LIMIT + 1).contains(&length),
            "round {} lasted {length} ticks: {:?}",
            round.round,
            round.reason
        );
        assert!(
            matches!(round.reason, RoundEnd::TimeLimit | RoundEnd::LastStanding),
            "{:?}",
            round.reason
        );
    }
    let size = lab.size();
    for rider in lab.riders() {
        assert!(rider.position.is_finite());
        assert!(rider.position.x.abs() <= size.width * 0.5 + 1.0);
        assert!(rider.position.y.abs() <= size.height * 0.5 + 1.0);
    }
    lab
}

#[test]
fn bots_play_a_6000_by_3000_arena() {
    let scenario = scenario(6, [6000.0, 3000.0], None);
    let lab = play(&scenario);
    // The bots really rode: every one of them laid trail and looked around.
    assert!(lab.stats().iter().all(|s| !s.lifetimes.is_empty()));
}

#[test]
fn bots_play_a_wide_and_a_small_arena() {
    play(&scenario(5, [3000.0, 1400.0], None));
    play(&scenario(3, [900.0, 700.0], None));
}

#[test]
fn bots_play_a_12000_arena_with_other_physics() {
    let physics = SimParams {
        trail_max_length: 1500.0,
        ..SimParams::DEFAULT
    };
    let scenario = scenario(8, [12000.0, 12000.0], Some(physics));
    let lab = play(&scenario);
    assert_eq!(lab.params().trail_max_length, 1500.0);
}

#[test]
fn a_scenario_file_sets_the_physics_and_checks_its_keys() {
    let text = "until = 10\narena = [3000, 1500]\n[physics]\ntrail_max_length = 900.0\n\
                [[rider]]\nname = \"a\"\n";
    let scenario = Scenario::parse(text).unwrap();
    let lab = Lab::new(&scenario);
    assert_eq!(lab.params().trail_max_length, 900.0);
    assert_eq!(lab.params().base_speed, SimParams::DEFAULT.base_speed);
    assert_eq!((lab.size().width, lab.size().height), (3000.0, 1500.0));
    let typo = "[physics]\ntrail_max_lenght = 900.0\n[[rider]]\nname = \"a\"\n";
    assert!(Scenario::parse(typo).is_err());
}
