//! What the network needs on top of the game's entities. The `game` crate
//! spawns riders with no transport components; observers here add them, so a
//! rider seated by anyone (a bot, a scripted rider) reaches the clients.
//!
//! Humans are not handled here: `systems::spawn_human` gives each its own
//! prediction and interpolation targets (the owner predicts, the others
//! interpolate). The arena is replicated where `systems` spawns it.

use bevy::prelude::*;
use game::rider::Human;
use lightyear::prelude::*;
use shared::{MatchStatus, Player};

/// The match's status entity goes to every client.
pub fn replicate_status(add: On<Add, MatchStatus>, mut commands: Commands) {
    commands
        .entity(add.entity)
        .insert(Replicate::to_clients(NetworkTarget::All));
}

/// A new rider that is not a human is replicated to every client and
/// interpolated by all of them. Observers on `Add` run once the whole bundle is
/// inserted, so `Human` is already there for a human spawned in one bundle.
pub fn replicate_riders(
    add: On<Add, Player>,
    humans: Query<(), With<Human>>,
    mut commands: Commands,
) {
    if humans.contains(add.entity) {
        return;
    }
    commands.entity(add.entity).insert((
        Replicate::to_clients(NetworkTarget::All),
        InterpolationTarget::to_clients(NetworkTarget::All),
    ));
}
