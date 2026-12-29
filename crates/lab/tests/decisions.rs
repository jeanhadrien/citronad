//! The decision oracle: a hash of every bot decision (tick, rider, steering,
//! the planner's whole report with floats as bits) over fixed seeds, checked
//! in as `decisions.expected`. A refactor that must keep the bots exact leaves
//! it unchanged; a change of behaviour moves it and bumps
//! `bots::PLANNER_VERSION`, then re-blesses it:
//!
//! ```text
//! LAB_BLESS=1 cargo nextest run -p citronad-lab --test decisions
//! ```
//!
//! (`just bless` re-blesses the goldens and this file together.) The matches
//! are short, so the test stays quick; they cover 2, 4, 8 and 16 riders (every
//! level of detail the rider count picks), last-rider-standing rounds, and the
//! shipped rooms with zones (`ROOMS`: the team coach, the zone goals, the
//! lethal edge), which tournaments cannot play. Like the goldens, the values
//! assume one platform's float behaviour.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use citronad_lab::tournament::{self, Suite};
use citronad_lab::{Lab, Scenario};
use game::RoomOverrides;

/// Rooms played in their own mode, short: past the countdown, a few seconds
/// of play.
const ROOMS: [&str; 2] = ["fortress", "sumo"];
const ROOM_RIDERS: usize = 6;
const ROOM_TICKS: u32 = 1500;

/// The shipped mode `id`, as a room that changes nothing plays it.
fn shipped(id: &str) -> script::LoadedRoom {
    let (room, _) = RoomOverrides::parse(&format!("mode = \"{id}\""), Path::new("")).unwrap();
    script::load_room(&room).unwrap()
}

/// The decision hash of a short run of the mode `id` full of its bots.
fn room_hash(id: &str) -> String {
    let room = shipped(id);
    let setup = room.setup.validate(shared::TICK_HZ).unwrap();
    let builds = room
        .roster
        .0
        .iter()
        .cycle()
        .take(ROOM_RIDERS)
        .cloned()
        .collect();
    let mut scenario = Scenario::from_mode(&setup, builds, 1, ROOM_TICKS).unwrap();
    // The lab has no humans: that rule would end every round.
    scenario.rules.as_mut().unwrap().end.no_human_left = None;
    let mut lab = Lab::in_mode(&scenario, setup, Box::new(room.controller));
    while lab.tick() < ROOM_TICKS {
        lab.step();
    }
    format!("{:016x}", lab.decision_hash().value())
}

const SUITE: &str = r#"
seeds = 1

[[build]]
name = "a"
bot = "adaptive"
[[build]]
name = "b"
bot = "survivalist"
[[build]]
name = "c"
bot = "duelist"
[[build]]
name = "d"
bot = "trapper"
[[build]]
name = "e"
bot = "artist"

[[setup]]
name = "duel"
riders = 2
[setup.match]
respawn = { after = 240 }
[setup.match.end]
time_limit = 600

[[setup]]
name = "ffa4"
riders = 4
[setup.match]
respawn = { after = 240 }
[setup.match.end]
time_limit = 600

[[setup]]
name = "ffa8"
riders = 8
[setup.match]
respawn = { after = 240 }
[setup.match.end]
time_limit = 600

[[setup]]
name = "ffa16"
riders = 16
[setup.match]
respawn = { after = 240 }
[setup.match.end]
time_limit = 600

[[setup]]
name = "rounds4"
riders = 4
[setup.match]
respawn = "never"
rounds = 2
[setup.match.end]
last_standing = true
time_limit = 1200
"#;

fn expected_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("decisions.expected")
}

#[test]
fn decisions_are_unchanged() {
    let suite = Suite::parse(SUITE).unwrap();
    let report = tournament::run(&suite, Some(2)).unwrap();
    let mut actual = String::new();
    for setup in &report.setups {
        writeln!(actual, "{} {}", setup.name, setup.decision_hash).unwrap();
    }
    for id in ROOMS {
        writeln!(actual, "{id} {}", room_hash(id)).unwrap();
    }
    if std::env::var("LAB_BLESS").is_ok_and(|v| v == "1") {
        std::fs::write(expected_path(), &actual).unwrap();
        return;
    }
    // Compare lines so a CRLF checkout of the file does not matter.
    let expected = std::fs::read_to_string(expected_path())
        .expect("decisions.expected missing: bless with LAB_BLESS=1");
    let expected: Vec<&str> = expected.lines().collect();
    let actual: Vec<&str> = actual.lines().collect();
    assert_eq!(
        actual, expected,
        "bot decisions changed. If a refactor was meant to be exact, it is not. If the behaviour \
         change is intended, bump bots::PLANNER_VERSION and re-bless with LAB_BLESS=1 \
         (just bless), then review which setups moved"
    );
}

/// The hashes do not depend on how many threads played the matches.
#[test]
fn decision_hashes_ignore_the_thread_count() {
    let suite = Suite::parse(SUITE.split("[[setup]]\nname = \"ffa8\"").next().unwrap()).unwrap();
    let one = tournament::run(&suite, Some(1)).unwrap();
    let many = tournament::run(&suite, Some(3)).unwrap();
    let hashes = |r: &tournament::Report| {
        r.setups
            .iter()
            .map(|s| s.decision_hash.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(hashes(&one), hashes(&many));
}
