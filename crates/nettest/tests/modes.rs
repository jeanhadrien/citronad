//! Luau modes over real UDP loopback. A fortress match: both clients receive
//! the teams and zones, the countdown holds prediction and server until the
//! same tick, and a conquest reaches them as a zone, an announcement and a
//! team win. A mode without a match: its status, pause, spawns and cues.

// Test crate: unwraps and prints are fine here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::time::Duration;

use bevy::input::keyboard::KeyCode;
use citronad_nettest::{Net, serial};
use shared::{MatchPhase, ZoneState};

const WAIT: Duration = Duration::from_secs(20);

/// Blue rides right along y = 350 into Gold's base; Gold rides left along
/// y = -350, away from Blue's. A crossing is enough to conquer.
const FORTRESS: &str = r#"
session.name("Fortress")
match.configure({
    rounds = 2,
    intermission_secs = 2,
    end_screen_secs = 5,
    round_secs = 60,
    respawn = "next_round",
    last_standing = true,
    wind_down_secs = 3,
})
match.set_teams({ { name = "Blue", hue = 215 }, { name = "Gold", hue = 45 } })
match.set_spawns({
    layout = "formation",
    teams = {
        { region = { -665, -465, -350, 465 }, heading = "right", slots = { { -600, 350 } } },
        { region = { 350, -465, 665, 465 }, heading = "left", slots = { { 600, -350 } } },
    },
})
for _, base in { { owner = "Blue", x = -500 }, { owner = "Gold", x = 500 } } do
    zones.add({
        circle = { center = { base.x, 350 }, radius = 140 },
        owner = base.owner,
        conquest = { attack_rate = 4, max_rate = 4 },
    })
end
function on_zone_conquered(event)
    hud.announce("Fortress conquered!")
    match.end_round({ winner = event.rider, winner_team = event.team, reason = "Fortress conquered" })
end
"#;

/// A free for all that shows the last killer's streak.
const STREAKS: &str = r#"
match.configure({
    rounds = 1,
    intermission_secs = 1,
    end_screen_secs = 8,
    round_secs = 180,
    respawn = "anytime",
    last_standing = false,
})
local streak = 0
local function show(text)
    hud.set({ counters = { { label = "Streak", value = text } } })
end
function on_round_start()
    streak = 0
    show("-")
end
function on_death(death)
    streak += 1
    show(`{death.killer_name} x{streak}`)
end
"#;

/// No match: the human starts paused beside a scripted rider, a turn resumes,
/// and the scripted rider leaves a moment later.
const FREEFORM: &str = r#"
session.name("Freeform")
local dummy, since = nil, nil
local function show(state)
    hud.set({ counters = { { label = "State", value = state } } })
end
function on_tick()
    if not riders.player() then
        return
    end
    if not dummy then
        arena.spawn({ name = "player", at = { -600, 0 }, heading = "+x" })
        dummy = arena.spawn({ name = "dummy", at = { -600, 300 }, heading = "+x" })
        arena.pause()
        show("paused")
    elseif arena.paused() then
        if input.turned() then
            arena.resume()
            audio.cue("go")
            show("riding")
            since = session.tick()
        end
    elseif since and session.tick() > since + session.hz() / 4 then
        since = nil
        arena.retire(dummy)
        show("alone")
    end
end
"#;

/// A net whose server plays the mode `source`, written to `name`.luau beside
/// its config.
fn scripted(name: &str, source: &str) -> Net {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::write(dir.join(format!("{name}.luau")), source).unwrap();
    let room = dir.join(format!("{name}.toml"));
    let text = format!("mode = \"{name}.luau\"\n[server]\nname = \"nettest\"\nmax_players = 4\n");
    std::fs::write(&room, text).unwrap();
    Net::in_room_file(&room)
}

fn phase(net: &mut Net, client: usize) -> Option<MatchPhase> {
    net.clients[client].match_status().map(|s| s.phase)
}

#[test]
fn a_countdown_unfreezes_on_one_tick_and_a_conquest_reaches_the_clients() {
    let _guard = serial();
    let mut net = scripted("fortress_fast", FORTRESS);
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
    let mut net = scripted("streaks", STREAKS);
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

#[test]
fn a_mode_without_a_match_runs_online() {
    let _guard = serial();
    let mut net = scripted("freeform", FREEFORM);
    let ann = net.add_client_with("Ann", |_| {});
    let state = |net: &mut Net, value: &str| {
        net.clients[ann]
            .mode_hud()
            .and_then(|hud| hud.counters.first().cloned())
            .is_some_and(|counter| counter.value == value)
    };
    let status = |net: &mut Net| {
        let world = net.clients[ann].app.world_mut();
        world
            .query::<&shared::WorldStatus>()
            .iter(world)
            .next()
            .cloned()
    };
    let players = |net: &mut Net| {
        let world = net.clients[ann].app.world_mut();
        world
            .query_filtered::<(), bevy::prelude::With<shared::Player>>()
            .iter(world)
            .count()
    };

    let paused = net.run_until(WAIT, |net| {
        net.clients[ann].is_playing()
            && state(net, "paused")
            && status(net).is_some_and(|s| s.paused)
            && players(net) == 2
            && net.clients[ann].rider_alive()
    });
    assert!(paused, "{:?}", status(&mut net));
    assert_eq!(status(&mut net).unwrap().mode_name, "Freeform");
    assert!(net.clients[ann].match_status().is_none());
    let id = net.clients[ann].player_id().unwrap();
    // What this client predicts for its own rider.
    let predicted = |net: &mut Net| {
        let world = net.clients[ann].app.world_mut();
        world
            .query_filtered::<&shared::Pose, bevy::prelude::With<citronad_client_core::play::LocalRider>>()
            .single(world)
            .unwrap()
            .pos_f32()
    };
    let stood = predicted(&mut net);
    let held = net.server.tick();
    assert!(net.run_until(WAIT, |net| net.server.tick() > held + 30));
    let trace = &net.server.trace().0;
    assert_eq!(
        trace[&(id.clone(), held)].position,
        trace[&(id.clone(), held + 30)].position,
        "a paused mode does not ride"
    );
    assert_eq!(predicted(&mut net), stood, "nor does the client predict it");

    net.clients[ann].press(KeyCode::ArrowLeft);
    let riding = net.run_until(WAIT, |net| {
        status(net).is_some_and(|s| !s.paused) && net.clients[ann].cues() == [shared::ModeCue::Go]
    });
    assert!(riding, "{:?}", status(&mut net));
    let alone = net.run_until(WAIT, |net| state(net, "alone") && players(net) == 1);
    assert!(alone, "{} players", players(&mut net));
    assert!(net.clients[ann].rider_alive());
    assert!(net.clients[ann].match_status().is_none());
}
