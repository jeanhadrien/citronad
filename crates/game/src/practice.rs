//! A practice match: the match of a room file's game tables, played by the
//! roster's bots and the runner's human, with no server. The runner is the
//! client's local game; this module is the part of its start and end that is
//! the game's (the rules, the arena, the roster), so the runner names no
//! `scene` or `bots` type.

use std::path::Path;

use bevy_app::App;
use bevy_ecs::prelude::*;
use scene::room::GameConfig;
use shared::NetParams;

use crate::bot::{self, BotDebugConfig};
use crate::director::RoomMode;
use crate::round::{self, MatchState};

/// The shipped practice room: the game tables of a room file
/// (`scene::room::PRACTICE`).
pub const PRACTICE: &str = scene::room::PRACTICE;

/// The shipped rooms a runner can offer, [`PRACTICE`] first.
pub use scene::room::{PRESETS, Preset};

/// Check a room TOML string for a hosted match at `hz` ticks per second
/// without starting it: the game tables parse, the rules can run (the match
/// waits for a human), the turn interval is in range and the roster loads. A
/// table that is not the game's is refused: a hosted room would ignore it.
pub fn validate_room_toml(text: &str, hz: f64) -> Result<(), String> {
    let (config, rest) = GameConfig::parse(text, Path::new(""))?;
    if let Some(key) = rest.keys().next() {
        return Err(format!(
            "unknown table [{key}]: a room only has {}",
            scene::room::TABLES.join(", ")
        ));
    }
    config.rules(hz, true)?;
    config.turn_interval(hz)?;
    config.roster()?;
    config.mode_script()?;
    Ok(())
}

/// The practice systems, once at build: the bots' driving, the match and the
/// roster's respawns. Each runs only while its resource exists
/// ([`begin_practice`] inserts them, [`end_practice`] removes them).
pub fn add_practice_systems(app: &mut App) {
    bot::add_drive(app, BotDebugConfig::default());
    round::add_match_systems(app);
    bot::add_bots_systems(app);
}

/// Start a practice match from `text` (a room file's game tables, such as
/// [`PRACTICE`]) in a session running at `hz` ticks per second: the match with
/// the room's mode (it waits for a human), the arena (size, walls and physics
/// from the room, the defaults where it says nothing) and the roster's seats. Nothing changes
/// when the text is refused. The runner has inserted the `DeathLog` and the
/// [`crate::Draws`]; it adds the human, which the match places at its first
/// round. A scripted room needs [`begin_practice_with`].
pub fn begin_practice(world: &mut World, text: &str, hz: f64) -> Result<(), String> {
    begin_practice_with(world, text, hz, |config| {
        if config.mode_script()?.is_some() {
            return Err("this room is scripted: it needs a script runtime".to_owned());
        }
        Ok(RoomMode::of(config))
    })
}

/// [`begin_practice`] with the room's mode built by `mode`, for a runner that
/// plays scripts.
pub fn begin_practice_with(
    world: &mut World,
    text: &str,
    hz: f64,
    mode: impl FnOnce(&GameConfig) -> Result<RoomMode, String>,
) -> Result<(), String> {
    let (config, _rest) = GameConfig::parse(text, Path::new(""))?;
    let rules = config.rules(hz, true)?;
    let interval = config.turn_interval(hz)?;
    let roster = config.roster()?;
    let mode = mode(&config)?;

    let state = MatchState::new(rules).at_rate(hz).with_mode(mode);
    round::begin_match(world, state);
    let mut commands = world.commands();
    crate::arena::spawn_arena(
        &mut commands,
        config.arena_size(),
        config.physics,
        NetParams::DEFAULT,
        interval,
    );
    world.flush();
    round::sync_walls(world);
    bot::seat_roster(world, roster);
    Ok(())
}

/// End the practice match: the state and the roster go, the bots'
/// clock starts over. The players, the arena and the status entity are the
/// runner's to despawn.
pub fn end_practice(world: &mut World) {
    round::end_match(world);
    bot::unseat_roster(world);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Draws, testing};
    use bevy_app::FixedUpdate;

    #[test]
    fn a_refused_text_changes_nothing() {
        let mut world = World::new();
        world.insert_resource(Draws::Entropy(|| 1));
        assert!(begin_practice(&mut world, "[match]\nrounds = 0", shared::TICK_HZ).is_err());
        assert!(!world.contains_resource::<MatchState>());
        assert!(!world.contains_resource::<bot::BotRoster>());
    }

    #[test]
    fn a_room_check_refuses_what_a_hosted_match_could_not_run() {
        let hz = shared::TICK_HZ;
        for preset in PRESETS {
            assert_eq!(validate_room_toml(preset.text, hz), Ok(()), "{}", preset.id);
        }
        // Parses, but the rules cannot run.
        let no_rounds = PRACTICE.replace("rounds = 5", "rounds = 0");
        assert!(validate_room_toml(&no_rounds, hz).is_err());
        let slow_turns = PRACTICE.replace("turn_interval_secs = 0.03", "turn_interval_secs = 5.0");
        assert!(validate_room_toml(&slow_turns, hz).is_err());
        // A runner's table would be ignored by the hosted room.
        let fog = format!("{PRACTICE}\n[fog]\nenabled = true\n");
        assert!(validate_room_toml(&fog, hz).unwrap_err().contains("[fog]"));
    }

    #[test]
    fn the_shipped_room_seats_its_roster_and_leaves_clean() {
        let mut app = App::new();
        app.insert_resource(Draws::Entropy(|| 1));
        app.insert_resource(shared::DeathLog::default());
        add_practice_systems(&mut app);
        // Warm-up: what the systems create on their first runs is not the match's.
        for _ in 0..2 {
            app.world_mut().run_schedule(FixedUpdate);
        }
        let resources = testing::resource_names(app.world());
        let entities = testing::entity_set(app.world_mut());

        begin_practice(app.world_mut(), PRACTICE, shared::TICK_HZ).unwrap();
        let seats = app.world().resource::<bot::BotRoster>().0.len();
        assert!(seats > 0);
        assert_eq!(count::<bot::BotBrain>(app.world_mut()), seats);
        assert_eq!(count::<shared::Arena>(app.world_mut()), 1);
        assert!(app.world().contains_resource::<MatchState>());
        for _ in 0..5 {
            app.world_mut().run_schedule(FixedUpdate);
        }
        end_practice(app.world_mut());
        // The bots' clock, valve and memory start over (overwritten, not removed).
        assert_eq!(app.world().resource::<bot::DriveTick>().0, 0);
        let (valve, fresh) = (
            app.world().resource::<bot::BotValve>(),
            bot::BotValve::default(),
        );
        assert_eq!(valve.cap(), fresh.cap());
        assert_eq!(valve.capped_ticks(), fresh.capped_ticks());
        assert_eq!(valve.enabled(), fresh.enabled());
        assert_eq!(valve.average_ms(), fresh.average_ms());
        assert_eq!(
            format!("{:?}", app.world().resource::<bot::BotMemory>().0),
            format!("{:?}", bot::BotMemory::default().0)
        );
        // A second round of ticks: nothing re-creates what the end removed.
        for _ in 0..2 {
            app.world_mut().run_schedule(FixedUpdate);
        }

        testing::assert_same_resources(&resources, &testing::resource_names(app.world()));
        // The seats with their riders, the arena and the status entity are the
        // runner's to despawn: they are all that is left.
        let left: Vec<Entity> = testing::entity_set(app.world_mut())
            .difference(&entities)
            .copied()
            .collect();
        for entity in &left {
            let e = app.world().entity(*entity);
            assert!(
                e.contains::<bot::BotBrain>()
                    || e.contains::<shared::Rider>()
                    || e.contains::<shared::Arena>()
                    || e.contains::<shared::MatchStatus>(),
                "an entity the end leaves that is not a seat, the arena or the status"
            );
        }
        let runner_owned = seats + count::<shared::Arena>(app.world_mut());
        assert!(left.len() >= runner_owned);
    }

    fn count<C: Component>(world: &mut World) -> usize {
        world
            .query_filtered::<Entity, With<C>>()
            .iter(world)
            .count()
    }
}
