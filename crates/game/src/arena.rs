//! The arena entity of a game.

use bevy_ecs::prelude::*;
use shared::{Arena, ArenaSize, NetParams, SimParams, WallSegments, arena_walls};

/// Spawn the arena: its size, the match's physics and net timing, and the
/// boundary walls. The runner adds what it needs on top (the server replicates
/// it).
pub fn spawn_arena(
    commands: &mut Commands,
    size: ArenaSize,
    physics: SimParams,
    net: NetParams,
) -> Entity {
    commands
        .spawn((
            Arena,
            size,
            physics,
            net,
            WallSegments(arena_walls(size.width, size.height)),
        ))
        .id()
}
