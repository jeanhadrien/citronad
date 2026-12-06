use super::*;
use crate::physics::ray_hit;
use bevy_ecs::resource::IsResource;
use bevy_replicon::{
    prelude::{Replicated, ReplicationStorage},
    shared::replication::diff::{DiffHistory, diff_index::DiffIndex},
};
use glam::{DVec2, Vec2};
use lightyear::prelude::{HistoryState, Tick};

fn setup() -> (World, Schedule) {
    let mut world = World::new();
    world.insert_resource(SimulationRole::Server);
    world.spawn((Arena, WallSegments(arena_walls(ARENA_WIDTH, ARENA_HEIGHT))));
    let mut schedule = Schedule::default();
    schedule.add_systems(simulate_players);
    (world, schedule)
}

fn cycle(world: &mut World, position: DVec2, direction: Vec2) -> Entity {
    world
        .spawn((
            Player,
            Pose::new(position, direction),
            SpeedMult::base(),
            Life::living(None),
            ShouldHandleDeath(true),
            Trail::new(position),
        ))
        .id()
}

/// The room's minimum turn interval, on the arena.
fn set_interval(world: &mut World, ticks: u16) {
    world
        .query_filtered::<&mut TurnInterval, With<Arena>>()
        .single_mut(world)
        .unwrap()
        .0 = ticks;
}

/// One tick of base-speed travel.
fn step() -> f64 {
    f64::from(BASE_SPEED * TICK_SECS)
}

fn near(a: impl Into<f64>, b: impl Into<f64>) {
    let (a, b) = (a.into(), b.into());
    assert!((a - b).abs() < 0.01, "{a} != {b}");
}

/// Gameplay entities only: Bevy 0.19 stores resources as entities too.
fn sim_entities(world: &mut World) -> usize {
    world
        .query_filtered::<(), Without<IsResource>>()
        .iter(world)
        .count()
}

fn length(points: &[DVec2]) -> f64 {
    points.windows(2).map(|w| w[0].distance(w[1])).sum()
}

fn trail_length(trail: &Trail, head: DVec2) -> f64 {
    length(&trail.points(head, TRAIL_MAX_LENGTH))
}

/// Point-wise `near` for polylines: trail trimming accumulates float error.
fn near_points(actual: &[DVec2], expected: &[DVec2]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} != {expected:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!(a.distance(*e) < 0.01, "{actual:?} != {expected:?}");
    }
}

#[test]
fn a_cardinal_tick_rides_the_base_speed() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    schedule.run(&mut world);
    near(world.get::<Pose>(entity).unwrap().position.x, step());
    near(
        trail_length(world.get::<Trail>(entity).unwrap(), DVec2::X * step()),
        step(),
    );
}

/// The Arena's `SimParams` is what the sim reads: a faster base speed moves a
/// rider further per tick, and a shorter trail cap caps the trail at it.
#[test]
fn a_non_default_sim_params_on_the_arena_changes_the_sim() {
    let (mut world, mut schedule) = setup();
    let mut arena = world.query_filtered::<&mut SimParams, With<Arena>>();
    {
        let mut params = arena.single_mut(&mut world).unwrap();
        params.base_speed = 720.0;
        params.trail_max_length = 5.0;
    }
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    for _ in 0..3 {
        schedule.run(&mut world);
    }
    // 720 u/s over 3 ticks is 18 units, against 9 at the default.
    near(world.get::<Pose>(entity).unwrap().position.x, 18.0);
    let head = world.get::<Pose>(entity).unwrap().position;
    let trail = world.get::<Trail>(entity).unwrap();
    near(length(&trail.points(head, 5.0)), 5.0);
}

#[test]
fn human_turns_are_scoped_to_the_life_being_simulated() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    world.entity_mut(entity).insert((
        Life::living(Some(LifeGeneration(2))),
        ActionState(PlayerInput::from(Turn::LeftFor(1))),
    ));
    schedule.run(&mut world);
    assert_eq!(world.get::<Pose>(entity).unwrap().heading, Vec2::X);
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    assert_eq!(world.get::<Pose>(entity).unwrap().heading, Vec2::X);
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::LeftFor(2);
    schedule.run(&mut world);
    assert_eq!(world.get::<Pose>(entity).unwrap().heading, Vec2::Y);
    // Rewound life state accepts its own historical input, not a future life.
    world.get_mut::<Life>(entity).unwrap().generation = Some(LifeGeneration(1));
    // Out of the turn interval, so only the life decides below.
    world.get_mut::<Drive>(entity).unwrap().cooldown = 0;
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::RightFor(2);
    schedule.run(&mut world);
    assert_eq!(world.get::<Pose>(entity).unwrap().heading, Vec2::Y);
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::RightFor(1);
    schedule.run(&mut world);
    assert_eq!(world.get::<Pose>(entity).unwrap().heading, Vec2::X);
}

#[test]
fn ray_contacts_cover_zero_distance_collinear_and_endpoints() {
    let o = DVec2::ZERO;
    assert_eq!(ray_hit(o, Vec2::X, DVec2::ZERO, DVec2::Y), Some(0.0));
    assert_eq!(ray_hit(o, Vec2::X, DVec2::NEG_X, DVec2::X), Some(0.0));
    assert_eq!(
        ray_hit(o, Vec2::X, DVec2::X * 4.0, DVec2::X * 10.0),
        Some(4.0)
    );
    assert_eq!(ray_hit(o, Vec2::X, DVec2::NEG_X * 4.0, DVec2::NEG_X), None);
    assert_eq!(ray_hit(o, Vec2::X, DVec2::Y, DVec2::Y * 4.0), None);
    assert_eq!(
        ray_hit(o, Vec2::X, DVec2::X * 4.0, DVec2::X * 4.0),
        Some(4.0)
    );
    // A segment end exactly on the ray's line is met; one a hair past is not.
    assert_eq!(
        ray_hit(o, Vec2::X, DVec2::new(4.0, 0.0), DVec2::new(4.0, 5.0)),
        Some(4.0)
    );
    assert_eq!(
        ray_hit(
            o,
            Vec2::NEG_Y,
            DVec2::new(-2.0, -3.0),
            DVec2::new(2.0, -3.0)
        ),
        Some(3.0)
    );
}

/// No tolerance: one representable step off a trail is off it, even far
/// from the origin where that step is coarse.
#[test]
fn ray_contacts_are_exact_at_one_float_step() {
    for x in [0.5f64, 37.0, 600.0, 1400.0, 12000.0] {
        let next = f64::from_bits(x.to_bits() + 1);
        let trail = (DVec2::new(next, -50.0), DVec2::new(next, 50.0));
        // Parallel one step aside: free, both ways along it.
        assert_eq!(
            ray_hit(DVec2::new(x, 0.0), Vec2::Y, trail.0, trail.1),
            None,
            "{x}"
        );
        assert_eq!(
            ray_hit(DVec2::new(x, 0.0), Vec2::NEG_Y, trail.0, trail.1),
            None,
            "{x}"
        );
        // Facing it: met one step ahead, never at 0.
        let hit = ray_hit(DVec2::new(x, 0.0), Vec2::X, trail.0, trail.1).unwrap();
        assert!(hit > 0.0, "{x}: {hit}");
        // On its line: met.
        assert_eq!(
            ray_hit(DVec2::new(next, -60.0), Vec2::Y, trail.0, trail.1),
            Some(10.0)
        );
    }
}

#[test]
fn wall_rubber_drains_then_death_clears_trail_once() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(
        &mut world,
        DVec2::new(f64::from(ARENA_WIDTH) * 0.5 - 1.0, 0.0),
        Vec2::X,
    );
    world.get_mut::<Drive>(entity).unwrap().rubber = 10.0;
    schedule.run(&mut world);
    assert!(world.get::<IsColliding>(entity).unwrap().0);
    assert!(world.get::<Life>(entity).unwrap().alive);
    // One unit from the wall the rider moves the approach's step and pays for
    // the rest of its normal step.
    let tick = TickParams::DEFAULT;
    let normal = BASE_SPEED * TICK_SECS;
    let lost = normal - crate::physics::approach_step(&tick, 1.0, normal) as f32;
    let expected = 10.0 - lost * RUBBER_COST;
    near(world.get::<Drive>(entity).unwrap().rubber, expected);
    assert_eq!(
        world.get::<Drive>(entity).unwrap().rubber_regen_cooldown,
        tick.rubber_regen_delay_ticks
    );
    let ticks_to_die = (10.0 / (normal * RUBBER_COST)).ceil() as usize;
    for _ in 0..ticks_to_die {
        schedule.run(&mut world);
    }
    assert!(!world.get::<Life>(entity).unwrap().alive);
    assert!(!world.get::<ShouldHandleDeath>(entity).unwrap().0);
    assert_eq!(world.get::<Drive>(entity).unwrap().rubber, 0.0);
    assert!(world.get::<Trail>(entity).unwrap().0.is_empty());
    let position = world.get::<Pose>(entity).unwrap().position;
    schedule.run(&mut world);
    assert_eq!(world.get::<Pose>(entity).unwrap().position, position);
}

#[test]
fn entering_the_slowdown_zone_never_speeds_the_rider_up() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(
        &mut world,
        DVec2::new(f64::from(ARENA_WIDTH) * 0.5 - 11.9, 0.0),
        Vec2::X,
    );
    schedule.run(&mut world);
    assert!(world.get::<IsColliding>(entity).unwrap().0);
    let speed = world.get::<SpeedMult>(entity).unwrap().0;
    assert!(speed <= 1.0 + 1e-4, "lurched forward at {speed}x");
    // The edge of the zone is free: nothing was lost yet.
    assert!(world.get::<Drive>(entity).unwrap().rubber >= BASE_RUBBER - 1e-3);
}

#[test]
fn escape_regenerates_rubber_and_keeps_the_speed() {
    let (mut world, mut schedule) = setup();
    let edge = f64::from(ARENA_WIDTH) * 0.5;
    let entity = cycle(&mut world, DVec2::new(edge - 1.0, 0.0), Vec2::X);
    world.get_mut::<Drive>(entity).unwrap().target_speed = 2.0;
    world.get_mut::<Drive>(entity).unwrap().rubber = 70.0;
    schedule.run(&mut world);
    assert!(world.get::<SpeedMult>(entity).unwrap().0 < 1.0);
    // Facing the wall does not bleed the boost: it only fades like in open space.
    let target = world.get::<Drive>(entity).unwrap().target_speed;
    near(target, 2.0 - SPEED_DECAY);
    let rubber = world.get::<Drive>(entity).unwrap().rubber;
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    assert!(!world.get::<IsColliding>(entity).unwrap().0);
    // Regen stays paused during the post-drain delay.
    assert_eq!(world.get::<Drive>(entity).unwrap().rubber, rubber);
    // The turn costs 5% of the cruise speed.
    near(
        world.get::<SpeedMult>(entity).unwrap().0,
        target * TURN_SPEED_FACTOR,
    );
    assert!(world.get::<Grinding>(entity).unwrap().any());
    // Clear the turn input and step through the remaining delay ticks, then
    // verify the next tick regenerates rubber.
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::None;
    let delay = TickParams::DEFAULT.rubber_regen_delay_ticks;
    for _ in 1..delay {
        schedule.run(&mut world);
        assert_eq!(world.get::<Drive>(entity).unwrap().rubber, rubber);
    }
    schedule.run(&mut world);
    assert!(world.get::<Drive>(entity).unwrap().rubber > rubber);
}

#[test]
fn rubber_regen_runs_while_grinding_and_is_proportional_to_what_is_missing() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(
        &mut world,
        DVec2::new(0.0, f64::from(ARENA_HEIGHT) * 0.5 - 5.0),
        Vec2::X,
    );
    world.get_mut::<Drive>(entity).unwrap().rubber = 20.0;
    schedule.run(&mut world);
    // The top wall, on the left of a rider heading +X.
    let grinding = *world.get::<Grinding>(entity).unwrap();
    assert_eq!(grinding.left, Some(Contact::Wall));
    let low_gain = world.get::<Drive>(entity).unwrap().rubber - 20.0;
    near(
        low_gain,
        (BASE_RUBBER - 20.0 + RUBBER_REGEN_FLOOR) * RUBBER_REGEN,
    );
    // Less left means faster; more left tops off slower, and never exceeds max.
    world.get_mut::<Drive>(entity).unwrap().rubber = 100.0;
    schedule.run(&mut world);
    let high_gain = world.get::<Drive>(entity).unwrap().rubber - 100.0;
    near(
        high_gain,
        (BASE_RUBBER - 100.0 + RUBBER_REGEN_FLOOR) * RUBBER_REGEN,
    );
    assert!(low_gain > high_gain);
    world.get_mut::<Drive>(entity).unwrap().rubber = BASE_RUBBER - 0.01;
    schedule.run(&mut world);
    assert_eq!(world.get::<Drive>(entity).unwrap().rubber, BASE_RUBBER);
}

/// Grind strength of a trail `d` units to the side, as the sim defines it.
fn strength_at(d: f32) -> f32 {
    crate::physics::grind_strength(&TickParams::DEFAULT, f64::from(d))
}

#[test]
fn grind_strength_is_full_inside_the_range_and_zero_from_it() {
    assert_eq!(strength_at(0.0), 1.0);
    // Hovering pays as much as touching: no falloff.
    assert_eq!(strength_at(GRIND_RANGE * 0.5), 1.0);
    assert_eq!(strength_at(GRIND_RANGE - 0.01), 1.0);
    assert_eq!(strength_at(GRIND_RANGE), 0.0);
}

/// First-tick target speed of a rider with a foreign trail 3 units to each
/// listed side (`1.0` = left, `-1.0` = right).
fn first_tick_target(sides: &[f32]) -> f32 {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    for &side in sides {
        let head = DVec2::new(400.0, 3.0 * f64::from(side));
        let other = cycle(&mut world, head, Vec2::X);
        *world.get_mut::<Trail>(other).unwrap() = Trail(vec![head - DVec2::X * 800.0]);
    }
    schedule.run(&mut world);
    world.get::<Drive>(entity).unwrap().target_speed
}

#[test]
fn both_sides_add_up() {
    let single = first_tick_target(&[1.0]);
    let tunnel = first_tick_target(&[1.0, -1.0]);
    near(single - 1.0, strength_at(3.0) * GRIND_ACCEL);
    near(tunnel - 1.0, 2.0 * strength_at(3.0) * GRIND_ACCEL);
}

#[test]
fn grinding_converges_on_the_terminal_speed() {
    let (mut world, mut schedule) = setup();
    // Ten seconds of riding need more room than the default arena.
    let mut walls = world.query::<&mut WallSegments>();
    walls.single_mut(&mut world).unwrap().0 = arena_walls(8000.0, 8000.0);
    let edge = 4000.0;
    let entity = cycle(&mut world, DVec2::new(-edge + 100.0, edge - 6.0), Vec2::X);
    let mut last = 1.0;
    for _ in 0..(10.0 * TICK_HZ) as usize {
        schedule.run(&mut world);
        let target = world.get::<Drive>(entity).unwrap().target_speed;
        assert!(target >= last - 1e-6 && target <= MAX_SPEED_MULT);
        last = target;
    }
    // Arena walls pay only ARENA_WALL_GRIND of the trail strength.
    near(
        last,
        1.0 + GRIND_ACCEL_PER_SEC / SPEED_DECAY_PER_SEC * strength_at(6.0) * ARENA_WALL_GRIND,
    );
}

#[test]
fn slide_boosts_next_tick_and_open_space_decays_exponentially() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(
        &mut world,
        DVec2::new(0.0, f64::from(ARENA_HEIGHT) * 0.5 - 5.0),
        Vec2::X,
    );
    schedule.run(&mut world);
    assert!(world.get::<Grinding>(entity).unwrap().any());
    near(world.get::<SpeedMult>(entity).unwrap().0, 1.0);
    let target = world.get::<Drive>(entity).unwrap().target_speed;
    assert!(target > 1.0);
    schedule.run(&mut world);
    near(world.get::<SpeedMult>(entity).unwrap().0, target);
    world.get_mut::<Pose>(entity).unwrap().position = DVec2::ZERO;
    *world.get_mut::<Trail>(entity).unwrap() = Trail::new(DVec2::ZERO);
    world.get_mut::<Drive>(entity).unwrap().target_speed = 2.0;
    schedule.run(&mut world);
    assert!(!world.get::<Grinding>(entity).unwrap().any());
    near(
        world.get::<Drive>(entity).unwrap().target_speed,
        2.0 - SPEED_DECAY,
    );
    near(world.get::<SpeedMult>(entity).unwrap().0, 2.0);
    // The excess fades by a fixed fraction per tick, not a fixed amount.
    world.get_mut::<Drive>(entity).unwrap().target_speed = 1.5;
    schedule.run(&mut world);
    near(
        world.get::<Drive>(entity).unwrap().target_speed,
        1.5 - 0.5 * SPEED_DECAY,
    );
}

#[test]
fn turns_cost_speed_down_to_a_floor_and_recover_below_base() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    world.get_mut::<Drive>(entity).unwrap().target_speed = 2.0;
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    // The penalty applies to the tick's own step.
    near(
        world.get::<SpeedMult>(entity).unwrap().0,
        2.0 * TURN_SPEED_FACTOR,
    );
    // Turn spam settles at the floor instead of stalling the rider, even in a
    // room that allows a turn every tick.
    world.get_mut::<Drive>(entity).unwrap().target_speed = 1.0;
    set_interval(&mut world, 1);
    for i in 0..100 {
        let turn = if i % 2 == 0 { Turn::Right } else { Turn::Left };
        world
            .get_mut::<ActionState<PlayerInput>>(entity)
            .unwrap()
            .0
            .turn = turn;
        schedule.run(&mut world);
        let target = world.get::<Drive>(entity).unwrap().target_speed;
        assert!(world.get::<Life>(entity).unwrap().alive, "died at tick {i}");
        assert!(target >= MIN_SPEED_MULT - 0.05, "stalled at {target}");
    }
    // Back on a straight, it recovers to base speed.
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::None;
    for i in 0..(1.5 * TICK_HZ) as usize {
        schedule.run(&mut world);
        let p = world.get::<Pose>(entity).unwrap().position;
        assert!(
            world.get::<Life>(entity).unwrap().alive,
            "died in recovery tick {i} at {p}"
        );
    }
    near(world.get::<Drive>(entity).unwrap().target_speed, 1.0);
}

#[test]
fn opponent_active_trail_can_be_a_sliding_wall() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    let other = cycle(&mut world, DVec2::new(100.0, 5.0), Vec2::Y);
    *world.get_mut::<Trail>(other).unwrap() = Trail(vec![DVec2::new(-10.0, 5.0)]);
    schedule.run(&mut world);
    let grinding = *world.get::<Grinding>(entity).unwrap();
    assert_eq!(grinding.left, Some(Contact::Trail(other)));
    assert_eq!(grinding.right, None);
    assert!(!world.get::<IsColliding>(entity).unwrap().0);
    assert!(world.get::<Drive>(entity).unwrap().target_speed > 1.0);
}

#[test]
fn grinding_names_the_owner_of_the_trail_even_its_own() {
    let (mut world, mut schedule) = setup();
    // A spiral: the oldest leg runs inside the grind range, left of the head.
    let y = 0.5 * f64::from(GRIND_RANGE);
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    *world.get_mut::<Trail>(entity).unwrap() = Trail(vec![
        DVec2::new(-100.0, y),
        DVec2::new(200.0, y),
        DVec2::new(200.0, -100.0),
        DVec2::new(-100.0, -100.0),
        DVec2::new(-100.0, 0.0),
    ]);
    schedule.run(&mut world);
    let grinding = *world.get::<Grinding>(entity).unwrap();
    assert_eq!(grinding.left, Some(Contact::Trail(entity)));
    assert_eq!(grinding.right, None);
    assert!(grinding.touches(Contact::Trail(entity)));
}

#[test]
fn exact_boundary_contact_blocks_outward_but_allows_escape_or_tangent() {
    for heading in [Vec2::X, Vec2::NEG_X, Vec2::Y] {
        let (mut world, mut schedule) = setup();
        let start = DVec2::new(f64::from(ARENA_WIDTH) * 0.5, 0.0);
        let entity = cycle(&mut world, start, heading);
        schedule.run(&mut world);
        let blocked = heading == Vec2::X;
        let moved = world.get::<Pose>(entity).unwrap().position != start;
        assert_eq!(world.get::<IsColliding>(entity).unwrap().0, blocked);
        assert_eq!(moved, !blocked);
        if blocked {
            assert!(world.get::<Drive>(entity).unwrap().rubber < BASE_RUBBER);
        }
    }
}

#[test]
fn opponent_active_and_completed_segments_both_collide() {
    let gap = crate::physics::braking_gap(&TickParams::DEFAULT, BASE_SPEED * TICK_SECS) * 0.5;
    for points in [
        vec![DVec2::new(gap, -10.0), DVec2::new(gap, 10.0)],
        vec![
            DVec2::new(gap, -10.0),
            DVec2::new(gap, 10.0),
            DVec2::new(gap + 15.0, 10.0),
        ],
    ] {
        let (mut world, mut schedule) = setup();
        let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
        let head = *points.last().unwrap();
        let other = cycle(&mut world, head, Vec2::Y);
        *world.get_mut::<Trail>(other).unwrap() = Trail(points[..points.len() - 1].to_vec());
        schedule.run(&mut world);
        assert!(world.get::<IsColliding>(entity).unwrap().0);
        assert!(world.get::<Pose>(entity).unwrap().position.x < gap);
        assert!(world.get::<Drive>(entity).unwrap().rubber < BASE_RUBBER);
    }
}

#[test]
fn old_self_segment_collides_but_own_active_and_turn_junction_do_not() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    *world.get_mut::<Trail>(entity).unwrap() = Trail(vec![
        DVec2::new(5.0, -10.0),
        DVec2::new(5.0, 10.0),
        DVec2::new(-10.0, 10.0),
        DVec2::new(-10.0, 0.0),
    ]);
    schedule.run(&mut world);
    assert!(world.get::<IsColliding>(entity).unwrap().0);

    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    *world.get_mut::<Trail>(entity).unwrap() = Trail(vec![DVec2::NEG_X * 10.0]);
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    near(world.get::<Pose>(entity).unwrap().position.x, 0.0);
    near(
        world.get::<Pose>(entity).unwrap().position.y,
        BASE_SPEED * TICK_SECS * TURN_SPEED_FACTOR,
    );
    assert!(!world.get::<IsColliding>(entity).unwrap().0);
    assert!(!world.get::<Grinding>(entity).unwrap().any());
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::None;
    schedule.run(&mut world);
    assert!(!world.get::<Grinding>(entity).unwrap().any());
}

#[test]
fn reversing_into_own_active_segment_is_not_excluded() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::NEG_X);
    *world.get_mut::<Trail>(entity).unwrap() = Trail(vec![DVec2::NEG_X * 10.0]);
    schedule.run(&mut world);
    assert!(world.get::<IsColliding>(entity).unwrap().0);
    assert_eq!(world.get::<Pose>(entity).unwrap().position, DVec2::ZERO);
}

#[test]
fn high_speed_cannot_tunnel_through_wall_or_trail() {
    for trail in [false, true] {
        let (mut world, mut schedule) = setup();
        let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
        let barrier = if trail {
            let other = cycle(&mut world, DVec2::new(50.0, 10.0), Vec2::Y);
            *world.get_mut::<Trail>(other).unwrap() = Trail(vec![DVec2::new(50.0, -10.0)]);
            50.0
        } else {
            1200.0
        };
        world.get_mut::<Drive>(entity).unwrap().target_speed = 1000.0;
        schedule.run(&mut world);
        assert!(world.get::<Pose>(entity).unwrap().position.x < barrier);
        schedule.run(&mut world);
        assert!(world.get::<Pose>(entity).unwrap().position.x < barrier);
    }
}

#[test]
fn cornered_trail_consumes_oldest_end_gradually() {
    // Zigzag corners 10 apart, then a long run: the tail eats the corners one
    // by one and the trail stays at the cap.
    let mut corners = vec![DVec2::ZERO];
    for i in 1..=4 {
        let step = if i % 2 == 1 { DVec2::X } else { DVec2::Y };
        corners.push(corners[i - 1] + step * 10.0);
    }
    let mut trail = Trail(corners);
    let last = DVec2::new(20.0, 20.0);
    let head = last + DVec2::Y * (f64::from(TRAIL_MAX_LENGTH) - 15.0);
    trail.prune(head, TRAIL_MAX_LENGTH);
    near_points(
        &trail.points(head, TRAIL_MAX_LENGTH),
        &[DVec2::new(15.0, 10.0), DVec2::new(20.0, 10.0), last, head],
    );
    near(trail_length(&trail, head), TRAIL_MAX_LENGTH);
    let head = last + DVec2::Y * (f64::from(TRAIL_MAX_LENGTH) + 20.0);
    trail.prune(head, TRAIL_MAX_LENGTH);
    assert_eq!(trail.0, vec![last]);
    near_points(
        &trail.points(head, TRAIL_MAX_LENGTH),
        &[last + DVec2::Y * 20.0, head],
    );
}

#[test]
fn simulation_caps_long_straight_trail_without_erasing_active_segment() {
    let (mut world, mut schedule) = setup();
    // The trail cap exceeds the default arena's width: ride in a bigger one.
    let mut walls = world.query::<&mut WallSegments>();
    walls.single_mut(&mut world).unwrap().0 = arena_walls(8000.0, 8000.0);
    let entity = cycle(&mut world, DVec2::new(-3000.0, 0.0), Vec2::X);
    for _ in 0..(TRAIL_MAX_LENGTH / (BASE_SPEED * TICK_SECS)) as usize + 50 {
        schedule.run(&mut world);
    }
    let trail = world.get::<Trail>(entity).unwrap();
    let head = world.get::<Pose>(entity).unwrap().position;
    near(trail_length(trail, head), TRAIL_MAX_LENGTH);
    // A straight run never adds corners: the replicated value stays put.
    assert_eq!(trail.0, vec![DVec2::new(-3000.0, 0.0)]);
    let points = trail.points(head, TRAIL_MAX_LENGTH);
    assert_eq!(points.len(), 2);
    assert!(points[0].distance(points[1]) > 0.0);
    assert!(world.get::<Life>(entity).unwrap().alive);
}

/// Replication sends what change detection flags: a rider riding straight
/// must leave its trail and its drive unflagged, or they go out every tick
/// (the drive here: a full tank, no cooldown and a cruise already at rest).
#[test]
fn riding_straight_flags_neither_trail_nor_drive() {
    #[derive(Resource, Default)]
    struct Flagged(u32, u32);
    fn count(
        trails: Query<(), Changed<Trail>>,
        drives: Query<(), Changed<Drive>>,
        mut flagged: ResMut<Flagged>,
    ) {
        flagged.0 += trails.iter().count() as u32;
        flagged.1 += drives.iter().count() as u32;
    }
    let (mut world, mut schedule) = setup();
    world.init_resource::<Flagged>();
    schedule.add_systems(count.after(simulate_players));
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    schedule.run(&mut world); // the spawn itself counts as a change
    *world.resource_mut::<Flagged>() = Flagged::default();
    for _ in 0..10 {
        schedule.run(&mut world);
    }
    assert_eq!(
        (world.resource::<Flagged>().0, world.resource::<Flagged>().1),
        (0, 0)
    );
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    assert_eq!(
        (world.resource::<Flagged>().0, world.resource::<Flagged>().1),
        (1, 1),
        "a turn flags the trail and the drive (cooldown, speed)"
    );
}

#[test]
fn zero_length_turns_do_not_churn_vertices() {
    let mut trail = Trail::new(DVec2::ZERO);
    for _ in 0..10 {
        trail.turn(DVec2::ZERO);
    }
    assert_eq!(trail.0.len(), 1);
    trail.turn(DVec2::X * 3.0);
    trail.turn(DVec2::X * 3.0);
    assert_eq!(trail.0, vec![DVec2::ZERO, DVec2::X * 3.0]);
}

#[test]
fn dead_opponents_are_not_obstacles() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    let other = cycle(&mut world, DVec2::new(1.0, 10.0), Vec2::Y);
    *world.get_mut::<Trail>(other).unwrap() = Trail(vec![DVec2::new(1.0, -10.0)]);
    world.get_mut::<Life>(other).unwrap().alive = false;
    schedule.run(&mut world);
    assert!(!world.get::<IsColliding>(entity).unwrap().0);
    assert!(world.get::<Trail>(other).unwrap().0.is_empty());
}

#[test]
fn client_advances_only_predicted_player_and_has_no_trail_child_entities() {
    let (mut world, mut schedule) = setup();
    world.insert_resource(SimulationRole::Client);
    let local = cycle(&mut world, DVec2::ZERO, Vec2::X);
    world.entity_mut(local).insert(Predicted);
    let remote = cycle(&mut world, DVec2::new(100.0, 100.0), Vec2::Y);
    world
        .get_mut::<ActionState<PlayerInput>>(remote)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    near(world.get::<Pose>(local).unwrap().position.x, step());
    near(world.get::<Pose>(local).unwrap().position.y, 0.0);
    assert_eq!(
        world.get::<Pose>(remote).unwrap().position,
        DVec2::new(100.0, 100.0)
    );
    assert_eq!(world.get::<Pose>(remote).unwrap().heading, Vec2::Y);
    assert_eq!(sim_entities(&mut world), 3);
}

#[test]
fn client_rollback_uses_historical_opponent_trails_not_future_render_state() {
    let (mut world, mut schedule) = setup();
    world.insert_resource(SimulationRole::Client);
    let mut timeline = LocalTimeline::default();
    timeline.apply_delta(11);
    world.insert_resource(timeline);
    let local = cycle(&mut world, DVec2::ZERO, Vec2::X);
    world.entity_mut(local).insert(Predicted);
    let remote = cycle(&mut world, DVec2::new(100.0, 100.0), Vec2::Y);
    let mut trails = ConfirmedHistory::<Trail>::default();
    trails.insert_explicit(
        Tick(10),
        HistoryState::Updated(Trail(vec![DVec2::new(5.0, -10.0)])),
    );
    trails.insert_explicit(
        Tick(20),
        HistoryState::Updated(Trail::new(DVec2::new(100.0, 100.0))),
    );
    let mut heads = ConfirmedHistory::<Pose>::default();
    heads.insert_explicit(
        Tick(10),
        HistoryState::Updated(Pose::new(DVec2::new(5.0, 10.0), Vec2::Y)),
    );
    heads.insert_explicit(
        Tick(20),
        HistoryState::Updated(Pose::new(DVec2::new(100.0, 100.0), Vec2::Y)),
    );
    let mut lives = ConfirmedHistory::<Life>::default();
    lives.insert_explicit(Tick(10), HistoryState::Updated(Life::living(None)));
    world.entity_mut(remote).insert((trails, heads, lives));
    schedule.run(&mut world);
    assert!(world.get::<IsColliding>(local).unwrap().0);
    assert!(world.get::<Pose>(local).unwrap().position.x < 5.0);
}

#[test]
fn restoring_trail_snapshot_replays_turn_without_duplicate_geometry() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    schedule.run(&mut world);
    let trail = world.get::<Trail>(entity).unwrap().clone();
    let pose = *world.get::<Pose>(entity).unwrap();
    let drive = *world.get::<Drive>(entity).unwrap();
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    let result = world.get::<Trail>(entity).unwrap().clone();
    world.entity_mut(entity).insert((trail, pose, drive));
    schedule.run(&mut world);
    assert_eq!(*world.get::<Trail>(entity).unwrap(), result);
    assert_eq!(sim_entities(&mut world), 2);
}

#[test]
fn a_turn_inside_the_interval_is_not_executed() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    let interval = TurnInterval::default().0;
    assert_eq!(interval, 4, "0.03 s at 120 Hz, rounded up");
    let mut turned = Vec::new();
    for tick in 0..3 * u32::from(interval) {
        world
            .get_mut::<ActionState<PlayerInput>>(entity)
            .unwrap()
            .0
            .turn = Turn::Left;
        let before = world.get::<Pose>(entity).unwrap().heading;
        schedule.run(&mut world);
        if world.get::<Pose>(entity).unwrap().heading != before {
            turned.push(tick);
        }
    }
    let n = u32::from(interval);
    assert_eq!(
        turned,
        [0, n, 2 * n],
        "one turn per interval, on its first tick"
    );
    // Turn spam pays one penalty per executed turn only.
    let target = world.get::<Drive>(entity).unwrap().target_speed;
    assert!(target > TURN_SPEED_FACTOR * TURN_SPEED_FACTOR, "{target}");
}

#[test]
fn an_interval_of_one_tick_allows_a_turn_every_tick() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    set_interval(&mut world, 1);
    for expected in [Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y, Vec2::X] {
        world
            .get_mut::<ActionState<PlayerInput>>(entity)
            .unwrap()
            .0
            .turn = Turn::Left;
        schedule.run(&mut world);
        assert_eq!(world.get::<Pose>(entity).unwrap().heading, expected);
        assert_eq!(world.get::<Drive>(entity).unwrap().cooldown, 0);
    }
}

#[test]
fn turn_intervals_round_up_to_whole_ticks() {
    assert_eq!(TurnInterval::from_secs(0.1, TICK_HZ), TurnInterval(12));
    assert_eq!(TurnInterval::from_secs(0.105, TICK_HZ), TurnInterval(13));
    assert_eq!(TurnInterval::from_secs(0.001, TICK_HZ), TurnInterval(1));
    assert_eq!(TurnInterval::from_secs(0.0, TICK_HZ), TurnInterval(1));
    assert_eq!(TurnInterval::from_secs(1.0, TICK_HZ), TurnInterval(120));
    // The same seconds at other rates.
    assert_eq!(TurnInterval::from_secs(0.1, 60.0), TurnInterval(6));
    assert_eq!(TurnInterval::from_secs(0.04, 60.0), TurnInterval(3));
    assert_eq!(TurnInterval::from_secs(0.04, 240.0), TurnInterval(10));
}

#[test]
fn death_and_a_new_placement_clear_the_cooldown() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .turn = Turn::Left;
    schedule.run(&mut world);
    assert!(world.get::<Drive>(entity).unwrap().cooldown > 0);
    world.get_mut::<Life>(entity).unwrap().alive = false;
    schedule.run(&mut world);
    assert_eq!(world.get::<Drive>(entity).unwrap().cooldown, 0);
    world.get_mut::<Drive>(entity).unwrap().cooldown = 5;
    let spawn = crate::spawn::SafeSpawn {
        position: Vec2::ZERO,
        direction: Vec2::X,
    };
    world
        .entity_mut(entity)
        .insert(crate::spawn::placed(&spawn));
    assert_eq!(world.get::<Drive>(entity).unwrap().cooldown, 0);
}

#[test]
fn snapshot_collision_results_do_not_depend_on_spawn_order() {
    let run = |reverse: bool| {
        let (mut world, mut schedule) = setup();
        let mut entities = Vec::new();
        let mut positions = vec![DVec2::ZERO, DVec2::new(5.0, 10.0)];
        if reverse {
            positions.reverse();
        }
        for p in positions {
            let entity = cycle(
                &mut world,
                p,
                if p == DVec2::ZERO { Vec2::X } else { Vec2::Y },
            );
            if p != DVec2::ZERO {
                *world.get_mut::<Trail>(entity).unwrap() = Trail(vec![DVec2::new(5.0, -10.0)]);
            }
            entities.push((p, entity));
        }
        schedule.run(&mut world);
        entities.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        entities
            .iter()
            .map(|(_, e)| {
                (
                    world.get::<Pose>(*e).unwrap().position,
                    world.get::<Drive>(*e).unwrap().rubber,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn seeded_spawns_are_repeatable_distinct_and_inside_centered_arena() {
    let a = spawn_from_seed(1);
    assert_eq!(a, spawn_from_seed(1));
    assert_ne!(a.0, spawn_from_seed(2).0);
    assert!(a.0.x.abs() <= ARENA_WIDTH * 0.5 - 100.0);
    assert!(a.0.y.abs() <= ARENA_HEIGHT * 0.5 - 100.0);
    assert_eq!(a.1.length_squared(), 1.0);
}

/// Two riders whose trails end at their positions, coming from 50 units back.
fn riders_with_tails(world: &mut World, riders: [(DVec2, Vec2); 2]) -> [Entity; 2] {
    riders.map(|(position, direction)| {
        let entity = cycle(world, position, direction);
        *world.get_mut::<Trail>(entity).unwrap() =
            Trail(vec![position - direction.as_dvec2() * 50.0]);
        entity
    })
}

#[test]
fn same_tick_crossing_blocks_the_later_arrival() {
    let (mut world, mut schedule) = setup();
    // A reaches (0,0) a third into the tick, B two thirds in.
    let [a, b] = riders_with_tails(
        &mut world,
        [
            (DVec2::new(-step() / 3.0, 0.0), Vec2::X),
            (DVec2::new(0.0, -2.0 * step() / 3.0), Vec2::Y),
        ],
    );
    schedule.run(&mut world);
    near(world.get::<Pose>(a).unwrap().position.x, 2.0 * step() / 3.0);
    // B approaches A's new trail like any obstacle: closer, never across.
    let pb = world.get::<Pose>(b).unwrap().position;
    assert!(
        pb.y < 0.0 && pb.y > -2.0 * step() / 3.0,
        "B crossed or did not move: {pb}"
    );
    assert!(world.get::<IsColliding>(b).unwrap().0);
    assert!(world.get::<Drive>(b).unwrap().rubber < BASE_RUBBER);
    for _ in 0..5 {
        schedule.run(&mut world);
    }
    assert!(world.get::<Pose>(b).unwrap().position.y < 0.0);
    // Stopped just short of A's trail, B can still turn along it.
    world.get_mut::<ActionState<PlayerInput>>(b).unwrap().0.turn = Turn::Left;
    schedule.run(&mut world);
    world.get_mut::<ActionState<PlayerInput>>(b).unwrap().0.turn = Turn::None;
    for _ in 0..120 {
        schedule.run(&mut world);
    }
    assert!(world.get::<Life>(b).unwrap().alive, "B could not turn away");
    assert!(world.get::<Life>(a).unwrap().alive);
}

#[test]
fn a_crossing_stop_keeps_the_full_trail_length() {
    // The tail follows the final (shortened) head, not the move B would have
    // made without A in the way.
    let (mut world, mut schedule) = setup();
    let mut walls = world.query::<&mut WallSegments>();
    walls.single_mut(&mut world).unwrap().0 = arena_walls(8000.0, 8000.0);
    let [_, b] = riders_with_tails(
        &mut world,
        [
            (DVec2::new(-step() / 3.0, 0.0), Vec2::X),
            (DVec2::new(0.0, -2.0 * step() / 3.0), Vec2::Y),
        ],
    );
    *world.get_mut::<Trail>(b).unwrap() = Trail(vec![DVec2::new(0.0, -3000.0)]);
    schedule.run(&mut world);
    assert!(world.get::<IsColliding>(b).unwrap().0);
    let head = world.get::<Pose>(b).unwrap().position;
    near(
        trail_length(world.get::<Trail>(b).unwrap(), head),
        TRAIL_MAX_LENGTH,
    );
}

#[test]
fn equal_arrival_at_a_crossing_blocks_both() {
    let (mut world, mut schedule) = setup();
    let [a, b] = riders_with_tails(
        &mut world,
        [
            (DVec2::new(-1.0, 0.0), Vec2::X),
            (DVec2::new(0.0, -1.0), Vec2::Y),
        ],
    );
    schedule.run(&mut world);
    assert!(world.get::<Pose>(a).unwrap().position.x < 0.0);
    assert!(world.get::<Pose>(b).unwrap().position.y < 0.0);
    // Neither yields: both stay stopped, drain rubber and die together.
    for _ in 0..120 {
        schedule.run(&mut world);
    }
    assert!(!world.get::<Life>(a).unwrap().alive);
    assert!(!world.get::<Life>(b).unwrap().alive);
}

#[test]
fn equal_arrival_turning_away_survives_and_the_other_rider_goes_on() {
    let (mut world, mut schedule) = setup();
    let [a, b] = riders_with_tails(
        &mut world,
        [
            (DVec2::new(-1.0, 0.0), Vec2::X),
            (DVec2::new(0.0, -1.0), Vec2::Y),
        ],
    );
    schedule.run(&mut world);
    world.get_mut::<ActionState<PlayerInput>>(a).unwrap().0.turn = Turn::Right;
    schedule.run(&mut world);
    world.get_mut::<ActionState<PlayerInput>>(a).unwrap().0.turn = Turn::None;
    for _ in 0..120 {
        schedule.run(&mut world);
    }
    assert!(world.get::<Life>(a).unwrap().alive, "A could not turn away");
    assert!(world.get::<Life>(b).unwrap().alive);
    assert!(world.get::<Pose>(b).unwrap().position.y > 100.0);
}

#[test]
fn boosted_head_on_stops_both_short_and_a_turn_still_escapes() {
    let (mut world, mut schedule) = setup();
    let [a, b] = riders_with_tails(
        &mut world,
        [
            (DVec2::new(0.0, 0.0), Vec2::X),
            (DVec2::new(10.0, 0.0), Vec2::NEG_X),
        ],
    );
    for e in [a, b] {
        world.get_mut::<Drive>(e).unwrap().target_speed = 2.0;
    }
    schedule.run(&mut world);
    let (xa, xb) = (
        world.get::<Pose>(a).unwrap().position.x,
        world.get::<Pose>(b).unwrap().position.x,
    );
    assert!(xa < 5.0 && xb > 5.0, "riders overlapped: {xa} {xb}");
    world.get_mut::<ActionState<PlayerInput>>(a).unwrap().0.turn = Turn::Left;
    schedule.run(&mut world);
    world.get_mut::<ActionState<PlayerInput>>(a).unwrap().0.turn = Turn::None;
    for _ in 0..120 {
        schedule.run(&mut world);
    }
    assert!(
        world.get::<Life>(a).unwrap().alive,
        "turning away did not escape"
    );
    assert!(!world.get::<Life>(b).unwrap().alive);
}

#[test]
fn long_segments_do_not_reach_past_their_corner() {
    let (mut world, mut schedule) = setup();
    let b = cycle(&mut world, DVec2::new(500.0, 300.0), Vec2::Y);
    *world.get_mut::<Trail>(b).unwrap() =
        Trail(vec![DVec2::new(-500.0, 0.0), DVec2::new(500.0, 0.0)]);
    let a = cycle(&mut world, DVec2::new(500.5, -11.0), Vec2::Y);
    for _ in 0..5 {
        schedule.run(&mut world);
        assert!(!world.get::<IsColliding>(a).unwrap().0);
    }
}

#[test]
fn a_rider_stopped_before_a_crossing_lays_no_trail_there() {
    use crate::physics::{Move, resolve_crossings};
    let mv = |x: f64, y: f64, direction: Vec2| Move {
        from: DVec2::new(x, y),
        direction,
        length: 3.0,
    };
    // B stops A at (0,0) a sixth into the tick. A alone would cross (1,0) at
    // half-tick, ahead of C (0.8), and stop C; stopped earlier, it does not.
    let a = mv(-0.5, 0.0, Vec2::X);
    let b = mv(0.0, -0.3, Vec2::Y);
    let c = mv(1.0, -2.4, Vec2::Y);
    // Each stop is the distance to the meeting point.
    let lengths = resolve_crossings(&[a, b, c]);
    assert!(lengths[0].is_some_and(|l| l <= 0.5));
    assert_eq!(lengths[1], None);
    assert_eq!(lengths[2], None);
    let without_b = resolve_crossings(&[a, c]);
    assert_eq!(without_b[0], None);
    assert!(without_b[1].is_some_and(|l| l <= 2.4));
}

fn hold_brake(world: &mut World, entity: Entity, held: bool) {
    world
        .get_mut::<ActionState<PlayerInput>>(entity)
        .unwrap()
        .0
        .brake = held;
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} != {b}");
}

/// Cruise after one tick of a rider starting at `cruise` in the room `room`,
/// the brake held or not, grinding a foreign trail on its left when `grind`.
fn cruise_after_tick(room: SimParams, cruise: f32, brake: bool, grind: bool) -> f32 {
    let (mut world, mut schedule) = setup();
    *world
        .query_filtered::<&mut SimParams, With<Arena>>()
        .single_mut(&mut world)
        .unwrap() = room;
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    world.get_mut::<Drive>(entity).unwrap().target_speed = cruise;
    hold_brake(&mut world, entity, brake);
    if grind {
        let head = DVec2::new(400.0, 3.0);
        let other = cycle(&mut world, head, Vec2::X);
        *world.get_mut::<Trail>(other).unwrap() = Trail(vec![head - DVec2::X * 800.0]);
    }
    schedule.run(&mut world);
    world.get::<Drive>(entity).unwrap().target_speed
}

/// The brake takes its strength off the cruise each tick at any cruise, on
/// top of the pull toward base speed and of the grind.
#[test]
fn braking_lowers_the_cruise_by_the_brake_strength() {
    let room = SimParams::DEFAULT;
    let decel = TickParams::from(&room, TICK_SECS).brake_decel;
    for cruise in [0.8, 1.0, 2.0] {
        for grind in [false, true] {
            let free = cruise_after_tick(room, cruise, false, grind);
            let braked = cruise_after_tick(room, cruise, true, grind);
            close(free - braked, decel);
        }
    }
    // The grind still adds while braking.
    assert!(cruise_after_tick(room, 1.0, true, true) > cruise_after_tick(room, 1.0, true, false));
}

/// No brake takes the cruise below the minimum speed; a cruise already below
/// it stays.
#[test]
fn the_brake_stops_at_the_minimum_speed() {
    // Two whole cruise units a tick: past the minimum from any start below 2.
    let room = SimParams {
        brake_decel_per_sec: 2.0 / TICK_SECS,
        ..SimParams::DEFAULT
    };
    assert_eq!(
        cruise_after_tick(room, 1.0, true, false),
        room.min_speed_mult
    );
    let below = 0.5 * room.min_speed_mult;
    assert_eq!(cruise_after_tick(room, below, true, false), below);
}

#[test]
fn a_room_without_brake_strength_ignores_the_brake() {
    let room = SimParams {
        brake_decel_per_sec: 0.0,
        ..SimParams::DEFAULT
    };
    for grind in [false, true] {
        assert_eq!(
            cruise_after_tick(room, 1.0, true, grind).to_bits(),
            cruise_after_tick(room, 1.0, false, grind).to_bits()
        );
    }
    // No brake at all: no brake light, nothing drained.
    let (mut world, mut schedule) = setup();
    *world
        .query_filtered::<&mut SimParams, With<Arena>>()
        .single_mut(&mut world)
        .unwrap() = room;
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    hold_brake(&mut world, entity, true);
    schedule.run(&mut world);
    assert!(!world.get::<Braking>(entity).unwrap().0);
    assert_eq!(
        world.get::<Drive>(entity).unwrap().brake_tank,
        Drive::FULL_TANK
    );
}

/// Braking drains the tank; only a released brake refills it; a brake held on
/// an empty tank leaves it empty and does not brake.
#[test]
fn the_brake_tank_drains_while_braking_and_refills_only_when_released() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::new(-600.0, 0.0), Vec2::X);
    let tick = TickParams::DEFAULT;
    let tank = |world: &World| world.get::<Drive>(entity).unwrap().brake_tank;
    let braking = |world: &World| world.get::<Braking>(entity).unwrap().0;
    assert_eq!(tank(&world), Drive::FULL_TANK);

    hold_brake(&mut world, entity, true);
    schedule.run(&mut world);
    assert!(braking(&world));
    close(tank(&world), Drive::FULL_TANK - tick.brake_drain);
    hold_brake(&mut world, entity, false);
    schedule.run(&mut world);
    assert!(!braking(&world));
    close(
        tank(&world),
        Drive::FULL_TANK - tick.brake_drain + tick.brake_refill,
    );

    // Held until empty, then on: the tank stays empty and the cruise recovers.
    hold_brake(&mut world, entity, true);
    let ticks = (Drive::FULL_TANK / tick.brake_drain).ceil() as usize + 1;
    for _ in 0..ticks {
        schedule.run(&mut world);
    }
    assert_eq!(tank(&world), Drive::EMPTY_TANK);
    let cruise = world.get::<Drive>(entity).unwrap().target_speed;
    schedule.run(&mut world);
    assert!(!braking(&world));
    assert_eq!(tank(&world), Drive::EMPTY_TANK);
    assert!(world.get::<Drive>(entity).unwrap().target_speed > cruise);

    hold_brake(&mut world, entity, false);
    schedule.run(&mut world);
    close(tank(&world), tick.brake_refill);
}

#[test]
fn death_empties_the_brake_tank_and_a_placement_fills_it() {
    let (mut world, mut schedule) = setup();
    let entity = cycle(&mut world, DVec2::ZERO, Vec2::X);
    hold_brake(&mut world, entity, true);
    schedule.run(&mut world);
    assert!(world.get::<Braking>(entity).unwrap().0);
    world.get_mut::<Life>(entity).unwrap().alive = false;
    schedule.run(&mut world);
    assert_eq!(
        world.get::<Drive>(entity).unwrap().brake_tank,
        Drive::EMPTY_TANK
    );
    assert!(!world.get::<Braking>(entity).unwrap().0);
    let spawn = crate::spawn::SafeSpawn {
        position: Vec2::ZERO,
        direction: Vec2::X,
    };
    world
        .entity_mut(entity)
        .insert(crate::spawn::placed(&spawn));
    assert_eq!(
        world.get::<Drive>(entity).unwrap().brake_tank,
        Drive::FULL_TANK
    );
    assert!(!world.get::<Braking>(entity).unwrap().0);
}

/// The authoritative server records a rider's trail changes as diffs and never
/// writes the component any other way: the trail matches the in-place one
/// tick for tick, and the diff history is never reset (which would send a
/// snapshot instead of a few bytes).
#[test]
fn a_replicated_riders_trail_is_the_same_through_recorded_diffs() {
    let (mut plain, mut plain_schedule) = setup();
    let (mut diffed, mut diffed_schedule) = setup();
    diffed.init_resource::<ReplicationStorage>();
    // A short trail, so turn spam prunes it all the time.
    for world in [&mut plain, &mut diffed] {
        let mut arena = world.query_filtered::<&mut SimParams, With<Arena>>();
        arena.single_mut(world).unwrap().trail_max_length = 4.0 * step() as f32;
    }
    let start = DVec2::new(100.0, 100.0);
    let a = cycle(&mut plain, start, Vec2::X);
    let b = cycle(&mut diffed, start, Vec2::X);
    diffed.entity_mut(b).insert(Replicated);
    set_interval(&mut plain, 1);
    set_interval(&mut diffed, 1);

    let (mut diffs, mut pruned) = (0u16, false);
    for i in 0..300 {
        for (world, rider) in [(&mut plain, a), (&mut diffed, b)] {
            world
                .get_mut::<ActionState<PlayerInput>>(rider)
                .unwrap()
                .0
                .turn = if i % 7 < 5 { Turn::Left } else { Turn::Right };
        }
        let before = plain.get::<Trail>(a).unwrap().shape();
        plain_schedule.run(&mut plain);
        diffed_schedule.run(&mut diffed);
        let trail = plain.get::<Trail>(a).unwrap();
        assert_eq!(diffed.get::<Trail>(b), Some(trail), "tick {i}");
        assert_eq!(
            diffed.get::<Pose>(b).unwrap(),
            plain.get::<Pose>(a).unwrap()
        );
        if !plain.get::<Life>(a).unwrap().alive {
            break;
        }
        if let Some(diff) = trail.diff_since(before) {
            diffs += 1;
            pruned |= diff.pruned > 0;
        }
    }
    assert!(diffs > 20 && pruned, "the run must turn and prune: {diffs}");
    // One history entry per changed tick, none of them a reset.
    let history = diffed
        .resource::<ReplicationStorage>()
        .get::<DiffHistory<Trail>>(b)
        .unwrap();
    assert_eq!(history.current_index(), DiffIndex::default() + (diffs - 1));
}
