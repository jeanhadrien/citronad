//! Teams: the sides of a room, and the deterministic balance of its riders
//! (`docs/specs/gameplay/match.md`, TEAM rules).

use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::Score;

/// A team of the room, named by its index in [`Teams`].
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    Reflect,
)]
pub struct TeamId(pub u8);

/// One team: its name, color band and record of the match.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct TeamInfo {
    pub id: TeamId,
    pub name: String,
    /// Base hue of the color band, in degrees.
    pub hue: f32,
    /// Full width of the color band, in degrees.
    pub spread: f32,
    /// Kept by the team: a rider moved elsewhere leaves it here (TEAM-10).
    pub score: Score,
}

/// The teams of the room, on the match status entity. Absent without teams.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct Teams(pub Vec<TeamInfo>);

/// Who can win, own or score: a rider on its own (named by its player
/// entity), or a team.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Rider(Entity),
    Team(TeamId),
}

impl Side {
    /// The side `rider` plays for.
    pub fn of(rider: Entity, team: Option<TeamId>) -> Self {
        team.map_or(Self::Rider(rider), Self::Team)
    }
}

/// The team a joining rider goes to: the one with the fewest riders, the
/// first of `teams` among equals (TEAM-4). `riders` are the teams of the
/// riders already there.
pub fn smallest_team(teams: &[TeamId], riders: impl IntoIterator<Item = TeamId>) -> Option<TeamId> {
    let mut sizes = vec![0usize; teams.len()];
    for team in riders {
        if let Some(i) = teams.iter().position(|t| *t == team) {
            sizes[i] += 1;
        }
    }
    (0..teams.len()).min_by_key(|&i| sizes[i]).map(|i| teams[i])
}

/// The moves that even the teams out between two rounds (TEAM-5, TEAM-6): the
/// newest rider of the largest teams goes to a smallest one until no two teams
/// differ by more than one rider. `riders` are in join order, oldest first.
pub fn rebalance<Id: Copy + PartialEq>(
    teams: &[TeamId],
    riders: &[(Id, TeamId)],
) -> Vec<(Id, TeamId)> {
    let mut now = riders.to_vec();
    let mut moves: Vec<(Id, TeamId)> = Vec::new();
    loop {
        let size = |team: TeamId| now.iter().filter(|(_, t)| *t == team).count();
        let (Some(small), Some(most)) = (
            teams.iter().copied().min_by_key(|t| size(*t)),
            teams.iter().map(|t| size(*t)).max(),
        ) else {
            break;
        };
        if most - size(small) <= 1 {
            break;
        }
        let Some(i) = now
            .iter()
            .rposition(|(_, t)| teams.contains(t) && size(*t) == most)
        else {
            break;
        };
        now[i].1 = small;
        let id = now[i].0;
        moves.retain(|(moved, _)| *moved != id);
        moves.push((id, small));
    }
    moves
}

/// A new match: every rider on a team, shuffled by `seed`, the teams even
/// (TEAM-7). Returns the riders in the order given.
pub fn reshuffle<Id: Copy>(teams: &[TeamId], riders: &[Id], mut seed: u64) -> Vec<(Id, TeamId)> {
    if teams.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..riders.len()).collect();
    for i in (1..order.len()).rev() {
        order.swap(
            i,
            (crate::spawn::split_mix(&mut seed) % (i as u64 + 1)) as usize,
        );
    }
    let first = (crate::spawn::split_mix(&mut seed) % teams.len() as u64) as usize;
    let mut out: Vec<(Id, TeamId)> = riders.iter().map(|id| (*id, teams[0])).collect();
    for (n, i) in order.into_iter().enumerate() {
        out[i].1 = teams[(first + n) % teams.len()];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAMS: [TeamId; 3] = [TeamId(0), TeamId(1), TeamId(2)];

    fn sizes(riders: &[(u32, TeamId)]) -> Vec<usize> {
        TEAMS
            .iter()
            .map(|t| riders.iter().filter(|(_, of)| of == t).count())
            .collect()
    }

    #[test]
    fn a_joiner_goes_to_the_smallest_team() {
        let there = [TeamId(0), TeamId(0), TeamId(2)];
        assert_eq!(smallest_team(&TEAMS, there), Some(TeamId(1)));
        assert_eq!(smallest_team(&TEAMS, []), Some(TeamId(0)));
        assert_eq!(smallest_team(&[], []), None);
    }

    #[test]
    fn rebalancing_moves_the_newest_riders_of_the_largest_team_only_as_needed() {
        let two = [TeamId(0), TeamId(1)];
        let riders = [
            (1, TeamId(0)),
            (2, TeamId(0)),
            (3, TeamId(0)),
            (4, TeamId(0)),
        ];
        assert_eq!(rebalance(&two, &riders), [(4, TeamId(1)), (3, TeamId(1))]);
        // A difference of one is left alone.
        let near = [(1, TeamId(0)), (2, TeamId(1)), (3, TeamId(1))];
        assert!(rebalance(&two, &near).is_empty());
    }

    #[test]
    fn a_new_match_deals_every_rider_evenly_and_by_seed() {
        let riders: Vec<u32> = (0..8).collect();
        let dealt = reshuffle(&TEAMS, &riders, 7);
        assert_eq!(dealt, reshuffle(&TEAMS, &riders, 7));
        let mut counts = sizes(&dealt);
        counts.sort_unstable();
        assert_eq!(counts, [2, 3, 3]);
        assert!((0..20).any(|seed| reshuffle(&TEAMS, &riders, seed) != dealt));
    }
}
