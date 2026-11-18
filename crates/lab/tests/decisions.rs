//! The decision oracle: a hash of every bot decision (tick, rider, steering,
//! the planner's whole report with floats as bits) over fixed seeds, checked
//! in as `decisions.expected`. A refactor that must keep the bots exact leaves
//! it unchanged; a change of behaviour moves it and bumps
//! `bots::PLANNER_VERSION`, then re-blesses it:
//!
//! ```text
//! LAB_BLESS=1 cargo nextest run -p tron-zero-lab --test decisions
//! ```
//!
//! (`just bless` re-blesses the goldens and this file together.) The matches
//! are short, so the test stays quick; they cover 2, 4, 8 and 16 riders (every
//! level of detail the rider count picks) and last-rider-standing rounds with
//! the round heat. Like the goldens, the values assume one platform's float
//! behaviour.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::path::PathBuf;

use tron_zero_lab::tournament::{self, Suite};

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
