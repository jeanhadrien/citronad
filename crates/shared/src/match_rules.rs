//! Match rules: how a match of one or more rounds is played and when it ends
//! (`docs/specs/gameplay/match.md`).
//!
//! Plain data and pure decisions, outside the simulation: nothing here is read
//! by `simulate_players`, replicated or part of `PROTOCOL_ID`. [`MatchRules`]
//! is the data, [`MatchFlow`] the state machine that plays a match by it.
//! Rules of a mode (zones, scores) live in `mode` and reach the flow as a
//! [`RoundCall`].

use bevy_ecs::entity::Entity;
use serde::{Deserialize, Serialize};

use crate::constants::TICK_HZ;
use crate::{MatchPhase, Score, Side, TeamId};

/// What happens to a rider after its death.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Respawn {
    /// Dead until the next round.
    #[default]
    Never,
    /// Back in the arena during the round: automatic riders this many ticks
    /// after the death, humans when they ask for it.
    After(u32),
}

/// Ticks a dead automatic rider (a bot) waits before it rides again, in a
/// round with respawns.
pub const RESPAWN_DELAY_TICKS: u32 = 240;
/// [`RESPAWN_DELAY_TICKS`] in seconds (at the compiled rate): what a session
/// at another rate waits.
pub const RESPAWN_DELAY_SECS: f64 = 2.0;
const _: () = assert!(RESPAWN_DELAY_SECS * crate::constants::TICK_HZ == RESPAWN_DELAY_TICKS as f64);

impl Respawn {
    /// Ticks between a death and an automatic respawn, `None` when riders
    /// stay dead until the next round.
    pub fn delay(self) -> Option<u32> {
        match self {
            Self::Never => None,
            Self::After(ticks) => Some(ticks),
        }
    }
}

/// When a round stops. Conditions combine: the first one met ends the round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndRules {
    /// Round length in ticks; `None` for a round without a clock.
    #[serde(default)]
    pub time_limit: Option<u32>,
    /// End when at most one rider (or one team) is alive; the survivor wins
    /// the round.
    #[serde(default)]
    pub last_standing: bool,
    /// End this many ticks after no human is left in the round (all of them
    /// dead with no respawn), so the bots ride on for a moment; `None` never.
    /// With respawns a dead human can come back, so it never fires.
    #[serde(default)]
    pub no_human_left: Option<u32>,
}

/// Why a round ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundEnd {
    /// At most one rider alive; with exactly one alive it is the winner.
    LastStanding,
    TimeLimit,
    /// Every human is out of the round; the riders left are not humans.
    NoHumanLeft,
    /// A mode rule ended it; its [`RoundCall`] says why.
    Rule,
}

impl RoundEnd {
    /// The round-end reason shown to players.
    pub fn label(self) -> &'static str {
        match self {
            Self::LastStanding => "Last standing",
            Self::TimeLimit => "Time limit",
            Self::NoHumanLeft => "No humans left",
            Self::Rule => "Objective",
        }
    }
}

/// A mode rule's decision to end the round.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundCall {
    /// The sides that won on this tick, each once. Two opposing ones are a
    /// draw (RULE-3).
    pub winners: Vec<Side>,
    pub reason: String,
    /// This round is the match's last.
    pub end_match: bool,
}

impl RoundCall {
    pub fn claim(&mut self, side: Side) {
        if !self.winners.contains(&side) {
            self.winners.push(side);
        }
    }

    pub fn winner(&self) -> Option<Side> {
        match self.winners[..] {
            [only] => Some(only),
            _ => None,
        }
    }
}

/// One match: a respawn policy, an end condition and a number of rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchRules {
    #[serde(default)]
    pub respawn: Respawn,
    #[serde(default)]
    pub end: EndRules,
    #[serde(default = "one_round")]
    pub rounds: u32,
    /// Ticks of the `Countdown` before each round (at least one tick runs).
    #[serde(default = "default_intermission")]
    pub intermission: u32,
    /// Ticks of the `WindDown` after a round (at least one tick runs).
    #[serde(default)]
    pub wind_down: u32,
    /// Ticks between the last round and the next match, showing the standings.
    #[serde(default = "default_final_intermission")]
    pub final_intermission: u32,
    /// A match needs a human present: with none, it waits (`Free`) and is
    /// dropped when the last one leaves.
    #[serde(default)]
    pub needs_human: bool,
}

/// `secs` seconds in ticks at `hz` ticks per second.
pub fn secs_to_ticks(secs: u32, hz: f64) -> u32 {
    (f64::from(secs) * hz) as u32
}

// Serde defaults cannot know the session's rate: the compiled one.
fn default_intermission() -> u32 {
    secs_to_ticks(3, TICK_HZ)
}

fn default_final_intermission() -> u32 {
    secs_to_ticks(8, TICK_HZ)
}

fn one_round() -> u32 {
    1
}

impl Default for MatchRules {
    fn default() -> Self {
        Self {
            respawn: Respawn::default(),
            end: EndRules::default(),
            rounds: one_round(),
            intermission: default_intermission(),
            wind_down: 0,
            final_intermission: default_final_intermission(),
            needs_human: false,
        }
    }
}

impl MatchRules {
    /// Whether a round that began `elapsed` ticks ago is over, and why.
    /// `humanless` counts the ticks, this one included, since no human rides.
    pub fn round_end(&self, elapsed: u32, humanless: u32, roster: &Roster) -> Option<RoundEnd> {
        if self.end.last_standing && roster.last_standing() {
            return Some(RoundEnd::LastStanding);
        }
        if let Some(delay) = self.end.no_human_left
            && self.respawn == Respawn::Never
            && roster.humans_alive == 0
            && humanless >= delay
        {
            return Some(RoundEnd::NoHumanLeft);
        }
        match self.end.time_limit {
            Some(limit) if elapsed >= limit => Some(RoundEnd::TimeLimit),
            _ => None,
        }
    }

    /// Riders a match needs to start: a last-standing round with one rider
    /// would be over on its first tick.
    pub fn min_riders(&self) -> usize {
        if self.end.last_standing { 2 } else { 1 }
    }

    /// Reject rules a round cannot be played by. A round with respawns and no
    /// end condition is allowed: it lasts until the match is dropped.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_with(false)
    }

    /// [`MatchRules::validate`] for a room whose mode rules can end a round
    /// (`rule_ends`).
    pub fn validate_with(&self, rule_ends: bool) -> Result<(), String> {
        if self.rounds == 0 {
            return Err("match: rounds must be at least 1".into());
        }
        if self.end.time_limit == Some(0) {
            return Err("match: time_limit must be at least 1 tick".into());
        }
        if self.end.last_standing && self.respawn != Respawn::Never {
            return Err("match: last_standing needs respawn = \"never\"".into());
        }
        let ends = rule_ends
            || self.end.time_limit.is_some()
            || self.end.last_standing
            || self.end.no_human_left.is_some();
        if self.respawn == Respawn::Never && !ends {
            // The dead would never come back and the round never end.
            return Err("match: a round without respawns needs an end condition".into());
        }
        Ok(())
    }
}

/// Who is in the arena on this tick, as the flow needs to see it. The caller
/// builds it from its own riders; the flow never sees how they joined.
#[derive(Clone, Copy, Debug)]
pub struct Roster<'a> {
    /// Everybody in the arena roster, alive or not.
    pub riders: usize,
    /// Humans among them.
    pub humans: usize,
    /// Riders still riding, in a stable order.
    pub alive: &'a [Entity],
    /// Humans among `alive`.
    pub humans_alive: usize,
    /// Riders of each team; empty without teams.
    pub team_sizes: &'a [usize],
    /// The teams with a rider alive, each once.
    pub teams_alive: &'a [TeamId],
}

impl<'a> Roster<'a> {
    /// A roster without humans (the lab's, and the flow's tests).
    pub fn riders(riders: usize, alive: &'a [Entity]) -> Self {
        Self {
            riders,
            humans: 0,
            alive,
            humans_alive: 0,
            team_sizes: &[],
            teams_alive: &[],
        }
    }

    fn teams(&self) -> bool {
        !self.team_sizes.is_empty()
    }

    /// At most one side still rides.
    fn last_standing(&self) -> bool {
        if self.teams() {
            self.teams_alive.len() <= 1
        } else {
            self.alive.len() <= 1
        }
    }

    /// The only side riding, if exactly one does.
    fn survivor(&self) -> Option<Side> {
        match (self.teams(), self.teams_alive, self.alive) {
            (true, &[team], _) => Some(Side::Team(team)),
            (false, _, &[rider]) => Some(Side::Rider(rider)),
            _ => None,
        }
    }
}

/// What [`MatchFlow`] decided for one tick; the caller applies it to its world.
#[derive(Debug, PartialEq, Eq)]
pub enum MatchStep {
    Idle,
    /// Retire everybody and apply pending changes. `new_match`: reshuffle the
    /// teams; otherwise rebalance them.
    Break {
        new_match: bool,
    },
    /// Place every rider, reset the zones, pause the sim; `new_match` resets
    /// the scores.
    Countdown {
        new_match: bool,
    },
    /// Resume the sim: the round is on.
    Go,
    /// The round is decided, for `reason`; the flow is in `WindDown`.
    RoundOver {
        reason: RoundEnd,
        winner: Option<Side>,
    },
    /// The match is over: retire everybody.
    MatchOver,
}

/// The state machine of a match: phases, round counter and clock, decided by
/// [`MatchRules`]. Pure and counted in fixed ticks; the caller applies each
/// [`MatchStep`] to its riders.
#[derive(Debug)]
pub struct MatchFlow {
    rules: MatchRules,
    phase: MatchPhase,
    /// Current round from 1; 0 while `Free`.
    round: u32,
    /// Ticks spent in this phase.
    ticks: u32,
    /// Ticks of this round with no human riding.
    humanless: u32,
    /// The round being wound down is the match's last.
    last_round: bool,
    /// Extra minimum riders required by mode rules (MATCH-5).
    min_riders_floor: usize,
}

impl MatchFlow {
    /// Idle until enough riders are here, then a countdown and round 1.
    pub fn new(rules: MatchRules) -> Self {
        Self {
            rules,
            phase: MatchPhase::Free,
            round: 0,
            ticks: 0,
            humanless: 0,
            last_round: false,
            min_riders_floor: 1,
        }
    }

    /// Already playing round 1, its riders placed by the caller.
    pub fn in_round(rules: MatchRules) -> Self {
        Self {
            phase: MatchPhase::Playing,
            round: 1,
            ..Self::new(rules)
        }
    }

    pub fn phase(&self) -> MatchPhase {
        self.phase
    }

    /// Current round, from 1; 0 while `Free`.
    pub fn round(&self) -> u32 {
        self.round
    }

    pub fn rules(&self) -> &MatchRules {
        &self.rules
    }

    /// Replace the rules. Meant for `Free` or a `Break` (MATCH-9); the clocks
    /// keep counting.
    pub fn set_rules(&mut self, rules: MatchRules) {
        self.rules = rules;
    }

    /// Raise the minimum riders required to start or continue a match (MATCH-5).
    pub fn set_min_riders(&mut self, min: usize) {
        self.min_riders_floor = min.max(1);
    }

    /// End the match when the current wind-down finishes (e.g. a round-win
    /// bonus crossed a score target).
    pub fn end_match_after_round(&mut self) {
        self.last_round = true;
    }

    /// Ticks left of a timed pause (`Countdown`, `WindDown` or `MatchOver`),
    /// `None` otherwise. Counted after the tick's `advance`.
    pub fn break_ticks_left(&self) -> Option<u32> {
        match self.phase {
            MatchPhase::Free | MatchPhase::Break | MatchPhase::Playing => None,
            MatchPhase::Countdown | MatchPhase::WindDown | MatchPhase::MatchOver => {
                self.clock_len().map(|len| len.saturating_sub(self.ticks))
            }
        }
    }

    /// Whether a match is on. When false the match waits for riders.
    pub fn is_running(&self) -> bool {
        self.phase != MatchPhase::Free
    }

    /// Whether the round clock runs out on the next `advance`.
    pub fn time_up(&self) -> bool {
        self.phase == MatchPhase::Playing
            && self
                .rules
                .end
                .time_limit
                .is_some_and(|limit| self.ticks + 1 >= limit)
    }

    /// Whether a dead rider may be placed now. While the match waits, humans
    /// ride free and nobody else rides, unless the match is about to start
    /// (it would retire them at once); during a round, respawns follow the
    /// rules; otherwise nobody is placed.
    pub fn may_spawn(&self, human: bool, roster: &Roster) -> bool {
        match self.phase {
            MatchPhase::Free => human && !self.can_start(roster),
            MatchPhase::Playing => self.rules.respawn != Respawn::Never,
            MatchPhase::Break
            | MatchPhase::Countdown
            | MatchPhase::WindDown
            | MatchPhase::MatchOver => false,
        }
    }

    /// The start condition of a match: a rider on every team, or enough
    /// riders without teams (MATCH-4..6); and a human when the rules need one.
    fn can_start(&self, roster: &Roster) -> bool {
        let riders = if roster.teams() {
            roster.team_sizes.iter().all(|&size| size > 0)
        } else {
            roster.riders >= self.rules.min_riders().max(self.min_riders_floor)
        };
        riders && (!self.rules.needs_human || roster.humans > 0)
    }

    /// Advance one fixed tick, after the tick's deaths.
    pub fn advance(&mut self, roster: &Roster) -> MatchStep {
        self.advance_with(roster, None)
    }

    /// [`MatchFlow::advance`] with the mode rules' call of this tick, which
    /// only counts while `Playing` (MATCH-13).
    pub fn advance_with(&mut self, roster: &Roster, call: Option<&RoundCall>) -> MatchStep {
        if self.rules.needs_human && roster.humans == 0 {
            // Nobody to play for: drop the match, or keep waiting.
            self.enter(MatchPhase::Free, 0);
            return MatchStep::Idle;
        }
        match self.phase {
            MatchPhase::Free => {
                if !self.can_start(roster) {
                    return MatchStep::Idle;
                }
                self.enter(MatchPhase::Break, 1);
                MatchStep::Break { new_match: true }
            }
            MatchPhase::Break => {
                if !self.can_start(roster) {
                    self.enter(MatchPhase::Free, 0);
                    return MatchStep::Idle;
                }
                self.enter(MatchPhase::Countdown, self.round);
                MatchStep::Countdown {
                    new_match: self.round == 1,
                }
            }
            MatchPhase::Countdown => {
                if !self.wait(self.rules.intermission) {
                    return MatchStep::Idle;
                }
                self.enter(MatchPhase::Playing, self.round);
                MatchStep::Go
            }
            MatchPhase::Playing => self.play(roster, call),
            MatchPhase::WindDown => {
                if !self.wait(self.rules.wind_down) {
                    return MatchStep::Idle;
                }
                if self.last_round {
                    self.enter(MatchPhase::MatchOver, self.round);
                    MatchStep::MatchOver
                } else {
                    self.enter(MatchPhase::Break, self.round + 1);
                    MatchStep::Break { new_match: false }
                }
            }
            MatchPhase::MatchOver => {
                if !self.can_start(roster) {
                    self.enter(MatchPhase::Free, 0);
                    return MatchStep::Idle;
                }
                if !self.wait(self.rules.final_intermission) {
                    return MatchStep::Idle;
                }
                self.enter(MatchPhase::Break, 1);
                MatchStep::Break { new_match: true }
            }
        }
    }

    fn play(&mut self, roster: &Roster, call: Option<&RoundCall>) -> MatchStep {
        self.ticks += 1;
        self.humanless = match roster.humans_alive {
            0 => self.humanless + 1,
            _ => 0,
        };
        let builtin = self.rules.round_end(self.ticks, self.humanless, roster);
        let survivor = match builtin {
            Some(RoundEnd::LastStanding) => roster.survivor(),
            _ => None,
        };
        let (reason, winner) = match (builtin, call) {
            (None, None) => return MatchStep::Idle,
            (Some(end), None) => (end, survivor),
            // RULE-3: everyone dying on the same tick in last-standing is a draw.
            (Some(RoundEnd::LastStanding), Some(_)) if survivor.is_none() => {
                (RoundEnd::LastStanding, None)
            }
            (builtin, Some(call)) => {
                let mut merged = call.clone();
                if let Some(side) = survivor {
                    merged.claim(side);
                }
                (builtin.unwrap_or(RoundEnd::Rule), merged.winner())
            }
        };
        self.last_round = self.round >= self.rules.rounds || call.is_some_and(|c| c.end_match);
        self.enter(MatchPhase::WindDown, self.round);
        MatchStep::RoundOver { reason, winner }
    }

    fn enter(&mut self, phase: MatchPhase, round: u32) {
        self.phase = phase;
        self.round = round;
        self.ticks = 0;
        self.humanless = 0;
    }

    /// Count a pause tick; true once it has lasted `len` ticks.
    fn wait(&mut self, len: u32) -> bool {
        self.ticks += 1;
        self.ticks >= len
    }

    /// Ticks the current phase's clock lasts, `None` without a limit.
    fn clock_len(&self) -> Option<u32> {
        match self.phase {
            MatchPhase::Free | MatchPhase::Break => None,
            MatchPhase::Countdown => Some(self.rules.intermission),
            MatchPhase::Playing => self.rules.end.time_limit,
            MatchPhase::WindDown => Some(self.rules.wind_down),
            MatchPhase::MatchOver => Some(self.rules.final_intermission),
        }
    }

    /// Whole seconds left on this phase's clock at `hz` ticks per second,
    /// `None` without a limit.
    pub fn secs_left(&self, hz: f64) -> Option<u16> {
        self.clock_len().map(|len| {
            let left = (f64::from(len.saturating_sub(self.ticks)) / hz).ceil() as u32;
            left.min(u32::from(u16::MAX)) as u16
        })
    }
}

/// The winner of a round that ran out of time: the top scorer, for a
/// one-round match (with several rounds the scores span the match, not this
/// round). Otherwise `survivor`, the flow's winner. `scores` is called only
/// when needed.
pub fn round_winner<T: Copy>(
    rules: &MatchRules,
    reason: RoundEnd,
    survivor: Option<T>,
    scores: impl FnOnce() -> Vec<(T, Score)>,
) -> Option<T> {
    if survivor.is_some() || reason != RoundEnd::TimeLimit || rules.rounds != 1 {
        return survivor;
    }
    top_scorer(&scores())
}

/// The top scorer: most points, then most kills, then fewest deaths. Without a
/// point or a kill nobody wins (a rider that never rode is not ahead of those
/// who died), and a tie at the top has no winner.
pub fn top_scorer<T: Copy>(scores: &[(T, Score)]) -> Option<T> {
    let rank = |s: &Score| (s.points, s.kills, std::cmp::Reverse(s.deaths));
    unique_max(
        scores
            .iter()
            .filter(|(_, s)| s.points > 0 || s.kills > 0)
            .map(|(side, s)| (*side, rank(s))),
    )
}

/// The winner of a match (RULE-5): the most points where the room awards
/// them, the most round wins otherwise; a tie at the top has no winner.
pub fn match_winner<T: Copy>(awards_points: bool, scores: &[(T, Score)]) -> Option<T> {
    if awards_points {
        unique_max(scores.iter().map(|(side, s)| (*side, s.points)))
    } else {
        let won = scores.iter().filter(|(_, s)| s.wins > 0);
        unique_max(won.map(|(side, s)| (*side, s.wins)))
    }
}

fn unique_max<T, R: Ord>(ranked: impl Iterator<Item = (T, R)>) -> Option<T> {
    let mut best: Option<(Option<T>, R)> = None;
    for (item, rank) in ranked {
        match &mut best {
            Some((_, top)) if rank < *top => {}
            Some((only, top)) if rank == *top => *only = None,
            _ => best = Some((Some(item), rank)),
        }
    }
    best.and_then(|(item, _)| item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entities(n: u32) -> Vec<Entity> {
        (1..=n)
            .map(Entity::from_raw_u32)
            .map(Option::unwrap)
            .collect()
    }

    fn end(rules: &MatchRules, elapsed: u32, riders: &[Entity]) -> Option<RoundEnd> {
        rules.round_end(elapsed, 0, &Roster::riders(riders.len(), riders))
    }

    #[test]
    fn a_match_goes_through_break_countdown_and_wind_down() {
        let rules = MatchRules {
            wind_down: 2,
            ..rounds_of(2, None)
        };
        let riders = entities(2);
        let mut flow = MatchFlow::new(rules);
        assert_eq!(flow.break_ticks_left(), None);
        assert_eq!(
            step(&mut flow, 2, &riders),
            MatchStep::Break { new_match: true }
        );
        assert_eq!(
            step(&mut flow, 2, &riders),
            MatchStep::Countdown { new_match: true }
        );
        assert_eq!(flow.break_ticks_left(), Some(3));
        idle(&mut flow, &riders, 2);
        assert!(!flow.may_spawn(true, &Roster::riders(2, &riders)));
        assert_eq!(step(&mut flow, 2, &riders), MatchStep::Go);
        assert!(matches!(
            step(&mut flow, 2, &riders[..1]),
            MatchStep::RoundOver { .. }
        ));
        assert_eq!(flow.phase(), MatchPhase::WindDown);
        assert!(!flow.may_spawn(true, &Roster::riders(2, &riders)));
        // The survivor dying now changes nothing.
        assert_eq!(step(&mut flow, 2, &[]), MatchStep::Idle);
        assert_eq!(
            step(&mut flow, 2, &[]),
            MatchStep::Break { new_match: false }
        );
        assert_eq!((flow.phase(), flow.round()), (MatchPhase::Break, 2));
    }

    #[test]
    fn teams_need_a_rider_each_and_the_last_team_wins() {
        let riders = entities(3);
        let both = [TeamId(0), TeamId(1)];
        let one = [TeamId(1)];
        let mut flow = MatchFlow::new(rounds_of(2, None));
        let empty_team = Roster {
            team_sizes: &[3, 0],
            teams_alive: &both,
            ..Roster::riders(3, &riders)
        };
        assert_eq!(flow.advance(&empty_team), MatchStep::Idle);
        assert!(!flow.is_running());
        let mut flow = MatchFlow::in_round(rounds_of(2, None));
        let full = Roster {
            team_sizes: &[2, 1],
            ..empty_team
        };
        assert_eq!(flow.advance(&full), MatchStep::Idle);
        let wiped = Roster {
            teams_alive: &one,
            ..full
        };
        assert_eq!(
            flow.advance(&wiped),
            MatchStep::RoundOver {
                reason: RoundEnd::LastStanding,
                winner: Some(Side::Team(TeamId(1)))
            }
        );
    }

    #[test]
    fn a_rule_call_ends_the_round_and_may_end_the_match() {
        let riders = entities(2);
        let roster = Roster::riders(2, &riders);
        let side = Side::Rider(riders[0]);
        let call = RoundCall {
            winners: vec![side],
            reason: "Score reached".into(),
            end_match: true,
        };
        let mut flow = MatchFlow::in_round(rounds_of(5, None));
        assert_eq!(
            flow.advance_with(&roster, Some(&call)),
            MatchStep::RoundOver {
                reason: RoundEnd::Rule,
                winner: Some(side)
            }
        );
        assert_eq!(flow.advance(&roster), MatchStep::MatchOver);
        // A call against the survivor of the same tick is a draw.
        let mut flow = MatchFlow::in_round(rounds_of(5, None));
        assert_eq!(
            flow.advance_with(&Roster::riders(2, &riders[1..]), Some(&call)),
            MatchStep::RoundOver {
                reason: RoundEnd::LastStanding,
                winner: None
            }
        );
    }

    #[test]
    fn the_match_winner_has_the_points_or_else_the_round_wins() {
        let score = |points, wins| Score {
            points,
            wins,
            ..Score::default()
        };
        let table = [(1, score(5, 0)), (2, score(3, 2))];
        assert_eq!(match_winner(true, &table), Some(1));
        assert_eq!(match_winner(false, &table), Some(2));
        let tied = [(1, score(5, 0)), (2, score(5, 1))];
        assert_eq!(match_winner(true, &tied), None);
        assert_eq!(match_winner(false, &[(1, score(5, 0))]), None);
    }

    #[test]
    fn last_standing_ends_on_one_or_none_alive() {
        let rules = MatchRules {
            end: EndRules {
                time_limit: Some(100),
                last_standing: true,
                ..EndRules::default()
            },
            ..MatchRules::default()
        };
        let riders = entities(3);
        assert_eq!(end(&rules, 10, &riders), None);
        assert_eq!(end(&rules, 10, &riders[..1]), Some(RoundEnd::LastStanding));
        assert_eq!(end(&rules, 10, &[]), Some(RoundEnd::LastStanding));
        assert_eq!(end(&rules, 100, &riders), Some(RoundEnd::TimeLimit));
    }

    #[test]
    fn time_limit_alone_ignores_deaths() {
        let rules = MatchRules {
            respawn: Respawn::After(240),
            end: EndRules {
                time_limit: Some(100),
                ..EndRules::default()
            },
            ..MatchRules::default()
        };
        assert_eq!(end(&rules, 99, &[]), None);
        assert_eq!(end(&rules, 100, &entities(4)), Some(RoundEnd::TimeLimit));
    }

    #[test]
    fn no_human_left_ends_a_round_after_its_delay_without_respawns_only() {
        let mut rules = MatchRules {
            end: EndRules {
                no_human_left: Some(4),
                ..EndRules::default()
            },
            ..MatchRules::default()
        };
        let bots = entities(3);
        let roster = |humans_alive| Roster {
            riders: 4,
            humans: 1,
            alive: &bots,
            humans_alive,
            ..Roster::riders(4, &bots)
        };
        assert_eq!(rules.round_end(5, 0, &roster(1)), None);
        // The bots ride on for the delay, then the round ends.
        assert_eq!(rules.round_end(5, 3, &roster(0)), None);
        assert_eq!(
            rules.round_end(5, 4, &roster(0)),
            Some(RoundEnd::NoHumanLeft)
        );
        // A dead human may come back: the round goes on.
        rules.respawn = Respawn::After(10);
        assert_eq!(rules.round_end(5, 4, &roster(0)), None);
    }

    fn rounds_of(rounds: u32, limit: Option<u32>) -> MatchRules {
        MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: limit,
                last_standing: true,
                ..EndRules::default()
            },
            rounds,
            intermission: 3,
            wind_down: 0,
            final_intermission: 5,
            needs_human: false,
        }
    }

    fn step(flow: &mut MatchFlow, riders: usize, alive: &[Entity]) -> MatchStep {
        flow.advance(&Roster::riders(riders, alive))
    }

    /// Run `ticks` idle ticks with everyone alive.
    fn idle(flow: &mut MatchFlow, riders: &[Entity], ticks: u32) {
        for _ in 0..ticks {
            assert_eq!(step(flow, riders.len(), riders), MatchStep::Idle);
        }
    }

    /// Bring a fresh match to the first tick of round 1.
    fn playing(flow: &mut MatchFlow, riders: &[Entity]) {
        assert_eq!(
            step(flow, riders.len(), riders),
            MatchStep::Break { new_match: true }
        );
        begin(flow, riders, true);
    }

    /// From a `Break` to the first tick of the round.
    fn begin(flow: &mut MatchFlow, riders: &[Entity], new_match: bool) {
        assert_eq!(
            step(flow, riders.len(), riders),
            MatchStep::Countdown { new_match }
        );
        idle(flow, riders, flow.rules.intermission.max(1) - 1);
        assert_eq!(step(flow, riders.len(), riders), MatchStep::Go);
        assert_eq!(flow.phase(), MatchPhase::Playing);
    }

    /// Out of a `WindDown` of no length into the next round.
    fn next_round(flow: &mut MatchFlow, riders: &[Entity]) {
        assert_eq!(
            step(flow, riders.len(), riders),
            MatchStep::Break { new_match: false }
        );
        begin(flow, riders, false);
    }

    #[test]
    fn fewer_than_two_riders_keep_a_last_standing_match_free() {
        let mut flow = MatchFlow::new(rounds_of(2, None));
        let riders = entities(1);
        idle(&mut flow, &riders, 10);
        assert!(!flow.is_running());
        assert_eq!(step(&mut flow, 0, &[]), MatchStep::Idle);
    }

    #[test]
    fn a_second_rider_starts_a_countdown_then_round_one() {
        let mut flow = MatchFlow::new(rounds_of(2, None));
        playing(&mut flow, &entities(2));
        assert!(flow.is_running());
        assert_eq!(flow.round(), 1);
    }

    #[test]
    fn a_match_that_needs_a_human_waits_for_one_and_drops_when_none_is_left() {
        let rules = MatchRules {
            respawn: Respawn::After(10),
            end: EndRules {
                time_limit: Some(1000),
                ..EndRules::default()
            },
            intermission: 2,
            needs_human: true,
            ..MatchRules::default()
        };
        let mut flow = MatchFlow::new(rules);
        let riders = entities(3);
        // Bots alone never start it.
        idle(&mut flow, &riders, 5);
        assert!(!flow.is_running());
        // One human is enough without last standing.
        let with_human = Roster {
            humans: 1,
            ..Roster::riders(4, &riders)
        };
        assert_eq!(
            flow.advance(&with_human),
            MatchStep::Break { new_match: true }
        );
        for _ in 0..3 {
            flow.advance(&with_human);
        }
        assert_eq!(flow.phase(), MatchPhase::Playing);
        assert!(flow.may_spawn(false, &with_human));
        // The human leaves mid-round: the match is dropped, and the bots wait.
        let bots = Roster::riders(3, &riders);
        assert_eq!(flow.advance(&bots), MatchStep::Idle);
        assert!(!flow.is_running());
        assert!(!flow.may_spawn(false, &bots));
    }

    #[test]
    fn a_waiting_human_rides_free_until_the_match_can_start() {
        let rules = MatchRules {
            needs_human: true,
            ..rounds_of(3, None)
        };
        let flow = MatchFlow::new(rules);
        let alone = Roster {
            humans: 1,
            ..Roster::riders(1, &[])
        };
        assert!(flow.may_spawn(true, &alone));
        assert!(!flow.may_spawn(false, &alone));
        // A second rider: the countdown starts this tick, nobody is placed.
        let pair = Roster { riders: 2, ..alone };
        assert!(!flow.may_spawn(true, &pair));
    }

    #[test]
    fn the_last_rider_alive_wins_and_the_break_precedes_the_next_round() {
        let mut flow = MatchFlow::new(rounds_of(3, None));
        let riders = entities(3);
        playing(&mut flow, &riders);
        assert!(!flow.may_spawn(true, &Roster::riders(3, &riders)));
        idle(&mut flow, &riders, 5);
        // Two of three die.
        assert_eq!(
            step(&mut flow, 3, &riders[..1]),
            MatchStep::RoundOver {
                reason: RoundEnd::LastStanding,
                winner: Some(Side::Rider(riders[0]))
            }
        );
        assert_eq!((flow.phase(), flow.round()), (MatchPhase::WindDown, 1));
        next_round(&mut flow, &riders);
        assert_eq!(flow.round(), 2);
    }

    #[test]
    fn nobody_wins_when_the_last_riders_die_together_or_time_runs_out() {
        let mut flow = MatchFlow::new(rounds_of(3, Some(10)));
        let riders = entities(3);
        playing(&mut flow, &riders);
        assert_eq!(
            step(&mut flow, 3, &[]),
            MatchStep::RoundOver {
                reason: RoundEnd::LastStanding,
                winner: None
            }
        );
        next_round(&mut flow, &riders);
        // Time limit with several alive: round 2 lasts exactly 10 ticks.
        idle(&mut flow, &riders, 9);
        assert_eq!(
            step(&mut flow, 3, &riders),
            MatchStep::RoundOver {
                reason: RoundEnd::TimeLimit,
                winner: None
            }
        );
    }

    #[test]
    fn the_last_round_leads_to_the_standings_then_a_new_match() {
        let mut flow = MatchFlow::new(rounds_of(1, None));
        let riders = entities(2);
        playing(&mut flow, &riders);
        assert_eq!(
            step(&mut flow, 2, &riders[1..]),
            MatchStep::RoundOver {
                reason: RoundEnd::LastStanding,
                winner: Some(Side::Rider(riders[1]))
            }
        );
        assert_eq!(step(&mut flow, 2, &riders), MatchStep::MatchOver);
        idle(&mut flow, &riders, 4);
        assert_eq!(
            step(&mut flow, 2, &riders),
            MatchStep::Break { new_match: true }
        );
        begin(&mut flow, &riders, true);
        assert_eq!(flow.round(), 1);
    }

    #[test]
    fn a_leaver_counts_as_eliminated_and_too_few_riders_end_the_match() {
        let mut flow = MatchFlow::new(rounds_of(3, None));
        let riders = entities(2);
        playing(&mut flow, &riders);
        // One rider left the arena: one alive, the survivor wins.
        assert_eq!(
            step(&mut flow, 1, &riders[..1]),
            MatchStep::RoundOver {
                reason: RoundEnd::LastStanding,
                winner: Some(Side::Rider(riders[0]))
            }
        );
        // Still alone at the break: back to free riding.
        step(&mut flow, 1, &riders[..1]);
        assert_eq!(step(&mut flow, 1, &riders[..1]), MatchStep::Idle);
        assert!(!flow.is_running());
        assert_eq!(flow.round(), 0);
    }

    #[test]
    fn the_clock_counts_down_in_whole_seconds() {
        let mut flow = MatchFlow::new(rounds_of(2, Some(secs_to_ticks(90, TICK_HZ))));
        assert_eq!(flow.secs_left(TICK_HZ), None);
        let riders = entities(2);
        step(&mut flow, 2, &riders);
        step(&mut flow, 2, &riders);
        assert_eq!(flow.secs_left(TICK_HZ), Some(1));
        flow.enter(MatchPhase::Free, 0);
        playing(&mut flow, &riders);
        assert_eq!(flow.secs_left(TICK_HZ), Some(90));
        idle(&mut flow, &riders, secs_to_ticks(1, TICK_HZ));
        assert_eq!(flow.secs_left(TICK_HZ), Some(89));
    }

    #[test]
    fn the_top_scorer_has_the_most_kills_then_the_fewest_deaths() {
        let [a, b, c] = entities(3)[..] else {
            unreachable!()
        };
        let score = |kills, deaths| Score {
            kills,
            deaths,
            ..Score::default()
        };
        assert_eq!(
            top_scorer(&[(a, score(3, 5)), (b, score(4, 9)), (c, score(1, 0))]),
            Some(b)
        );
        assert_eq!(top_scorer(&[(a, score(3, 5)), (b, score(3, 2))]), Some(b));
        assert_eq!(top_scorer(&[(a, score(3, 2)), (b, score(3, 2))]), None);
        assert_eq!(top_scorer::<Entity>(&[]), None);
        // A late joiner at 0/0 is not ahead of riders who died without a kill.
        assert_eq!(top_scorer(&[(a, score(0, 1)), (b, score(0, 0))]), None);
    }
}
