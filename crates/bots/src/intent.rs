//! Intent: what a bot is after. One goal steers at a time, picked from the
//! bot's wants on its own cadence (`[tuning.intent]`), and hands the planner a
//! [`Guide`]: what the goal contributes to a look. Survival is not a goal: the
//! planner judges it first, whatever the guide says.

use glam::Vec2;

use crate::atlas::Atlas;
use crate::objective::Weights;
use crate::plan::Maneuver;
use crate::style::{Figure, Progress};
use crate::tuning::Tuning;
use crate::world::RiderSnapshot;

/// Every goal a bot can steer by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    /// Hunt: pressure a target, cut it off, hold territory.
    Fight,
    /// Ride the figure of the build (`crate::style`).
    Draw,
}

impl Goal {
    /// The goal a bot with `weights` wants.
    pub fn wanted(weights: &Weights) -> Self {
        if weights.style > 0.0 {
            Goal::Draw
        } else {
            Goal::Fight
        }
    }

    /// The goal's turns are due at set times, so news must watch them
    /// (`crate::news`).
    pub(crate) fn timed_turns(self) -> bool {
        self == Goal::Draw
    }
}

/// A brain's intent, kept from one look to the next.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Intent {
    /// The goal steering, and the tick it was picked.
    steering: Option<(Goal, u32)>,
    /// The opponent being pressured, so the bot does not dither between
    /// targets.
    pub focus: Option<u64>,
}

impl Intent {
    /// The goal steering at `tick`, picked anew every `cadence` ticks.
    pub fn steer(&mut self, tick: u32, weights: &Weights, cadence: u32) -> Goal {
        match self.steering {
            Some((goal, at)) if tick.saturating_sub(at) < cadence => goal,
            _ => {
                let goal = Goal::wanted(weights);
                self.steering = Some((goal, tick));
                goal
            }
        }
    }
}

/// What the steering goal contributes to one look.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Guide {
    /// The bot's place in the strategic map, with the chokepoint to cut a foe
    /// off at (kill intent), when the map has one.
    Fight { map: Option<(usize, Option<Vec2>)> },
    /// The figure and where the bot stands in it.
    Draw { figure: Figure, progress: Progress },
}

/// What the goal says of one candidate, one value per term it rates; the
/// planner counts them only for a line that has room.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Rating {
    pub style: f32,
    pub waypoint: f32,
    pub domain: f32,
}

/// The bot and budget of the look a guide is asked about.
#[derive(Clone, Copy)]
pub(crate) struct Ask<'a> {
    pub atlas: &'a Atlas,
    pub rider: &'a RiderSnapshot,
    pub weights: &'a Weights,
    pub tuning: &'a Tuning,
    /// Distance covered per tick.
    pub step: f32,
    pub horizon: u32,
}

impl Guide {
    /// The guide of `goal` for this look; `foes` are the perceived opponents'
    /// ids, nearest first.
    pub fn new(goal: Goal, ask: Ask, foes: impl Iterator<Item = u64>) -> Self {
        match goal {
            Goal::Fight => Guide::Fight {
                map: cut_point(ask, foes),
            },
            Goal::Draw => {
                let figure = Figure::new(ask.weights, &ask.tuning.artist);
                let points = ask
                    .rider
                    .trail
                    .points_f32(ask.rider.pos, ask.atlas.world.physics.trail_max_length);
                Guide::Draw {
                    figure,
                    progress: figure.progress(&points),
                }
            }
        }
    }

    /// The goal's own maneuvers, on top of the planner's.
    pub fn candidates(&self, ask: Ask) -> Vec<Maneuver> {
        match *self {
            Guide::Fight { .. } => Vec::new(),
            Guide::Draw { figure, progress } => figure.candidates(progress, ask.step, ask.horizon),
        }
    }

    /// The one line a bot on this goal is on: what a Reflex look checks.
    /// `current` is what is left of its plan.
    pub fn line(&self, ask: Ask, current: Option<Maneuver>) -> Maneuver {
        match self {
            Guide::Fight { .. } => current,
            // The figure's next turn at its exact time.
            Guide::Draw { .. } => self.candidates(ask).first().copied(),
        }
        .unwrap_or_else(Maneuver::hold)
    }

    /// Rate `maneuver`, whose line ends at `end`.
    pub fn rate(&self, ask: Ask, maneuver: &Maneuver, end: Vec2) -> Rating {
        match *self {
            Guide::Fight { map } => strategic(ask, map, end),
            Guide::Draw { figure, progress } => Rating {
                style: figure.rate(progress, maneuver, ask.step, ask.horizon),
                ..Rating::default()
            },
        }
    }

    /// Ticks until the goal's next turn is due, and between two turns.
    pub fn turn_times(&self, step: f32) -> Option<(u32, u32)> {
        match *self {
            Guide::Fight { .. } => None,
            Guide::Draw { figure, progress } => {
                Some((figure.due(progress, step), figure.each(step)))
            }
        }
    }
}

/// The bot's place in the strategic map and the nearest chokepoint it can cut a
/// perceived foe off at: where its kill intent leads (`Terms::waypoint`).
fn cut_point(ask: Ask, foes: impl Iterator<Item = u64>) -> Option<(usize, Option<Vec2>)> {
    let weights = ask.weights;
    if weights.waypoint <= 0.0 && weights.domain <= 0.0 {
        return None;
    }
    let map = ask.atlas.strategy()?;
    let me = map.index_of(ask.rider.id)?;
    let range = ask.tuning.strategy.waypoint_range;
    let cut = (weights.waypoint > 0.0)
        .then(|| {
            foes.filter_map(|id| map.waypoint(me, map.index_of(id)?))
                .filter(|cut| cut.pos.distance(ask.rider.pos_f32()) <= range)
                .min_by_key(|cut| (cut.left, cut.arrive))
                .map(|cut| cut.pos)
        })
        .flatten();
    crate::kernel::count(crate::kernel::Kernel::MapLooks, 1);
    if cut.is_some() {
        crate::kernel::count(crate::kernel::Kernel::Cuts, 1);
    }
    Some((me, cut))
}

/// What the strategic map says of a line ending at `end`: the progress it makes
/// towards the chokepoint to cut the target off at (`-1..=1`), and the share of
/// the cells around its end that the bot reaches first (`0..=1`).
fn strategic(ask: Ask, place: Option<(usize, Option<Vec2>)>, end: Vec2) -> Rating {
    let (Some(map), Some((me, cut))) = (ask.atlas.strategy(), place) else {
        return Rating::default();
    };
    let waypoint = cut.map_or(0.0, |cut| {
        let (from, to) = (ask.rider.pos_f32().distance(cut), end.distance(cut));
        // A bot that has arrived has nothing left to approach.
        if from < ask.atlas.space().grid().coarse_side() * ask.tuning.strategy.arrive_cells {
            0.0
        } else {
            ((from - to) / (ask.step * ask.horizon as f32)).clamp(-1.0, 1.0)
        }
    });
    let domain = if ask.weights.domain > 0.0 {
        map.claim(me, end)
    } else {
        0.0
    };
    Rating {
        style: 0.0,
        waypoint,
        domain,
    }
}

/// A foe a territory race covered, as a possible target.
#[derive(Clone, Copy)]
pub(crate) struct Prey {
    pub id: u64,
    /// Coarse cells it reaches first.
    pub cells: u32,
    pub distance: f32,
    /// Its rubber left.
    pub rubber: f32,
}

/// Whom to pressure: the most vulnerable of `prey` (index into it), unless the
/// `focus` of last time is nearly as vulnerable. Picked by the weights that
/// run the race, so whatever goal steers.
pub(crate) fn choose_target(
    tuning: &Tuning,
    base_rubber: f32,
    prey: &[Prey],
    focus: Option<u64>,
) -> Option<usize> {
    let t = &tuning.target;
    let vulnerability = |i: usize| {
        let foe = &prey[i];
        (1.0 + foe.cells as f32).ln() + t.distance * foe.distance / 1000.0
            - t.rubber * (1.0 - foe.rubber / base_rubber).clamp(0.0, 1.0)
    };
    let best = (0..prey.len()).min_by(|&a, &b| vulnerability(a).total_cmp(&vulnerability(b)))?;
    let kept = focus.and_then(|id| prey.iter().position(|f| f.id == id));
    Some(match kept {
        Some(k) if vulnerability(k) <= vulnerability(best) + t.stick => k,
        _ => best,
    })
}
