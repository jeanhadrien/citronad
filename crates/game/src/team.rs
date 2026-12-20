//! Who is on which team (`docs/specs/gameplay/match.md`, TEAM rules): the
//! world side of `shared`'s balance helpers. A player's team is in its
//! `Standing`.

use bevy_ecs::prelude::*;
use shared::{Standing, TeamId, rebalance, reshuffle, smallest_team};

use crate::draws::{Draw, Draws, RiderIndex};
use crate::player::Players;

pub(crate) fn team_of(world: &World, player: Entity) -> Option<TeamId> {
    world.get::<Standing>(player)?.team
}

fn set_team(world: &mut World, rider: Entity, team: TeamId) {
    if let Some(mut standing) = world.get_mut::<Standing>(rider)
        && standing.team != Some(team)
    {
        standing.team = Some(team);
    }
}

/// Keep `joined` (the room's players, oldest first) up to date and give each
/// newcomer the smallest team (TEAM-4). Players seen first on the same tick
/// join in the stable player order.
pub(crate) fn assign(world: &mut World, teams: &[TeamId], joined: &mut Vec<Entity>) {
    let players = Players::of(world);
    let ordered = players.ordered(world);
    joined.retain(|rider| ordered.contains(rider));
    for rider in ordered {
        if !joined.contains(&rider) {
            joined.push(rider);
        }
        if team_of(world, rider).is_none_or(|team| !teams.contains(&team)) {
            let others = joined.iter().filter_map(|&r| team_of(world, r));
            if let Some(team) = smallest_team(teams, others) {
                set_team(world, rider, team);
            }
        }
    }
}

/// The balance of a break: a new match deals everybody again (TEAM-7), else
/// the newest players move only as needed (TEAM-5, TEAM-6). `count` varies the
/// deal from match to match.
pub(crate) fn balance(
    world: &mut World,
    teams: &[TeamId],
    joined: &[Entity],
    new_match: bool,
    count: u64,
) {
    let moves = if new_match {
        let seed = world
            .get_resource::<Draws>()
            .map_or(count, |d| d.pick(Draw::Teams, count, RiderIndex::Seat(0)));
        reshuffle(teams, joined, seed)
    } else {
        let riders: Vec<(Entity, TeamId)> = joined
            .iter()
            .filter_map(|&rider| Some((rider, team_of(world, rider)?)))
            .collect();
        rebalance(teams, &riders)
    };
    for (rider, team) in moves {
        set_team(world, rider, team);
    }
}
