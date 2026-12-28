//! A scripted match mode on the director seam.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use bevy_ecs::entity::Entity;
use game::api::{DeathView, EngineView, RiderHandle};
use game::{DirectorAction, GameConfig, MatchView, ModeDirector, TickSnapshot};
use script::{ScriptMatchDirector, room_mode};
use shared::{Effect, ModeRules, RoundCall, Side};

const KILLER: RiderHandle = RiderHandle(0);

/// A point per trail kill; three in a round win it.
const KILL_STREAK: &str = r#"
local streaks = {}
local function show(streak)
    hud.set({ counters = { { label = "Streak", value = streak } } })
end
return {
    on_round_start = function()
        streaks = {}
        show(0)
    end,
    on_death = function(death)
        local killer = death.killer
        if not killer then
            return
        end
        local streak = (streaks[killer] or 0) + 1
        streaks[killer] = streak
        killer:add_score(1)
        hud.announce(`{death.killer_name} x{streak}`)
        show(streak)
        if streak == 3 then
            mode.end_round(killer, "Streak")
        end
    end,
}
"#;

fn entity(index: u32) -> Entity {
    Entity::from_raw_u32(index + 1).unwrap()
}

/// One tick in which [`KILLER`] kills another rider, or nobody dies.
fn tick(director: &mut ScriptMatchDirector, kill: bool) -> Vec<DirectorAction> {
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

fn counters(actions: &[DirectorAction]) -> Vec<String> {
    actions
        .iter()
        .rev()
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
fn a_mode_scores_shows_announces_and_ends_the_round() {
    let mut director =
        ScriptMatchDirector::new("streak", KILL_STREAK, ModeRules::default(), 0).unwrap();
    director.on_round_start();
    assert_eq!(counters(&tick(&mut director, false)), ["0"]);

    let first = tick(&mut director, true);
    assert_eq!(counters(&first), ["1"]);
    assert!(first.contains(&DirectorAction::Effect(Effect::Points {
        rider: Some(entity(0)),
        team: None,
        points: 1,
    })));
    assert!(first.iter().any(|action| matches!(
        action,
        DirectorAction::Effect(Effect::Announce { text, .. }) if text == "a x1"
    )));
    tick(&mut director, true);
    let third = tick(&mut director, true);
    assert!(third.contains(&DirectorAction::EndRound(RoundCall {
        winners: [Side::Rider(entity(0))].into_iter().collect(),
        reason: "Streak".into(),
        end_match: false,
    })));

    director.on_round_start();
    assert_eq!(counters(&tick(&mut director, true)), ["1"], "a new round");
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
fn a_room_names_a_script_file_that_must_exist() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::write(dir.join("streak.luau"), KILL_STREAK).unwrap();
    let room = |script: &str| {
        let text = format!(
            "script = \"{script}\"\n{}",
            game::practice::PRACTICE.trim_start_matches('\u{feff}')
        );
        let (config, _) = GameConfig::parse(&text, dir).unwrap();
        room_mode(&config, 0).map(|mode| mode.director.needs_view())
    };
    assert_eq!(room("streak.luau"), Ok(true));
    assert!(room("nope.luau").unwrap_err().contains("nope.luau"));
}
