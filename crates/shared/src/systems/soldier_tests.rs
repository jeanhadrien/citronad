use super::*;
use glam::Vec2;

/// A server world with the default arena, `simulate_riders` then
/// `simulate_soldiers`, and both logs.
fn setup(params: SimParams) -> (World, Schedule) {
    let mut world = World::new();
    world.insert_resource(SimulationRole::Server);
    world.init_resource::<DeathLog>();
    world.init_resource::<ShotLog>();
    world.init_resource::<ShotOrders>();
    world.spawn((
        Arena,
        params,
        WallSegments(arena_walls(ARENA_WIDTH, ARENA_HEIGHT)),
    ));
    let mut schedule = Schedule::default();
    schedule.add_systems((simulate_riders, simulate_soldiers.after(simulate_riders)));
    (world, schedule)
}

fn soldier(world: &mut World, at: DVec2, ammo: u8) -> Entity {
    world
        .spawn((
            Soldier,
            Footing {
                position: at,
                aim: Aim::default(),
            },
            SoldierState::armed(ammo),
        ))
        .id()
}

fn rider(world: &mut World, at: DVec2, heading: Vec2) -> Entity {
    world
        .spawn((
            Rider,
            Pose::new(at, heading),
            SpeedMult::base(),
            Life::living(None),
            ShouldHandleDeath(true),
            Trail::new(at),
        ))
        .id()
}

fn walk_to(world: &mut World, soldier: Entity, x: i8, y: i8) {
    world
        .get_mut::<ActionState<PlayerInput>>(soldier)
        .unwrap()
        .0
        .walk = Walk { x, y };
}

fn fire(world: &mut World, shooter: Entity, toward: Vec2) {
    world
        .resource_mut::<ShotOrders>()
        .0
        .push((shooter, Aim::along(toward)));
}

fn state(world: &World, soldier: Entity) -> SoldierState {
    *world.get::<SoldierState>(soldier).unwrap()
}

fn position(world: &World, soldier: Entity) -> DVec2 {
    world.get::<Footing>(soldier).unwrap().position
}

fn deaths(world: &World) -> Vec<(Entity, DeathCause)> {
    world
        .resource::<DeathLog>()
        .0
        .iter()
        .map(|d| (d.victim, d.cause))
        .collect()
}

/// One tick of walking at full speed.
fn walk_step() -> f64 {
    f64::from(WALK_SPEED * TICK_SECS)
}

#[test]
fn a_soldier_walks_at_walk_speed_and_takes_its_aim() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    walk_to(&mut world, s, 0, 127);
    world
        .get_mut::<ActionState<PlayerInput>>(s)
        .unwrap()
        .0
        .aim
        .yaw = 123;
    schedule.run(&mut world);
    let footing = *world.get::<Footing>(s).unwrap();
    assert_eq!(footing.position, DVec2::new(0.0, walk_step()));
    assert_eq!(footing.aim.yaw, 123);
}

#[test]
fn a_room_walk_speed_is_what_the_soldier_walks() {
    let fast = SimParams {
        walk_speed: WALK_SPEED * 2.0,
        ..SimParams::DEFAULT
    };
    let (mut world, mut schedule) = setup(fast);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    walk_to(&mut world, s, 127, 0);
    schedule.run(&mut world);
    let moved = position(&world, s).x;
    assert!((moved - 2.0 * walk_step()).abs() < 1e-9, "{moved}");
}

#[test]
fn a_trail_blocks_a_walking_soldier() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    // A rider riding across the soldier's way, ahead of it.
    let r = rider(&mut world, DVec2::new(20.0, -10.0), Vec2::Y);
    let s = soldier(&mut world, DVec2::new(0.0, 0.0), 1);
    walk_to(&mut world, s, 127, 0);
    for _ in 0..200 {
        schedule.run(&mut world);
    }
    assert!(world.get::<Life>(r).unwrap().alive);
    let x = position(&world, s).x;
    assert_eq!(x, 20.0 - f64::from(SOLDIER_RADIUS), "stopped by the trail");
}

#[test]
fn a_rider_head_splats_a_soldier_and_rides_on() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    let r = rider(&mut world, DVec2::new(-10.0, 0.0), Vec2::X);
    let s = soldier(&mut world, DVec2::new(0.0, 0.0), 1);
    for _ in 0..10 {
        schedule.run(&mut world);
    }
    assert!(!state(&world, s).alive);
    assert_eq!(deaths(&world), [(s, DeathCause::Splat(r))]);
    // Neither killed nor slowed.
    assert!(world.get::<Life>(r).unwrap().alive);
    assert_eq!(world.get::<SpeedMult>(r).unwrap().0, SpeedMult::base().0);
}

#[test]
fn a_shot_at_a_rider_kills_it_and_starts_the_reload() {
    let quick = SimParams {
        reload_duration_secs: 0.1,
        ..SimParams::DEFAULT
    };
    let (mut world, mut schedule) = setup(quick);
    let r = rider(&mut world, DVec2::new(100.0, 0.0), Vec2::Y);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    fire(&mut world, s, Vec2::X);
    schedule.run(&mut world);
    assert!(!world.get::<Life>(r).unwrap().alive);
    assert_eq!(deaths(&world), [(r, DeathCause::Shot(s))]);
    let after = state(&world, s);
    assert_eq!(after.ammo, 1, "a hit keeps the ammo");
    let reload = TickParams::from(&quick, TICK_SECS).reload_ticks;
    assert!(reload > 1);
    assert_eq!(after.reload, reload);
    let shot = world.resource::<ShotLog>().0[0];
    assert_eq!(shot.hit, ShotHit::Rider(r));

    // Reloading: no shot until the reload is over (GUN-3). The next target
    // rides at the soldier, head first, far enough not to reach it.
    let r2 = rider(&mut world, DVec2::new(-300.0, 0.0), Vec2::X);
    for _ in 1..reload {
        fire(&mut world, s, Vec2::NEG_X);
        schedule.run(&mut world);
    }
    assert!(world.get::<Life>(r2).unwrap().alive);
    fire(&mut world, s, Vec2::NEG_X);
    schedule.run(&mut world);
    assert!(!world.get::<Life>(r2).unwrap().alive);
}

#[test]
fn a_miss_spends_the_ammo_for_good() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    fire(&mut world, s, Vec2::X);
    schedule.run(&mut world);
    assert_eq!(state(&world, s).ammo, 0);
    assert_eq!(world.resource::<ShotLog>().0[0].hit, ShotHit::Wall);
    // Empty: nothing more is fired.
    let r = rider(&mut world, DVec2::new(100.0, 0.0), Vec2::Y);
    fire(&mut world, s, Vec2::X);
    schedule.run(&mut world);
    assert!(world.get::<Life>(r).unwrap().alive);
    assert_eq!(world.resource::<ShotLog>().0.len(), 1);
}

#[test]
fn a_trail_stops_a_shot() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    let wall = rider(&mut world, DVec2::new(50.0, -300.0), Vec2::Y);
    let target = soldier(&mut world, DVec2::new(100.0, 0.0), 0);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    // Let the trail grow past the line of fire.
    for _ in 0..360 {
        schedule.run(&mut world);
    }
    fire(&mut world, s, Vec2::X);
    schedule.run(&mut world);
    assert!(state(&world, target).alive);
    let shot = world.resource::<ShotLog>().0[0];
    assert_eq!(shot.hit, ShotHit::Trail(wall));
    assert_eq!(state(&world, s).ammo, 0);
}

#[test]
fn a_shot_at_a_soldier_kills_it_and_keeps_the_ammo() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    let target = soldier(&mut world, DVec2::new(0.0, 100.0), 1);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    fire(&mut world, s, Vec2::Y);
    // Twice in one tick: one shot only (GUN-4).
    fire(&mut world, s, Vec2::Y);
    schedule.run(&mut world);
    assert!(!state(&world, target).alive);
    assert_eq!(deaths(&world), [(target, DeathCause::Shot(s))]);
    assert_eq!(state(&world, s), SoldierState::armed(1));
    assert_eq!(world.resource::<ShotLog>().0.len(), 1);
}

#[test]
fn a_room_without_the_raygun_never_fires() {
    let unarmed = SimParams {
        raygun: false,
        ..SimParams::DEFAULT
    };
    let (mut world, mut schedule) = setup(unarmed);
    let r = rider(&mut world, DVec2::new(100.0, 0.0), Vec2::Y);
    let s = soldier(&mut world, DVec2::ZERO, 1);
    fire(&mut world, s, Vec2::X);
    schedule.run(&mut world);
    assert!(world.get::<Life>(r).unwrap().alive);
    assert!(world.resource::<ShotLog>().0.is_empty());
}

#[test]
fn a_client_walks_only_its_predicted_soldier_and_decides_nothing() {
    let (mut world, mut schedule) = setup(SimParams::DEFAULT);
    world.insert_resource(SimulationRole::Client);
    let own = soldier(&mut world, DVec2::ZERO, 1);
    world.entity_mut(own).insert(Predicted);
    let other = soldier(&mut world, DVec2::new(0.0, 50.0), 1);
    let r = rider(&mut world, DVec2::new(100.0, 0.0), Vec2::Y);
    world.entity_mut(r).insert(Predicted);
    for s in [own, other] {
        walk_to(&mut world, s, 127, 0);
    }
    fire(&mut world, own, Vec2::X);
    schedule.run(&mut world);
    assert_eq!(position(&world, own).x, walk_step());
    assert_eq!(position(&world, other).x, 0.0);
    assert!(world.get::<Life>(r).unwrap().alive);
}
