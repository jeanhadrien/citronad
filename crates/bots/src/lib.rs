//! Bot brain: look at a read-only `WorldSnapshot`, plan a maneuver, follow it.
//!
//! Pure and deterministic (no networking, wall clock or `rand`), so any runner
//! can drive it: `drive::drive` runs one tick for a set of brains. Bots act only
//! through ordinary `PlayerInput`s; physics is never touched.
//!
//! Difficulty is a budget (`config::BotKnobs`: reaction, horizon, variety,
//! noise); personality is the weight vector of the objective
//! (`objective::Weights`). One planner serves every build.

pub mod atlas;
pub mod attention;
pub mod config;
pub mod drive;
pub mod forecast;
pub mod grind;
pub mod kernel;
pub mod news;
pub mod noise;
pub mod objective;
pub mod plan;
pub mod planner;
pub mod race;
pub mod roster;
pub mod schedule;
pub mod space;
pub mod spec;
pub mod strategy;
pub mod style;
pub mod tuning;
pub mod world;

use atlas::Atlas;
use config::BotBuild;
use news::Seen;
use plan::{Action, Plan};
use planner::{Params, Report, plan as plan_maneuver, reflex, survives};
use schedule::{Level, SchedulerConfig, Tier, period, should_redecide};
use space::Scratch;
use style::Figure;

/// Version of the planner's behaviour. It enters every build's rating id
/// (`config::BotBuild::rating_id`), so a change in how the bots decide starts a
/// fresh rating history. Bump it with every behaviour change of this crate (and
/// re-bless the goldens and the lab's decision hashes); never for a refactor
/// that keeps every decision.
pub const PLANNER_VERSION: u32 = 11;

/// One bot's decision state across a life (or a round). A fresh life or round
/// gets a fresh brain.
#[derive(Clone, Debug)]
pub struct Brain {
    /// The build with its durations in ticks of the session's rate (the files
    /// hold seconds; see `BotBuild::at`).
    pub build: BotBuild,
    /// Ticks per second of the session this brain plays in.
    hz: f64,
    /// The turns still to emit.
    plan: Plan,
    /// Seeds the bot's misjudgments, so two brains with the same build and the
    /// same view still err differently. The caller picks it.
    seed: u64,
    /// Phase of this bot's planning ticks, so bots do not all plan at once.
    slot: usize,
    scratch: Scratch,
    /// Tick of the first look: the start of this brain's round.
    born: Option<u32>,
    /// The opponent being pressured, kept from one plan to the next so the
    /// bot does not dither between targets.
    target: Option<u64>,
    /// The last plan was to ride straight on.
    steady: bool,
    /// Plays a round of last rider standing: the round heats up.
    round: bool,
    /// What the last plan saw, to tell whether the world has news since.
    seen: Option<Seen>,
    /// Ticks the budget has held back this bot's cadence look (`drive`).
    owed: u32,
    /// The level of the last plan: what the budget charges for the next look.
    last: Level,
    /// The strategic map, shared with the other brains of the room (`drive`).
    strategy: Option<std::sync::Arc<strategy::Map>>,
}

/// What one tick decided.
#[derive(Clone)]
pub struct Decision {
    /// The steering input for this tick.
    pub action: Action,
    /// Set when this tick planned anew.
    pub report: Option<Report>,
    /// How much thinking this look got.
    pub level: Level,
    /// The look fell on the bot's reaction cadence.
    pub cadence: bool,
    /// A cadence look with a plan to compare to, in whose world nothing was
    /// new (see `news`): the bot keeps its plan, unless a due turn is deadly.
    pub quiet: bool,
}

impl Brain {
    /// A brain for `build` in a session of `hz` ticks per second: every
    /// duration of the build (seconds in the files) becomes ticks here, once,
    /// as `(secs * hz).round()` (at least 1 where 0 would stall the planner).
    pub fn new(build: BotBuild, seed: u64, slot: usize, hz: f64) -> Self {
        Self {
            build: build.at(hz),
            hz,
            plan: Plan::default(),
            seed,
            slot,
            scratch: Scratch::default(),
            born: None,
            target: None,
            steady: false,
            round: false,
            seen: None,
            owed: 0,
            last: Level::Full,
            strategy: None,
        }
    }

    /// The session rate this brain's durations were converted at.
    pub fn hz(&self) -> f64 {
        self.hz
    }

    /// The seed this brain's misjudgments come from.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The seat this brain plans in (its phase among the room's bots).
    pub fn slot(&self) -> usize {
        self.slot
    }

    /// The same bot for a new life: no plan, a new seed.
    pub fn reborn(&self, seed: u64) -> Self {
        Self::new(self.build.clone(), seed, self.slot, self.hz)
    }

    /// The same bot for a new round of last rider standing: it grows bolder
    /// as the round ages, so rounds come to an end.
    pub fn reborn_for_round(&self, seed: u64) -> Self {
        Self {
            round: true,
            ..self.reborn(seed)
        }
    }

    /// Whether this tick needs a look at the world: time to plan again, or a
    /// planned turn is due (and is checked before it is made). Other ticks
    /// are `Action::Hold` without a snapshot.
    pub fn wants_view(&self, tick: u32, scheduler: &SchedulerConfig) -> bool {
        self.on_cadence(tick, scheduler) || self.plan.due(tick)
    }

    /// The reaction cadence falls on `tick`, or the budget held the look back.
    pub(crate) fn on_cadence(&self, tick: u32, scheduler: &SchedulerConfig) -> bool {
        self.owed > 0
            || should_redecide(scheduler, tick, self.slot, self.build.knobs.reaction_ticks)
    }

    /// A planned turn is due at `tick`: a look that never waits.
    pub(crate) fn turn_due(&self, tick: u32) -> bool {
        self.plan.due(tick)
    }

    /// Ticks the budget has already held this bot's look back.
    pub(crate) fn owed(&self) -> u32 {
        self.owed
    }

    /// The budget holds this tick's cadence look back.
    pub(crate) fn defer(&mut self) {
        self.owed += 1;
    }

    /// The level the next look is charged at.
    pub(crate) fn last_level(&self) -> Level {
        self.last
    }

    /// The input for tick `world.tick` for the rider at `index`, under the
    /// level of detail `tier`. Plans anew on the reaction cadence, or at once
    /// when a due turn no longer survives the physics; otherwise follows the
    /// plan.
    pub fn act(
        &mut self,
        atlas: &Atlas,
        index: usize,
        tier: Tier,
        scheduler: &SchedulerConfig,
    ) -> Decision {
        self.act_capped(atlas, index, tier, scheduler, Level::Full)
    }

    /// [`Brain::act`] with the level of a cadence look held to at most `cap`
    /// (the runner's load valve). A due turn that no longer survives, and a
    /// Reflex line that fails its checks, still plan at Full: danger is never
    /// capped.
    pub fn act_capped(
        &mut self,
        atlas: &Atlas,
        index: usize,
        tier: Tier,
        scheduler: &SchedulerConfig,
        cap: Level,
    ) -> Decision {
        let tick = atlas.world.tick;
        let mut params = Params::new(&self.build, tier, self.seed);
        params.steady = self.steady;
        params.rounds = self.round;
        params.age = tick.saturating_sub(*self.born.get_or_insert(tick));
        self.plan.drop_before(tick);
        let cadence = self.on_cadence(tick, scheduler);
        let rest = self.plan.remaining(tick);
        let figure = Figure::of(&params.weights, &params.tuning.artist).is_some();
        let quiet = cadence
            && self.seen.as_ref().is_some_and(|seen| {
                !seen.news(
                    atlas,
                    index,
                    tier,
                    &params,
                    figure,
                    period(scheduler, self.build.knobs.reaction_ticks),
                    rest.as_ref()
                        .and_then(|rest| rest.turns().first().map(|t| t.at)),
                )
            });
        // A look in a quiet world keeps its plan, unless the turn that is due
        // no longer survives the physics: that always plans.
        let deadly = |plan: &Plan| {
            rest.as_ref()
                .is_some_and(|rest| plan.due(tick) && !survives(atlas, index, rest, &params))
        };
        // What a look in the plan's world thinks: a due turn that no longer
        // survives, or the first look, is Full; otherwise attention picks.
        let mut level = if quiet || !cadence {
            Level::Full
        } else {
            attention::pick(
                atlas,
                index,
                &params,
                self.seen.as_ref(),
                self.build.knobs.variety,
            )
            .min(cap)
        };
        let replan = (cadence && !quiet) || deadly(&self.plan);
        if replan && level != Level::Full && deadly(&self.plan) {
            level = Level::Full;
        }
        if cadence {
            self.owed = 0;
        }
        let report = replan.then(|| {
            let mut outcome = None;
            if level == Level::Reflex {
                outcome = reflex(atlas, index, &params.reflex(), &mut self.scratch, rest);
                if outcome.is_none() {
                    level = Level::Full;
                }
            }
            let mut outcome = outcome.unwrap_or_else(|| {
                let params = if level == Level::Tactical {
                    params.tactical()
                } else {
                    params
                };
                plan_maneuver(atlas, index, &params, &mut self.scratch, rest, self.target)
            });
            self.target = outcome.report.target;
            self.steady = outcome.maneuver.kind == plan::Kind::Hold;
            self.plan = Plan::start(tick, &outcome.maneuver);
            self.seen = Some(Seen::capture(atlas, index, tier, &params, &mut outcome));
            self.last = level;
            outcome.report
        });
        Decision {
            action: self.plan.take(tick),
            report,
            level: if quiet && report.is_none() {
                Level::Skip
            } else {
                level
            },
            cadence,
            quiet,
        }
    }
}
