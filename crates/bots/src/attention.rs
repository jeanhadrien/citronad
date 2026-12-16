//! Attention: how much a look that plans anew should think.
//!
//! Three detail levels (`schedule::Level`), picked deterministically from the
//! atlas, cheapest first:
//!
//! - **Reflex**: open space and nothing to meet. The line the bot is on is
//!   measured with rays and one small flood and verified by one rollout.
//! - **Tactical**: riders near, no fight. The usual candidates at reduced
//!   variety, no territory race.
//! - **Full**: danger, a fight, or no open plan to lean on.
//!
//! Every rider counts alike, bot or person: a look is cheap because nobody is
//! near, never because the riders near are bots. A teammate is something to
//! meet, never a fight; a zone goal fights only the opponent it is about
//! (`intent::fights`).
//!
//! Danger escalates at once: a Reflex look whose line fails its checks becomes
//! Full, and so does any look whose due turn would not survive. The build caps
//! the highest level (`Levels::full_variety`). Thresholds: `[tuning.levels]`.

use crate::atlas::Atlas;
use crate::news::Seen;
use crate::planner::Params;
use crate::schedule::Level;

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
    let pace = world.physics.base_step * rider.target_speed_mult.max(min_cruise);
    let (mut nearest, mut contact) = (f32::INFINITY, f32::INFINITY);
    for (i, other) in world.riders.iter().enumerate() {
        if i == me || !other.alive {
            continue;
        }
        let distance = rider.pos_f32().distance(other.pos_f32());
        // A teammate is no fight, but still something to meet.
        if !rider.allied(other) {
            nearest = nearest.min(distance);
        }
        let theirs = world.physics.base_step
            * other
                .speed_mult
                .max(other.target_speed_mult)
                .max(min_cruise);
        contact = contact.min(distance / (pace + theirs));
    }
    let fights = crate::intent::fights(
        params.goal,
        &params.weights,
        world,
        rider,
        &params.tuning.goals,
        params.held,
    );
    let level = if seen.is_none() || (fights && nearest <= levels.fight_range) {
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

    fn rider(pos: Vec2) -> RiderSnapshot {
        RiderSnapshot {
            id: 1,
            team: None,
            pos: pos.as_dvec2(),
            dir: Vec2::X,
            trail: Trail(vec![(pos - Vec2::X * 30.0).as_dvec2()]),
            alive: true,
            rubber: shared::BASE_RUBBER,
            speed_mult: 1.0,
            target_speed_mult: 1.0,
            cooldown: 0,
            interval: shared::TurnInterval::default().0,
        }
    }

    /// The bot's spot: near the south west corner, riding east.
    const ME: Vec2 = Vec2::new(-ARENA_WIDTH * 0.5 + 100.0, -ARENA_HEIGHT * 0.5 + 100.0);

    /// The level of a bot at `ME` with another rider at `other`.
    fn level_beside(other: Vec2, difficulty: u32) -> Level {
        let walls = Arc::new(arena_walls(ARENA_WIDTH, ARENA_HEIGHT));
        let mut foe = rider(other);
        foe.id = 2;
        let world = WorldSnapshot::new(walls, vec![rider(ME), foe], 10);
        let atlas = Atlas::new(world);
        let mut tuning = crate::roster::builtin_tuning().unwrap();
        // Short of the Reflex contact distance, so that there is a gap between
        // the two at any base speed.
        tuning.levels.fight_range = contact_range() * 0.6;
        let build =
            BotBuild::from_difficulty("t", Personality::Adaptive, Difficulty(difficulty), tuning);
        let params = Params::new(&build, Tier::Full, 1);
        let mut outcome = plan(&atlas, 0, &params, &mut Scratch::default(), None, None);
        let seen = Seen::capture(&atlas, 0, Tier::Full, &params, &mut outcome);
        pick(&atlas, 0, &params, Some(&seen), build.knobs.variety)
    }

    /// Distance two riders at base speed close in the Reflex contact time.
    fn contact_range() -> f32 {
        let levels = crate::roster::builtin_tuning().unwrap().levels;
        2.0 * shared::BASE_SPEED * levels.reflex_contact_secs as f32
    }

    #[test]
    fn the_level_follows_distance_and_the_builds_cap() {
        // The opposite corner; inside the fight range; just beyond it, sooner
        // met than the Reflex contact time.
        let far = -ME;
        let near = ME + Vec2::new(0.2, 0.1) * contact_range();
        let mid = ME + Vec2::new(0.48, 0.64) * contact_range();
        assert_eq!(level_beside(far, 2500), Level::Reflex);
        assert_eq!(level_beside(mid, 2500), Level::Tactical);
        assert_eq!(level_beside(near, 2500), Level::Full);
        // A weak build never goes beyond Tactical.
        assert_eq!(level_beside(near, 500), Level::Tactical);
    }

    #[test]
    fn a_look_before_any_plan_is_full() {
        let walls = Arc::new(arena_walls(ARENA_WIDTH, ARENA_HEIGHT));
        let world = WorldSnapshot::new(walls, vec![rider(Vec2::ZERO)], 10);
        let atlas = Atlas::new(world);
        let tuning = crate::roster::builtin_tuning().unwrap();
        let build = BotBuild::from_difficulty("t", Personality::Adaptive, Difficulty(2500), tuning);
        let params = Params::new(&build, Tier::Full, 1);
        assert_eq!(pick(&atlas, 0, &params, None, 3), Level::Full);
    }
}
