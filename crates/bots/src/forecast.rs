//! Rollout forecasting. A [`Rollout`] steps one bot and the riders near it
//! through the exact shared physics (`step_riders`, the sim's own tick), so a
//! projected line cannot disagree with what the sim would do. The bot steers;
//! the others ride straight on.
//!
//! The obstacles are culled to what the stepped riders can sense within the
//! rollout (a bound from the physics' own speed limits), so a rollout costs the
//! neighbourhood, not the room, and gives the same results as over everything.

use glam::Vec2;
use shared::physics::{
    RiderState, RiderStep, Segment, StepBuffers, StepOutcome, normal_step, rubber_zone,
    step_riders_sensing,
};
use shared::{GRIND_ACCEL, GRIND_RANGE, MAX_SPEED_MULT, SPEED_DECAY, SPEED_RECOVER};

use crate::atlas::Atlas;
use crate::plan::Action;

/// Most grind a rider can earn in one tick, per unit of `GRIND_ACCEL`: both
/// sides at full strength, with room for rounding.
const MAX_GRIND: f32 = 2.1;
/// Extra reach kept beyond the bound, against rounding.
const CULL_SLACK: f32 = 2.0;

/// An upper bound of how far a rider starting at cruise multiplier `start` can
/// get in `ticks` ticks, and of how fast it can ride at the end of them.
fn reach_bound(start: f32, ticks: u32) -> (f32, f32) {
    let cap = MAX_SPEED_MULT.max(start);
    let (mut cruise, mut reach) = (start.max(0.0), 0.0);
    for _ in 0..ticks {
        reach += normal_step(cruise);
        let rate = if cruise < 1.0 {
            SPEED_RECOVER
        } else {
            SPEED_DECAY
        };
        cruise = (cruise + GRIND_ACCEL * MAX_GRIND + (1.0 - cruise) * rate).min(cap);
    }
    (reach * 1.001, cap)
}

/// Whether the extent of `s` touches the box `lo..=hi`.
fn touches(s: &Segment, lo: Vec2, hi: Vec2) -> bool {
    s.a.min(s.b).cmple(hi).all() && s.a.max(s.b).cmpge(lo).all()
}

/// A bot and its neighbours, stepped tick by tick.
pub struct Rollout {
    /// The bot first, then the riders close enough to matter.
    steps: Vec<RiderStep>,
    /// Snapshot index of each step; the owner tag of its trail segments.
    ids: Vec<usize>,
    /// The box each stepped rider can sense in (parallel to `steps`).
    boxes: Vec<(Vec2, Vec2)>,
    /// What each stepped rider senses (parallel to `steps`): the walls and the
    /// trails of riders that are not stepped, within its box (the first
    /// `fixed` entries, kept), then the stepped riders' growing trails within
    /// its box, rebuilt every tick so the start-of-tick snapshot matches
    /// `simulate_players`.
    sensed: Vec<Vec<Segment>>,
    fixed: Vec<usize>,
    /// Every stepped rider's trail legs of this tick.
    legs: Vec<Segment>,
    points: Vec<Vec2>,
    outcomes: Vec<StepOutcome>,
    buffers: StepBuffers,
    /// Steps left before the culled obstacles stop being a full picture.
    budget: u32,
}

impl Rollout {
    /// Start from the atlas' world with bot `me` and every living rider within
    /// `radius` of it, for at most `ticks` steps. `None` when `me` is dead.
    pub fn new(atlas: &Atlas, me: usize, radius: f32, ticks: u32) -> Option<Self> {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::RolloutNew);
        let world = &atlas.world;
        let bot = world.riders.get(me).filter(|r| r.alive)?;
        let mut ids = vec![me];
        ids.extend(
            world
                .riders
                .iter()
                .enumerate()
                .filter(|&(i, r)| i != me && r.alive && r.pos.distance(bot.pos) <= radius)
                .map(|(i, _)| i),
        );
        let steps = ids
            .iter()
            .map(|&i| {
                let rider = &world.riders[i];
                RiderStep {
                    owner: Some(i as u64),
                    state: RiderState {
                        position: rider.pos,
                        direction: rider.dir,
                        target_speed: rider.target_speed_mult,
                        rubber: rider.rubber,
                    },
                    turn: Action::Hold.to_input(),
                    trail: rider.trail.clone(),
                }
            })
            .collect();
        // The box the stepped riders can sense in: where each can get to, plus
        // the farthest an obstacle still matters (the rubber zone ahead, the
        // grind range beside).
        let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        let mut boxes = Vec::with_capacity(ids.len());
        for &i in &ids {
            let rider = &world.riders[i];
            let (reach, cap) = reach_bound(rider.target_speed_mult, ticks);
            let extent = reach + rubber_zone(cap).max(GRIND_RANGE) + CULL_SLACK;
            let (from, to) = (
                rider.pos - Vec2::splat(extent),
                rider.pos + Vec2::splat(extent),
            );
            boxes.push((from, to));
            lo = lo.min(from);
            hi = hi.max(to);
        }
        let mut statics = Vec::new();
        atlas.gather_box(
            lo,
            hi,
            |s| s.owner.is_none_or(|owner| !ids.contains(&(owner as usize))),
            &mut statics,
        );
        crate::kernel::count(crate::kernel::Kernel::Riders, ids.len() as u64);
        crate::kernel::count(crate::kernel::Kernel::Statics, statics.len() as u64);
        // Each rider keeps the statics of its own box.
        let sensed: Vec<Vec<Segment>> = boxes
            .iter()
            .map(|&(from, to)| {
                statics
                    .iter()
                    .filter(|s| touches(s, from, to))
                    .copied()
                    .collect()
            })
            .collect();
        Some(Self {
            steps,
            fixed: sensed.iter().map(Vec::len).collect(),
            sensed,
            boxes,
            legs: Vec::new(),
            ids,
            points: Vec::new(),
            budget: ticks,
            outcomes: Vec::new(),
            buffers: StepBuffers::default(),
        })
    }

    /// One tick: the bot does `turn`, the others hold. `false` when the bot
    /// died. A neighbour that dies leaves no trail, as in the sim.
    pub fn step(&mut self, turn: Action) -> bool {
        debug_assert!(
            self.budget > 0,
            "stepped past the ticks the box was cut for"
        );
        self.budget = self.budget.saturating_sub(1);
        crate::kernel::count(crate::kernel::Kernel::Steps, 1);
        {
            let _time = crate::kernel::Timer::start(crate::kernel::Kernel::StepLegs);
            self.legs.clear();
            for (step, &id) in self.steps.iter().zip(&self.ids) {
                step.trail
                    .points_into(step.state.position, &mut self.points);
                self.legs
                    .extend(Segment::trail_legs(&self.points, id as u64));
            }
        }
        {
            let _time = crate::kernel::Timer::start(crate::kernel::Kernel::StepSense);
            for ((sensed, &fixed), &(lo, hi)) in
                self.sensed.iter_mut().zip(&self.fixed).zip(&self.boxes)
            {
                sensed.truncate(fixed);
                sensed.extend(self.legs.iter().filter(|s| touches(s, lo, hi)).copied());
                crate::kernel::count(
                    crate::kernel::Kernel::Dynamic,
                    (sensed.len() - fixed) as u64,
                );
            }
        }
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::StepPhysics);
        self.steps[0].turn = turn.to_input();
        let sensed = &self.sensed;
        step_riders_sensing(
            &mut self.steps,
            |i| &sensed[i][..],
            &mut self.outcomes,
            &mut self.buffers,
        );
        if self.outcomes[0].died {
            return false;
        }
        for (step, outcome) in self.steps.iter_mut().zip(&self.outcomes) {
            if outcome.died {
                continue;
            }
            step.state = RiderState {
                position: outcome.position,
                direction: outcome.direction,
                target_speed: outcome.target_speed,
                rubber: outcome.rubber,
            };
        }
        // A neighbour that died leaves the rollout, highest index first.
        for index in (1..self.outcomes.len()).rev() {
            if self.outcomes[index].died {
                self.steps.remove(index);
                self.ids.remove(index);
                self.boxes.remove(index);
                self.sensed.remove(index);
                self.fixed.remove(index);
            }
        }
        true
    }

    /// The bot's state.
    pub fn me(&self) -> &RiderState {
        &self.steps[0].state
    }

    /// State of the rider at snapshot index `id`, if it is stepped and alive.
    pub fn state_of(&self, id: usize) -> Option<&RiderState> {
        let at = self.ids.iter().position(|&i| i == id)?;
        Some(&self.steps[at].state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{RiderSnapshot, WorldSnapshot};
    use bevy_ecs::prelude::*;
    use glam::Vec2;
    use shared::{
        ARENA_HEIGHT, ARENA_WIDTH, ActionState, Arena, Direction, IsAlive, Player, Position,
        Rubber, SimulationRole, SpeedMult, TargetSpeedMult, Trail, WallSegments, arena_walls,
        simulate_players,
    };

    fn cycle(world: &mut World, position: Vec2, direction: Vec2) -> Entity {
        world
            .spawn((
                Player,
                Position(position),
                Direction(direction),
                SpeedMult::base(),
                IsAlive(true),
                shared::ShouldHandleDeath(true),
                Trail::new(position),
            ))
            .id()
    }

    fn rider_snapshot(world: &World, entities: &[Entity]) -> Atlas {
        let riders = entities
            .iter()
            .map(|entity| {
                let trail = world.get::<Trail>(*entity).unwrap().clone();
                RiderSnapshot {
                    id: entity.to_bits(),
                    pos: world.get::<Position>(*entity).unwrap().0,
                    dir: world.get::<Direction>(*entity).unwrap().0,
                    trail,
                    alive: world.get::<IsAlive>(*entity).unwrap().0,
                    rubber: world.get::<Rubber>(*entity).unwrap().0,
                    speed_mult: world.get::<SpeedMult>(*entity).unwrap().0,
                    target_speed_mult: world.get::<TargetSpeedMult>(*entity).unwrap().0,
                    human: false,
                }
            })
            .collect();
        Atlas::new(WorldSnapshot::new(
            std::sync::Arc::new(arena_walls(ARENA_WIDTH, ARENA_HEIGHT)),
            riders,
            0,
        ))
    }

    fn sim_state(world: &World, entity: Entity) -> (Vec2, Vec2, f32) {
        (
            world.get::<Position>(entity).unwrap().0,
            world.get::<Direction>(entity).unwrap().0,
            world.get::<Rubber>(entity).unwrap().0,
        )
    }

    fn rollout_state(state: &RiderState) -> (Vec2, Vec2, f32) {
        (state.position, state.direction, state.rubber)
    }

    #[test]
    fn rollout_matches_simulation_trace() {
        let mut world = World::new();
        world.insert_resource(SimulationRole::Server);
        world.spawn((Arena, WallSegments(arena_walls(ARENA_WIDTH, ARENA_HEIGHT))));
        let a = cycle(&mut world, Vec2::new(-300.0, 0.0), Vec2::X);
        let b = cycle(&mut world, Vec2::new(300.0, 400.0), Vec2::NEG_Y);
        // A cornered trail so turning and side-sliding both come into play.
        *world.get_mut::<Trail>(b).unwrap() =
            Trail(vec![Vec2::new(200.0, 500.0), Vec2::new(300.0, 500.0)]);

        let mut schedule = Schedule::default();
        schedule.add_systems(simulate_players);

        let inputs = [
            Action::Hold,
            Action::Hold,
            Action::Left,
            Action::Hold,
            Action::Right,
            Action::Left,
            Action::Left,
            Action::Hold,
        ];

        let snapshot = rider_snapshot(&world, &[a, b]);
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, 200).unwrap();

        for action in inputs {
            world
                .get_mut::<ActionState<shared::PlayerInput>>(a)
                .unwrap()
                .0 = action.to_input();
            schedule.run(&mut world);
            assert!(rollout.step(action));

            let sim = sim_state(&world, a);
            let forecast = rollout_state(rollout.me());
            assert!(
                (sim.0 - forecast.0).length() < 1e-3,
                "position diverged: {:?} vs {:?}",
                sim.0,
                forecast.0
            );
            assert_eq!(sim.1, forecast.1, "direction diverged");
            assert!((sim.2 - forecast.2).abs() < 1e-3, "rubber diverged");
            let sim_b = sim_state(&world, b);
            let forecast_b = rollout_state(rollout.state_of(1).unwrap());
            assert!((sim_b.0 - forecast_b.0).length() < 1e-3, "foe diverged");
        }
    }

    #[test]
    fn rollout_resolves_same_tick_crossings_like_the_simulation() {
        let mut world = World::new();
        world.insert_resource(SimulationRole::Server);
        world.spawn((Arena, WallSegments(arena_walls(ARENA_WIDTH, ARENA_HEIGHT))));
        // A reaches (0,0) a third into the first tick, B two thirds in: the
        // sim stops B, and the rollout must too.
        let a = cycle(&mut world, Vec2::new(-1.0, 0.0), Vec2::X);
        let b = cycle(&mut world, Vec2::new(0.0, -2.0), Vec2::Y);
        *world.get_mut::<Trail>(a).unwrap() = Trail(vec![Vec2::new(-50.0, 0.0)]);
        *world.get_mut::<Trail>(b).unwrap() = Trail(vec![Vec2::new(0.0, -50.0)]);
        let mut schedule = Schedule::default();
        schedule.add_systems(simulate_players);

        let snapshot = rider_snapshot(&world, &[a, b]);
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, 200).unwrap();
        for _ in 0..5 {
            schedule.run(&mut world);
            assert!(rollout.step(Action::Hold));
            assert_eq!(
                sim_state(&world, a),
                rollout_state(rollout.me()),
                "rollout diverged from the sim"
            );
            assert_eq!(
                sim_state(&world, b),
                rollout_state(rollout.state_of(1).unwrap()),
                "rollout diverged from the sim"
            );
        }
        assert!(rollout.state_of(1).unwrap().position.y < 0.0, "B crossed A");
    }

    #[test]
    fn a_rider_driving_into_a_wall_dies() {
        let mut world = World::new();
        world.spawn((Arena, WallSegments(arena_walls(ARENA_WIDTH, ARENA_HEIGHT))));
        let a = cycle(&mut world, Vec2::new(900.0, 0.0), Vec2::X);
        let snapshot = rider_snapshot(&world, &[a]);
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, 200).unwrap();
        let alive_for = (0..200).take_while(|_| rollout.step(Action::Hold)).count();
        // 100 units at 3 per tick, then the rubber runs out.
        assert!((40..80).contains(&alive_for), "{alive_for}");
    }
}
