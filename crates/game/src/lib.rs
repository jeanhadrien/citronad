//! The game as ECS systems, for any runner (the server, and the client's
//! local game: a scripted experience and a practice match).
//!
//! Rules of the game that hold whoever runs it and need an ECS world: players,
//! their riders and their markers, seeded draws, seats, bot driving, the match and the
//! placement of humans. No transport, no replication, no `rand`, no metrics,
//! no env vars, no wall clock outside `bevy_platform`: the runner injects them.
//! Wasm-safe.
//!
//! The tick is [`GameSet`]: the runner puts its own systems in the sets, the
//! rules of this crate sit in the same ones.

pub mod api;
pub mod arena;
pub mod bot;
pub mod director;
pub mod draws;
pub mod experience;
pub mod mode;
pub mod player;
pub mod practice;
pub mod respawn;
pub mod rider;
pub mod round;
pub mod script;
pub mod soldier;
mod team;
pub mod zone;

#[cfg(test)]
mod testing;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;

pub use arena::spawn_arena;
pub use director::{
    DeclarativeDirector, DirectorAction, MatchView, ModeDirector, RoomMode, TickSnapshot,
};
pub use draws::{Draw, Draws, JoinOrder, RiderIndex, draw};
pub use player::{Human, InitialSpawn, Players, Respawns, Seated, retire};
pub use round::{MatchEvent, MatchState, SessionTick, sim_running};
pub use scene::room::{GameConfig, RoomOverrides};
pub use zone::{ZoneIndex, ZoneLog};

/// The phases of one fixed tick, in this order (`configure_sets` chains them).
/// A new `FixedUpdate` system of the game goes in one of them and, when it must
/// sit before or after the simulation, says so by its set.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameSet {
    /// Dead riders are placed again: humans, then bots.
    Spawn,
    /// Every rider's input for this tick: the runner's humans, then scripts,
    /// then bots ([`bot::BotDrive`]).
    Input,
    /// `shared::simulate_riders`; the runner puts it here. A match pauses the
    /// set during a countdown ([`round::sim_running`]).
    Simulate,
    /// Whatever reads the tick's result: zones, scores, the runner's kill feed,
    /// eliminations, its death counters. Nothing drains the log here.
    Observe,
    /// The director: `round::advance_match` (or the experience's).
    Direct,
    /// Runner hooks that act at a break (the server's tuning and roster).
    Break,
    /// The status the clients see; then the `DeathLog` is drained
    /// ([`round::drain_deaths`]).
    Publish,
}

/// Every [`GameSet`] but [`GameSet::Simulate`]: the rules of the game. A runner
/// that only predicts (an online client) keeps this set off and still runs the
/// simulation.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GameRules;

/// Marks an app whose sets are configured, so a second call does nothing.
#[derive(Resource)]
struct SetsConfigured;

/// Chain the [`GameSet`]s in `FixedUpdate` and put all but `Simulate` in
/// [`GameRules`]. Idempotent.
pub fn configure_sets(app: &mut App) {
    if app.world().contains_resource::<SetsConfigured>() {
        return;
    }
    app.insert_resource(SetsConfigured);
    app.configure_sets(
        FixedUpdate,
        (
            GameSet::Spawn,
            GameSet::Input,
            GameSet::Simulate,
            GameSet::Observe,
            GameSet::Direct,
            GameSet::Break,
            GameSet::Publish,
        )
            .chain(),
    );
    app.configure_sets(
        FixedUpdate,
        (
            GameSet::Spawn,
            GameSet::Input,
            GameSet::Observe,
            GameSet::Direct,
            GameSet::Break,
            GameSet::Publish,
        )
            .in_set(GameRules),
    );
}
