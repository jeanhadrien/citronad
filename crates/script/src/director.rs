//! A script as the director of a match.

use core::fmt;

use game::api::{EngineApi, EngineCommand, RiderHandle};
use game::{DeclarativeDirector, DirectorAction, MatchView, ModeDirector, TickSnapshot};
use shared::{Effect, ModeRules, RoundCall, Side};
use tracing::warn;

use crate::ScriptRuntime;
use crate::experience::error_hud;

/// Times in a row a failed script is rebuilt for a new round.
const MAX_RECOVERIES: u32 = 3;
/// What players are told: the error names the server's files and code.
const PUBLIC_ERROR: &str = "Mode script error";

/// A scripted match mode, on top of the room's declarative rules: they run and
/// score as without a script. A script that fails stops and says so; the match
/// goes on, and the next round starts the script afresh, [`MAX_RECOVERIES`]
/// times in a row at most.
pub struct ScriptMatchDirector {
    name: String,
    source: String,
    /// Failed rounds since the last clean one.
    failures: u32,
    /// The script has run a tick since the round began.
    ran: bool,
    runtime: ScriptRuntime,
    rules: DeclarativeDirector,
    seed: u64,
    draws: u64,
    reported: bool,
    /// An experience-only command was refused and logged.
    refused: bool,
}

impl ScriptMatchDirector {
    /// `name` is what error traces call the script; `seed` fixes its `rng`.
    pub fn new(name: &str, source: &str, rules: ModeRules, seed: u64) -> Result<Self, String> {
        Ok(Self {
            name: name.to_owned(),
            source: source.to_owned(),
            failures: 0,
            ran: false,
            runtime: ScriptRuntime::new(name, source)?,
            rules: DeclarativeDirector::new(rules),
            seed,
            draws: 0,
            reported: false,
            refused: false,
        })
    }

    pub fn last_error(&self) -> Option<&str> {
        self.runtime.error()
    }

    fn action(
        &mut self,
        command: EngineCommand,
        snapshot: &TickSnapshot,
        view: &MatchView,
        actions: &mut Vec<DirectorAction>,
    ) {
        let player = |handle: RiderHandle| view.players.get(&handle).copied();
        let team = |entity| {
            snapshot
                .riders
                .iter()
                .find(|fact| fact.entity == entity)
                .and_then(|fact| fact.team)
        };
        match command {
            EngineCommand::SetSpeedMult { handle, mult } => {
                actions.extend(
                    player(handle).map(|entity| DirectorAction::SetSpeedMult { entity, mult }),
                );
            }
            EngineCommand::SetRubber { handle, rubber } => {
                actions.extend(
                    player(handle).map(|entity| DirectorAction::SetRubber { entity, rubber }),
                );
            }
            EngineCommand::AddScore { handle, delta } => {
                actions.extend(player(handle).map(|entity| {
                    DirectorAction::Effect(Effect::Points {
                        rider: Some(entity),
                        team: team(entity),
                        points: delta,
                    })
                }));
            }
            EngineCommand::RetireRider(handle) => {
                actions.extend(
                    player(handle).map(|entity| DirectorAction::Effect(Effect::Retire(entity))),
                );
            }
            EngineCommand::Announce { text, color } => {
                actions.push(DirectorAction::Effect(Effect::Announce { text, color }));
            }
            EngineCommand::SetHud(hud) => actions.push(DirectorAction::SetHud(hud)),
            EngineCommand::PlayCue(cue) => actions.push(DirectorAction::PlayCue(cue)),
            EngineCommand::EndRound { winner, reason } => {
                let winners = winner
                    .and_then(player)
                    .map(|entity| team(entity).map_or(Side::Rider(entity), Side::Team));
                let mut reason = reason.unwrap_or_else(|| self.name.clone());
                shared::clip_text(&mut reason, shared::MAX_HUD_TEXT);
                actions.push(DirectorAction::EndRound(RoundCall {
                    winners: winners.into_iter().collect(),
                    reason,
                    end_match: false,
                }));
            }
            other @ (EngineCommand::SetWalls(_)
            | EngineCommand::SetPhysics(_)
            | EngineCommand::SetPaused(_)
            | EngineCommand::SpawnRider { .. }
            | EngineCommand::RetireAll
            | EngineCommand::EndExperience) => {
                // Once: a script may ask every tick.
                if !std::mem::replace(&mut self.refused, true) {
                    warn!(script = %self.name, command = ?other, "A match mode cannot do that; ignored");
                }
            }
        }
    }
}

impl fmt::Debug for ScriptMatchDirector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptMatchDirector")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl ModeDirector for ScriptMatchDirector {
    fn on_round_start(&mut self) {
        self.rules.on_round_start();
        let ran = std::mem::take(&mut self.ran);
        if self.runtime.error().is_none() {
            if ran {
                self.failures = 0;
            }
        } else if self.failures <= MAX_RECOVERIES {
            match ScriptRuntime::new(&self.name, &self.source) {
                Ok(runtime) => {
                    self.runtime = runtime;
                    self.reported = false;
                }
                Err(error) => warn!(script = %self.name, "Script not rebuilt: {error}"),
            }
        }
        self.runtime.round_start();
    }

    fn needs_view(&self) -> bool {
        true
    }

    fn on_tick(
        &mut self,
        snapshot: &TickSnapshot,
        view: Option<&MatchView>,
    ) -> Vec<DirectorAction> {
        let mut actions = self.rules.on_tick(snapshot, None);
        let Some(view) = view else {
            return actions;
        };
        let (seed, mut draws) = (self.seed, self.draws);
        let mut rng = || {
            draws += 1;
            split_mix(seed.wrapping_add(draws.wrapping_mul(0x9e37_79b9_7f4a_7c15)))
        };
        // A match spawns nobody for a script: its spawn handles name nobody.
        let mut api = EngineApi::new(&view.engine, u32::MAX, &mut rng);
        let result = self.runtime.tick(&mut api);
        let (commands, _) = api.finish();
        self.ran = true;
        self.draws = draws;
        match result {
            Ok(()) => {
                for command in commands {
                    self.action(command, snapshot, view, &mut actions);
                }
            }
            // Every tick: the round's reset would hide it, and an unchanged
            // HUD is not sent again.
            Err(error) => {
                if !std::mem::replace(&mut self.reported, true) {
                    self.failures += 1;
                    warn!(script = %self.name, failures = self.failures, "Script failed: {error}");
                }
                actions.push(DirectorAction::SetHud(Box::new(error_hud(
                    PUBLIC_ERROR.to_owned(),
                ))));
            }
        }
        actions
    }

    fn rules(&self) -> Option<&ModeRules> {
        self.rules.rules()
    }

    fn round_win_points(&self) -> i32 {
        self.rules.round_win_points()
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

/// The SplitMix64 finalizer.
fn split_mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}
