//! Bots in the fortress room: they play for the bases.
//!
//! `fortress_figures` and `fortress_cost` are the measurements (ignored: run
//! them in release with `--run-ignored all --no-capture`); the other test
//! guards their gain.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::path::Path;

use citronad_lab::{EventKind, Lab, Scenario};
use game::RoomOverrides;
use shared::MatchPhase;

/// Cap of a run, in ticks: past the room's countdown and round limit.
const UNTIL: u32 = 15_000;
/// Riders in the room: full teams of five.
const RIDERS: usize = 10;

/// The shipped mode `id`, as a room that changes nothing plays it.
fn shipped(id: &str) -> script::LoadedRoom {
    let (room, _) = RoomOverrides::parse(&format!("mode = \"{id}\""), Path::new("")).unwrap();
    script::load_room(&room).unwrap()
}

/// The shipped mode `id` full of its bots, rotated by `seed` so both sides get
/// every personality.
fn room_lab(id: &str, seed: u64, until: u32) -> Lab {
    let room = shipped(id);
    let setup = room.setup.validate(shared::TICK_HZ).unwrap();
    let roster = room.roster.0;
    let builds: Vec<_> = roster
        .iter()
        .cycle()
        .skip(seed as usize % roster.len())
        .take(RIDERS)
        .cloned()
        .collect();
    let mut scenario = Scenario::from_mode(&setup, builds, seed, until).unwrap();
    // The lab has no humans: that rule would end every round.
    scenario.rules.as_mut().unwrap().end.no_human_left = None;
    Lab::in_mode(&scenario, setup, Box::new(room.controller))
}

#[derive(Default, Debug)]
struct Figures {
    rounds: u32,
    /// Rounds by side (Blue, Gold, none) and cause (conquest, the rest).
    conquered: [u32; 2],
    outlived: [u32; 2],
    draws: u32,
    deaths: u32,
    mate_kills: u32,
    /// Seconds of Playing, summed.
    seconds: f64,
}

/// The first round of the shipped room, per seed.
fn first_rounds(seeds: std::ops::Range<u64>) -> Figures {
    let mut figures = Figures::default();
    for seed in seeds {
        let mut lab = room_lab("fortress", seed, UNTIL);
        let (mut started, mut seen) = (None, 0);
        while lab.tick() < UNTIL {
            lab.step();
            let phase = lab.status().map(|status| status.phase);
            let Some(start) = started else {
                if phase == Some(MatchPhase::Playing) {
                    started = Some(lab.tick());
                    seen = lab.events().len();
                }
                continue;
            };
            let new: Vec<_> = lab.events()[seen..].to_vec();
            seen += new.len();
            for event in new {
                let EventKind::Death { cause, .. } = event.kind else {
                    continue;
                };
                figures.deaths += 1;
                if let Some(killer) = cause.strip_prefix("trail:")
                    && lab.rider(killer).unwrap().team == lab.rider(&event.rider).unwrap().team
                {
                    figures.mate_kills += 1;
                }
            }
            if phase != Some(MatchPhase::Playing) {
                let status = lab.status().unwrap();
                let side = match status.winner.as_deref() {
                    Some("Blue") => Some(0),
                    Some("Gold") => Some(1),
                    _ => None,
                };
                let conquest = status.round_end_reason.as_deref() == Some("Fortress conquered");
                match side {
                    Some(side) if conquest => figures.conquered[side] += 1,
                    Some(side) => figures.outlived[side] += 1,
                    None => figures.draws += 1,
                }
                figures.rounds += 1;
                figures.seconds += f64::from(lab.tick() - start) / shared::TICK_HZ;
                break;
            }
        }
    }
    figures
}

fn report(figures: &Figures) {
    eprintln!(
        "{figures:?}, mean round {:.1} s",
        figures.seconds / f64::from(figures.rounds.max(1))
    );
}

#[test]
#[ignore = "the measurement: minutes of bots"]
fn fortress_figures() {
    let figures = first_rounds(1..101);
    report(&figures);
    assert_eq!(figures.rounds, 100);
}

/// Mean wall-clock microseconds the bots spend per tick over the first
/// `ticks` ticks of play of `room`, averaged over `seeds`.
fn bot_micros_per_tick(room: &str, seeds: std::ops::Range<u64>, ticks: u32) -> f64 {
    let (mut nanos, mut counted) = (0u64, 0u64);
    for seed in seeds {
        let mut lab = room_lab(room, seed, UNTIL);
        let mut start = None;
        while lab.tick() < UNTIL {
            lab.step();
            let playing = lab.status().map(|status| status.phase) == Some(MatchPhase::Playing);
            match start {
                None if playing => start = Some(lab.tick_nanos().len()),
                Some(at) if !playing || lab.tick_nanos().len() - at >= ticks as usize => break,
                _ => {}
            }
        }
        let at = start.unwrap();
        let played = &lab.tick_nanos()[at..];
        nanos += played.iter().map(|&n| u64::from(n)).sum::<u64>();
        counted += played.len() as u64;
    }
    nanos as f64 / counted.max(1) as f64 / 1000.0
}

/// The bots' cost in the fortress room against free for all, both with
/// `RIDERS` bots. Wall clock: run it alone, in release, on a quiet machine.
#[test]
#[ignore = "the measurement: wall-clock cost"]
fn fortress_cost() {
    let fortress = bot_micros_per_tick("fortress", 1..6, 2400);
    let ffa = bot_micros_per_tick("ffa", 1..6, 2400);
    eprintln!("bots per tick: fortress {fortress:.0} us, ffa {ffa:.0} us");
}

#[test]
fn bots_play_for_the_bases_without_riding_their_teammates_down() {
    let figures = first_rounds(1..9);
    report(&figures);
    assert_eq!(figures.rounds, 8);
    // Blind to the bases, 6 rounds in 40 ended on a conquest and 22 on the
    // time limit; playing for them, about 3 in 4 and none.
    let conquests: u32 = figures.conquered.iter().sum();
    assert!(conquests * 2 >= figures.rounds, "{conquests} conquests");
    assert!(figures.mate_kills * 10 <= figures.deaths, "{figures:?}");
}
