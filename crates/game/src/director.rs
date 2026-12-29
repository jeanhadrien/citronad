//! What a room plays beyond the match flow: its mode. The [`ModeDirector`] is
//! the seam between the match and whoever judges a round; [`DeclarativeDirector`]
//! runs the rules written in a room file (`shared::mode`).

use core::fmt::Debug;
use std::collections::BTreeMap;

use bevy_ecs::entity::Entity;
use bots::zones::ZoneRole;
use scene::room::{GameConfig, ZoneSetup};
use shared::spawn::SpawnLayout;
use shared::{Effect, ModeRules, ModeState, RoundCall, Teams};

use crate::api::{EngineView, ModeCue, ModeHud, RiderHandle};

/// One `Playing` tick as a director sees it: plain data in a stable order, so
/// a seeded match replays.
pub type TickSnapshot<'a> = shared::TickFacts<'a>;

/// The tick as the script API reads it, for a director that asks for it
/// ([`ModeDirector::needs_view`]).
#[derive(Clone, Debug, Default)]
pub struct MatchView {
    pub engine: EngineView,
    /// The player each handle of the view names. A player keeps its handle.
    pub players: BTreeMap<RiderHandle, Entity>,
}

/// What a director wants done to the world.
#[derive(Clone, Debug, PartialEq)]
pub enum DirectorAction {
    Effect(Effect),
    /// At most one per tick.
    EndRound(RoundCall),
    SetHud(Box<ModeHud>),
    PlayCue(ModeCue),
}

/// Judges the rounds of a match. Deterministic: no clock and no randomness of
/// its own, everything it reads is in the snapshot.
pub trait ModeDirector: Debug + Send + Sync {
    /// A countdown begins: forget the last round.
    fn on_round_start(&mut self);

    /// Whether [`ModeDirector::on_tick`] reads a [`MatchView`].
    fn needs_view(&self) -> bool {
        false
    }

    /// One `Playing` tick; the actions run in order. `view` is there when
    /// [`ModeDirector::needs_view`].
    fn on_tick(&mut self, snapshot: &TickSnapshot, view: Option<&MatchView>)
    -> Vec<DirectorAction>;

    /// The declarative rules the rounds follow, if the director has any: what
    /// the zones' meanings are read from.
    fn rules(&self) -> Option<&ModeRules> {
        None
    }

    /// What each of the room's zones means to the bots, in their order: by
    /// default, what [`ModeDirector::rules`] makes of them.
    fn zone_roles(&self, zones: &[ZoneSetup]) -> Vec<ZoneRole> {
        crate::zone::zone_roles(self.rules(), zones)
    }

    /// Points the winner of a round earns.
    fn round_win_points(&self) -> i32 {
        0
    }

    /// Whether points, not round wins, decide the match.
    fn awards_points(&self) -> bool {
        false
    }

    /// Whether `points` reaches a round-ending score target.
    fn score_target_reached(&self, _points: i32) -> bool {
        false
    }

    /// Whether a rule needs at least two riders to start (MATCH-5).
    fn needs_two_riders(&self) -> bool {
        false
    }
}

/// The triggers and actions of a room file.
#[derive(Debug, Default)]
pub struct DeclarativeDirector {
    rules: ModeRules,
    state: ModeState,
}

impl DeclarativeDirector {
    pub fn new(rules: ModeRules) -> Self {
        Self {
            rules,
            state: ModeState::default(),
        }
    }
}

impl ModeDirector for DeclarativeDirector {
    fn on_round_start(&mut self) {
        self.state = ModeState::default();
    }

    fn on_tick(
        &mut self,
        snapshot: &TickSnapshot,
        _view: Option<&MatchView>,
    ) -> Vec<DirectorAction> {
        let outcome = shared::evaluate(&self.rules, &mut self.state, snapshot);
        let effects = outcome.effects.into_iter().map(DirectorAction::Effect);
        let call = outcome.call.map(DirectorAction::EndRound);
        effects.chain(call).collect()
    }

    fn rules(&self) -> Option<&ModeRules> {
        Some(&self.rules)
    }

    fn round_win_points(&self) -> i32 {
        self.rules.scoring.round_win
    }

    fn awards_points(&self) -> bool {
        self.rules.awards_points()
    }

    fn score_target_reached(&self, points: i32) -> bool {
        self.rules.score_target_reached(points)
    }

    fn needs_two_riders(&self) -> bool {
        self.rules.needs_two_riders()
    }
}

/// The mode of a room, as a match plays it. The default is a plain free for
/// all: no teams, zones, inner walls or rules.
#[derive(Debug)]
pub struct RoomMode {
    /// Display label, empty without one.
    pub name: String,
    /// Empty for a free for all.
    pub teams: Teams,
    pub layout: SpawnLayout,
    pub zones: Vec<ZoneSetup>,
    /// Inner walls, `[x1, y1, x2, y2]`.
    pub walls: Vec<[f32; 4]>,
    pub director: Box<dyn ModeDirector>,
}

impl Default for RoomMode {
    fn default() -> Self {
        Self {
            name: String::new(),
            teams: Teams::default(),
            layout: SpawnLayout::default(),
            zones: Vec::new(),
            walls: Vec::new(),
            director: Box::new(DeclarativeDirector::default()),
        }
    }
}

impl RoomMode {
    /// The mode tables of a room file.
    pub fn of(config: &GameConfig) -> Self {
        Self {
            name: config.mode_name().to_owned(),
            teams: config.teams(),
            layout: config.spawn_layout(),
            zones: config.zones(),
            walls: config.walls().to_vec(),
            director: Box::new(DeclarativeDirector::new(config.mode_rules())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::{ModeAction, Rule, Score, Scoring, Target, Trigger};

    #[test]
    fn a_declarative_director_fires_a_condition_once_until_the_next_round() {
        let mut director = DeclarativeDirector::new(ModeRules {
            scoring: Scoring::default(),
            rules: vec![Rule {
                on: Trigger::TimeLimit,
                then: vec![
                    ModeAction::Announce {
                        text: "time".into(),
                        color: 0,
                    },
                    ModeAction::EndRound {
                        winner: Some(Target::Actor),
                        reason: None,
                    },
                ],
            }],
        });
        let riders = [shared::RiderFact {
            entity: Entity::from_raw_u32(1).unwrap(),
            team: None,
            alive: true,
            score: Score::default(),
        }];
        let up = TickSnapshot {
            riders: &riders,
            teams: &[],
            deaths: &[],
            zones: &[],
            time_up: true,
            no_humans: false,
        };
        let actions = director.on_tick(&up, None);
        assert!(matches!(
            actions[..],
            [
                DirectorAction::Effect(Effect::Announce { .. }),
                DirectorAction::EndRound(_)
            ]
        ));
        assert!(director.on_tick(&up, None).is_empty());
        director.on_round_start();
        assert_eq!(director.on_tick(&up, None), actions);
    }
}
