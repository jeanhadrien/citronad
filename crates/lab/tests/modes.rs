//! The shipped modes end to end on the real sim: a fortress base is conquered,
//! and a sumo ring closes past a rider. The modes are the shipped ones, sped
//! up or rearranged so that straight-riding riders decide them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use citronad_lab::{EventKind, Lab, Scenario};
use game::api::ValidatedSetup;
use script::{ScriptMode, builtin_mode};
use shared::{MatchPhase, RoundEnd, ZoneState};

/// Cap of every run, in ticks: a round that is not decided by then failed.
const LIMIT: u32 = 1800;

/// The shipped mode `id` with each `from` of `edits` (which must be there)
/// replaced, and two idle riders (they ride straight on).
fn room(id: &str, edits: &[(&str, &str)]) -> (Lab, ValidatedSetup) {
    let mut source = builtin_mode(id).unwrap().source.to_owned();
    for (from, to) in edits {
        assert!(source.contains(from), "the mode no longer says {from:?}");
        source = source.replace(from, to);
    }
    let (setup, mode) = ScriptMode::load(id, &source).unwrap();
    let setup = setup.validate(shared::TICK_HZ).unwrap();
    let builds = bots::roster::builtin()
        .unwrap()
        .into_iter()
        .take(2)
        .collect();
    let mut scenario = Scenario::from_mode(&setup, builds, 5, LIMIT).unwrap();
    // The lab has no humans: that rule would end every round.
    scenario.rules.as_mut().unwrap().end.no_human_left = None;
    for rider in &mut scenario.scene.riders {
        rider.bot = None;
    }
    let lab = Lab::in_mode(&scenario, setup.clone(), Box::new(mode));
    (lab, setup)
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
    let (mut lab, setup) = room(
        "fortress",
        &[
            ("{ -600, 0 },", "{ -600, 350 },"),
            ("{ 600, 0 },", "{ 600, -350 },"),
            (
                "center = { base.x, 0 }, radius",
                "center = { base.x, 350 }, radius",
            ),
            ("attack_rate = 0.2", "attack_rate = 4"),
            ("max_rate = 0.5", "max_rate = 4"),
        ],
    );
    let wind_down = setup.match_rules().unwrap().wind_down;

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
    assert_eq!(lab.tick() - decided, wind_down);
    step_until(&mut lab, |lab| phase(lab) == Some(MatchPhase::Countdown));
    assert!(lab.zones().iter().all(|(_, meter)| meter.progress == 0.0));
}

#[test]
fn a_rider_the_sumo_ring_closes_past_is_retired_and_the_other_wins() {
    let (mut lab, _) = room("sumo", &[("rate = 12,", "rate = 1200,")]);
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
