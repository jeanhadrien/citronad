//! Replan on news: what a plan saw when it was made, and whether the world
//! has shown anything new since.
//!
//! The planner models every opponent as riding straight on. Between two looks
//! in which no rider near the bot turned, died, spawned or changed speed band,
//! the world went the way the plan assumed, so planning again would give the
//! same answer one reaction later. [`Seen`] is what a plan saw; [`Seen::news`]
//! compares it to a later view. A bot never reacts faster than its reaction:
//! news is only acted on at its cadence looks. Pure functions of snapshots, no
//! clock.

use glam::Vec2;

use crate::atlas::Atlas;
use crate::intent::{self, Goal};
use crate::planner::{Mode, Outcome, Params};
use crate::schedule::Tier;

/// Where a plan's rollout puts the bot after a tick: position and target speed.
#[derive(Clone, Copy, Debug)]
pub struct Own {
    pub pos: Vec2,
    pub speed: f32,
}

/// A rider near the bot when it planned.
#[derive(Clone, Copy, Debug)]
struct Watched {
    id: u64,
    /// Its newest trail corner: pruning drops corners at the tail without any
    /// turn, so a corner count would not do.
    corner: Option<glam::DVec2>,
    band: i32,
}

/// What one plan saw.
#[derive(Clone, Debug)]
pub struct Seen {
    tick: u32,
    /// The horizon the plan was verified over.
    horizon: u32,
    /// The plan was made in open space: any other mode (an escape, a fight,
    /// little room) is time-critical and needs every look.
    open: bool,
    /// A bot that fights had opponents within the radius: it is hunting or
    /// being hunted, and the timing of its turns matters.
    engaged: bool,
    tier: Tier,
    /// The goal that steered and the opponent it was about: a new role from
    /// the coach, or a guard's new intruder, is news.
    goal: Goal,
    goal_target: Option<u64>,
    /// The riders within the radius that were alive.
    near: Vec<Watched>,
    /// The bot's own predicted track, one entry per tick after `tick`.
    track: Vec<Own>,
    /// An artist's own newest corner: a figure turn made changes where it is
    /// in its figure.
    own_corner: Option<glam::DVec2>,
    /// The tick a figure turn beyond the plan will have entered the horizon,
    /// when it had not at `tick`.
    figure_at: Option<u32>,
}

fn band(speed: f32, step: f32) -> i32 {
    (speed / step.max(1e-3)).floor() as i32
}

/// How far from the bot riders are watched for news.
fn radius(params: &Params) -> f32 {
    let tuning = &params.tuning.replan;
    if params.goal.timed_turns() {
        tuning.artist_radius
    } else {
        tuning.radius
    }
}

impl Seen {
    /// What the plan of bot `me` at the atlas' tick saw, given its `outcome`.
    pub fn capture(
        atlas: &Atlas,
        me: usize,
        tier: Tier,
        params: &Params,
        outcome: &mut Outcome,
    ) -> Self {
        let tuning = &params.tuning.replan;
        let world = &atlas.world;
        let tick = world.tick;
        let origin = world.riders[me].pos_f32();
        let radius = radius(params);
        let near: Vec<Watched> = world
            .riders
            .iter()
            .enumerate()
            .filter(|&(i, r)| i != me && r.alive && r.pos_f32().distance(origin) <= radius)
            .map(|(i, r)| Watched {
                id: r.id,
                corner: atlas.facts(i).corner,
                band: band(atlas.facts(i).speed, tuning.speed_step),
            })
            .collect();
        let rider = &world.riders[me];
        let foes_near = world.riders.iter().enumerate().any(|(i, r)| {
            i != me && r.alive && !rider.allied(r) && r.pos_f32().distance(origin) <= radius
        });
        let engaged = foes_near
            && intent::fights(
                params.goal,
                &params.weights,
                world,
                rider,
                &params.tuning.goals,
                params.held,
            );
        let planned = outcome.maneuver.turns().len() as u32;
        let figure_at = outcome.turn_times.and_then(|(due, each)| {
            let at = tick + due + planned * each;
            (at >= tick + params.horizon).then_some(at)
        });
        Self {
            tick,
            horizon: params.horizon,
            open: outcome.report.mode == Mode::Explore,
            engaged,
            tier,
            goal: params.goal,
            goal_target: outcome.report.goal_target,
            near,
            track: std::mem::take(&mut outcome.trace),
            own_corner: atlas.facts(me).corner,
            figure_at,
        }
    }

    /// Whether the world of `atlas` shows news to bot `me` since this plan was
    /// made: a watched rider turned, died or changed speed band; a rider came
    /// within the radius; the bot is off its predicted track; a figure turn
    /// came into the horizon; the level of detail or the goal changed, or a
    /// guard's intruder did; the plan is `max_stale` ticks old, or would no
    /// longer vouch for the
    /// ticks up to the bot's next look, `period` ticks on; an artist's planned
    /// turn (`next_turn` ticks away) is near.
    pub fn news(
        &self,
        atlas: &Atlas,
        me: usize,
        tier: Tier,
        params: &Params,
        period: u32,
        next_turn: Option<u32>,
    ) -> bool {
        let tuning = &params.tuning.replan;
        let world = &atlas.world;
        let age = world.tick.saturating_sub(self.tick);
        let rider = &world.riders[me];
        let pace =
            world.physics.base_step * rider.target_speed_mult.max(params.tuning.room.min_cruise);
        if !self.open
            || self.engaged
            || atlas.facts(me).clear < tuning.calm_ticks * pace
            || age >= tuning.max_stale
            || (age + period) as f32 > tuning.horizon_share * self.horizon as f32
            || tier != self.tier
            || params.goal != self.goal
        {
            return true;
        }
        if params.goal == Goal::Guard
            && intent::intruder(world, rider, &params.tuning.goals, params.held).map(|r| r.id)
                != self.goal_target
        {
            return true;
        }
        let Some(expected) = age.checked_sub(1).and_then(|k| self.track.get(k as usize)) else {
            return true;
        };
        if rider.pos_f32().distance(expected.pos) > tuning.drift
            || (rider.target_speed_mult - expected.speed).abs() > tuning.drift_speed
        {
            return true;
        }
        if params.goal.timed_turns()
            && (atlas.facts(me).corner != self.own_corner
                || next_turn.is_some_and(|at| at <= tuning.turn_watch))
        {
            return true;
        }
        if self
            .figure_at
            .is_some_and(|at| at < world.tick + params.horizon)
        {
            return true;
        }
        let radius = radius(params);
        let mut watched = 0;
        for (i, r) in world.riders.iter().enumerate() {
            if i == me || !r.alive {
                continue;
            }
            match self.near.iter().find(|w| w.id == r.id) {
                Some(w) => {
                    let facts = atlas.facts(i);
                    if facts.corner != w.corner || band(facts.speed, tuning.speed_step) != w.band {
                        return true;
                    }
                    watched += 1;
                }
                None if r.pos_f32().distance(rider.pos_f32()) <= radius => return true,
                None => {}
            }
        }
        // A watched rider that is gone from the snapshot, or dead.
        watched != self.near.len()
    }
}
