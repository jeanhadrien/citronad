//! The shipped tutorial: its steps can be passed, idling and near misses do
//! not pass, and it plays the same in every run. The last step is tuned by hand
//! and only checked to be set up.

use citronad_lab::tutorial::Tutorial;
use game::api::BannerKind;
use shared::{PlayerInput, Pose, TICK_HZ, Turn};

/// Turns of one ride: seconds from the placement and the turn.
type Moves = &'static [(f64, Turn)];

/// The solutions of steps 1, 2 (ridden alone) and 3.
const STEERING: Moves = &[(2.0, Turn::Left), (4.67, Turn::Right)];
const RUBBER: Moves = &[(2.2, Turn::Left)];
const CUT_OFF: Moves = &[(4.3, Turn::Left)];

fn ticks(secs: f64) -> u32 {
    (secs * TICK_HZ).round() as u32
}

fn turn(turn: Turn) -> PlayerInput {
    PlayerInput {
        turn,
        ..PlayerInput::default()
    }
}

/// Read the message on screen and go on.
fn read(game: &mut Tutorial) {
    for _ in 0..ticks(5.0) {
        if game.hud().input_ready && game.hud().prompt.is_some() {
            game.tick(PlayerInput {
                brake: true,
                ..PlayerInput::default()
            });
            game.tick(PlayerInput::default());
            assert!(game.hud().message.is_none(), "{:?}", game.hud());
            return;
        }
        game.tick(PlayerInput::default());
    }
    panic!("no message to read: {:?}", game.hud());
}

/// Ride with `moves` until the result, leaving a freeze with `escape`. Returns
/// the result and the ride tick of the freeze, if one came.
fn ride(game: &mut Tutorial, moves: Moves, escape: Turn) -> (BannerKind, Option<u32>) {
    let mut frozen = None;
    for _ in 0..ticks(70.0) {
        if let Some(result) = game.result() {
            return (result, frozen);
        }
        let hud = game.hud();
        let input = if hud.message.is_some() {
            frozen.get_or_insert(game.ride_tick());
            if hud.input_ready {
                turn(escape)
            } else {
                PlayerInput::default()
            }
        } else {
            let now = game.ride_tick();
            moves
                .iter()
                .find(|(secs, _)| ticks(*secs) == now)
                .map_or_else(PlayerInput::default, |&(_, side)| turn(side))
        };
        game.tick(input);
    }
    panic!("the ride is never decided: {:?}", game.hud());
}

/// Read, ride, and wait for the next message (or the end).
fn attempt(game: &mut Tutorial, moves: Moves, escape: Turn) -> (BannerKind, Option<u32>) {
    read(game);
    let out = ride(game, moves, escape);
    for _ in 0..ticks(5.0) {
        if game.hud().message.is_some() {
            return out;
        }
        game.tick(PlayerInput::default());
    }
    panic!("nothing follows the result: {:?}", game.hud());
}

fn step(game: &Tutorial) -> u32 {
    game.hud().step.map_or(0, |(n, _)| n)
}

/// A tutorial at the message of step `n`, the ones before passed.
fn at(n: u32) -> Tutorial {
    let mut game = Tutorial::new();
    let rides = [STEERING, &[], RUBBER, CUT_OFF];
    let steps_before = [0, 1, 3, 4];
    for moves in &rides[..steps_before[n as usize - 1]] {
        assert_eq!(attempt(&mut game, moves, Turn::Left).0, BannerKind::Pass);
    }
    game.tick(PlayerInput::default());
    assert_eq!(step(&game), n, "{:?}", game.hud());
    game
}

#[test]
fn steps_one_to_three_pass_with_their_solutions() {
    let mut game = at(4);
    assert_eq!(step(&game), 4);
    assert_eq!(
        game.poses().len(),
        3,
        "the corridor's two guides are placed"
    );
    // Idling in the corridor crashes and says how to do better.
    assert_eq!(attempt(&mut game, &[], Turn::Left).0, BannerKind::Fail);
    assert_eq!(step(&game), 4);
}

#[test]
fn idling_fails_every_step_that_needs_a_move() {
    for n in [1, 3] {
        let mut game = at(n);
        assert_eq!(attempt(&mut game, &[], Turn::Left).0, BannerKind::Fail);
        assert_eq!(step(&game), n);
    }
    // Step 2 alone: nobody turns away from the wall.
    let mut game = at(2);
    assert_eq!(attempt(&mut game, &[], Turn::Left).0, BannerKind::Pass);
    assert_eq!(attempt(&mut game, &[], Turn::Left).0, BannerKind::Fail);
}

#[test]
fn near_misses_do_not_pass() {
    let mut game = at(1);
    let early: Moves = &[(2.0, Turn::Left)];
    assert_eq!(attempt(&mut game, early, Turn::Left).0, BannerKind::Fail);
    // Before the wall, a turn costs no rubber and proves nothing.
    let mut game = at(2);
    assert_eq!(attempt(&mut game, &[], Turn::Left).0, BannerKind::Pass);
    let before_contact: Moves = &[(1.8, Turn::Left)];
    assert_eq!(
        attempt(&mut game, before_contact, Turn::Left).0,
        BannerKind::Fail
    );
    let mut game = at(3);
    let too_early: Moves = &[(2.5, Turn::Left)];
    assert_eq!(
        attempt(&mut game, too_early, Turn::Left).0,
        BannerKind::Fail
    );
}

#[test]
fn the_freeze_comes_before_the_solo_turn_and_either_turn_passes() {
    for escape in [Turn::Left, Turn::Right] {
        let mut game = at(2);
        let (result, frozen) = attempt(&mut game, &[], escape);
        assert_eq!(result, BannerKind::Pass, "{escape:?}");
        let frozen = frozen.expect("the guided ride freezes");
        assert!(frozen < ticks(RUBBER[0].0), "freezes at {frozen}");
        let (result, frozen) = attempt(&mut game, RUBBER, escape);
        assert_eq!((result, frozen), (BannerKind::Pass, None), "alone");
    }
}

#[test]
fn three_failed_solo_rides_bring_the_freeze_back() {
    let mut game = at(2);
    assert_eq!(attempt(&mut game, &[], Turn::Left).0, BannerKind::Pass);
    for _ in 0..3 {
        let (result, frozen) = attempt(&mut game, &[], Turn::Left);
        assert_eq!((result, frozen), (BannerKind::Fail, None));
    }
    let (result, frozen) = attempt(&mut game, &[], Turn::Left);
    assert_eq!(result, BannerKind::Pass);
    assert!(frozen.is_some());
}

#[test]
fn two_runs_of_the_same_inputs_are_identical() {
    let run = || {
        let mut game = Tutorial::new();
        let mut seen: Vec<Vec<Pose>> = Vec::new();
        for moves in [STEERING, &[], RUBBER, CUT_OFF] {
            seen.push(game.poses());
            attempt(&mut game, moves, Turn::Left);
        }
        for _ in 0..ticks(1.0) {
            game.tick(PlayerInput::default());
        }
        seen.push(game.poses());
        (seen, game.hud().clone())
    };
    assert_eq!(run(), run());
}
