//! Intent: what a bot is after. One goal steers at a time: the team coach's
//! role, else the bot's own want. It hands the planner a [`Guide`]: what the
//! goal contributes to a look. Survival is not a goal: the planner judges it
//! first, whatever the guide says.

use glam::Vec2;

use crate::atlas::Atlas;
use crate::coach::{self, Base, Role};
use crate::objective::Weights;
use crate::plan::Maneuver;
use crate::style::{Figure, Progress};
use crate::tuning::{Goals, Tuning};
use crate::world::{RiderSnapshot, WorldSnapshot};

/// Every goal a bot can steer by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    /// Hunt: pressure a target, cut it off, hold territory.
    Fight,
    /// Ride the figure of the build (`crate::style`).
    Draw,
    /// Stay inside the team's own base.
    Hold,
    /// Stay near the own base and meet opponents heading for it.
    Guard,
    /// Get into an opponents' base and stay.
    Breach,
}

/// How far along its goal a bot is, for the report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// A goal without phases.
    #[default]
    None,
    /// Hold, Breach: on the way to the base.
    Approach,
    /// Hold: inside its own base.
    Keep,
    /// Guard: waiting on the side the opponents come from.
    Patrol,
    /// Guard: between the base and an opponent heading for it.
    Intercept,
    /// Guard: an opponent is inside the base.
    Defend,
    /// Breach: inside the opponents' base.
    Conquer,
}

impl From<Role> for Goal {
    fn from(role: Role) -> Self {
        match role {
            Role::Hold => Goal::Hold,
            Role::Guard => Goal::Guard,
            Role::Breach => Goal::Breach,
        }
    }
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

    /// The goal plays for a base: it needs a rating at every look.
    pub(crate) fn plays_zones(self) -> bool {
        matches!(self, Goal::Hold | Goal::Guard | Goal::Breach)
    }
}

/// A brain's intent, kept from one look to the next.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Intent {
    /// The opponent being pressured, so the bot does not dither between
    /// targets.
    pub focus: Option<u64>,
    /// The opponent the goal was about at the last look (a guard's intruder),
    /// kept while it stays near (`coach::threat`).
    pub held: Option<u64>,
}

impl Intent {
    /// The goal steering: the coach's `role`, else the bot's own want.
    pub fn steer(weights: &Weights, role: Option<Role>) -> Goal {
        role.map_or_else(|| Goal::wanted(weights), Goal::from)
    }
}

/// A guard's intruder: the opponent its base is attacked by, `held` while it
/// stays near (`coach::threat`). `None` without one, or without a base.
pub(crate) fn intruder<'a>(
    world: &'a WorldSnapshot,
    rider: &RiderSnapshot,
    goals: &Goals,
    held: Option<u64>,
) -> Option<&'a RiderSnapshot> {
    let team = rider.team?;
    let home = coach::own_base(&world.zones, team)?;
    coach::threat(world, team, home, goals, held)
}

/// Whether a look on `goal` takes up the fight: the build fights, and a zone
/// goal only against the opponent it is about (`Guide::weights`).
pub(crate) fn fights(
    goal: Goal,
    weights: &Weights,
    world: &WorldSnapshot,
    rider: &RiderSnapshot,
    goals: &Goals,
    held: Option<u64>,
) -> bool {
    weights.fights()
        && match goal {
            Goal::Fight | Goal::Draw => true,
            Goal::Hold | Goal::Breach => false,
            Goal::Guard => intruder(world, rider, goals, held).is_some(),
        }
}

/// What the steering goal contributes to one look.
#[derive(Clone, Debug)]
pub(crate) enum Guide {
    /// The bot's place in the strategic map, with the chokepoint to cut a foe
    /// off at (kill intent), when the map has one.
    Fight { map: Option<(usize, Option<Vec2>)> },
    /// The figure and where the bot stands in it.
    Draw { figure: Figure, progress: Progress },
    /// The place a zone goal is after.
    Zone(Place),
}

/// A disc a bot is after, with the way to it.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    disc: Base,
    /// Steps to the disc from every cell (`Space::distances`).
    steps: Vec<u16>,
    /// The bot's own distance to it, in units.
    from: f32,
    pub phase: Phase,
    /// The opponent to head off.
    pub target: Option<u64>,
}

impl Place {
    fn new(ask: Ask, disc: Base, phase: Phase, target: Option<u64>) -> Self {
        let space = ask.atlas.space();
        let pos = ask.rider.pos_f32();
        let block = ask.tuning.goals.block_ticks.min(u32::from(u16::MAX - 1)) as u16;
        let beyond = (ask.step * ask.horizon as f32 / space.grid().cell) as u16 + 2;
        let steps = space.distances(disc.center, disc.radius, block, pos, beyond);
        let mut place = Self {
            disc,
            steps,
            from: 0.0,
            phase,
            target,
        };
        place.from = place
            .distance(ask.atlas, pos)
            .unwrap_or_else(|| place.straight(ask.atlas, pos));
        place
    }

    /// Units to the disc from `p` the way around what is shut; `None` where
    /// the field knows no way (shut off, or past where it stopped).
    fn distance(&self, atlas: &Atlas, p: Vec2) -> Option<f32> {
        if self.disc.contains(p) {
            return Some(0.0);
        }
        let grid = atlas.space().grid();
        match self.steps[grid.cell_index(p)] {
            u16::MAX => None,
            steps => Some(f32::from(steps.max(1)) * grid.cell),
        }
    }

    /// The straight cardinal distance to the disc from `p`: never more than
    /// the way around.
    fn straight(&self, atlas: &Atlas, p: Vec2) -> f32 {
        let d = (p - self.disc.center).abs();
        (d.x + d.y - self.disc.radius).max(atlas.space().grid().cell)
    }

    /// `1` for a line that ends in the disc, else the share of its length
    /// gained towards it, `-1..=1`. A line that ends where the field knows no
    /// way claims no gain: the straight distance would flatter it.
    fn progress(&self, ask: Ask, end: Vec2) -> f32 {
        let length = ask.step * ask.horizon as f32;
        match self.distance(ask.atlas, end) {
            Some(0.0) => 1.0,
            Some(to) => ((self.from - to) / length).clamp(-1.0, 1.0),
            None => ((self.from - self.straight(ask.atlas, end)) / length).clamp(-1.0, 0.0),
        }
    }
}

/// The guide of a zone goal: where it leads, by the base and the opponents.
/// `None` when the room has no such base any more.
fn place(goal: Goal, ask: Ask) -> Option<Place> {
    let world = &ask.atlas.world;
    let team = ask.rider.team?;
    let t = &ask.tuning.goals;
    let pos = ask.rider.pos_f32();
    let home = coach::own_base(&world.zones, team)?;
    let core = |base: Base| Base {
        radius: base.radius * t.core,
        ..base
    };
    Some(match goal {
        Goal::Hold => {
            let phase = if home.contains(pos) {
                Phase::Keep
            } else {
                Phase::Approach
            };
            Place::new(ask, core(home), phase, None)
        }
        Goal::Breach => {
            let theirs = coach::foe_base(&world.zones, team, pos)?;
            let phase = if theirs.contains(pos) {
                Phase::Conquer
            } else {
                Phase::Approach
            };
            Place::new(ask, core(theirs), phase, None)
        }
        Goal::Guard => {
            let post = |towards: Vec2| Base {
                center: home.center
                    + (towards - home.center).normalize_or_zero() * home.radius * t.post,
                radius: home.radius * t.leash,
            };
            match coach::threat(world, team, home, t, ask.held) {
                Some(foe) if home.contains(foe.pos_f32()) => {
                    Place::new(ask, core(home), Phase::Defend, Some(foe.id))
                }
                Some(foe) => Place::new(ask, post(foe.pos_f32()), Phase::Intercept, Some(foe.id)),
                None => {
                    let theirs = coach::foe_base(&world.zones, team, home.center)?;
                    Place::new(ask, post(theirs.center), Phase::Patrol, None)
                }
            }
        }
        Goal::Fight | Goal::Draw => return None,
    })
}

/// What the goal says of one candidate, one value per term it rates; the
/// planner counts them only for a line that has room.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Rating {
    pub style: f32,
    pub waypoint: f32,
    pub domain: f32,
    /// What a zone goal adds to the line's score, already weighted.
    pub pull: f32,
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
    /// The opponent the goal was about at the last look (`Intent::held`).
    pub held: Option<u64>,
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
            // Without the base it is after, the bot fights as it would.
            Goal::Hold | Goal::Guard | Goal::Breach => place(goal, ask).map_or_else(
                || Guide::Fight {
                    map: cut_point(ask, foes),
                },
                Guide::Zone,
            ),
        }
    }

    /// The bot's `weights` as this goal uses them: a zone goal keeps only what
    /// survival and its place need, so it is not steered twice.
    pub fn weights(&self, weights: Weights, tuning: &Tuning) -> Weights {
        let Guide::Zone(place) = self else {
            return weights;
        };
        let kill = if place.target.is_some() { 1.0 } else { 0.0 };
        Weights {
            pressure: weights.pressure * kill,
            control: 0.0,
            engage: 0.0,
            waypoint: 0.0,
            domain: 0.0,
            grind: weights.grind * tuning.goals.grind,
            risk: weights.risk.max(tuning.goals.risk),
            ..weights
        }
    }

    pub fn phase(&self) -> Phase {
        match self {
            Guide::Zone(place) => place.phase,
            _ => Phase::None,
        }
    }

    /// The opponent the goal is about.
    pub fn target(&self) -> Option<u64> {
        match self {
            Guide::Zone(place) => place.target,
            _ => None,
        }
    }

    /// The goal's own maneuvers, on top of the planner's.
    pub fn candidates(&self, ask: Ask) -> Vec<Maneuver> {
        match *self {
            Guide::Fight { .. } | Guide::Zone(_) => Vec::new(),
            Guide::Draw { figure, progress } => figure.candidates(progress, ask.step, ask.horizon),
        }
    }

    /// The one line a bot on this goal is on: what a Reflex look checks.
    /// `current` is what is left of its plan.
    pub fn line(&self, ask: Ask, current: Option<Maneuver>) -> Maneuver {
        match self {
            Guide::Fight { .. } | Guide::Zone(_) => current,
            // The figure's next turn at its exact time.
            Guide::Draw { .. } => self.candidates(ask).first().copied(),
        }
        .unwrap_or_else(Maneuver::hold)
    }

    /// Rate `maneuver`, whose line ends at `end` and runs `hug` along
    /// something closed.
    pub fn rate(&self, ask: Ask, maneuver: &Maneuver, end: Vec2, hug: f32) -> Rating {
        match *self {
            Guide::Zone(ref place) => {
                let t = &ask.tuning.goals;
                let inside = if place.disc.contains(end) {
                    t.hug * hug
                } else {
                    0.0
                };
                Rating {
                    pull: t.pull * place.progress(ask, end) + inside,
                    ..Rating::default()
                }
            }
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
            Guide::Fight { .. } | Guide::Zone(_) => None,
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
        pull: 0.0,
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
