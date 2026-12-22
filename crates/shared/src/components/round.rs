//! Replicated state of the match (server-authoritative display data).
//!
//! Never read by `simulate_riders`: the match is decided by `MatchFlow` and
//! only shown by clients.

use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::{DeathRecord, TeamId};

/// Where the match is, as clients see it (`docs/specs/gameplay/match.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum MatchPhase {
    /// No match runs: waiting for players. Humans ride free with manual
    /// respawns; nobody else rides.
    #[default]
    Free,
    /// Every rider is retired; room changes and team balance apply.
    Break,
    /// Riders are placed and the sim is paused until the round starts.
    Countdown,
    /// A round is being played.
    Playing,
    /// The round is decided; riders still move.
    WindDown,
    /// The last round ended; the scores are final.
    MatchOver,
}

/// The single match entity of a server.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct MatchStatus {
    /// Display label of the room's game mode.
    pub mode_name: String,
    /// Rounds per match.
    pub rounds: u32,
    /// Current (or, before it starts, upcoming) round, from 1; 0 when `Free`.
    pub round: u32,
    pub phase: MatchPhase,
    /// Whole seconds left on the clock of this phase; `None` without a limit.
    pub secs_left: Option<u16>,
    /// Winner of the last round; `None` for a draw. In `MatchOver`, the
    /// match winner.
    pub winner: Option<String>,
    /// Why the last round ended.
    pub round_end_reason: Option<String>,
    /// The server tick the paused sim resumes on, during `Countdown`.
    pub unfreeze_tick: Option<u32>,
    /// Whether the server accepts a dead human's respawn request right now
    /// (the server's own decision, so clients never re-derive it).
    pub respawn_now: bool,
}

/// The match being played, on the match status entity: it pairs the replay
/// files the server and the clients write of it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ReplayMatch(pub u64);

/// The latest message of the room, on the match status entity.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct Announcement {
    /// Bumped by each message, so the same text twice shows twice; 0 is none.
    pub seq: u32,
    pub text: String,
    /// Packed RGB.
    pub color: u32,
}

/// Fog-of-war settings (`docs/to_handle/fog.md`), on the match status entity.
/// Absent when fog is off.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Reflect)]
pub struct FogRules {
    /// The Glow rule.
    pub glow: bool,
    /// The Sparks rule.
    pub sparks: bool,
    /// Full width of the vision cone, in degrees.
    pub cone_angle: f32,
    /// Depth of the vision cone, in world units.
    pub cone_range: f32,
    /// Proximity rule: radius of the circle around the rider that is always seen.
    pub proximity_radius: f32,
    /// Glow rule: radius around every seen trail part. `None`: the room's live
    /// `grind_range`, so anyone close enough to grind a seen trail is inside
    /// its glow.
    pub glow_radius: Option<f32>,
    /// Sparks rule: radius of the circle around a grinding rider.
    pub sparks_radius: f32,
    /// Sparks rule: seconds the circle lasts after the grind ends.
    pub sparks_secs: f32,
}

impl FogRules {
    /// The shipped fog: every rule on, the radii of `visibility.rs`.
    pub const DEFAULT: Self = Self {
        glow: true,
        sparks: true,
        cone_angle: FOG_CONE_ANGLE,
        cone_range: FOG_CONE_RANGE,
        proximity_radius: crate::visibility::FOG_PROXIMITY_RADIUS,
        glow_radius: None,
        sparks_radius: crate::visibility::FOG_SPARKS_RADIUS,
        sparks_secs: crate::visibility::FOG_SPARKS_SECS,
    };
}

impl Default for FogRules {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Default full width of the vision cone, in degrees.
pub const FOG_CONE_ANGLE: f32 = 120.0;
/// Default depth of the vision cone, in world units.
pub const FOG_CONE_RANGE: f32 = 380.0;

/// A rider's or a team's record this match, reset when a new match starts.
/// Replicated in the rider's [`Standing`](crate::Standing) and in
/// [`Teams`](crate::Teams) for the scoreboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct Score {
    pub kills: u32,
    pub deaths: u32,
    /// Rounds won.
    pub wins: u32,
    /// Points of the mode's rules.
    pub points: i32,
}

/// One line of a rider's [`Score`] earned on a death.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credit {
    Kill,
    Death,
}

impl Score {
    pub fn add(&mut self, credit: Credit) {
        match credit {
            Credit::Kill => self.kills += 1,
            Credit::Death => self.deaths += 1,
        }
    }

    /// What one tick's deaths earn: each victim a death, its killer (the
    /// owner of the trail it hit, the soldier who shot it, the rider who
    /// splatted it) a kill (both riders of a mutual crash get one of each).
    /// A wall, its own trail or a teammate (TEAM-8) is a death only.
    pub fn credits<'a>(
        records: &'a [DeathRecord],
        team_of: impl Fn(Entity) -> Option<TeamId> + 'a,
    ) -> impl Iterator<Item = (Entity, Credit)> + 'a {
        records.iter().flat_map(move |record| {
            let teammate =
                |killer| team_of(killer).is_some_and(|t| team_of(record.victim) == Some(t));
            let kill = record
                .cause
                .killer()
                .filter(|&killer| killer != record.victim && !teammate(killer))
                .map(|killer| (killer, Credit::Kill));
            std::iter::once((record.victim, Credit::Death)).chain(kill)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeathCause;

    #[test]
    fn a_mutual_crash_is_a_kill_and_a_death_for_both_and_a_wall_only_a_death() {
        let [a, b, c] = [1, 2, 3].map(|i| Entity::from_raw_u32(i).unwrap());
        let records = [
            DeathRecord {
                tick: None,
                victim: a,
                cause: DeathCause::Trail(b),
            },
            DeathRecord {
                tick: None,
                victim: b,
                cause: DeathCause::Trail(a),
            },
            DeathRecord {
                tick: None,
                victim: c,
                cause: DeathCause::Wall,
            },
        ];
        let mut scores = [Score::default(); 3];
        for (entity, credit) in Score::credits(&records, |_| None) {
            scores[entity.index_u32() as usize - 1].add(credit);
        }
        let line = |kills, deaths| Score {
            kills,
            deaths,
            ..Score::default()
        };
        assert_eq!(scores, [line(1, 1), line(1, 1), line(0, 1)]);
        // On one team, the crash is a death for each and a kill for nobody.
        let kills = Score::credits(&records, |_| Some(TeamId(0)))
            .filter(|(_, credit)| *credit == Credit::Kill)
            .count();
        assert_eq!(kills, 0);
    }
}
