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
use crate::planner::{Outcome, Params, heat};
use crate::schedule::Tier;
use crate::tuning::Replan;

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
    corner: Option<Vec2>,
    band: i32,
}

/// What one plan saw.
#[derive(Clone, Debug)]
pub struct Seen {
    tick: u32,
    tier: Tier,
    heat: u32,
    /// The riders within the radius that were alive.
    near: Vec<Watched>,
    /// The bot's own predicted track, one entry per tick after `tick`.
    track: Vec<Own>,
    /// An artist's own newest corner: a figure turn made changes where it is
    /// in its figure.
    own_corner: Option<Vec2>,
    /// The tick a figure turn beyond the plan will have entered the horizon,
    /// when it had not at `tick`.
    figure_at: Option<u32>,
}

fn band(speed: f32, step: f32) -> i32 {
    (speed / step.max(1e-3)).floor() as i32
}

fn heat_band(params: &Params, tuning: &Replan) -> u32 {
    (heat(params) * tuning.heat_bands).floor() as u32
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
        let origin = world.riders[me].pos;
        let near = world
            .riders
            .iter()
            .enumerate()
            .filter(|&(i, r)| i != me && r.alive && r.pos.distance(origin) <= tuning.radius)
            .map(|(i, r)| Watched {
                id: r.id,
                corner: atlas.facts(i).corner,
                band: band(atlas.facts(i).speed, tuning.speed_step),
            })
            .collect();
        let planned = outcome.maneuver.turns().len() as u32;
        let figure_at = outcome.figure.and_then(|(due, each)| {
            let at = tick + due + planned * each;
            (at >= tick + params.horizon).then_some(at)
        });
        Self {
            tick,
            tier,
            heat: heat_band(params, tuning),
            near,
            track: std::mem::take(&mut outcome.trace),
            own_corner: atlas.facts(me).corner,
            figure_at,
        }
    }

    /// Whether the world of `atlas` shows news to bot `me` since this plan was
    /// made: a watched rider turned, died or changed speed band; a rider came
    /// within the radius; the bot is off its predicted track; a figure turn
    /// came into the horizon; the level of detail or the round heat stepped;
    /// the plan is `max_stale` ticks old. `figure`: the bot rides a figure.
    pub fn news(
        &self,
        atlas: &Atlas,
        me: usize,
        tier: Tier,
        params: &Params,
        figure: bool,
    ) -> bool {
        let tuning = &params.tuning.replan;
        let world = &atlas.world;
        let age = world.tick.saturating_sub(self.tick);
        if age >= tuning.max_stale || tier != self.tier || heat_band(params, tuning) != self.heat {
            return true;
        }
        let rider = &world.riders[me];
        let Some(expected) = age.checked_sub(1).and_then(|k| self.track.get(k as usize)) else {
            return true;
        };
        if rider.pos.distance(expected.pos) > tuning.drift
            || (rider.target_speed_mult - expected.speed).abs() > tuning.drift_speed
        {
            return true;
        }
        if figure && atlas.facts(me).corner != self.own_corner {
            return true;
        }
        if self
            .figure_at
            .is_some_and(|at| at < world.tick + params.horizon)
        {
            return true;
        }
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
                None if r.pos.distance(rider.pos) <= tuning.radius => return true,
                None => {}
            }
        }
        // A watched rider that is gone from the snapshot, or dead.
        watched != self.near.len()
    }
}
