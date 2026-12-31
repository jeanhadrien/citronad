//! Bots in the sumo room: they stay inside the closing ring.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::path::Path;

use citronad_lab::{EventKind, Lab, Scenario};
use game::RoomOverrides;
use shared::MatchPhase;

/// Cap of a run, in ticks: past the room's countdown and round limit.
const UNTIL: u32 = 12_000;
const SEEDS: std::ops::Range<u64> = 1..13;

/// The shipped mode `id`, as a room that changes nothing plays it.
fn shipped(id: &str) -> script::LoadedRoom {
    let (room, _) = RoomOverrides::parse(&format!("mode = \"{id}\""), Path::new("")).unwrap();
    script::load_room(&room).unwrap()
}

struct Figures {
    /// Riders that rode a round.
    riders: u32,
    /// Of them, those the ring retired.
    left: u32,
    deaths: u32,
    /// Seconds ridden, summed.
    ridden: f64,
}

/// The first round of the shipped room full of its bots, per seed.
fn first_rounds() -> Figures {
    let mut figures = Figures {
        riders: 0,
        left: 0,
        deaths: 0,
        ridden: 0.0,
    };
    for seed in SEEDS {
        let room = shipped("sumo");
        let setup = room.setup.validate(shared::TICK_HZ).unwrap();
        let mut scenario = Scenario::from_mode(&setup, room.roster.0, seed, UNTIL).unwrap();
        // The lab has no humans: that rule would end every round.
        scenario.rules.as_mut().unwrap().end.no_human_left = None;
        let mut lab = Lab::in_mode(&scenario, setup, Box::new(room.controller));
        let (mut started, mut seen) = (None, 0);
        let mut riding: Vec<String> = Vec::new();
        while lab.tick() < UNTIL {
            lab.step();
            let phase = lab.status().map(|status| status.phase);
            let Some(start) = started else {
                if phase == Some(MatchPhase::Playing) {
                    started = Some(lab.tick());
                    riding = lab.riders().into_iter().map(|r| r.name).collect();
                    figures.riders += riding.len() as u32;
                    seen = lab.events().len();
                }
                continue;
            };
            let seconds = f64::from(lab.tick() - start) / shared::TICK_HZ;
            let died: Vec<String> = lab.events()[seen..]
                .iter()
                .filter(|e| matches!(e.kind, EventKind::Death { .. }))
                .map(|e| e.rider.clone())
                .collect();
            seen = lab.events().len();
            let over = phase != Some(MatchPhase::Playing);
            riding.retain(|name| {
                let alive = lab.rider(name).unwrap().alive;
                if died.contains(name) {
                    figures.deaths += 1;
                } else if !alive {
                    figures.left += 1;
                } else if !over {
                    return true;
                }
                figures.ridden += seconds;
                false
            });
            if over {
                break;
            }
        }
        assert!(started.is_some() && riding.is_empty(), "seed {seed}");
    }
    figures
}

#[test]
fn bots_stay_inside_the_closing_ring() {
    let figures = first_rounds();
    let mean = figures.ridden / f64::from(figures.riders);
    eprintln!(
        "riders {} left {} deaths {} mean life {mean:.1} s",
        figures.riders, figures.left, figures.deaths
    );
    // Blind to the ring, 52 of 72 riders left it and lived 14 s on average;
    // seeing it, none left and they lived 36 s.
    assert!(figures.left * 10 <= figures.riders, "{} left", figures.left);
    assert!(mean > 25.0, "{mean}");
}
