//! Every step of the shipped tutorial that has a solution is solvable and not trivial (idling and
//! its near misses do not pass); steps with
//! other riders play the same in every run, as the client's local game plays them
//! (`crates/scene/fixtures/riders.toml`, also run by `game::tutorial`).

use std::collections::BTreeMap;

use citronad_lab::tutorial::{play, scenario};
use citronad_lab::{EventKind, Lab};
use scene::Action;
use scene::step::{BUILTIN, Fail, PLAYER, RiderState, parse};

const RIDERS: &str = include_str!("../../scene/fixtures/riders.toml");

#[test]
fn every_shipped_solution_passes_and_idling_does_not() {
    for (i, step) in parse(BUILTIN).unwrap().iter().enumerate() {
        if step.solution.is_empty() {
            continue;
        }
        let n = i + 1;
        assert_eq!(play(step, &step.solution), Ok(()), "step {n}: the solution");
        assert!(play(step, &BTreeMap::new()).is_err(), "step {n}: idling");
        for (k, script) in step.must_fail.iter().enumerate() {
            assert!(play(step, script).is_err(), "step {n}: near miss {}", k + 1);
        }
    }
}

/// The solo ride (the solution) has to turn after the freeze would come, or the
/// guided ride could pass without it; and whichever way the player leaves the
/// freeze, the ride passes.
#[test]
fn a_freeze_comes_before_the_solution_and_either_turn_passes() {
    for (i, step) in parse(BUILTIN).unwrap().iter().enumerate() {
        let n = i + 1;
        let Some(pause) = &step.pause else {
            continue;
        };
        let mut lab = Lab::new(&scenario(step, &BTreeMap::new()));
        let frozen = (1..step.timeout).find(|_| {
            lab.step();
            let player = lab.rider(PLAYER).unwrap();
            let state = RiderState {
                alive: player.alive,
                position: player.position,
                colliding: player.colliding,
                rubber: player.rubber,
            };
            pause.due(&state, &step.physics)
        });
        let frozen = frozen.unwrap_or_else(|| panic!("step {n}: it never freezes"));
        let turn = *step.solution.keys().next().unwrap();
        assert!(
            frozen < turn,
            "step {n}: freezes at {frozen}, turns at {turn}"
        );
        for action in [Action::Left, Action::Right] {
            let out = BTreeMap::from([(frozen, action)]);
            assert_eq!(play(step, &out), Ok(()), "step {n}: {action:?}");
        }
    }
}

#[test]
fn scene_riders_play_the_same_in_every_run() {
    let steps = parse(RIDERS).unwrap();
    for (i, step) in steps.iter().enumerate() {
        let run = || {
            let mut lab = Lab::new(&scenario(step, &BTreeMap::new()));
            lab.run(step.timeout, 30);
            lab.events().to_vec()
        };
        assert_eq!(run(), run(), "step {}", i + 1);
    }
    // The scripted turn lands on placement tick 60, as on the server.
    let mut lab = Lab::new(&scenario(&steps[0], &BTreeMap::new()));
    lab.run(steps[0].timeout, 0);
    let turns: Vec<u32> = lab
        .events()
        .iter()
        .filter(|e| e.rider == "guide" && matches!(e.kind, EventKind::Turn { .. }))
        .map(|e| e.tick)
        .collect();
    assert_eq!(turns, [60]);
    let idle = BTreeMap::new();
    assert_eq!(play(&steps[1], &idle), Ok(()), "a kill on the laid trail");
    assert_eq!(
        play(&steps[2], &idle),
        Err(Fail::RiderDead("victim".into()))
    );
}
