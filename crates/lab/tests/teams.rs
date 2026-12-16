//! Bots in a team room: teammates do not ride each other down.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::Path;

use citronad_lab::{EventKind, Lab, Scenario};
use scene::room::{FORTRESS, GameConfig};

/// Ticks of each seeded run: the start of a match.
const UNTIL: u32 = 1800;
/// Seeds in which bots blind to teams rode a teammate down within `UNTIL`
/// (6 of 24 seeds did over 7200 ticks). Pick new ones after a change of play.
const SEEDS: [u64; 3] = [8, 15, 17];
/// Riders in the room: full teams of five, so teammates often meet.
const RIDERS: usize = 10;

/// Deaths on a teammate's trail, deaths on an opponent's, and all deaths, over
/// the fortress room full of bots.
fn deaths() -> (u32, u32, u32) {
    let (config, _) = GameConfig::parse(FORTRESS, Path::new("")).unwrap();
    let (mut on_mate, mut on_foe, mut all) = (0, 0, 0);
    for seed in SEEDS {
        let roster = config.roster().unwrap();
        let builds: Vec<_> = roster.iter().cycle().take(RIDERS).cloned().collect();
        let mut scenario = Scenario::from_config(&config, builds, seed, UNTIL).unwrap();
        // The lab has no humans: that rule would end every round.
        scenario.rules.as_mut().unwrap().end.no_human_left = None;
        let mut lab = Lab::in_room(&scenario, &config);
        let mut seen = 0;
        while lab.tick() < UNTIL && !lab.done() {
            lab.step();
            let new: Vec<_> = lab.events()[seen..].to_vec();
            seen += new.len();
            for event in new {
                let EventKind::Death { cause, .. } = event.kind else {
                    continue;
                };
                all += 1;
                let Some(killer) = cause.strip_prefix("trail:") else {
                    continue;
                };
                let victim = lab.rider(&event.rider).unwrap();
                let killer = lab.rider(killer).unwrap();
                assert!(victim.team.is_some() && killer.team.is_some());
                if victim.team == killer.team {
                    on_mate += 1;
                } else {
                    on_foe += 1;
                }
            }
        }
        let teams: BTreeSet<_> = lab.riders().iter().map(|r| r.team).collect();
        assert_eq!(teams.len(), 2);
    }
    (on_mate, on_foe, all)
}

#[test]
fn teammates_do_not_kill_each_other() {
    let (on_mate, on_foe, all) = deaths();
    assert!(all > 0);
    assert!(
        on_mate == 0,
        "{on_mate} of {all} deaths on a teammate's trail, {on_foe} on an opponent's"
    );
}
