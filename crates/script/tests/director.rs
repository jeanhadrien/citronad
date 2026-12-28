//! A scripted match mode on the director seam, and the shipped Speed Kill.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use bevy_ecs::entity::Entity;
use game::api::{DeathView, EngineView, RiderHandle, RiderView};
use game::{DirectorAction, GameConfig, MatchView, ModeDirector, TickSnapshot};
use script::{SPEED_KILL, ScriptMatchDirector, room_mode};
use shared::{Effect, ModeRules};

const KILLER: RiderHandle = RiderHandle(0);

fn entity(index: u32) -> Entity {
    Entity::from_raw_u32(index + 1).unwrap()
}

/// One tick in which [`KILLER`] kills another rider, or nobody dies.
fn tick(director: &mut ScriptMatchDirector, kill: bool) -> Vec<DirectorAction> {
    tick_seeing(director, kill, Vec::new())
}

fn tick_seeing(
    director: &mut ScriptMatchDirector,
    kill: bool,
    riders: Vec<RiderView>,
) -> Vec<DirectorAction> {
    let death = DeathView {
        victim: RiderHandle(1),
        victim_name: "b".into(),
        killer: Some(KILLER),
        killer_name: Some("a".into()),
        is_wall: false,
        is_self: false,
    };
    let view = MatchView {
        engine: EngineView {
            deaths: if kill { vec![death] } else { Vec::new() },
            riders,
            ..EngineView::default()
        },
        players: BTreeMap::from([(KILLER, entity(0)), (RiderHandle(1), entity(1))]),
    };
    let snapshot = TickSnapshot {
        riders: &[],
        teams: &[],
        deaths: &[],
        zones: &[],
        time_up: false,
        no_humans: false,
    };
    director.on_tick(&snapshot, Some(&view))
}

fn speed_of_killer(actions: &[DirectorAction]) -> Option<f32> {
    actions.iter().find_map(|action| match action {
        DirectorAction::SetSpeedMult { entity: e, mult } if *e == entity(0) => Some(*mult),
        _ => None,
    })
}

fn counters(actions: &[DirectorAction]) -> Vec<String> {
    actions
        .iter()
        .find_map(|action| match action {
            DirectorAction::SetHud(hud) => Some(&hud.counters),
            _ => None,
        })
        .into_iter()
        .flatten()
        .map(|counter| counter.value.clone())
        .collect()
}

#[test]
fn speed_kill_boosts_each_kill_up_to_a_cap_until_the_next_round() {
    let mut director =
        ScriptMatchDirector::new("speed_kill", SPEED_KILL, ModeRules::default(), 0).unwrap();
    director.on_round_start();
    assert_eq!(counters(&tick(&mut director, false)), ["-", "x1.00"]);

    let first = tick(&mut director, true);
    assert_eq!(speed_of_killer(&first), Some(1.25));
    assert_eq!(counters(&first), ["a x1", "x1.25"]);
    assert!(first.contains(&DirectorAction::Effect(Effect::Points {
        rider: Some(entity(0)),
        team: None,
        points: 1,
    })));
    assert_eq!(speed_of_killer(&tick(&mut director, true)), Some(1.5));
    tick(&mut director, true);
    tick(&mut director, true);
    assert_eq!(speed_of_killer(&tick(&mut director, true)), Some(2.0));

    director.on_round_start();
    assert_eq!(speed_of_killer(&tick(&mut director, true)), Some(1.25));
    assert_eq!(director.last_error(), None);
}

#[test]
fn a_failed_match_script_keeps_saying_why_and_queues_nothing_else() {
    let source = "function on_tick() hud.announce('half') error('boom') end";
    let mut director = ScriptMatchDirector::new("t", source, ModeRules::default(), 0).unwrap();
    for _ in 0..2 {
        let actions = tick(&mut director, false);
        let [DirectorAction::SetHud(hud)] = &actions[..] else {
            panic!("{actions:?}");
        };
        assert_eq!(hud.error.as_deref(), Some("Mode script error"));
    }
    assert!(director.last_error().unwrap().contains("boom"));
}

#[test]
fn a_failed_script_starts_afresh_next_round_until_it_keeps_failing() {
    let source = "function on_death() error('boom') end";
    let mut director = ScriptMatchDirector::new("t", source, ModeRules::default(), 0).unwrap();
    let mut round = |fail: bool| {
        director.on_round_start();
        tick(&mut director, false);
        let healthy = director.last_error().is_none();
        tick(&mut director, fail);
        healthy
    };
    assert!(round(true));
    assert!(round(false), "rebuilt after a failure");
    // The clean round above reset the count: three rebuilds again.
    for _ in 0..4 {
        assert!(round(true));
    }
    assert!(!round(false), "stays stopped");
}

#[test]
fn speed_kill_never_slows_a_grinding_killer() {
    let mut director =
        ScriptMatchDirector::new("speed_kill", SPEED_KILL, ModeRules::default(), 0).unwrap();
    let grinding = RiderView {
        handle: KILLER,
        alive: true,
        speed_mult: 1.6,
        ..RiderView::default()
    };
    assert_eq!(
        speed_of_killer(&tick_seeing(&mut director, true, vec![grinding])),
        Some(1.6)
    );
}

#[test]
fn a_room_names_a_shipped_mode_or_a_file_that_must_exist() {
    let room = |script: &str| {
        let text = format!(
            "script = \"{script}\"\n{}",
            game::practice::PRACTICE.trim_start_matches('\u{feff}')
        );
        let (config, _) = GameConfig::parse(&text, std::path::Path::new("rooms")).unwrap();
        room_mode(&config, 0).map(|mode| mode.director.needs_view())
    };
    assert_eq!(room("speed_kill"), Ok(true));
    assert!(room("nope").unwrap_err().contains("nope"));
    assert!(room("nope.luau").unwrap_err().contains("nope.luau"));
}
