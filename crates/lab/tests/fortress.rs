//! Bots in the fortress room: they play for the bases.
//!
//! `fortress_figures` is the measurement (ignored: run it in release with
//! `--run-ignored all --no-capture`); the other test guards its gain.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::path::Path;

use citronad_lab::{EventKind, Lab, Scenario};
use scene::room::{FORTRESS, GameConfig};
use shared::MatchPhase;

/// Cap of a run, in ticks: past the room's countdown and round limit.
const UNTIL: u32 = 15_000;
/// Riders in the room: full teams of five.
const RIDERS: usize = 10;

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
    let (config, _) = GameConfig::parse(FORTRESS, Path::new("")).unwrap();
    let mut figures = Figures::default();
    for seed in seeds {
        let roster = config.roster().unwrap();
        // Rotated by seed, so both sides get every personality.
        let builds: Vec<_> = roster
            .iter()
            .cycle()
            .skip(seed as usize % roster.len())
            .take(RIDERS)
            .cloned()
            .collect();
        let mut scenario = Scenario::from_config(&config, builds, seed, UNTIL).unwrap();
        // The lab has no humans: that rule would end every round.
        scenario.rules.as_mut().unwrap().end.no_human_left = None;
        let mut lab = Lab::in_room(&scenario, &config);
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
