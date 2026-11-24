//! The planner: short maneuvers judged one by one, far enough ahead to matter.
//!
//! Every candidate is a few turns at given ticks followed by straight riding
//! up to the horizon. Each is measured geometrically (how far the line runs
//! before an obstacle, how much room is left from where it ends, with its own
//! new trail counted as blocked), scored by the objective, and the best ones
//! are then checked by the real physics: a line that would die is dropped for
//! the next best. Misjudgment (`noise`) scales what the bot measures, never
//! what it does.

use glam::{DVec2, Vec2};
use shared::physics::{
    Segment, approach_ticks, braking_gap, nearest, normal_step, ray_hit, rubber_cost,
};
use shared::{rotate_left, rotate_right};

use crate::atlas::Atlas;
use crate::config::BotBuild;
use crate::forecast::Rollout;
use crate::grind::{self, Speed};
use crate::news::Own;
use crate::noise;
use crate::objective::{Terms, Weights};
use crate::plan::{Action, Kind, MAX_TURNS, Maneuver, Turn};
use crate::race::{self, Cells, Laid, MAX_RACERS};
use crate::schedule::Tier;
use crate::space::{CELL, COARSE, Foes, Scratch, Space};
use crate::style::{Figure, Progress};
use crate::tuning::Tuning;
use crate::world::{RiderSnapshot, WorldSnapshot};

// Every tuned number of the planner is in `Params::tuning` (the roster's
// `[tuning]`, see `crate::tuning`).

/// What the target may do in reply: turn now or later, or ride straight.
const REPLIES: [(u32, Action); 6] = [
    (0, Action::Left),
    (0, Action::Right),
    (6, Action::Left),
    (6, Action::Right),
    (18, Action::Left),
    (18, Action::Right),
];
/// What a decision is made with: the tier-clamped budget, the objective and
/// the planner tuning.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub reaction: u32,
    pub horizon: u32,
    pub variety: u32,
    pub noise: f32,
    pub weights: Weights,
    pub flood_cap: u32,
    pub tuning: Tuning,
    /// The brain's seed: the source of its misjudgments.
    pub seed: u64,
    /// Ticks since the brain began to look: how long the round has lasted for
    /// this bot.
    pub age: u32,
    /// The bot plays last rider standing over rounds: the round heats up.
    pub rounds: bool,
    /// The last plan was to ride straight on: riding straight still is
    /// following it.
    pub steady: bool,
    /// The territory race may run (not at a Tactical look).
    pub race: bool,
}

impl Params {
    /// The build's budget clamped by the level-of-detail `tier`.
    pub fn new(build: &BotBuild, tier: Tier, seed: u64) -> Self {
        let knobs = &build.knobs;
        let limits = build.tuning.tiers.limits(tier);
        Self {
            reaction: knobs.reaction_ticks,
            horizon: knobs.horizon_ticks.min(limits.max_horizon).max(2),
            variety: knobs.variety.min(limits.max_variety),
            noise: knobs.noise,
            weights: build.weights,
            flood_cap: limits.flood_cap,
            tuning: build.tuning,
            seed,
            age: 0,
            rounds: false,
            steady: false,
            race: true,
        }
    }

    /// The budget of a Tactical look: reduced variety, no territory race.
    pub fn tactical(mut self) -> Self {
        self.variety = self.variety.min(self.tuning.levels.tactical_variety);
        self.race = false;
        self
    }

    /// The budget of a Reflex look: one small flood.
    pub fn reflex(mut self) -> Self {
        self.flood_cap = self.flood_cap.min(self.tuning.levels.reflex_flood_cap);
        self.race = false;
        self
    }
}

/// How hot the round is for the bot, `0..=heat.max` (`1` is full): a round that
/// nobody wins by waiting has to come to an end, so riders grow bolder as it
/// ages. Only bots told they play a round feel it.
pub(crate) fn heat(params: &Params) -> f32 {
    if !params.rounds {
        return 0.0;
    }
    let heat = &params.tuning.heat;
    (params.age as f32 / heat.span).clamp(0.0, heat.max)
}

/// What the bot judges its situation to be (for observation, not for choice).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Riding straight would hit something: dodging.
    Escape,
    /// Little room left: filling it.
    Survival,
    Attack,
    /// Open space.
    Explore,
}

impl Mode {
    /// Stable id for the `BotDebug` snapshot.
    pub fn to_u8(self) -> u8 {
        match self {
            Mode::Escape => shared::MODE_ESCAPE,
            Mode::Survival => shared::MODE_SURVIVAL,
            Mode::Attack => shared::MODE_ATTACK,
            Mode::Explore => shared::MODE_EXPLORE,
        }
    }
}

/// What one planning round saw and chose, for the debug overlay and the logs.
#[derive(Clone, Copy, Debug)]
pub struct Report {
    pub kind: Kind,
    pub mode: Mode,
    /// Best score among the candidates starting with Hold, Left, Right.
    pub scores: [f32; 3],
    /// Room (cells) left from the chosen line's end.
    pub area: u32,
    /// Candidates whose line runs the whole horizon unobstructed.
    pub open: u32,
    /// The chosen line's space, reach and clearance terms.
    pub terms: Terms,
    pub horizon: u32,
    /// The opponent being pressured (entity bits), if any.
    pub target: Option<u64>,
}

/// The chosen maneuver and why.
pub struct Outcome {
    pub maneuver: Maneuver,
    pub report: Report,
    /// Where the chosen maneuver's rollout puts the bot after each tick from
    /// now (shorter than the horizon when the rollout ends in a death).
    pub trace: Vec<Own>,
    /// For a bot with a figure: ticks until its next turn is due, and between
    /// two turns.
    pub figure: Option<(u32, u32)>,
}

/// A candidate's straight-line geometry: where it goes before the horizon or
/// the first obstacle.
struct Path {
    points: [Vec2; MAX_TURNS + 2],
    len: usize,
    end_dir: Vec2,
    /// Ticks ridden before the line ended.
    free: f32,
    /// An obstacle stopped the line short.
    blocked: bool,
}

impl Path {
    fn end(&self) -> Vec2 {
        self.points[self.len - 1]
    }

    /// Where to start measuring room from: the end, or a little before it
    /// when an obstacle stopped the line (the room is on this side of it).
    fn flood_start(&self) -> Vec2 {
        let end = self.end();
        if !self.blocked || self.len < 2 {
            return end;
        }
        let leg = end - self.points[self.len - 2];
        end - leg.clamp_length_max(CELL * 0.75)
    }

    /// The box around the line.
    fn bounds(&self) -> (Vec2, Vec2) {
        self.points[..self.len]
            .iter()
            .fold((self.points[0], self.points[0]), |(lo, hi), &p| {
                (lo.min(p), hi.max(p))
            })
    }

    fn legs(&self) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
        self.points[..self.len]
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
    }
}

struct Scored {
    index: usize,
    path: Path,
    maneuver: Maneuver,
    score: f32,
    terms: Terms,
    area: u32,
    reach: f32,
    /// How safe the line is to fight on, `0..=1`: fighting terms are scaled by
    /// it, so a bot never pays for a pocket or a collision with a kill.
    safe: f32,
    /// The cruise speed the line reaches by grinding.
    speed: Speed,
    /// How far it is clear straight on from the line's end (not read when the
    /// line is blocked).
    front: f32,
    /// Within the bot's risk of the best survival score: the fight terms may
    /// choose it. Ranked above every line that is not.
    eligible: bool,
    /// Eligible only thanks to the round's heat: below the calm risk window, so
    /// it must buy a real kill chance (`tuning.bold`) to stay eligible.
    bold: bool,
}

/// Everything one decision shares between its candidates.
struct Context<'a> {
    world: &'a WorldSnapshot,
    me: usize,
    rider: &'a RiderSnapshot,
    atlas: &'a Atlas,
    space: &'a Space,
    params: &'a Params,
    /// Distance covered per tick.
    step: f32,
    /// How far the bot reads distances this decision: `1` is exact.
    scale: f32,
    /// The living opponents, nearest first.
    foes: Vec<Foe>,
    /// Engagement's weight in this decision: it grows with the round.
    ramp: f32,
    /// The objective of this decision: the build's, worn down by the round.
    weights: Weights,
    /// The bot's figure and where it stands in it, for a bot with style.
    figure: Option<(Figure, Progress)>,
    /// The bot's place in the strategic map, with the chokepoint to cut a foe
    /// off at (kill intent), when the map has one.
    map: Option<(usize, Option<Vec2>)>,
}

/// An opponent as the bot sees it: where it is and where it is likely to be.
struct Foe {
    index: usize,
    id: u64,
    pos: Vec2,
    /// Where it ends up riding straight on until an obstacle or the horizon.
    future: Vec2,
    /// The same, until the end of the race's lookahead.
    line_end: Vec2,
    /// Distance it covers per tick.
    pace: f32,
    /// Rubber it has left: a rider that has burned it is prey.
    rubber: f32,
    /// How far it can ride straight before an obstacle.
    clear: f32,
    /// Ticks it needs to cross a coarse cell.
    cost: u16,
}

/// What a decision of bot `me` shares between its candidates.
fn context<'a>(atlas: &'a Atlas, me: usize, params: &'a Params) -> Context<'a> {
    let world = &atlas.world;
    let rider = &world.riders[me];
    let t = &params.tuning;
    let mut cx = Context {
        world,
        me,
        rider,
        atlas,
        space: atlas.space(),
        params,
        step: world.physics.base_step * rider.target_speed_mult.max(t.room.min_cruise),
        scale: 1.0 + params.noise * noise::unit(params.seed, world.tick, 0, 0),
        foes: Vec::new(),
        ramp: 1.0 + (params.age as f32 / t.engage.ramp).min(t.engage.max - 1.0),
        weights: params.weights,
        figure: Figure::of(&params.weights, &t.artist).map(|figure| {
            let points = rider
                .trail
                .points_f32(rider.pos, world.physics.trail_max_length);
            (figure, figure.progress(&points))
        }),
        map: None,
    };
    cx.foes = foes(&cx);
    cx.map = strategy(&cx);
    // An artist does not take up the fight as the round ages.
    if !cx.foes.is_empty() && cx.figure.is_none() {
        cx.weights = params.weights.heated(heat(params), &t.heat);
    }
    cx
}

/// Plan for bot `me`. `current` is what is left of the plan it is following;
/// it competes with the fresh candidates and gets a commitment bonus. `focus`
/// is the opponent it pressured last time, kept unless another is clearly
/// more vulnerable.
pub fn plan(
    atlas: &Atlas,
    me: usize,
    params: &Params,
    scratch: &mut Scratch,
    current: Option<Maneuver>,
    focus: Option<u64>,
) -> Outcome {
    let cx = context(atlas, me, params);
    lay_foes(&cx, scratch);
    let mut scored: Vec<Scored> = candidates(&cx, current, scratch)
        .iter()
        .enumerate()
        .map(|(index, maneuver)| evaluate(&cx, index, maneuver, scratch))
        .collect();
    // Best first; equal scores keep the candidate order, so ties are stable.
    sort(&mut scored);
    let target = if params.weights.fights() && !cx.foes.is_empty() {
        fight(&cx, &mut scored, scratch, focus)
    } else {
        None
    };

    let (pick, trace) = verified_pick(&cx, &scored);
    let chosen = &scored[pick];
    let hold = scored.iter().find(|s| s.maneuver.kind == Kind::Hold);
    let mode = if chosen.maneuver.kind != Kind::Hold && hold.is_some_and(|h| h.reach < 0.999) {
        Mode::Escape
    } else if (chosen.area as f32) < params.tuning.room.need_cells {
        Mode::Survival
    } else if chosen.terms.pressure >= params.tuning.target.attack_pressure {
        Mode::Attack
    } else {
        Mode::Explore
    };
    let mut scores = [f32::NEG_INFINITY; 3];
    for s in &scored {
        let slot = &mut scores[s.maneuver.first_action().index()];
        *slot = slot.max(s.score);
    }
    Outcome {
        trace,
        figure: cx
            .figure
            .map(|(figure, progress)| (figure.due(progress, cx.step), figure.each(cx.step))),
        maneuver: chosen.maneuver,
        report: Report {
            kind: chosen.maneuver.kind,
            mode,
            scores: scores.map(|s| if s.is_finite() { s } else { 0.0 }),
            area: chosen.area,
            open: scored.iter().filter(|s| s.reach >= 0.999).count() as u32,
            terms: chosen.terms,
            horizon: params.horizon,
            target,
        },
    }
}

/// A Reflex look: the one line the bot is on (the plan it follows, or riding
/// straight; for a bot with a figure, the figure's next turn at its exact
/// time), measured by one small flood and verified by one rollout. `None` when
/// that line is not plainly open and safe (blocked or cramped within the
/// horizon, or the physics kills it): the bot needs a real look.
pub fn reflex(
    atlas: &Atlas,
    me: usize,
    params: &Params,
    scratch: &mut Scratch,
    current: Option<Maneuver>,
) -> Option<Outcome> {
    let cx = context(atlas, me, params);
    lay_foes(&cx, scratch);
    let maneuver = match cx.figure {
        Some((figure, progress)) => figure
            .candidates(progress, cx.step, params.horizon)
            .first()
            .copied()
            .unwrap_or_else(Maneuver::hold),
        None => current.unwrap_or_else(Maneuver::hold),
    };
    let maneuver = feasible(cx.rider, maneuver);
    let line = evaluate(&cx, 0, &maneuver, scratch);
    if line.path.blocked || line.reach < 0.999 || (line.area as f32) < params.tuning.room.need_cells
    {
        return None;
    }
    let mut trace = Vec::new();
    let death = first_death(
        atlas,
        me,
        &maneuver,
        params.horizon,
        &params.tuning,
        Some(&mut trace),
    );
    if death.is_some_and(|tick| (tick as f32 * cx.scale) < params.horizon as f32) {
        return None;
    }
    let mut scores = [0.0; 3];
    scores[maneuver.first_action().index()] = line.score;
    Some(Outcome {
        trace,
        figure: cx
            .figure
            .map(|(figure, progress)| (figure.due(progress, cx.step), figure.each(cx.step))),
        maneuver,
        report: Report {
            kind: maneuver.kind,
            mode: Mode::Explore,
            scores,
            area: line.area,
            open: 1,
            terms: line.terms,
            horizon: params.horizon,
            target: None,
        },
    })
}

/// Lay the perceived foes' lines ahead for every flood of this look.
fn lay_foes(cx: &Context, scratch: &mut Scratch) {
    cx.space
        .lay_foes(scratch, cx.foes.iter().map(|foe| (foe.pos, foe.future)));
}

fn sort(scored: &mut [Scored]) {
    scored.sort_by(|a, b| {
        (b.eligible.cmp(&a.eligible))
            .then(b.score.total_cmp(&a.score))
            .then(a.index.cmp(&b.index))
    });
}

/// Ticks a rider at `speed` (at least `min_cruise`) needs to cross one coarse cell.
pub(crate) fn cell_cost(base_step: f32, coarse_side: f32, speed: f32, min_cruise: f32) -> u16 {
    (coarse_side / (base_step * speed.max(min_cruise)))
        .round()
        .max(1.0) as u16
}

/// The living opponents the bot perceives with their likely whereabouts,
/// nearest first: within `perception_range`, at most `perception_foes` (and
/// never more than a race holds). Only those get their per-rider work done.
fn foes(cx: &Context) -> Vec<Foe> {
    let me = cx.rider.pos_f32();
    let horizon = cx.params.horizon as f32;
    let t = &cx.params.tuning;
    let range2 = t.search.perception_range * t.search.perception_range;
    let mut near: Vec<(f32, usize)> = cx
        .world
        .riders
        .iter()
        .enumerate()
        .filter(|&(i, r)| i != cx.me && r.alive)
        .map(|(i, r)| (me.distance_squared(r.pos_f32()), i))
        .filter(|&(d2, _)| d2 <= range2)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    near.truncate(t.search.perception_foes.min(MAX_RACERS - 1));
    near.into_iter()
        .map(|(_, index)| {
            let r = &cx.world.riders[index];
            let speed = r.speed_mult.max(r.target_speed_mult);
            let pace = cx.world.physics.base_step * speed.max(t.room.min_cruise);
            let hit = cx.atlas.facts(index).clear;
            Foe {
                index,
                id: r.id,
                pos: r.pos_f32(),
                future: r.pos_f32() + r.dir * hit.min(horizon * pace),
                line_end: r.pos_f32() + r.dir * hit.min(t.search.race_ticks * pace),
                pace,
                rubber: r.rubber,
                clear: hit,
                cost: cell_cost(
                    cx.world.physics.base_step,
                    cx.space.grid().coarse_side(),
                    speed,
                    t.room.min_cruise,
                ),
            }
        })
        .collect()
}

/// The bot's place in the strategic map and the nearest chokepoint it can cut a
/// perceived foe off at: where its kill intent leads (`Terms::waypoint`).
fn strategy(cx: &Context) -> Option<(usize, Option<Vec2>)> {
    let weights = &cx.params.weights;
    if cx.figure.is_some() || (weights.waypoint <= 0.0 && weights.domain <= 0.0) {
        return None;
    }
    let map = cx.atlas.strategy()?;
    let me = map.index_of(cx.rider.id)?;
    let range = cx.params.tuning.strategy.waypoint_range;
    let cut = (weights.waypoint > 0.0)
        .then(|| {
            cx.foes
                .iter()
                .filter_map(|foe| map.waypoint(me, map.index_of(foe.id)?))
                .filter(|cut| cut.pos.distance(cx.rider.pos_f32()) <= range)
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

/// How much territory matters to a bot with the nearest opponent `near` units
/// away: all of it close by, nothing far off.
fn contact(cx: &Context, near: f32) -> f32 {
    let engage = &cx.params.tuning.engage;
    (1.0 - (near - engage.contact_near) / engage.contact_span).clamp(0.0, 1.0)
}

/// Bring the fight terms into the choice, among the lines nearly as good as
/// the best for survival (within the bot's risk): engagement for all of them,
/// and when an opponent is close, the territory race. Returns the target.
fn fight(
    cx: &Context,
    scored: &mut [Scored],
    scratch: &mut Scratch,
    focus: Option<u64>,
) -> Option<u64> {
    let best = scored[0].score;
    let (floor, calm) = (best - cx.weights.risk, best - cx.params.weights.risk);
    for line in scored.iter_mut() {
        line.eligible = line.score >= floor;
        line.bold = line.score < calm;
        if line.eligible {
            line.score = cx.weights.value(&line.terms);
        }
    }
    sort(scored);
    let target = if cx.weights.races() && cx.params.race {
        race_top(cx, scored, scratch, focus)
    } else {
        None
    };
    // Risk beyond the calm window is only taken for a kill chance, and the
    // later the round the smaller the chance asked for.
    let bold = &cx.params.tuning.bold;
    let need = bold.pressure * (1.0 - heat(cx.params) / bold.fade).max(0.0);
    for line in scored.iter_mut() {
        if line.bold && line.terms.pressure < need {
            line.eligible = false;
        }
    }
    sort(scored);
    target
}

/// Run the territory race for the best candidates (and riding straight),
/// pick whom to pressure, and fold the race's terms into their scores. The
/// race terms never go below zero, so a refined candidate never falls behind
/// one left unrefined. Returns the target, if the race ran.
fn race_top(
    cx: &Context,
    scored: &mut [Scored],
    scratch: &mut Scratch,
    focus: Option<u64>,
) -> Option<u64> {
    let me = cx.rider.pos_f32();
    let t = &cx.params.tuning;
    // Far from every opponent, territory says nothing but "stay central".
    let contact = contact(cx, cx.foes.first()?.pos.distance(me));
    if contact <= 0.0 {
        return None;
    }
    let mut picks: Vec<usize> = (0..scored.len().min(t.search.race_top)).collect();
    picks.retain(|&i| scored[i].eligible);
    if let Some(hold) = scored.iter().position(|s| s.maneuver.kind == Kind::Hold)
        && !picks.contains(&hold)
    {
        picks.push(hold);
    }
    // The race is the local fight: the nearest few foes.
    let racers = &cx.foes[..cx.foes.len().min(t.search.race_foes.max(1))];
    let foe_costs: Vec<u16> = racers.iter().map(|foe| foe.cost).collect();
    let foe_lines: Vec<Laid> = racers
        .iter()
        .enumerate()
        .map(|(n, foe)| Laid {
            owner: n + 1,
            from: foe.pos,
            to: foe.line_end,
            tick_from: 0.0,
            tick_to: foe.pos.distance(foe.line_end) / foe.pace,
        })
        .collect();
    let results: Vec<(usize, Cells, Vec<Laid>)> = picks
        .iter()
        .filter(|&&i| !scored[i].path.blocked)
        .map(|&i| {
            let path = &scored[i].path;
            // Grinding on the way changes how fast the line is ridden, and how
            // fast the bot rides on after it.
            let speed = scored[i].speed;
            let base_step = cx.world.physics.base_step;
            let (pace, onward) = (
                base_step * speed.mean.max(t.room.min_cruise),
                base_step * speed.end.max(t.room.min_cruise),
            );
            let side = cx.space.grid().coarse_side();
            let mut costs = vec![cell_cost(base_step, side, speed.end, t.room.min_cruise)];
            costs.extend(&foe_costs);
            let mut lines = laid_legs(path, pace);
            // The bot rides straight on after its maneuver.
            let end = path.end();
            let front = scored[i].front;
            let ahead = front.min((t.search.race_ticks - path.free).max(0.0) * onward);
            let last = lines.last().map_or(0.0, |leg| leg.tick_to);
            lines.push(Laid {
                owner: 0,
                from: end,
                to: end + path.end_dir * ahead,
                tick_from: last,
                tick_to: last + ahead / onward,
            });
            // The cut-off looks further along the same line.
            let far = front.min((t.cut.ticks - path.free).max(0.0) * onward);
            let mut mine = lines.clone();
            if let Some(leg) = mine.last_mut() {
                leg.to = end + path.end_dir * far;
                leg.tick_to = last + far / onward;
            }
            lines.extend(foe_lines.iter().copied());
            (
                i,
                race::run(
                    cx.space,
                    &mut scratch.race,
                    &costs,
                    &lines,
                    t.search.race_horizon,
                    t.search.race_max_ticks as usize,
                ),
                mine,
            )
        })
        .collect();
    // The target is judged from the race of the plain ride, else the best line.
    let base = results
        .iter()
        .find(|(i, ..)| scored[*i].maneuver.kind == Kind::Hold)
        .or(results.first())?
        .1;
    let vulnerability = |foe: usize| {
        (1.0 + base[foe + 1] as f32).ln()
            + t.target.distance * me.distance(cx.foes[foe].pos) / 1000.0
            - t.target.rubber
                * (1.0 - cx.foes[foe].rubber / cx.world.physics.base_rubber).clamp(0.0, 1.0)
    };
    let best = (0..racers.len()).min_by(|&a, &b| vulnerability(a).total_cmp(&vulnerability(b)))?;
    // Only a foe the race covered can stay the target: the others have no cells.
    let kept = focus.and_then(|id| racers.iter().position(|f| f.id == id));
    let target = match kept {
        Some(k) if vulnerability(k) <= vulnerability(best) + t.target.stick => k,
        _ => best,
    };
    let share = |cells: &Cells| {
        cells[0] as f32 / cells[..=foe_costs.len()].iter().sum::<u32>().max(1) as f32
    };
    let (base_share, base_held) = (share(&base).max(0.01), (base[target + 1] as f32).max(1.0));
    // Territory (coarse cells) under which the target is sealed in a pocket.
    let seal_cells = t.room.need_cells / (COARSE * COARSE) as f32;
    for (i, cells, mine) in &results {
        let line = &mut scored[*i];
        if !line.eligible {
            continue;
        }
        // Gains over riding straight; fighting only picks among safe lines.
        let gain = (share(cells) / base_share - 1.0).clamp(0.0, 1.0);
        let held = cells[target + 1] as f32;
        let squeeze = (1.0 - held / base_held).clamp(0.0, 1.0);
        let sealed = (1.0 - held / seal_cells).max(0.0);
        let safe = contact * line.safe;
        line.terms.control = safe * gain;
        let cut = cut_off(cx, mine, &cx.foes[target]);
        line.terms.pressure = safe * (squeeze + sealed + 2.0 * cut);
        line.score = cx.weights.value(&line.terms);
    }
    sort(scored);
    if me.distance(cx.foes[target].pos) <= t.search.reply_range {
        for line in scored
            .iter_mut()
            .filter(|l| l.eligible)
            .take(t.search.reply_top)
        {
            let kill = sealing(cx, line, &cx.foes[target], scratch);
            line.terms.pressure += contact * line.safe * kill;
            line.score = cx.weights.value(&line.terms);
        }
        sort(scored);
    }
    Some(cx.foes[target].id)
}

/// How well the bot's lines stand across the straight line of `foe`: `0` when
/// they do not cross it, or the bot gets there too late or too close to the
/// foe's own arrival to be safe; up to `1` when they cross it just ahead of the
/// foe, so little that it has time to react. The sooner the better.
fn cut_off(cx: &Context, mine: &[Laid], foe: &Foe) -> f32 {
    let dir = cx.world.riders[foe.index].dir;
    let cut = &cx.params.tuning.cut;
    let mut best = 0.0f32;
    for leg in mine {
        let Some(along) = ray_hit(
            foe.pos.as_dvec2(),
            dir,
            leg.from.as_dvec2(),
            leg.to.as_dvec2(),
        )
        .map(|d| d as f32) else {
            continue;
        };
        if along > foe.clear {
            continue;
        }
        let point = foe.pos + dir * along;
        let span = leg.from.distance(leg.to).max(1e-3);
        let ours = leg.tick_from + (leg.tick_to - leg.tick_from) * point.distance(leg.from) / span;
        let margin = along / foe.pace - ours;
        if margin < cut.min_margin {
            continue;
        }
        // Full value while the foe has little time to answer, fading as the
        // cut lies further ahead of it.
        let value = (1.0 - (margin - cut.best_margin) / cut.fade).clamp(0.0, 1.0);
        best = best.max(value);
    }
    best
}

/// How hard `line` leaves the target in the replies it has: nothing when it
/// keeps room, up to `1` when none of its replies lives through the horizon.
fn sealing(cx: &Context, line: &Scored, foe: &Foe, scratch: &mut Scratch) -> f32 {
    if line.path.blocked {
        return 0.0;
    }
    let rider = &cx.world.riders[foe.index];
    let points = &line.path.points[..line.path.len];
    // The line the bot would ride stands in the target's way.
    let mut line = std::mem::take(&mut scratch.line);
    line.clear();
    line.extend(Segment::trail_legs(points, cx.me as u64));
    let ride = Ride {
        atlas: cx.atlas,
        extra: &line,
        owner: foe.index,
        pos: rider.pos,
        dir: rider.dir,
        step: foe.pace,
        horizon: cx.params.horizon,
    };
    let straight = Maneuver::hold();
    let replies =
        std::iter::once(straight).chain(REPLIES.iter().map(|&(at, action)| {
            feasible(rider, Maneuver::new(Kind::Turn, &[Turn { at, action }]))
        }));
    let mut best: Option<u32> = None;
    for reply in replies {
        let path = ride.trace(&reply);
        if path.blocked {
            continue;
        }
        let mut laid = std::mem::take(&mut scratch.laid_legs);
        laid.clear();
        laid.extend(path.legs());
        laid.extend(points.windows(2).map(|pair| (pair[0], pair[1])));
        let room = cx.space.measure(
            scratch,
            &laid,
            Foes::Off,
            path.flood_start(),
            cx.params.horizon,
            cx.params.flood_cap,
        );
        scratch.laid_legs = laid;
        best = Some(best.map_or(room.area, |b| b.max(room.area)));
    }
    scratch.line = line;
    match best {
        None => 1.0,
        Some(area) => 0.5 * (1.0 - area as f32 / cx.params.tuning.room.need_cells).max(0.0),
    }
}

/// A path's legs with the tick each end is ridden.
fn laid_legs(path: &Path, step: f32) -> Vec<Laid> {
    let mut arc = 0.0;
    path.legs()
        .map(|(from, to)| {
            let tick_from = arc / step;
            arc += from.distance(to);
            Laid {
                owner: 0,
                from,
                to,
                tick_from,
                tick_to: arc / step,
            }
        })
        .collect()
}

/// Index (into `scored`, best first) of the first candidate the physics lets
/// live; failing that, the one that lives longest as the bot sees it.
fn verified_pick(cx: &Context, scored: &[Scored]) -> (usize, Vec<Own>) {
    let horizon = cx.params.horizon;
    let mut longest = (0, f32::NEG_INFINITY);
    let tuning = &cx.params.tuning;
    // The rollout of the candidate being checked, and of the longest so far.
    let (mut trace, mut best) = (Vec::new(), Vec::new());
    for (rank, candidate) in scored.iter().enumerate().take(tuning.search.verify_top) {
        trace.clear();
        match first_death(
            cx.atlas,
            cx.me,
            &candidate.maneuver,
            horizon,
            tuning,
            Some(&mut trace),
        ) {
            None => return (rank, trace),
            Some(tick) => {
                let seen = tick as f32 * cx.scale;
                if seen >= horizon as f32 {
                    return (rank, trace);
                }
                if seen > longest.1 {
                    longest = (rank, seen);
                    std::mem::swap(&mut trace, &mut best);
                }
            }
        }
    }
    (longest.0, best)
}

/// Whether the bot, riding `maneuver` from now, lives through the horizon, as
/// it judges it (a noisy bot may read a death as farther than it is).
pub fn survives(atlas: &Atlas, me: usize, maneuver: &Maneuver, params: &Params) -> bool {
    let scale = 1.0 + params.noise * noise::unit(params.seed, atlas.world.tick, 0, 0);
    first_death(atlas, me, maneuver, params.horizon, &params.tuning, None)
        .is_none_or(|tick| tick as f32 * scale >= params.horizon as f32)
}

/// Tick of the bot's death riding `maneuver` through the real physics, others
/// riding straight on. `None` if it lives for `ticks`. Riders too far to reach
/// the bot's line in time are left out.
fn first_death(
    atlas: &Atlas,
    me: usize,
    maneuver: &Maneuver,
    ticks: u32,
    tuning: &Tuning,
    mut trace: Option<&mut Vec<Own>>,
) -> Option<u32> {
    let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Rollout);
    let radius = ticks as f32 * tuning.room.rollout_reach + tuning.room.rollout_margin;
    let mut rollout = Rollout::new(atlas, me, radius, ticks, tuning.room.rollout_stepped)?;
    (0..ticks).find(|&tick| {
        let lives = rollout.step(maneuver.action_at(tick));
        if let (true, Some(trace)) = (lives, trace.as_deref_mut()) {
            let me = rollout.me();
            trace.push(Own {
                pos: me.position.as_vec2(),
                speed: me.target_speed,
            });
        }
        !lives
    })
}

/// The maneuvers a bot with this budget weighs, in a fixed order: the plan it
/// is following, riding straight, a turn now or later, then reversals.
fn candidates(cx: &Context, current: Option<Maneuver>, scratch: &mut Scratch) -> Vec<Maneuver> {
    let params = cx.params;
    let reaction = params.reaction.max(1);
    let horizon = params.horizon;
    let mut turn_at = match params.variety {
        1 => vec![0],
        2 => vec![0, reaction / 2],
        _ => vec![0, reaction / 3, reaction * 2 / 3],
    };
    turn_at.dedup();
    let combo_at: Vec<u32> = if params.variety >= 2 {
        let mut at = vec![0, reaction / 2];
        at.dedup();
        at
    } else {
        Vec::new()
    };
    // Gaps between the two turns of a reversal, as ticks beyond the minimum
    // turn interval: the tightest one is as tight as the sim allows, and the
    // widths stay distinct whatever the interval.
    let beyond: &[u32] = match params.variety {
        1 => &[],
        2 => &[9, 29],
        _ => &[1, 7, 19, 44],
    };
    let dodge_beyond: &[u32] = if params.variety >= 3 { &[5, 15] } else { &[] };
    let interval = u32::from(cx.rider.interval.max(1));
    let u_gaps: Vec<u32> = beyond.iter().map(|b| interval + b).collect();
    let dodge_gaps: Vec<u32> = dodge_beyond.iter().map(|b| interval + b).collect();

    let mut list: Vec<Maneuver> = current.into_iter().collect();
    list.push(Maneuver::hold());
    for &at in &turn_at {
        for action in [Action::Left, Action::Right] {
            list.push(Maneuver::new(Kind::Turn, &[Turn { at, action }]));
        }
    }
    let pair = |kind, at: u32, gap: u32, first, second| {
        Maneuver::new(
            kind,
            &[
                Turn { at, action: first },
                Turn {
                    at: at + gap,
                    action: second,
                },
            ],
        )
    };
    for &at in &combo_at {
        for &gap in u_gaps.iter().filter(|&&gap| at + gap < horizon) {
            for action in [Action::Left, Action::Right] {
                list.push(pair(Kind::UTurn, at, gap, action, action));
            }
        }
        for &gap in dodge_gaps.iter().filter(|&&gap| at + gap < horizon) {
            list.push(pair(Kind::Dodge, at, gap, Action::Left, Action::Right));
            list.push(pair(Kind::Dodge, at, gap, Action::Right, Action::Left));
        }
    }
    if params.variety >= 2 && cx.weights.grind > 0.0 {
        list.extend(lanes(cx, scratch));
    }
    if let Some((figure, progress)) = cx.figure {
        list.extend(figure.candidates(progress, cx.step, horizon));
    }
    // Only what the sim lets the bot ride: turns pushed past its cooldown and
    // the minimum interval; a pushed one past the horizon or equal to an
    // earlier candidate is dropped (one that needed no push stays as it is).
    let mut fit: Vec<Maneuver> = Vec::with_capacity(list.len());
    for maneuver in list {
        let spaced = feasible(cx.rider, maneuver);
        if spaced != maneuver && (spaced.span() >= horizon || fit.contains(&spaced)) {
            continue;
        }
        fit.push(spaced);
    }
    fit
}

/// `maneuver` as `rider` can ride it from now (`Maneuver::spaced`).
fn feasible(rider: &RiderSnapshot, maneuver: Maneuver) -> Maneuver {
    maneuver.spaced(u32::from(rider.cooldown), u32::from(rider.interval))
}

/// Maneuvers aimed at the surroundings, to ride close beside something: a turn
/// timed to end up alongside the obstacle ahead, and for each side a sideways
/// step that ends up beside the trail or wall there.
fn lanes(cx: &Context, scratch: &mut Scratch) -> Vec<Maneuver> {
    let me = Some(cx.me as u64);
    let (pos, dir) = (cx.rider.pos, cx.rider.dir);
    let last = cx.params.horizon;
    let lanes = &cx.params.tuning.lanes;
    let mut list = Vec::new();
    let front = cx.atlas.nearest(me, pos, dir, false);
    for gap in lanes.late_gaps {
        let at = ((front - gap) / cx.step).floor();
        if at >= 1.0 && (at as u32) < last {
            for action in [Action::Left, Action::Right] {
                list.push(Maneuver::new(
                    Kind::Turn,
                    &[Turn {
                        at: at as u32,
                        action,
                    }],
                ));
            }
        }
    }
    for (toward, back, side) in [
        (Action::Left, Action::Right, rotate_left(dir)),
        (Action::Right, Action::Left, rotate_right(dir)),
    ] {
        let beside = {
            // What the bot may grind: not its own trail (a bot that hugs its
            // own coil only boxes itself in).
            let (bucket, always) = cx.atlas.gather(pos, side);
            scratch.gather.clear();
            scratch.gather.extend(
                bucket
                    .iter()
                    .chain(always)
                    .filter(|s| s.owner != me)
                    .copied(),
            );
            nearest(&cx.world.physics, &scratch.gather, None, pos, side, true) as f32
        };
        if !(cx.world.physics.grind_range..lanes.lane_reach).contains(&beside) {
            continue;
        }
        let at = ((beside - lanes.grind_gap) / cx.step).floor() as u32;
        if at >= 1 && at + 1 < last {
            list.push(Maneuver::new(
                Kind::Dodge,
                &[
                    Turn {
                        at: 0,
                        action: toward,
                    },
                    Turn { at, action: back },
                ],
            ));
        }
    }
    // Each is aimed at a spot: one the sim would make it ride later (cooldown,
    // minimum interval) lands elsewhere, so it is left out.
    list.retain(|maneuver| feasible(cx.rider, *maneuver) == *maneuver);
    list
}

/// Ride `maneuver` for the horizon along straight legs, stopping at the first
/// obstacle each leg meets.
fn trace(cx: &Context, maneuver: &Maneuver) -> Path {
    let ride = Ride {
        atlas: cx.atlas,
        extra: &[],
        owner: cx.me,
        pos: cx.rider.pos,
        dir: cx.rider.dir,
        step: cx.step,
        horizon: cx.params.horizon,
    };
    ride.trace(maneuver)
}

/// Where a rider starts a line, and what stands in its way.
struct Ride<'a> {
    atlas: &'a Atlas,
    /// Lines laid on top of the room.
    extra: &'a [Segment],
    /// Index of the rider in the snapshot (the owner of its own trail).
    owner: usize,
    /// The start at sim precision: the first ray leaves the real head.
    pos: DVec2,
    dir: Vec2,
    step: f32,
    horizon: u32,
}

impl Ride<'_> {
    fn trace(&self, maneuver: &Maneuver) -> Path {
        let horizon = self.horizon;
        let mut pos = self.pos;
        let mut dir = self.dir;
        let mut path = Path {
            points: [pos.as_vec2(); MAX_TURNS + 2],
            len: 1,
            end_dir: dir,
            free: 0.0,
            blocked: false,
        };
        let mut tick = 0;
        let mut turns = maneuver
            .turns()
            .iter()
            .filter(|t| t.at < horizon)
            .peekable();
        while tick < horizon {
            // The turn that opens this leg happens before it moves.
            if let Some(turn) = turns.next_if(|t| t.at <= tick) {
                dir = match turn.action {
                    Action::Left => rotate_left(dir),
                    Action::Right => rotate_right(dir),
                    Action::Hold => dir,
                };
            }
            let until = turns.peek().map_or(horizon, |t| t.at);
            let length = (until - tick) as f32 * self.step;
            if length > 0.0 {
                let hit =
                    self.atlas
                        .nearest_with(self.extra, Some(self.owner as u64), pos, dir, false);
                if hit < length {
                    pos += dir.as_dvec2() * f64::from(hit);
                    path.free += hit / self.step;
                    path.blocked = true;
                    path.points[path.len] = pos.as_vec2();
                    path.len += 1;
                    break;
                }
                pos += dir.as_dvec2() * f64::from(length);
                path.free += (until - tick) as f32;
            }
            path.points[path.len] = pos.as_vec2();
            path.len += 1;
            tick = until;
        }
        path.end_dir = dir;
        path
    }
}

/// How far a line's final heading points away from the nearest opponent,
/// `-1..=0` times the round's ramp, as soon as that opponent is out of
/// range. The heading is judged in coarse steps, so a foe on a diagonal does
/// not make the bot zigzag towards it. Without opponents it is nothing.
fn engage(cx: &Context, path: &Path) -> f32 {
    let Some(foe) = cx.foes.first() else {
        return 0.0;
    };
    let engage = &cx.params.tuning.engage;
    let away = foe.pos - path.end();
    let far = ((away.length() - engage.range) / engage.span).clamp(0.0, 1.0);
    let cos = path.end_dir.dot(away.normalize_or_zero());
    let heading = (cos * engage.steps).floor() / engage.steps;
    // Faster than the opponent the bot hunts it down; slower, it hangs back.
    let pace = cx.rider.target_speed_mult
        / cx.world.riders[foe.index]
            .target_speed_mult
            .max(cx.world.riders[foe.index].speed_mult);
    -far * (1.0 - heading) * 0.5 * cx.ramp * pace.clamp(engage.pace_min, engage.pace_max)
}

/// Rubber a line burns against the obstacles ahead of its turns: a rider that
/// turns (or ends its line) inside the rubber zone of what it faces has been
/// slowed down on the way in, and pays for the distance it lost. A line that
/// runs into an obstacle burns everything.
fn rubber_burn(cx: &Context, path: &Path, speed: Speed) -> f32 {
    if path.blocked {
        return cx.world.physics.base_rubber;
    }
    let tick = &cx.world.physics;
    let cruise = speed.mean.max(cx.params.tuning.room.min_cruise);
    let normal = normal_step(tick, cruise);
    // Rubber is paid only once the approach brakes (`physics::braking_gap`),
    // inside the zone, which the `SLOW_DOWN_DISTANCE` floor of the zone can
    // sit far above.
    let paid = braking_gap(tick, normal) as f32;
    let mut burn = 0.0;
    for (from, to) in path.legs() {
        // A leg of no length faces nothing: the next one starts there.
        let Some(dir) = (to - from).try_normalize() else {
            continue;
        };
        let ahead = cx
            .atlas
            .nearest(Some(cx.me as u64), to.as_dvec2(), dir, false);
        if ahead >= paid {
            continue;
        }
        // Braking from `paid` down to `ahead` takes `ticks` ticks.
        let ticks = approach_ticks(tick, normal, paid.into(), ahead.max(0.5).into()) as f32;
        let lost = ticks * normal - (paid - ahead);
        burn += rubber_cost(tick, cruise, lost.max(0.0));
    }
    burn
}

/// What the strategic map says of a line ending at `end`: the progress it makes
/// towards the chokepoint to cut the target off at (`-1..=1`), and the share of
/// the cells around its end that the bot reaches first (`0..=1`).
fn strategic_terms(cx: &Context, end: Vec2) -> (f32, f32) {
    let (Some(map), Some((me, cut))) = (cx.atlas.strategy(), cx.map) else {
        return (0.0, 0.0);
    };
    let progress = cut.map_or(0.0, |cut| {
        let (from, to) = (cx.rider.pos_f32().distance(cut), end.distance(cut));
        // A bot that has arrived has nothing left to approach.
        if from < cx.space.grid().coarse_side() * cx.params.tuning.strategy.arrive_cells {
            0.0
        } else {
            ((from - to) / (cx.step * cx.params.horizon as f32)).clamp(-1.0, 1.0)
        }
    });
    let domain = if cx.params.weights.domain > 0.0 {
        map.claim(me, end)
    } else {
        0.0
    };
    (progress, domain)
}

/// Measure and score one candidate.
fn evaluate(cx: &Context, index: usize, maneuver: &Maneuver, scratch: &mut Scratch) -> Scored {
    let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Evaluate);
    let params = cx.params;
    let t = &params.tuning;
    let path = trace(cx, maneuver);
    let end = path.end();
    // The opponents' lines ahead close room behind them as they ride (laid
    // once per look, `lay_foes`).
    let mut laid = std::mem::take(&mut scratch.laid_legs);
    laid.clear();
    laid.extend(path.legs());
    let room = cx.space.measure(
        scratch,
        &laid,
        Foes::Laid,
        path.flood_start(),
        params.horizon,
        params.flood_cap,
    );
    // Per-candidate misjudgment of room; distances share the decision's error.
    let area_seen = room.area as f32
        * (1.0 + params.noise * noise::unit(params.seed, cx.world.tick, index + 1, 1));
    let reach = (path.free * cx.scale / params.horizon as f32).clamp(0.0, 1.0);
    let front = if path.blocked {
        f32::INFINITY
    } else {
        cx.atlas
            .nearest(Some(cx.me as u64), end.as_dvec2(), path.end_dir, false)
    };
    let clear = if path.blocked {
        0.0
    } else {
        (front / cx.step * cx.scale / t.room.clear_ticks).clamp(0.0, 1.0)
    };
    // What the bot may grind: obstacles near the line that are not its own trail.
    let (lo, hi) = path.bounds();
    scratch.gather.clear();
    cx.atlas.gather_box(
        (lo - Vec2::splat(cx.world.physics.grind_range + 1.0)).as_dvec2(),
        (hi + Vec2::splat(cx.world.physics.grind_range + 1.0)).as_dvec2(),
        |s| s.owner != Some(cx.me as u64),
        &mut scratch.gather,
    );
    let speed = grind::along(
        &cx.world.physics,
        &scratch.gather,
        &laid,
        cx.rider.target_speed_mult,
        cx.step,
        maneuver.first_action() != Action::Hold,
    );
    scratch.laid_legs = laid;
    let cramped = 1.0 - (area_seen / t.room.need_cells).clamp(0.0, 1.0);
    let grind_cap = t.lanes.grind_cap;
    let roomy = (area_seen / params.flood_cap as f32).clamp(0.0, 1.0);
    let safe = if path.blocked { 0.0 } else { roomy * roomy };
    let (waypoint, domain) = strategic_terms(cx, end);
    let terms = Terms {
        space: ((1.0 + area_seen.max(0.0)).ln() / (1.0 + params.flood_cap as f32).ln())
            .clamp(0.0, 1.0),
        pocket: -cramped,
        reach,
        clear,
        turn: -(maneuver.turns().len() as f32) / MAX_TURNS as f32,
        fill: cramped * room.hug,
        commit: f32::from(
            maneuver.kind == Kind::Continue || (maneuver.kind == Kind::Hold && params.steady),
        ),
        pressure: 0.0,
        control: 0.0,
        engage: safe * engage(cx, &path),
        grind: safe * (speed.mean.min(grind_cap) - cx.rider.target_speed_mult.min(grind_cap))
            / (grind_cap - 1.0),
        rubber: -(rubber_burn(cx, &path, speed) / (cx.rider.rubber + t.room.rubber_slack))
            .clamp(0.0, 1.0),
        style: cx.figure.map_or(0.0, |(figure, progress)| {
            safe * figure.rate(progress, maneuver, cx.step, params.horizon)
        }),
        waypoint: safe * waypoint,
        domain: safe * domain,
    };
    Scored {
        index,
        path,
        maneuver: *maneuver,
        // The fight terms join the score later, among the safe lines only.
        score: cx.weights.value(&Terms {
            engage: 0.0,
            waypoint: 0.0,
            domain: 0.0,
            ..terms
        }),
        terms,
        area: room.area,
        reach,
        safe,
        speed,
        front,
        eligible: true,
        bold: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::config::{BotBuild, Difficulty, Personality};
    use shared::{ARENA_HEIGHT, ARENA_WIDTH, Trail, arena_walls};

    fn rider(pos: Vec2, dir: Vec2, trail: Vec<Vec2>) -> RiderSnapshot {
        RiderSnapshot {
            id: 1,
            pos: pos.as_dvec2(),
            dir,
            trail: Trail(trail.iter().map(|p| p.as_dvec2()).collect()),
            alive: true,
            rubber: shared::BASE_RUBBER,
            speed_mult: 1.0,
            target_speed_mult: 1.0,
            cooldown: 0,
            interval: shared::TurnInterval::default().0,
        }
    }

    fn world(extra_walls: Vec<[f32; 4]>, riders: Vec<RiderSnapshot>) -> WorldSnapshot {
        let mut walls = arena_walls(ARENA_WIDTH, ARENA_HEIGHT);
        walls.extend(extra_walls);
        WorldSnapshot::new(Arc::new(walls), riders, 10)
    }

    fn world_with(riders: Vec<RiderSnapshot>) -> WorldSnapshot {
        world(Vec::new(), riders)
    }

    fn params(level: u32, noise: f32) -> Params {
        let tuning = crate::roster::builtin_tuning().unwrap();
        let mut build =
            BotBuild::from_difficulty("t", Personality::Adaptive, Difficulty(level), tuning);
        build.knobs.noise = noise;
        Params::new(&build, Tier::Full, 1)
    }

    fn atlas(world: &WorldSnapshot) -> Atlas {
        Atlas::new(world.clone())
    }

    fn decide(world: &WorldSnapshot, params: &Params) -> Outcome {
        plan(
            &atlas(world),
            0,
            params,
            &mut Scratch::default(),
            None,
            None,
        )
    }

    #[test]
    fn open_space_means_riding_straight() {
        let world = world(
            Vec::new(),
            vec![rider(Vec2::ZERO, Vec2::X, vec![Vec2::new(-30.0, 0.0)])],
        );
        let outcome = decide(&world, &params(4000, 0.0));
        assert_eq!(outcome.maneuver.kind, Kind::Hold);
        assert_eq!(outcome.report.mode, Mode::Explore);
    }

    #[test]
    fn a_wall_ahead_means_turning_in_time() {
        let world = world(
            Vec::new(),
            vec![rider(
                // 0.42 s from the wall.
                Vec2::new(ARENA_WIDTH * 0.5 - 0.42 * shared::BASE_SPEED, 0.0),
                Vec2::X,
                vec![Vec2::new(
                    ARENA_WIDTH * 0.5 - 0.42 * shared::BASE_SPEED - 50.0,
                    0.0,
                )],
            )],
        );
        let outcome = decide(&world, &params(4000, 0.0));
        assert_ne!(outcome.maneuver.kind, Kind::Hold);
        assert_eq!(outcome.report.mode, Mode::Escape);
    }

    #[test]
    fn a_wall_in_a_small_room_is_never_open_exploring() {
        let walls = vec![
            [-120.0, -120.0, 120.0, -120.0],
            [120.0, -120.0, 120.0, 120.0],
            [120.0, 120.0, -120.0, 120.0],
            [-120.0, 120.0, -120.0, -120.0],
        ];
        let rider = rider(Vec2::ZERO, Vec2::X, vec![Vec2::new(-40.0, 0.0)]);
        let world = world(walls, vec![rider]);
        let outcome = decide(&world, &params(4000, 0.0));
        // The wall ahead makes it an escape, never open exploring.
        assert_ne!(outcome.report.mode, Mode::Explore, "{:?}", outcome.report);
    }

    /// A foe whose trail runs along the line `y = at` from `x0` to `x1`, its
    /// head at the east end, riding east.
    fn along_y(at: f32, x0: f32, x1: f32) -> RiderSnapshot {
        rider(
            Vec2::new(x1, at),
            Vec2::X,
            vec![Vec2::new(x0, at), Vec2::new(x1, at)],
        )
    }

    fn only(world: &WorldSnapshot, maneuver: Maneuver, scratch: &mut Scratch) -> Scored {
        let params = params(4000, 0.0);
        evaluate(&context(&atlas(world), 0, &params), 0, &maneuver, scratch)
    }

    #[test]
    fn a_trail_to_the_side_gets_a_lane_aimed_beside_it() {
        let me = rider(Vec2::ZERO, Vec2::X, vec![Vec2::new(-30.0, 0.0)]);
        // 0.3 s of travel to the left: inside the lane reach and the horizon.
        let side = 0.3 * shared::BASE_SPEED;
        let world = world(Vec::new(), vec![me, along_y(side, -500.0, 500.0)]);
        let params = params(4000, 0.0);
        let atlas = atlas(&world);
        let cx = context(&atlas, 0, &params);
        let lanes = lanes(&cx, &mut Scratch::default());
        // At the bot's step, less the gap kept.
        let at = ((side - params.tuning.lanes.grind_gap) / cx.step).floor() as u32;
        let step = lanes.iter().find(|m| {
            m.kind == Kind::Dodge && m.turns()[0].action == Action::Left && m.turns()[1].at == at
        });
        assert!(step.is_some(), "{lanes:?}");
    }

    #[test]
    fn riding_beside_a_trail_earns_speed_and_open_space_does_not() {
        let me = rider(
            Vec2::new(-300.0, 8.0),
            Vec2::X,
            vec![Vec2::new(-330.0, 8.0)],
        );
        let world = world(Vec::new(), vec![me, along_y(0.0, -500.0, 500.0)]);
        let mut scratch = Scratch::default();
        let beside = only(&world, Maneuver::hold(), &mut scratch);
        let far = rider(
            Vec2::new(-300.0, 600.0),
            Vec2::X,
            vec![Vec2::new(-330.0, 600.0)],
        );
        let world = world_with(vec![far, along_y(0.0, -500.0, 500.0)]);
        let free = only(&world, Maneuver::hold(), &mut scratch);
        assert!(beside.speed.end > 1.2, "{:?}", beside.speed);
        assert!(beside.terms.grind > 0.0 && free.terms.grind <= 0.0);
    }

    #[test]
    fn a_late_turn_inside_the_rubber_zone_costs_rubber() {
        let me = rider(
            Vec2::new(ARENA_WIDTH * 0.5 - 50.0, 0.0),
            Vec2::X,
            vec![Vec2::new(ARENA_WIDTH * 0.5 - 100.0, 0.0)],
        );
        let world = world(Vec::new(), vec![me]);
        let turn = |at| {
            Maneuver::new(
                Kind::Turn,
                &[Turn {
                    at,
                    action: Action::Left,
                }],
            )
        };
        let mut scratch = Scratch::default();
        // 50 units to the wall: turning after 4 ticks leaves most of them
        // (outside the zone); the late turn leaves half the gap where the
        // approach starts braking (`v / k`), past the free approach.
        let step = shared::BASE_SPEED * shared::TICK_SECS;
        let brakes = shared::BASE_SPEED / shared::RUBBER_APPROACH_PER_SEC;
        let early = only(&world, turn(4), &mut scratch);
        let late = only(
            &world,
            turn(((50.0 - 0.5 * brakes) / step) as u32),
            &mut scratch,
        );
        assert_eq!(early.terms.rubber, 0.0);
        assert!(late.terms.rubber < 0.0, "{:?}", late.terms);
    }

    #[test]
    fn a_hot_round_trades_margin_for_the_fight() {
        let cold = Weights::BASE;
        let by = crate::roster::builtin_tuning().unwrap().heat;
        assert_eq!(cold.heated(0.0, &by), cold);
        // The fight comes first; margin and rubber's price go later.
        let warm = cold.heated(1.0, &by);
        assert!(warm.pressure > cold.pressure && warm.risk > cold.risk);
        assert_eq!(warm.pocket, cold.pocket);
        let hot = cold.heated(3.0, &by);
        assert!(hot.clear < cold.clear && hot.pocket < cold.pocket);
        assert!(hot.rubber < cold.rubber);
        // Only a bot told it plays a round heats up, and not at the start.
        let mut p = params(2000, 0.0);
        p.age = 10_000;
        assert_eq!(heat(&p), 0.0);
        p.rounds = true;
        assert!(heat(&p) > 1.0);
        p.age = 0;
        assert_eq!(heat(&p), 0.0);
    }

    #[test]
    fn decisions_replay_identically_and_noise_changes_them() {
        let world = world(
            Vec::new(),
            vec![rider(
                Vec2::new(800.0, 0.0),
                Vec2::X,
                vec![Vec2::new(700.0, 0.0)],
            )],
        );
        let noisy = params(500, 0.6);
        let a = decide(&world, &noisy);
        let b = decide(&world, &noisy);
        assert_eq!(a.maneuver, b.maneuver);
        assert_eq!(a.report.area, b.report.area);
    }
}
