//! A fortress room over real UDP loopback: both clients receive the teams and
//! zones, the countdown holds prediction and server until the same tick, and a
//! conquest reaches them as a zone, an announcement and a team win.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::Duration;

use citronad_nettest::{Net, serial};
use shared::{MatchPhase, ZoneState};

const WAIT: Duration = Duration::from_secs(20);

/// Blue rides right along y = 350 into Gold's base; Gold rides left along
/// y = -350, away from Blue's. A crossing is enough to conquer.
const ROOM: &str = r#"
mode = "Fortress"

[server]
name = "nettest"
max_players = 4

[match]
rounds = 2
intermission_secs = 2
end_screen_secs = 5

[round]
secs = 60
respawn = "next_round"
last_standing = true
wind_down_secs = 3

[bots]
roster = "builtin"

[[teams.team]]
name = "Blue"
hue = 215.0

[[teams.team]]
name = "Gold"
hue = 45.0

[spawns]
layout = "formation"

[[spawns.team]]
region = [-665.0, -465.0, -350.0, 465.0]
heading = "right"
slots = [[-600.0, 350.0]]

[[spawns.team]]
region = [350.0, -465.0, 665.0, 465.0]
heading = "left"
slots = [[600.0, -350.0]]

[[zone]]
circle = { center = [-500.0, 350.0], radius = 140.0 }
owner = "Blue"
conquest = { attack_rate = 4.0, max_rate = 4.0 }

[[zone]]
circle = { center = [500.0, 350.0], radius = 140.0 }
owner = "Gold"
conquest = { attack_rate = 4.0, max_rate = 4.0 }

[[rule]]
on = "zone_conquered"
do = [
    { announce = { text = "Fortress conquered!" } },
    { end_round = { winner = "actor", reason = "Fortress conquered" } },
]
"#;

/// Shows the last killer's streak.
const STREAKS: &str = r#"
local streak = 0
local function show(text)
    hud.set({ counters = { { label = "Streak", value = text } } })
end
return {
    on_round_start = function()
        streak = 0
        show("-")
    end,
    on_death = function(death)
        streak += 1
        show(`{death.killer_name} x{streak}`)
    end,
}
"#;

fn phase(net: &mut Net, client: usize) -> Option<MatchPhase> {
    net.clients[client].match_status().map(|s| s.phase)
}

#[test]
fn a_countdown_unfreezes_on_one_tick_and_a_conquest_reaches_the_clients() {
    let _guard = serial();
    let mut net = Net::in_room(ROOM);
    let clients = [
        net.add_client_with("Ann", |_| {}),
        net.add_client_with("Bob", |_| {}),
    ];

    let counting = net.run_until(WAIT, |net| {
        clients.iter().all(|&i| {
            phase(net, i) == Some(MatchPhase::Countdown)
                && net.clients[i].rider_alive()
                && net.clients[i].zones().len() == 2
                && net.clients[i].teams().is_some()
        })
    });
    assert!(counting, "{:?}", net.clients[0].match_status());
    let status = net.clients[0].match_status().unwrap();
    assert_eq!(status.mode_name, "Fortress");
    let unfreeze = status.unfreeze_tick.expect("a countdown names its end");
    let names: Vec<String> = net.clients[0]
        .teams()
        .unwrap()
        .0
        .into_iter()
        .map(|team| team.name)
        .collect();
    assert_eq!(names, ["Blue", "Gold"]);

    let riding = net.run_until(WAIT, |net| {
        net.server.tick() > unfreeze + 30
            && clients
                .iter()
                .all(|&i| net.clients[i].tick() > unfreeze + 30)
    });
    assert!(riding);
    // Still on both sides up to the named tick, riding from it, and the
    // prediction agrees with the server.
    for i in clients {
        let id = net.clients[i].player_id().unwrap();
        let server = |tick| net.server.trace().0[&(id.clone(), tick)].position;
        let client = |tick: u32| net.clients[i].trace().history[&tick].position;
        for tick in unfreeze - 30..unfreeze {
            assert_eq!(server(tick), server(unfreeze - 1), "server moved early");
            assert_eq!(client(tick), server(tick), "client moved early");
        }
        assert_ne!(server(unfreeze), server(unfreeze - 1));
        assert_ne!(client(unfreeze), client(unfreeze - 1));
        assert!(client(unfreeze + 20).distance(server(unfreeze + 20)) < 1e-6);
    }

    let conquered = net.run_until(WAIT, |net| {
        clients.iter().all(|&i| {
            let client = &mut net.clients[i];
            client
                .zones()
                .get(1)
                .is_some_and(|(_, meter)| meter.state == ZoneState::Collapsed)
                && client
                    .announcement()
                    .is_some_and(|a| a.text == "Fortress conquered!")
                && client
                    .match_status()
                    .is_some_and(|s| s.winner.as_deref() == Some("Blue"))
                && client
                    .teams()
                    .is_some_and(|teams| teams.0[0].score.wins == 1)
        })
    });
    assert!(
        conquered,
        "{:?} {:?}",
        net.clients[0].match_status(),
        net.clients[0].zones()
    );
}

#[test]
fn a_scripted_room_replicates_its_hud_and_sounds() {
    let _guard = serial();
    let preset = game::practice::PRESETS
        .iter()
        .find(|preset| preset.id == "ffa")
        .unwrap();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::write(dir.join("streaks.luau"), STREAKS).unwrap();
    let room = dir.join("streaks.toml");
    let text = format!(
        "script = \"streaks.luau\"\n{}\n[server]\nname = \"nettest\"\nmax_players = 4\n",
        preset.text.trim_start_matches('\u{feff}')
    );
    std::fs::write(&room, text).unwrap();
    let mut net = Net::in_room_file(&room);
    let clients = [
        net.add_client_with("Ann", |_| {}),
        net.add_client_with("Bob", |_| {}),
    ];
    let shown = |net: &mut Net, client: usize, streak: &str| {
        net.clients[client]
            .mode_hud()
            .and_then(|hud| hud.counters.first().cloned())
            .is_some_and(|counter| counter.value == streak)
    };
    let riding = net.run_until(WAIT, |net| {
        clients
            .iter()
            .all(|&i| phase(net, i) == Some(MatchPhase::Playing) && shown(net, i, "-"))
    });
    assert!(riding, "{:?}", net.clients[0].mode_hud());

    let ann = net.clients[0].player_id().unwrap();
    let bob = net.clients[1].player_id().unwrap();
    net.server.log_death(&bob, Some(&ann));
    net.server.play_cue(shared::ModeCue::Chime);
    let boosted = net.run_until(WAIT, |net| {
        clients
            .iter()
            .all(|&i| shown(net, i, "Ann x1") && net.clients[i].cues() == [shared::ModeCue::Chime])
    });
    assert!(boosted, "{:?}", net.clients[1].mode_hud());
}
