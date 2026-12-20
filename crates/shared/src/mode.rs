//! Mode rules (`docs/specs/gameplay/match.md`, RULE rules): triggers checked
//! on each `Playing` tick and the actions they run. Pure: the caller gathers
//! the [`TickFacts`], applies the [`Effect`]s and hands the [`RoundCall`] to
//! `MatchFlow::advance_with`.

use bevy_ecs::entity::Entity;

use crate::{DeathRecord, RoundCall, Score, Side, TeamId, ZoneEvent, ZoneOwner};

/// What a rule waits for. A zone trigger names a zone by its index in the
/// room's list, `None` for any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Kill,
    TeamKill,
    ZoneConquered(Option<u8>),
    ZoneEntered(Option<u8>),
    ZoneExited(Option<u8>),
    LastRider,
    LastTeam,
    /// A side's points reach this. A round it ends also ends the match.
    ScoreTarget(i32),
    TimeLimit,
    NoHumans,
}

impl Trigger {
    /// A condition that stays true: its rule fires once a round.
    fn is_condition(self) -> bool {
        matches!(
            self,
            Self::LastRider
                | Self::LastTeam
                | Self::ScoreTarget(_)
                | Self::TimeLimit
                | Self::NoHumans
        )
    }

    /// The round-end reason of a rule that names none.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Kill => "Kill",
            Self::TeamKill => "Team kill",
            Self::ZoneConquered(_) => "Zone conquered",
            Self::ZoneEntered(_) => "Zone reached",
            Self::ZoneExited(_) => "Zone left",
            Self::LastRider => "Last rider standing",
            Self::LastTeam => "Last team standing",
            Self::ScoreTarget(_) => "Score reached",
            Self::TimeLimit => "Time limit",
            Self::NoHumans => "No humans left",
        }
    }
}

/// Whom an action is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The killer, the conquering side, the rider entering or leaving, the
    /// survivor, or the side that reached the score.
    Actor,
    /// The rider killed, or the owner of the zone.
    Victim,
    /// The side with the most points (no side on a tie).
    Leader,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModeAction {
    AddPoints {
        to: Target,
        points: i32,
    },
    /// Retire a rider, or every rider of a team.
    Retire(Target),
    /// `winner` of `None` (or a target with nobody) is a draw.
    EndRound {
        winner: Option<Target>,
        reason: Option<String>,
    },
    Announce {
        text: String,
        /// Packed RGB.
        color: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub on: Trigger,
    pub then: Vec<ModeAction>,
}

/// Points awarded without a rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scoring {
    pub kill: i32,
    pub team_kill: i32,
    pub death: i32,
    /// Awarded by the caller to the winner of a round.
    pub round_win: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeRules {
    pub scoring: Scoring,
    pub rules: Vec<Rule>,
}

impl ModeRules {
    /// Whether the room awards points: what decides the match winner (RULE-5).
    pub fn awards_points(&self) -> bool {
        self.scoring != Scoring::default()
            || self
                .actions()
                .any(|a| matches!(a, ModeAction::AddPoints { .. }))
    }

    /// Whether some rule can end a round (MATCH-24).
    pub fn can_end_round(&self) -> bool {
        self.actions()
            .any(|a| matches!(a, ModeAction::EndRound { .. }))
    }

    /// Whether some reachable rule can end a round under `rules` (MATCH-24).
    pub fn can_end_round_with(&self, rules: &crate::MatchRules) -> bool {
        self.rules.iter().any(|rule| {
            let reachable = match rule.on {
                Trigger::TimeLimit => rules.end.time_limit.is_some(),
                Trigger::NoHumans => rules.respawn == crate::Respawn::Never,
                _ => true,
            };
            reachable
                && rule
                    .then
                    .iter()
                    .any(|a| matches!(a, ModeAction::EndRound { .. }))
        })
    }

    /// Whether `points` meets any `ScoreTarget` rule that ends the round.
    pub fn score_target_reached(&self, points: i32) -> bool {
        self.rules.iter().any(|rule| {
            matches!(rule.on, Trigger::ScoreTarget(target) if points >= target)
                && rule
                    .then
                    .iter()
                    .any(|a| matches!(a, ModeAction::EndRound { .. }))
        })
    }

    /// Whether a rule requires at least two riders to play (MATCH-5).
    pub fn needs_two_riders(&self) -> bool {
        self.rules
            .iter()
            .any(|rule| matches!(rule.on, Trigger::LastRider))
    }

    fn actions(&self) -> impl Iterator<Item = &ModeAction> {
        self.rules.iter().flat_map(|r| &r.then)
    }
}

/// Which condition rules already fired. A default one at each `Countdown`.
#[derive(Clone, Debug, Default)]
pub struct ModeState {
    fired: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
pub struct RiderFact {
    pub entity: Entity,
    pub team: Option<TeamId>,
    /// After this tick's deaths.
    pub alive: bool,
    /// Before this tick's points.
    pub score: Score,
}

/// One `Playing` tick, as the rules see it.
#[derive(Clone, Copy, Debug)]
pub struct TickFacts<'a> {
    /// The whole roster, in a stable order.
    pub riders: &'a [RiderFact],
    /// The teams and their score before this tick; empty without teams.
    pub teams: &'a [(TeamId, Score)],
    pub deaths: &'a [DeathRecord],
    /// Zone index, owner and event.
    pub zones: &'a [(u8, ZoneOwner, ZoneEvent)],
    /// The round clock runs out on this tick.
    pub time_up: bool,
    /// No human rides and none can come back.
    pub no_humans: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// To the rider's and the team's score, whichever is given.
    Points {
        rider: Option<Entity>,
        team: Option<TeamId>,
        points: i32,
    },
    Retire(Entity),
    Announce {
        text: String,
        color: u32,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// In the order the actions ran (RULE-2).
    pub effects: Vec<Effect>,
    pub call: Option<RoundCall>,
}

/// Who a fired trigger is about: a rider, or a side with no single rider.
#[derive(Clone, Copy)]
struct Subjects {
    actor: Option<Side>,
    victim: Option<Side>,
}

struct Eval<'a> {
    facts: &'a TickFacts<'a>,
    out: Outcome,
}

impl Eval<'_> {
    fn team_of(&self, rider: Entity) -> Option<TeamId> {
        self.facts
            .riders
            .iter()
            .find(|r| r.entity == rider)
            .and_then(|r| r.team)
    }

    /// The side that wins or scores for `side`: a rider's team, if it has one.
    fn team_side(&self, side: Side) -> Side {
        match side {
            Side::Rider(rider) => Side::of(rider, self.team_of(rider)),
            team => team,
        }
    }

    fn add_points(&mut self, side: Side, points: i32) {
        let (rider, team) = match side {
            Side::Rider(rider) => (Some(rider), self.team_of(rider)),
            Side::Team(team) => (None, Some(team)),
        };
        self.out.effects.push(Effect::Points {
            rider,
            team,
            points,
        });
    }

    /// Every side's points, this tick's effects included.
    fn totals(&self) -> Vec<(Side, i32)> {
        let pending = |side: Side| -> i32 {
            self.out
                .effects
                .iter()
                .map(|e| match *e {
                    Effect::Points {
                        rider,
                        team,
                        points,
                    } => match side {
                        Side::Rider(r) if rider == Some(r) => points,
                        Side::Team(t) if team == Some(t) => points,
                        _ => 0,
                    },
                    _ => 0,
                })
                .sum()
        };
        let sides: Vec<(Side, i32)> = if self.facts.teams.is_empty() {
            self.facts
                .riders
                .iter()
                .map(|r| (Side::Rider(r.entity), r.score.points))
                .collect()
        } else {
            self.facts
                .teams
                .iter()
                .map(|(t, s)| (Side::Team(*t), s.points))
                .collect()
        };
        sides
            .into_iter()
            .map(|(side, before)| (side, before + pending(side)))
            .collect()
    }

    fn resolve(&self, target: Target, subjects: Subjects) -> Option<Side> {
        match target {
            Target::Actor => subjects.actor,
            Target::Victim => subjects.victim,
            Target::Leader => {
                let totals = self.totals();
                let most = totals.iter().map(|(_, p)| *p).max()?;
                let mut top = totals.iter().filter(|(_, p)| *p == most);
                match (top.next(), top.next()) {
                    (Some((side, _)), None) => Some(*side),
                    _ => None,
                }
            }
        }
    }

    fn run(&mut self, rule: &Rule, subjects: Subjects) {
        for action in &rule.then {
            match action {
                ModeAction::AddPoints { to, points } => {
                    if let Some(side) = self.resolve(*to, subjects) {
                        self.add_points(side, *points);
                    }
                }
                ModeAction::Retire(target) => {
                    let Some(side) = self.resolve(*target, subjects) else {
                        continue;
                    };
                    for rider in self.facts.riders.iter().filter(|r| r.alive) {
                        let hit = match side {
                            Side::Rider(entity) => rider.entity == entity,
                            Side::Team(team) => rider.team == Some(team),
                        };
                        let effect = Effect::Retire(rider.entity);
                        if hit && !self.out.effects.contains(&effect) {
                            self.out.effects.push(effect);
                        }
                    }
                }
                ModeAction::EndRound { winner, reason } => {
                    let winner = winner
                        .and_then(|t| self.resolve(t, subjects))
                        .map(|s| self.team_side(s));
                    let call = self.out.call.get_or_insert_with(|| RoundCall {
                        winners: Vec::new(),
                        reason: reason.clone().unwrap_or_else(|| rule.on.reason().into()),
                        end_match: false,
                    });
                    call.end_match |= matches!(rule.on, Trigger::ScoreTarget(_));
                    if let Some(side) = winner {
                        call.claim(side);
                    }
                }
                ModeAction::Announce { text, color } => {
                    self.out.effects.push(Effect::Announce {
                        text: text.clone(),
                        color: *color,
                    });
                }
            }
        }
    }

    /// The riders still riding once this tick's retirements are done.
    fn survivors(&self) -> Vec<&RiderFact> {
        self.facts
            .riders
            .iter()
            .filter(|r| r.alive && !self.out.effects.contains(&Effect::Retire(r.entity)))
            .collect()
    }

    /// Whom a condition rule is about, once for each side meeting it.
    fn met(&self, trigger: Trigger) -> Vec<Option<Side>> {
        match trigger {
            Trigger::LastRider => {
                let alive = self.survivors();
                if self.facts.riders.len() > 1 && alive.len() <= 1 {
                    vec![alive.first().map(|r| Side::of(r.entity, r.team))]
                } else {
                    Vec::new()
                }
            }
            Trigger::LastTeam => {
                let mut alive: Vec<TeamId> =
                    self.survivors().iter().filter_map(|r| r.team).collect();
                alive.sort_unstable();
                alive.dedup();
                if self.facts.teams.len() > 1 && alive.len() <= 1 {
                    vec![alive.first().map(|t| Side::Team(*t))]
                } else {
                    Vec::new()
                }
            }
            Trigger::ScoreTarget(target) => self
                .totals()
                .into_iter()
                .filter(|(_, points)| *points >= target)
                .map(|(side, _)| Some(side))
                .collect(),
            Trigger::TimeLimit if self.facts.time_up => vec![None],
            Trigger::NoHumans if self.facts.no_humans => vec![None],
            _ => Vec::new(),
        }
    }
}

/// Run the rules over one `Playing` tick: points of [`Scoring`], then the
/// rules of this tick's deaths and zone events, then the conditions, in the
/// order the rules are written.
pub fn evaluate(rules: &ModeRules, state: &mut ModeState, facts: &TickFacts) -> Outcome {
    let mut eval = Eval {
        facts,
        out: Outcome::default(),
    };

    for death in facts.deaths {
        let victim = Side::Rider(death.victim);
        if rules.scoring.death != 0 {
            eval.add_points(victim, rules.scoring.death);
        }
        let Some(killer) = death.cause.killer() else {
            continue;
        };
        if killer == death.victim {
            continue;
        }
        let team = eval.team_of(killer);
        let teammate = team.is_some() && team == eval.team_of(death.victim);
        let (trigger, points) = if teammate {
            (Trigger::TeamKill, rules.scoring.team_kill)
        } else {
            (Trigger::Kill, rules.scoring.kill)
        };
        if points != 0 {
            eval.add_points(Side::Rider(killer), points);
        }
        for rule in rules.rules.iter().filter(|r| r.on == trigger) {
            eval.run(
                rule,
                Subjects {
                    actor: Some(Side::Rider(killer)),
                    victim: Some(victim),
                },
            );
        }
    }

    for &(index, owner, event) in facts.zones {
        let wanted = |zone: Option<u8>| zone.is_none_or(|z| z == index);
        for rule in &rules.rules {
            let actor = match (rule.on, event) {
                (Trigger::ZoneConquered(z), ZoneEvent::Conquered { by }) if wanted(z) => by,
                (Trigger::ZoneEntered(z), ZoneEvent::Entered(r))
                | (Trigger::ZoneExited(z), ZoneEvent::Exited(r))
                    if wanted(z) =>
                {
                    Some(Side::Rider(r))
                }
                _ => continue,
            };
            eval.run(
                rule,
                Subjects {
                    actor,
                    victim: owner.side(),
                },
            );
        }
    }

    for (i, rule) in rules.rules.iter().enumerate() {
        if !rule.on.is_condition() || state.fired.contains(&i) {
            continue;
        }
        let met = eval.met(rule.on);
        if !met.is_empty() {
            state.fired.push(i);
        }
        for actor in met {
            eval.run(
                rule,
                Subjects {
                    actor,
                    victim: None,
                },
            );
        }
    }

    eval.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeathCause;

    fn id(n: u32) -> Entity {
        Entity::from_raw_u32(n).unwrap()
    }

    fn rider(n: u32, team: Option<u8>) -> RiderFact {
        RiderFact {
            entity: id(n),
            team: team.map(TeamId),
            alive: true,
            score: Score::default(),
        }
    }

    fn facts<'a>(riders: &'a [RiderFact]) -> TickFacts<'a> {
        TickFacts {
            riders,
            teams: &[],
            deaths: &[],
            zones: &[],
            time_up: false,
            no_humans: false,
        }
    }

    fn end(on: Trigger, winner: Option<Target>) -> Rule {
        Rule {
            on,
            then: vec![ModeAction::EndRound {
                winner,
                reason: None,
            }],
        }
    }

    #[test]
    fn leaving_the_ring_retires_and_the_last_rider_wins() {
        let rules = ModeRules {
            scoring: Scoring::default(),
            rules: vec![
                Rule {
                    on: Trigger::ZoneExited(None),
                    then: vec![ModeAction::Retire(Target::Actor)],
                },
                end(Trigger::LastRider, Some(Target::Actor)),
            ],
        };
        let riders = [rider(1, None), rider(2, None)];
        let exit = |n| (0, ZoneOwner::Neutral, ZoneEvent::Exited(id(n)));
        let one = [exit(1)];
        let out = evaluate(
            &rules,
            &mut ModeState::default(),
            &TickFacts {
                zones: &one,
                ..facts(&riders)
            },
        );
        assert_eq!(out.effects, [Effect::Retire(id(1))]);
        assert_eq!(out.call.unwrap().winner(), Some(Side::Rider(id(2))));
        // Both out on the same tick: a draw.
        let both = [exit(1), exit(2)];
        let out = evaluate(
            &rules,
            &mut ModeState::default(),
            &TickFacts {
                zones: &both,
                ..facts(&riders)
            },
        );
        assert_eq!(out.call.unwrap().winner(), None);
    }

    #[test]
    fn a_teammate_earns_no_kill_points_and_a_score_target_ends_the_match_once() {
        let rules = ModeRules {
            scoring: Scoring {
                kill: 10,
                ..Scoring::default()
            },
            rules: vec![end(Trigger::ScoreTarget(10), Some(Target::Actor))],
        };
        let riders = [rider(1, Some(0)), rider(2, Some(0)), rider(3, Some(1))];
        let teams = [(TeamId(0), Score::default()), (TeamId(1), Score::default())];
        let death = |victim, killer| DeathRecord {
            tick: None,
            victim: id(victim),
            cause: DeathCause::Trail(id(killer)),
        };
        let mut state = ModeState::default();
        let friendly = [death(2, 1)];
        let out = evaluate(
            &rules,
            &mut state,
            &TickFacts {
                teams: &teams,
                deaths: &friendly,
                ..facts(&riders)
            },
        );
        assert_eq!(out, Outcome::default());
        let enemy = [death(3, 1)];
        let tick = TickFacts {
            teams: &teams,
            deaths: &enemy,
            ..facts(&riders)
        };
        let call = evaluate(&rules, &mut state, &tick).call.unwrap();
        assert_eq!(call.winner(), Some(Side::Team(TeamId(0))));
        assert!(call.end_match);
        assert_eq!(evaluate(&rules, &mut state, &tick).call, None);
    }

    #[test]
    fn opposing_conquests_on_one_tick_draw() {
        let rules = ModeRules {
            scoring: Scoring::default(),
            rules: vec![end(Trigger::ZoneConquered(None), Some(Target::Actor))],
        };
        let conquered = |zone: u8, by: u8| {
            (
                zone,
                ZoneOwner::Team(TeamId(zone)),
                ZoneEvent::Conquered {
                    by: Some(Side::Team(TeamId(by))),
                },
            )
        };
        let zones = [conquered(0, 1), conquered(1, 0)];
        let out = evaluate(
            &rules,
            &mut ModeState::default(),
            &TickFacts {
                zones: &zones,
                ..facts(&[])
            },
        );
        assert_eq!(out.call.unwrap().winner(), None);
    }
}
