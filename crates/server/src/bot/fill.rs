//! Bot fill (`[server] min_riders`): the room seats only the bots needed to
//! reach that many riders, the first builds of its roster first, and none
//! while no human is here. Seats change only while the match waits or at a
//! break: a bot never vanishes from under the riders, and a joiner waits for
//! the next round anyway.

use bevy::prelude::*;
use bots::config::BotBuild;
use game::bot::{BotRoster, swap_roster};
use game::player::Human;
use game::round::MatchState;
use shared::MatchPhase;

/// The room's whole roster and the riders the bots fill it up to.
#[derive(Resource)]
pub struct BotFill {
    pub min_riders: u32,
    pub builds: Vec<BotBuild>,
}

/// Bots to seat for `humans`: up to `min_riders` riders, none for an empty room.
fn wanted(min_riders: u32, humans: usize) -> usize {
    if humans == 0 {
        0
    } else {
        (min_riders as usize).saturating_sub(humans)
    }
}

/// Seat as many bots as the humans need, in `Free` or a `Break` (MATCH-9). In
/// `GameSet::Break`, after the match moved on this tick.
pub(crate) fn fill_bots(world: &mut World) {
    let Some(fill) = world.get_resource::<BotFill>() else {
        return;
    };
    let (min_riders, len) = (fill.min_riders, fill.builds.len());
    // A mode without a match seats its own riders.
    let Some(phase) = world.get_resource::<MatchState>().map(MatchState::phase) else {
        return;
    };
    if !matches!(phase, MatchPhase::Free | MatchPhase::Break) {
        return;
    }
    let humans = world
        .query_filtered::<(), With<Human>>()
        .iter(world)
        .count();
    let want = wanted(min_riders, humans).min(len);
    if want == world.resource::<BotRoster>().0.len() {
        return;
    }
    let builds = world.resource::<BotFill>().builds[..want].to_vec();
    swap_roster(world, builds);
    info!(humans, bots = want, "Bot fill");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bots_fill_up_to_the_minimum_and_never_an_empty_room() {
        let counts: Vec<usize> = (0..5).map(|humans| wanted(3, humans)).collect();
        assert_eq!(counts, [0, 2, 1, 0, 0]);
    }
}
