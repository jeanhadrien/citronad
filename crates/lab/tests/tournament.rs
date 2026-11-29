//! The tournament report must not depend on how many threads played it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use citronad_lab::tournament::{self, Suite};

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

[[setup]]
name = "duel"
riders = 2
[setup.match]
respawn = { after = 60 }
[setup.match.end]
time_limit = 600

[[setup]]
name = "rounds"
riders = 3
[setup.match]
rounds = 2
[setup.match.end]
last_standing = true
time_limit = 600
"#;

#[test]
fn report_is_identical_for_one_and_many_threads() {
    let suite = Suite::parse(SUITE).unwrap();
    let one = tournament::run(&suite, Some(1)).unwrap();
    let many = tournament::run(&suite, Some(4)).unwrap();
    assert_eq!(one.deterministic_json(), many.deterministic_json());
    // Duel: C(4,2) pairs x 2 seats x 1 seed; the rounds setup plays C(4,3) lineups x 3 seats.
    assert_eq!(one.setups[0].matches, 12);
    assert_eq!(one.setups[1].matches, 12);
    assert!(one.setups[1].rows.iter().all(|r| r.win_rate.is_some()));
    assert!(one.setups[0].rows.iter().all(|r| r.win_rate.is_none()));
}
