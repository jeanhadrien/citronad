//! The lab plays a server config's game tables (`scene::room`): every shipped
//! config loads, its rules are the server's but for `needs_human`, and its
//! roster rides.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use scene::room::GameConfig;
use shared::MatchRules;
use tron_zero_lab::{Lab, Scenario};

/// The configs the server ships (`crates/server/config`), read as files: the
/// lab never links the server.
const SHIPPED: [&str; 3] = ["official.toml", "local.toml", "dev-cloud.toml"];

/// Ticks each shipped config is played for: enough to place and drive.
const TICKS: u32 = 240;

fn shipped(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../server/config")
        .join(name)
}

#[test]
fn every_shipped_server_config_loads_and_plays_in_the_lab() {
    for name in SHIPPED {
        let (config, _server_tables) = GameConfig::load(&shipped(name)).unwrap();
        let builds = config.roster().unwrap();
        let count = builds.len();
        let scenario = Scenario::from_config(&config, builds, 1, TICKS).unwrap();
        assert_eq!(scenario.scene.riders.len(), count, "{name}");
        let mut lab = Lab::new(&scenario);
        while lab.tick() < TICKS && !lab.done() {
            lab.step();
        }
        assert_eq!(lab.size(), config.arena_size(), "{name}");
        assert_eq!(lab.params(), config.physics, "{name}");
    }
}

/// The server's rules (`ServerConfig::rules` is `game.rules(hz, true)`) and
/// the lab's, from the official config: equal except `needs_human`.
#[test]
fn the_lab_plays_the_official_rules_without_waiting_for_a_human() {
    let (config, _) = GameConfig::load(&shipped("official.toml")).unwrap();
    let server = config.rules(shared::TICK_HZ, true).unwrap();
    let lab = Scenario::from_config(&config, config.roster().unwrap(), 0, TICKS)
        .unwrap()
        .rules
        .unwrap();
    assert!(server.needs_human);
    assert!(!lab.needs_human);
    assert_eq!(
        MatchRules {
            needs_human: true,
            ..lab
        },
        server
    );
}
