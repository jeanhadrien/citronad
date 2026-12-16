//! Rollout forecasting. A [`Rollout`] steps one bot and the riders near it
//! through the exact shared physics (`step_riders`, the sim's own tick), so a
//! projected line cannot disagree with what the sim would do. The bot steers;
//! the others ride straight on.
//!
//! The obstacles are culled to what the stepped riders can sense within the
//! rollout (a bound from the physics' own speed limits), so a rollout costs the
//! neighbourhood, not the room, and gives the same results as over everything.
//!
//! Only the nearest neighbours are stepped (`[tuning.room] rollout_stepped`);
//! the others are [`Ghost`]s riding straight on, cheap and close to what a
//! stepped rider that holds does, but blind: they never grind, slow down at a
//! wall, die, or stop the bot at a crossing.

use glam::{DVec2, Vec2};
use shared::TickParams;
use shared::physics::{
    RiderState, RiderStep, Segment, StepBuffers, StepOutcome, normal_step, rubber_zone,
    step_riders_sensing,
};

use crate::atlas::Atlas;
use crate::plan::Action;

/// Extra reach kept beyond the bound, against rounding.
const CULL_SLACK: f32 = 2.0;

/// An upper bound of how far a rider starting at cruise multiplier `start` can
/// get in `ticks` ticks, and of how fast it can ride at the end of them.
///
/// Grind per tick is bounded by `tick.max_grind` (both sides at full strength,
/// walls included, with room for rounding).
fn reach_bound(tick: &TickParams, start: f32, ticks: u32) -> (f32, f32) {
    let cap = tick.max_speed_mult.max(start);
    let (mut cruise, mut reach) = (start.max(0.0), 0.0);
    for _ in 0..ticks {
        reach += normal_step(tick, cruise);
        let rate = if cruise < 1.0 {
            tick.speed_recover
        } else {
            tick.speed_decay
        };
        cruise = (cruise + tick.grind_accel * tick.max_grind + (1.0 - cruise) * rate).min(cap);
    }
    (reach * 1.001, cap)
}

/// Whether the extent of `s` touches the box `lo..=hi`.
fn touches(s: &Segment, lo: DVec2, hi: DVec2) -> bool {
    s.a.min(s.b).cmple(hi).all() && s.a.max(s.b).cmpge(lo).all()
}

/// A neighbour that rides straight on at its speed and stops where its road
/// ends, without the physics. Its trail grows and retreats like a rider's.
struct Ghost {
    id: usize,
    trail: shared::Trail,
    pos: DVec2,
    dir: Vec2,
    /// Distance per tick, and left to ride before its road ends.
    step: f64,
    left: f64,
    /// Its trail legs that stay as they are for the rest of the rollout (see
    /// `Rollout::stable`).
    stable: (usize, usize),
}

impl Ghost {
    fn ride(&mut self, cap: f32) {
        let step = self.step.min(self.left);
        self.left -= step;
        self.pos += self.dir.as_dvec2() * step;
        self.trail.prune(self.pos, cap);
    }
}

/// A bot and its neighbours, stepped tick by tick.
pub struct Rollout {
    /// The physics the steps run on (the snapshot's).
    tick: TickParams,
    /// The bot first, then the riders close enough to matter.
    steps: Vec<RiderStep>,
    /// Snapshot index of each step; the owner tag of its trail segments.
    ids: Vec<usize>,
    /// The box each stepped rider can sense in (parallel to `steps`).
    boxes: Vec<(DVec2, DVec2)>,
    /// How far each stepped rider can ride in the whole rollout (parallel to
    /// `steps`): its tail retreats no further.
    reach: Vec<f64>,
    /// Per stepped rider, its trail legs that stay as they are for the rest
    /// of the rollout: `from_head` in `stable[j].0..=stable[j].1` (empty when
    /// the first is larger). Older legs may be cut by the retreating tail; the
    /// head leg grows.
    stable: Vec<(usize, usize)>,
    /// The walls and the trails of riders that are not stepped, in the box of
    /// any stepped rider.
    statics: Vec<Segment>,
    /// What each stepped rider senses (parallel to `steps`): the statics and
    /// the stable legs of the stepped riders within its box (the first `fixed`
    /// entries, kept), then their other legs within its box, rebuilt every
    /// tick so the start-of-tick snapshot matches `simulate_players`.
    sensed: Vec<Vec<Segment>>,
    fixed: Vec<usize>,
    /// The neighbours that are not stepped.
    ghosts: Vec<Ghost>,
    /// The bot's newest corner: a turn renumbers every `from_head` of its
    /// trail, so its stable legs are renumbered with it.
    corner: Option<DVec2>,
    /// The stepped riders' changing trail legs of this tick.
    legs: Vec<Segment>,
    points: Vec<DVec2>,
    outcomes: Vec<StepOutcome>,
    buffers: StepBuffers,
    /// Steps left before the culled obstacles stop being a full picture.
    budget: u32,
}

impl Rollout {
    /// Start from the atlas' world with bot `me` and every living rider within
    /// `radius` of it, for at most `ticks` steps: the `stepped` nearest through
    /// the physics, the others as ghosts. `None` when `me` is dead.
    pub fn new(atlas: &Atlas, me: usize, radius: f32, ticks: u32, stepped: usize) -> Option<Self> {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::RolloutNew);
        let world = &atlas.world;
        let tick = world.physics;
        let bot = world.riders.get(me).filter(|r| r.alive)?;
        let mut near: Vec<(f32, usize)> = world
            .riders
            .iter()
            .enumerate()
            .filter(|&(i, r)| i != me && r.alive)
            .map(|(i, r)| (r.pos_f32().distance(bot.pos_f32()), i))
            .filter(|&(d, _)| d <= radius)
            .collect();
        // Nearest first, ties by index; then each part in index order.
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut ghosted: Vec<usize> = near.iter().skip(stepped).map(|&(_, i)| i).collect();
        ghosted.sort_unstable();
        near.truncate(stepped);
        near.sort_by_key(|&(_, i)| i);
        let mut ids = vec![me];
        ids.extend(near.iter().map(|&(_, i)| i));
        let ghosts: Vec<Ghost> = ghosted
            .iter()
            .map(|&i| {
                let rider = &world.riders[i];
                Ghost {
                    id: i,
                    trail: rider.trail.clone(),
                    pos: rider.pos,
                    dir: rider.dir,
                    step: f64::from(normal_step(&tick, rider.speed_mult)),
                    left: f64::from(atlas.facts(i).clear),
                    stable: (1, 0),
                }
            })
            .collect();
        let steps = ids
            .iter()
            .map(|&i| {
                let rider = &world.riders[i];
                RiderStep {
                    owner: Some(i as u64),
                    state: rider.state(),
                    turn: Action::Hold.to_turn(),
                    brake: false,
                    trail: rider.trail.clone(),
                }
            })
            .collect();
        // The box the stepped riders can sense in: where each can get to, plus
        // the farthest an obstacle still matters (the rubber zone ahead, the
        // grind range beside).
        let (mut lo, mut hi) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
        let mut boxes = Vec::with_capacity(ids.len());
        let mut reach_of = Vec::with_capacity(ids.len());
        for &i in &ids {
            let rider = &world.riders[i];
            let (reach, cap) = reach_bound(&tick, rider.target_speed_mult, ticks);
            let extent =
                f64::from(reach + rubber_zone(&tick, cap).max(tick.grind_range) + CULL_SLACK);
            let (from, to) = (
                rider.pos - DVec2::splat(extent),
                rider.pos + DVec2::splat(extent),
            );
            boxes.push((from, to));
            reach_of.push(f64::from(reach + CULL_SLACK));
            lo = lo.min(from);
            hi = hi.max(to);
        }
        let mut statics = Vec::new();
        atlas.gather_box(
            lo,
            hi,
            |s| {
                s.owner.is_none_or(|owner| {
                    !ids.contains(&(owner as usize)) && !ghosted.contains(&(owner as usize))
                })
            },
            &mut statics,
        );
        crate::kernel::count(crate::kernel::Kernel::Riders, ids.len() as u64);
        crate::kernel::count(crate::kernel::Kernel::Statics, statics.len() as u64);
        let mut rollout = Self {
            tick,
            steps,
            sensed: vec![Vec::new(); ids.len()],
            fixed: vec![0; ids.len()],
            stable: vec![(1, 0); ids.len()],
            reach: reach_of,
            boxes,
            statics,
            corner: None,
            ghosts,
            legs: Vec::new(),
            ids,
            points: Vec::new(),
            budget: ticks,
            outcomes: Vec::new(),
            buffers: StepBuffers::default(),
        };
        rollout.split();
        Some(rollout)
    }

    /// Split the stepped riders' trails into the legs that stay as they are
    /// for the rest of the rollout and the others, and give each stepped rider
    /// the statics and stable legs of its own box.
    fn split(&mut self) {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::StepSplit);
        self.corner = self.steps[0].trail.0.last().copied();
        let mut stable_legs = std::mem::take(&mut self.legs);
        stable_legs.clear();
        for ((step, &id), (stable, &reach)) in self
            .steps
            .iter()
            .zip(&self.ids)
            .zip(self.stable.iter_mut().zip(&self.reach))
        {
            step.trail.points_into(
                step.state.position,
                self.tick.trail_max_length,
                &mut self.points,
            );
            // A leg that starts at least `reach` from the tail is never cut:
            // the tail retreats as far as the head rides, at most. Only the
            // tail point is interpolated, so such a leg's ends are corners.
            let mut from_tail = 0.0;
            *stable = (1, 0);
            for leg in Segment::trail_legs(&self.points, id as u64) {
                if leg.from_head >= 1 && from_tail >= reach {
                    if stable.0 > stable.1 {
                        *stable = (1, leg.from_head);
                    }
                    stable_legs.push(leg);
                }
                from_tail += leg.a.distance(leg.b);
            }
        }
        let ticks = f64::from(self.budget);
        for ghost in &mut self.ghosts {
            ghost
                .trail
                .points_into(ghost.pos, self.tick.trail_max_length, &mut self.points);
            let reach = ghost.step * ticks + f64::from(CULL_SLACK);
            let mut from_tail = 0.0;
            ghost.stable = (1, 0);
            for leg in Segment::trail_legs(&self.points, ghost.id as u64) {
                if leg.from_head >= 1 && from_tail >= reach {
                    if ghost.stable.0 > ghost.stable.1 {
                        ghost.stable = (1, leg.from_head);
                    }
                    stable_legs.push(leg);
                }
                from_tail += leg.a.distance(leg.b);
            }
        }
        for ((sensed, fixed), &(lo, hi)) in self
            .sensed
            .iter_mut()
            .zip(self.fixed.iter_mut())
            .zip(&self.boxes)
        {
            sensed.clear();
            sensed.extend(
                self.statics
                    .iter()
                    .chain(&stable_legs)
                    .filter(|s| touches(s, lo, hi))
                    .copied(),
            );
            *fixed = sensed.len();
        }
        self.legs = stable_legs;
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
        // Only the bot turns, and a turn renumbers its legs one further from
        // the head: the stable ones keep their place in the fixed part.
        let corner = self.steps[0].trail.0.last().copied();
        if corner != self.corner {
            self.corner = corner;
            let bot = Some(self.ids[0] as u64);
            let (newest, oldest) = &mut self.stable[0];
            if newest <= oldest {
                *newest += 1;
                *oldest += 1;
                for (sensed, &fixed) in self.sensed.iter_mut().zip(&self.fixed) {
                    for s in sensed[..fixed].iter_mut().filter(|s| s.owner == bot) {
                        s.from_head += 1;
                    }
                }
            }
        }
        {
            let _time = crate::kernel::Timer::start(crate::kernel::Kernel::StepLegs);
            self.legs.clear();
            for ((step, &id), &stable) in self.steps.iter().zip(&self.ids).zip(&self.stable) {
                step.trail.points_into(
                    step.state.position,
                    self.tick.trail_max_length,
                    &mut self.points,
                );
                self.legs.extend(
                    Segment::trail_legs(&self.points, id as u64)
                        .filter(|s| !(stable.0..=stable.1).contains(&s.from_head)),
                );
            }
            for ghost in &self.ghosts {
                ghost
                    .trail
                    .points_into(ghost.pos, self.tick.trail_max_length, &mut self.points);
                let stable = ghost.stable;
                self.legs.extend(
                    Segment::trail_legs(&self.points, ghost.id as u64)
                        .filter(|s| !(stable.0..=stable.1).contains(&s.from_head)),
                );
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
        self.steps[0].turn = turn.to_turn();
        let sensed = &self.sensed;
        step_riders_sensing(
            &self.tick,
            &mut self.steps,
            |i| &sensed[i][..],
            &mut self.outcomes,
            &mut self.buffers,
        );
        if self.outcomes[0].died {
            return false;
        }
        for ghost in &mut self.ghosts {
            ghost.ride(self.tick.trail_max_length);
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
                rubber_regen_cooldown: outcome.rubber_regen_cooldown,
                cooldown: outcome.cooldown,
                interval: step.state.interval,
                brake_tank: outcome.brake_tank,
            };
        }
        // A neighbour that died leaves the rollout, highest index first.
        for index in (1..self.outcomes.len()).rev() {
            if self.outcomes[index].died {
                self.steps.remove(index);
                let dead = Some(self.ids.remove(index) as u64);
                self.boxes.remove(index);
                self.reach.remove(index);
                self.stable.remove(index);
                self.sensed.remove(index);
                self.fixed.remove(index);
                // Its stable legs leave what the others sense.
                for (sensed, fixed) in self.sensed.iter_mut().zip(self.fixed.iter_mut()) {
                    sensed.truncate(*fixed);
                    sensed.retain(|s| s.owner != dead);
                    *fixed = sensed.len();
                }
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
    use glam::{DVec2, Vec2};
    use shared::{
        ARENA_HEIGHT, ARENA_WIDTH, ActionState, Arena, Drive, Life, Player, Pose, SimParams,
        SimulationRole, SpeedMult, Trail, WallSegments, arena_walls, simulate_players,
    };

    fn cycle(world: &mut World, position: Vec2, direction: Vec2) -> Entity {
        world
            .spawn((
                Player,
                Pose::new(position.as_dvec2(), direction),
                SpeedMult::base(),
                Life::living(None),
                shared::ShouldHandleDeath(true),
                Trail::new(position.as_dvec2()),
            ))
            .id()
    }

    fn rider_snapshot(world: &World, entities: &[Entity]) -> Atlas {
        snapshot_in(
            world,
            entities,
            arena_walls(ARENA_WIDTH, ARENA_HEIGHT),
            SimParams::DEFAULT,
        )
    }

    fn snapshot_in(
        world: &World,
        entities: &[Entity],
        walls: Vec<[f32; 4]>,
        params: SimParams,
    ) -> Atlas {
        let riders = entities
            .iter()
            .map(|entity| {
                let trail = world.get::<Trail>(*entity).unwrap().clone();
                RiderSnapshot {
                    id: entity.to_bits(),
                    team: None,
                    pos: world.get::<Pose>(*entity).unwrap().position,
                    dir: world.get::<Pose>(*entity).unwrap().heading,
                    trail,
                    alive: world.get::<Life>(*entity).unwrap().alive,
                    rubber: world.get::<Drive>(*entity).unwrap().rubber,
                    speed_mult: world.get::<SpeedMult>(*entity).unwrap().0,
                    target_speed_mult: world.get::<Drive>(*entity).unwrap().target_speed,
                    cooldown: world.get::<Drive>(*entity).unwrap().cooldown,
                    interval: shared::TurnInterval::default().0,
                }
            })
            .collect();
        Atlas::new(
            WorldSnapshot::new(std::sync::Arc::new(walls), riders, 0).with_params(
                TickParams::from(&params, shared::TICK_SECS),
                shared::ArenaSize::default(),
            ),
        )
    }

    fn sim_state(world: &World, entity: Entity) -> (DVec2, Vec2, f32) {
        (
            world.get::<Pose>(entity).unwrap().position,
            world.get::<Pose>(entity).unwrap().heading,
            world.get::<Drive>(entity).unwrap().rubber,
        )
    }

    fn rollout_state(state: &RiderState) -> (DVec2, Vec2, f32) {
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
            Trail(vec![DVec2::new(200.0, 500.0), DVec2::new(300.0, 500.0)]);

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
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, 200, usize::MAX).unwrap();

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

    /// Culling obstacles to what the stepped riders can sense must not change
    /// a rollout, at a physics far from the defaults: twice the speed, a
    /// higher cap and arena walls that grind harder than any trail
    /// (`TickParams::max_grind` bounds that).
    #[test]
    fn a_culled_rollout_equals_the_simulation_at_720_4x_and_wall_grind_1_5() {
        let params = SimParams {
            base_speed: 720.0,
            max_speed_mult: 4.0,
            arena_wall_grind: 1.5,
            ..SimParams::DEFAULT
        };
        // The arena, a wall across the first rider's way, and a wall far
        // outside every rider's reach in the rollout's ticks.
        let mut walls = arena_walls(ARENA_WIDTH, ARENA_HEIGHT);
        walls.push([-300.0, -300.0, -300.0, 300.0]);
        walls.push([900.0, -400.0, 900.0, 400.0]);
        let mut world = World::new();
        world.insert_resource(SimulationRole::Server);
        world.spawn((Arena, params, WallSegments(walls.clone())));
        let a = cycle(&mut world, Vec2::new(-600.0, 0.0), Vec2::X);
        // Along the south wall, inside its grind range, riding fast.
        let b = cycle(
            &mut world,
            Vec2::new(0.0, -ARENA_HEIGHT * 0.5 + 0.5 * shared::GRIND_RANGE),
            Vec2::X,
        );
        for (entity, speed) in [(a, 3.0), (b, 2.0)] {
            world.get_mut::<SpeedMult>(entity).unwrap().0 = speed;
            world.get_mut::<Drive>(entity).unwrap().target_speed = speed;
        }
        let mut schedule = Schedule::default();
        schedule.add_systems(simulate_players);

        let ticks = 25;
        let snapshot = snapshot_in(&world, &[a, b], walls.clone(), params);
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, ticks, usize::MAX).unwrap();
        // The cull is real: the far wall is not in the rollout.
        let everything = snapshot.world.obstacles().len();
        assert!(rollout.statics.len() < everything, "nothing was culled");
        let inputs = [
            Action::Hold,
            Action::Hold,
            Action::Left,
            Action::Hold,
            Action::Right,
        ];
        let mut stepped = 0;
        for tick in 0..ticks as usize {
            let action = inputs.get(tick).copied().unwrap_or(Action::Hold);
            world
                .get_mut::<ActionState<shared::PlayerInput>>(a)
                .unwrap()
                .0 = action.to_input();
            schedule.run(&mut world);
            if !rollout.step(action) {
                break;
            }
            stepped += 1;
            assert_eq!(
                sim_state(&world, a),
                rollout_state(rollout.me()),
                "rider A at tick {tick}"
            );
            assert_eq!(
                sim_state(&world, b),
                rollout_state(rollout.state_of(1).unwrap()),
                "rider B at tick {tick}"
            );
        }
        assert!(stepped >= 10, "the rollout ended early: {stepped}");
        // B was grinding the south wall the whole way.
        assert!(world.get::<shared::Grinding>(b).unwrap().any());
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
        *world.get_mut::<Trail>(a).unwrap() = Trail(vec![DVec2::new(-50.0, 0.0)]);
        *world.get_mut::<Trail>(b).unwrap() = Trail(vec![DVec2::new(0.0, -50.0)]);
        let mut schedule = Schedule::default();
        schedule.add_systems(simulate_players);

        let snapshot = rider_snapshot(&world, &[a, b]);
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, 200, usize::MAX).unwrap();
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
        let a = cycle(
            &mut world,
            Vec2::new(ARENA_WIDTH * 0.5 - 100.0, 0.0),
            Vec2::X,
        );
        let snapshot = rider_snapshot(&world, &[a]);
        let mut rollout = Rollout::new(&snapshot, 0, 5000.0, 200, usize::MAX).unwrap();
        let alive_for = (0..200).take_while(|_| rollout.step(Action::Hold)).count();
        // 100 units at the base step, then the rubber runs out.
        let reach = (100.0 / TickParams::DEFAULT.base_step) as usize;
        assert!((reach..reach + 60).contains(&alive_for), "{alive_for}");
    }
}
