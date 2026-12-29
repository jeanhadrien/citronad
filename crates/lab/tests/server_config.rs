//! The lab plays the mode of a server config: every shipped config loads, its
//! rules are the server's but for `needs_human`, and its roster rides.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use bots::config::BotBuild;
use citronad_lab::{Lab, Scenario};
use game::api::{ModeOverrides, ValidatedSetup};
use scene::room::RoomOverrides;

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

/// The mode of a shipped config with its overrides, and its roster.
fn load(name: &str) -> (ValidatedSetup, Vec<BotBuild>) {
    let (room, _server_tables) = RoomOverrides::load(&shipped(name)).unwrap();
    let (mut setup, _controller) = script::load_mode(&room.mode, room.base_dir()).unwrap();
    let mode_roster = setup.bots.roster.clone();
    setup.apply_overrides(&ModeOverrides::from_room(&room).unwrap());
    let (builds, _text) = room.roster(&mode_roster, None).unwrap();
    (setup.validate(shared::TICK_HZ).unwrap(), builds)
}

#[test]
fn every_shipped_server_config_loads_and_plays_in_the_lab() {
    for name in SHIPPED {
        let (setup, builds) = load(name);
        let count = builds.len();
        assert!(count > 0, "{name}");
        let scenario = Scenario::from_mode(&setup, builds, 1, TICKS).unwrap();
        let rules = scenario.rules.unwrap();
        assert!(
            !rules.needs_human,
            "{name}: the lab has no human to wait for"
        );
        assert_eq!(scenario.scene.riders.len(), count, "{name}");
        let mut lab = Lab::new(&scenario);
        while lab.tick() < TICKS && !lab.done() {
            lab.step();
        }
        let arena = &setup.setup().arena;
        assert_eq!(lab.size(), arena.size, "{name}");
        assert_eq!(lab.params(), arena.physics, "{name}");
    }
}
