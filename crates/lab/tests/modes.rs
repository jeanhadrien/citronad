//! The room modes end to end on the real sim: a fortress base is conquered,
//! and a sumo ring closes past a rider. The rooms are the shipped ones, sped
//! up or rearranged so that straight-riding riders decide them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use citronad_lab::{EventKind, Lab, Scenario};
use scene::room::{FORTRESS, GameConfig, SUMO};
use shared::{MatchPhase, RoundEnd, ZoneState};

/// Cap of every run, in ticks: a round that is not decided by then failed.
const LIMIT: u32 = 1800;

/// `text` with `from` replaced, which must be there.
fn edit(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "the room no longer says {from:?}");
    text.replace(from, to)
}

/// Two idle riders (they ride straight on) in the room of `text`.
fn room(text: &str) -> (Lab, GameConfig) {
    let (config, _) = GameConfig::parse(text, Path::new("")).unwrap();
    let builds = config.roster().unwrap().into_iter().take(2).collect();
    let mut scenario = Scenario::from_config(&config, builds, 5, LIMIT).unwrap();
    // The lab has no humans: that rule would end every round.
    scenario.rules.as_mut().unwrap().end.no_human_left = None;
    for rider in &mut scenario.scene.riders {
        rider.bot = None;
    }
    (Lab::in_room(&scenario, &config), config)
}

fn step_until(lab: &mut Lab, mut done: impl FnMut(&Lab) -> bool) {
    while !done(lab) {
        assert!(lab.tick() < LIMIT, "{:?}", lab.status());
        lab.step();
    }
}

fn phase(lab: &Lab) -> Option<MatchPhase> {
    lab.status().map(|status| status.phase)
}

#[test]
fn conquering_a_fortress_announces_it_scores_the_team_and_winds_down() {
    // Blue rides right along y = 350 into Gold's base; Gold rides left along
    // y = -350, away from Blue's. A crossing is enough to conquer.
    let mut text = edit(FORTRESS, "[-600.0, 0.0],", "[-600.0, 350.0],");
    text = edit(&text, "[600.0, 0.0],", "[600.0, -350.0],");
    text = edit(&text, "center = [-500.0, 0.0]", "center = [-500.0, 350.0]");
    text = edit(&text, "center = [500.0, 0.0]", "center = [500.0, 350.0]");
    text = edit(&text, "attack_rate = 0.2", "attack_rate = 4.0");
    text = edit(&text, "max_rate = 0.5", "max_rate = 4.0");
    let (mut lab, config) = room(&text);
    let rules = config.rules(shared::TICK_HZ, false).unwrap();

    step_until(&mut lab, |lab| phase(lab) == Some(MatchPhase::WindDown));
    let status = lab.status().unwrap().clone();
    assert_eq!(status.winner.as_deref(), Some("Blue"));
    assert_eq!(
        status.round_end_reason.as_deref(),
        Some("Fortress conquered")
    );
    assert_eq!(lab.announcement().unwrap().text, "Fortress conquered!");
    let wins: Vec<_> = lab
        .teams()
        .unwrap()
        .0
        .iter()
        .map(|team| (team.name.clone(), team.score.wins))
        .collect();
    assert_eq!(wins, [("Blue".to_owned(), 1), ("Gold".to_owned(), 0)]);
    let zones = lab.zones();
    assert_eq!(zones[1].1.state, ZoneState::Collapsed);
    assert_eq!(zones[0].1.progress, 0.0, "nobody attacked Blue's base");

    // Riding goes on through the wind-down, then the next round counts down.
    let ahead = |lab: &Lab| lab.riders().iter().map(|r| r.position).collect::<Vec<_>>();
    let before = ahead(&lab);
    let decided = lab.tick();
    lab.step();
    assert_ne!(ahead(&lab), before);
    step_until(&mut lab, |lab| phase(lab) != Some(MatchPhase::WindDown));
    assert_eq!(lab.tick() - decided, rules.wind_down);
    step_until(&mut lab, |lab| phase(lab) == Some(MatchPhase::Countdown));
    assert!(lab.zones().iter().all(|(_, meter)| meter.progress == 0.0));
}

#[test]
fn a_rider_the_sumo_ring_closes_past_is_retired_and_the_other_wins() {
    let text = edit(SUMO, "rate = 12.0", "rate = 1200.0");
    let (mut lab, _) = room(&text);
    step_until(&mut lab, |lab| phase(lab) == Some(MatchPhase::Playing));
    let start = lab.zones()[0].0.shape;

    step_until(&mut lab, |lab| !lab.rounds().is_empty());
    let ring = lab.zones()[0].0.shape;
    assert_ne!(ring, start, "the ring shrank");
    let round = lab.rounds()[0];
    assert_eq!(round.reason, RoundEnd::LastStanding);
    let riders = lab.riders();
    let winner = round.winner.expect("one rider was still inside");
    let loser = 1 - winner;
    assert!(riders[winner].alive && !riders[loser].alive);
    assert!(ring.contains(riders[winner].position.as_dvec2()));
    assert!(!ring.contains(riders[loser].position.as_dvec2()));
    // Retired, not dead.
    assert!(
        lab.events()
            .iter()
            .all(|e| !matches!(e.kind, EventKind::Death { .. }))
    );
}

#[test]
fn a_speed_kill_leaves_the_killer_bursting() {
    let preset = scene::room::PRESETS
        .iter()
        .find(|preset| preset.id == "speed_kill")
        .unwrap();
    // A formation puts the two riders where Gold rides into Blue's trail.
    let text = format!(
        "{}
[[teams.team]]
name = \"Blue\"
hue = 215.0
[[teams.team]]
name = \"Gold\"
hue = 45.0
[spawns]
layout = \"formation\"
[[spawns.team]]
region = [-300.0, -100.0, -100.0, 100.0]
heading = \"right\"
slots = [[-200.0, 0.0]]
[[spawns.team]]
region = [-100.0, -465.0, 100.0, -300.0]
heading = \"up\"
slots = [[0.0, -400.0]]
",
        preset.text
    );
    let (mut lab, _) = room(&text);
    // The first ticks place the round's riders.
    step_until(&mut lab, |lab| {
        lab.tick() > 10 && lab.riders().iter().all(|r| r.alive)
    });
    step_until(&mut lab, |lab| lab.riders().iter().any(|r| !r.alive));
    for _ in 0..10 {
        lab.step();
    }
    let riders = lab.riders();
    let killer = riders.iter().find(|rider| rider.alive).unwrap();
    assert!(killer.target > 1.1, "{}", killer.target);
}
