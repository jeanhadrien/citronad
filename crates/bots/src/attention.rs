//! Attention: how much a look that plans anew should think.
//!
//! Three detail levels (`schedule::Level`), picked deterministically from the
//! atlas, cheapest first:
//!
//! - **Reflex**: open space and nothing to meet. The line the bot is on is
//!   measured with rays and one small flood and verified by one rollout.
//! - **Tactical**: riders near, no fight. The usual candidates at reduced
//!   variety, no territory race.
//! - **Full**: danger, a fight, a human near, or no open plan to lean on.
//!
//! Danger escalates at once: a Reflex look whose line fails its checks becomes
//! Full, and so does any look whose due turn would not survive. The build caps
//! the highest level (`Levels::full_variety`). Thresholds: `[tuning.levels]`.

use crate::atlas::Atlas;
use crate::news::Seen;
use crate::planner::Params;
use crate::schedule::Level;
use crate::space::STEP;

/// The level of a look of bot `me` that plans anew. `seen` is what its last
/// plan saw (none before the first look); `variety` is the build's own, not the
/// tier's.
pub fn pick(atlas: &Atlas, me: usize, params: &Params, seen: Option<&Seen>, variety: u32) -> Level {
    let levels = &params.tuning.levels;
    let cap = if variety >= levels.full_variety {
        Level::Full
    } else {
        Level::Tactical
    };
    let world = &atlas.world;
    let rider = &world.riders[me];
    let min_cruise = params.tuning.room.min_cruise;
    let pace = STEP * rider.target_speed_mult.max(min_cruise);
    let (mut nearest, mut contact, mut human) = (f32::INFINITY, f32::INFINITY, false);
    for (i, other) in world.riders.iter().enumerate() {
        if i == me || !other.alive {
            continue;
        }
        let distance = rider.pos.distance(other.pos);
        human |= other.human && distance <= levels.human_range;
        nearest = nearest.min(distance);
        let theirs = STEP
            * other
                .speed_mult
                .max(other.target_speed_mult)
                .max(min_cruise);
        contact = contact.min(distance / (pace + theirs));
    }
    let fights = params.weights.fights();
    let level = if human || seen.is_none() || (fights && nearest <= levels.fight_range) {
        Level::Full
    } else if atlas.facts(me).clear >= params.horizon as f32 * pace
        && contact
            >= if fights {
                levels.reflex_contact
            } else {
                levels.reflex_contact_calm
            }
    {
        Level::Reflex
    } else {
        Level::Tactical
    };
    level.min(cap)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Vec2;
    use shared::{ARENA_HEIGHT, ARENA_WIDTH, Trail, arena_walls};

    use super::*;
    use crate::config::{BotBuild, Difficulty, Personality};
    use crate::planner::plan;
    use crate::schedule::Tier;
    use crate::space::Scratch;
    use crate::world::{RiderSnapshot, WorldSnapshot};

    fn rider(pos: Vec2, human: bool) -> RiderSnapshot {
        RiderSnapshot {
            id: 1,
            pos,
            dir: Vec2::X,
            trail: Trail(vec![pos - Vec2::X * 30.0]),
            alive: true,
            rubber: shared::BASE_RUBBER,
            speed_mult: 1.0,
            target_speed_mult: 1.0,
            human,
        }
    }

    /// The level of a bot at the south west corner, riding east, with another
    /// rider at `other`.
    fn level_beside(other: Vec2, human: bool, difficulty: u32) -> Level {
        let walls = Arc::new(arena_walls(ARENA_WIDTH, ARENA_HEIGHT));
        let mut foe = rider(other, human);
        foe.id = 2;
        let world = WorldSnapshot::new(
            walls,
            vec![rider(Vec2::new(-800.0, -800.0), false), foe],
            10,
        );
        let atlas = Atlas::new(world);
        let tuning = crate::roster::builtin_tuning().unwrap();
        let build =
            BotBuild::from_difficulty("t", Personality::Adaptive, Difficulty(difficulty), tuning);
        let params = Params::new(&build, Tier::Full, 1);
        let mut outcome = plan(&atlas, 0, &params, &mut Scratch::default(), None, None);
        let seen = Seen::capture(&atlas, 0, Tier::Full, &params, &mut outcome);
        pick(&atlas, 0, &params, Some(&seen), build.knobs.variety)
    }

    #[test]
    fn the_level_follows_distance_humans_and_the_builds_cap() {
        let far = Vec2::new(900.0, 900.0);
        let near = Vec2::new(-600.0, -700.0);
        let mid = Vec2::new(-300.0, 100.0);
        assert_eq!(level_beside(far, false, 2500), Level::Reflex);
        assert_eq!(level_beside(mid, false, 2500), Level::Tactical);
        assert_eq!(level_beside(near, false, 2500), Level::Full);
        // A person anywhere in range asks for everything.
        assert_eq!(level_beside(mid, true, 2500), Level::Full);
        // A weak build never goes beyond Tactical.
        assert_eq!(level_beside(near, false, 500), Level::Tactical);
    }

    #[test]
    fn a_look_before_any_plan_is_full() {
        let walls = Arc::new(arena_walls(ARENA_WIDTH, ARENA_HEIGHT));
        let world = WorldSnapshot::new(walls, vec![rider(Vec2::ZERO, false)], 10);
        let atlas = Atlas::new(world);
        let tuning = crate::roster::builtin_tuning().unwrap();
        let build = BotBuild::from_difficulty("t", Personality::Adaptive, Difficulty(2500), tuning);
        let params = Params::new(&build, Tier::Full, 1);
        assert_eq!(pick(&atlas, 0, &params, None, 3), Level::Full);
    }
}
