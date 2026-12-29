//! Players on foot: the match's half of the soldier rules
//! (`docs/specs/gameplay/soldier.md`). The sim (`shared::simulate_soldiers`)
//! walks soldiers, fires their shots and splats them; this module decides who
//! becomes a soldier (SOL-1), who rides again (SOL-8, SOL-9, GUN-11), when a
//! dead soldier goes (SOL-10) and retires them (SOL-12). A soldier is its own
//! entity, linked to its player by `SoldierOf`; the player's `Pawn` stays its
//! rider, dead while the player is on foot.

use bevy_ecs::prelude::*;
use shared::protocol::ShotFired;
use shared::soldier::{WallSide, nearest_wall, touching_wall, wall_spawn};
use shared::spawn::SpawnField;
use shared::{
    Aim, Arena, DeathCause, DeathLog, DeathRecord, Footing, Life, MatchPhase, OnFoot, PawnOf, Pose,
    Profile, Rider, ShotRecord, SimParams, Soldier, SoldierOf, SoldierState,
};
use tracing::debug;

use crate::player::Human;
use crate::rider::{LeftPawns, rider_of};
use crate::round::MatchState;

/// The soldier of `player`, alive or dead, if it has one.
pub fn soldier_of(world: &World, player: Entity) -> Option<Entity> {
    world.get::<OnFoot>(player).map(OnFoot::get)
}

/// Whether `player` is on foot: its soldier lives.
pub fn on_foot(world: &World, player: Entity) -> bool {
    soldier_of(world, player)
        .and_then(|soldier| world.get::<SoldierState>(soldier))
        .is_some_and(|state| state.alive)
}

/// What a new soldier of `player` carries: alive at `position`, looking along
/// `aim`, with `ammo` shots. The runner adds whatever the network needs.
pub fn soldier(player: Entity, position: glam::DVec2, aim: Aim, ammo: u8) -> impl Bundle {
    (
        Soldier,
        SoldierOf(player),
        Footing { position, aim },
        SoldierState::armed(ammo),
    )
}

/// The room's physics, the defaults without an arena.
fn room(world: &mut World) -> SimParams {
    world
        .query_filtered::<&SimParams, With<Arena>>()
        .iter(world)
        .next()
        .copied()
        .unwrap_or_default()
}

/// On a soldier that shot a soldier (GUN-11) and has not ridden again yet:
/// its nearest wall had no safe spot (SPAWN-8). It rides again from its
/// nearest wall on the first tick one is safe, and stays on foot, armed,
/// until then (soldier.md leaves the unsafe case open). Local to the game.
#[derive(Component, Debug)]
pub struct RideOwed;

/// The match's soldier rules over this tick's result. In `GameSet::Direct`,
/// right before `advance_match`: after every reader of the tick's deaths in
/// `Observe`, and before the mode, so a player who went on foot this tick
/// counts as alive (SOL-11). A soldier that rides again is named in
/// `LeftPawns`, so the mode still credits its kills. Exclusive: placing
/// a rider needs every rider's fresh pose.
pub fn step_soldiers(world: &mut World) {
    let Some(phase) = world.get_resource::<MatchState>().map(MatchState::phase) else {
        return;
    };
    if phase == MatchPhase::Playing {
        let params = room(world);
        let deaths: Vec<DeathRecord> = world
            .get_resource::<DeathLog>()
            .map_or_else(Vec::new, |log| log.0.clone());
        for death in deaths {
            if world.get::<Rider>(death.victim).is_some() {
                if params.on_foot {
                    go_on_foot(world, death.victim, params.raygun);
                }
            } else if let DeathCause::Shot(killer) = death.cause
                && world.get::<Soldier>(death.victim).is_some()
                && alive(world, killer)
            {
                // GUN-11: a soldier who shoots a soldier rides again.
                world.entity_mut(killer).insert(RideOwed);
            }
        }
        let size = arena_size(world);
        // GUN-11, then SOL-8: a soldier at a wall rides again from it. Each
        // placement sees the ones before it: a stable order.
        let mut owed: Vec<(Entity, WallSide)> = world
            .query_filtered::<(Entity, &Footing, &SoldierState), (With<Soldier>, With<RideOwed>)>()
            .iter(world)
            .filter(|(.., state)| state.alive)
            .map(|(entity, footing, _)| (entity, nearest_wall(footing.position, size)))
            .collect();
        owed.sort_by_key(|(entity, _)| *entity);
        for (soldier, side) in owed {
            back_on_cycle(world, soldier, side);
        }
        let radius = f64::from(params.soldier_radius);
        let mut at_walls: Vec<(Entity, WallSide)> = world
            .query_filtered::<(Entity, &Footing, &SoldierState), With<Soldier>>()
            .iter(world)
            .filter(|(.., state)| state.alive)
            .filter_map(|(entity, footing, _)| {
                touching_wall(footing.position, size, radius).map(|side| (entity, side))
            })
            .collect();
        at_walls.sort_by_key(|(entity, _)| *entity);
        for (soldier, side) in at_walls {
            back_on_cycle(world, soldier, side);
        }
    }
    clear_fallen(world);
}

/// `soldier` leaves the world, its player noted for the tick's mode.
fn leave(world: &mut World, soldier: Entity) {
    let player = world.get::<SoldierOf>(soldier).map(|of| of.0);
    if let Some(player) = player
        && let Some(mut left) = world.get_resource_mut::<LeftPawns>()
    {
        left.record(soldier, player);
    }
    world.despawn(soldier);
}

fn arena_size(world: &mut World) -> shared::ArenaSize {
    world
        .query_filtered::<&shared::ArenaSize, With<Arena>>()
        .iter(world)
        .next()
        .copied()
        .unwrap_or_default()
}

fn alive(world: &World, soldier: Entity) -> bool {
    world
        .get::<SoldierState>(soldier)
        .is_some_and(|state| state.alive)
}

/// SOL-1: the human player of the rider that just died goes on foot where it
/// died, looking where it rode, with one shot if the room has the raygun
/// (GUN-1). Bots do not (soldier.md, Open questions).
fn go_on_foot(world: &mut World, rider: Entity, raygun: bool) {
    let Some(player) = world.get::<PawnOf>(rider).map(|of| of.0) else {
        return;
    };
    if world.get::<Human>(player).is_none() {
        return;
    }
    let Some(pose) = world.get::<Pose>(rider).copied() else {
        return;
    };
    // A dead soldier from an earlier life goes first: one soldier per player.
    if let Some(old) = soldier_of(world, player) {
        leave(world, old);
    }
    let ammo = u8::from(raygun);
    world.spawn(soldier(
        player,
        pose.position,
        Aim::along(pose.heading),
        ammo,
    ));
}

/// SOL-8, GUN-11, SOL-9: `soldier` leaves its soldier state and its player's
/// rider is placed at `side`, facing into the arena, in its next life. Only
/// where the spawn rules accept the spot (SPAWN-7); else the soldier stays on
/// foot (soldier.md leaves the unsafe case open) and tries again on a later
/// tick: SOL-8 while it touches the wall, GUN-11 through its [`RideOwed`].
fn back_on_cycle(world: &mut World, soldier: Entity, side: WallSide) -> bool {
    let Some(player) = world.get::<SoldierOf>(soldier).map(|of| of.0) else {
        return false;
    };
    let Some(position) = world.get::<Footing>(soldier).map(|f| f.position) else {
        return false;
    };
    let Some(rider) = rider_of(world, player) else {
        return false;
    };
    let Some(life) = world.get::<Life>(rider).copied() else {
        return false;
    };
    let Some(mut field) = SpawnField::with_living(world) else {
        return false;
    };
    let spot = wall_spawn(position, side, field.size(), field.rules().wall_margin);
    let Some(spawn) = field.place_at(spot) else {
        debug!(
            ?player,
            ?side,
            "Soldier at a wall: no safe spot, stays on foot"
        );
        return false;
    };
    // A new life, so turns pressed in the last one are stale.
    let generation = life.generation.map(|g| g.next().unwrap_or(g));
    world
        .entity_mut(rider)
        .insert(field.placed(&spawn, generation));
    leave(world, soldier);
    true
}

/// SOL-10: a dead soldier stays where it fell until its player rides again.
fn clear_fallen(world: &mut World) {
    let fallen: Vec<Entity> = world
        .query_filtered::<(Entity, &SoldierOf, &SoldierState), With<Soldier>>()
        .iter(world)
        .filter(|(_, _, state)| !state.alive)
        .filter(|(_, of, _)| {
            rider_of(world, of.0)
                .and_then(|rider| world.get::<Life>(rider))
                .is_some_and(|life| life.alive)
        })
        .map(|(entity, ..)| entity)
        .collect();
    for soldier in fallen {
        leave(world, soldier);
    }
}

/// What every player is told about `shots` (their tracers), each in its
/// shooter's player's color: what the server sends and what a local game
/// draws.
pub fn shots_fired<'a>(
    shots: &'a [ShotRecord],
    soldiers: &'a Query<&SoldierOf>,
    profiles: &'a Query<&Profile>,
) -> impl Iterator<Item = ShotFired> + 'a {
    shots.iter().map(move |shot| {
        let color = soldiers
            .get(shot.shooter)
            .ok()
            .and_then(|of| profiles.get(of.0).ok())
            .map_or(shared::PlayerColor::DEFAULT.0, |profile| profile.color.0);
        ShotFired {
            origin: shot.origin.as_vec3(),
            end: shot.end.as_vec3(),
            color,
            hit: shot.hit.into(),
        }
    })
}

/// Retire the soldiers of `players` (SOL-12): gone, alive or dead.
pub fn retire(world: &mut World, players: &[Entity]) {
    for &player in players {
        if let Some(soldier) = soldier_of(world, player) {
            world.despawn(soldier);
        }
    }
}

/// Retire every soldier (SOL-12).
pub fn retire_all(world: &mut World) {
    let soldiers: Vec<Entity> = world
        .query_filtered::<Entity, With<Soldier>>()
        .iter(world)
        .collect();
    for soldier in soldiers {
        world.despawn(soldier);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GameSet;
    use crate::api::{MatchSetup, ModeApi, ModeSetup};
    use crate::draws::{Draws, JoinOrder};
    use crate::mode::{ModeController, add_mode_systems, begin_mode};
    use crate::round::{MatchState, add_match};
    use bevy_app::{App, FixedUpdate};
    use glam::{DVec2, Vec2};
    use shared::protocol::RespawnOutcome;
    use shared::{
        ActionState, ArenaSize, EndRules, LifeGeneration, MatchRules, PlayerInput, Profile,
        Respawn, ShotLog, ShotOrders, SimulationRole, Standing, Walk, WallSegments, arena_walls,
        simulate_riders, simulate_soldiers,
    };

    const COUNTDOWN: u32 = 3;

    /// One round with no end but a far clock, no respawn.
    fn open_round(last_standing: bool, time_limit: u32) -> MatchRules {
        MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: Some(time_limit),
                last_standing,
                no_human_left: None,
            },
            rounds: 2,
            intermission: COUNTDOWN,
            wind_down: 0,
            final_intermission: 5,
            needs_human: true,
        }
    }

    /// A match on the real sims, with on-foot as `on_foot` says, and players:
    /// `true` a human, `false` a bot.
    fn app(rules: MatchRules, on_foot: bool, humans: &[bool]) -> (App, Vec<Entity>) {
        app_with(MatchState::new(rules), on_foot, humans)
    }

    /// [`app`] playing `state` (a room's mode).
    fn app_with(state: MatchState, on_foot: bool, humans: &[bool]) -> (App, Vec<Entity>) {
        let mut app = App::new();
        app.insert_resource(SimulationRole::Server);
        app.init_resource::<DeathLog>();
        app.init_resource::<ShotLog>();
        app.init_resource::<ShotOrders>();
        app.insert_resource(Draws::Seeded(1));
        add_match(&mut app, state);
        app.add_systems(
            FixedUpdate,
            (simulate_riders, simulate_soldiers.after(simulate_riders)).in_set(GameSet::Simulate),
        );
        let size = ArenaSize::default();
        app.world_mut().spawn((
            Arena,
            size,
            WallSegments(arena_walls(size.width, size.height)),
            SimParams {
                on_foot,
                ..SimParams::DEFAULT
            },
        ));
        let players = humans
            .iter()
            .enumerate()
            .map(|(i, &human)| {
                let (player, _) = crate::rider::spawn_player(
                    app.world_mut(),
                    (
                        shared::Player,
                        Standing::default(),
                        Profile::named(format!("p{i}")),
                        JoinOrder(i as u64),
                    ),
                    human.then_some(LifeGeneration(7)),
                );
                if human {
                    app.world_mut().entity_mut(player).insert(Human);
                }
                player
            })
            .collect();
        (app, players)
    }

    fn tick(app: &mut App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    fn phase(app: &App) -> MatchPhase {
        app.world().resource::<MatchState>().phase()
    }

    fn until(app: &mut App, wanted: MatchPhase) {
        for _ in 0..10_000 {
            if phase(app) == wanted {
                return;
            }
            tick(app);
        }
        panic!("never reached {wanted:?}");
    }

    fn rider(app: &App, player: Entity) -> Entity {
        rider_of(app.world(), player).unwrap()
    }

    /// `player`'s rider dies at `at`, as the sim would have it: dead, its
    /// death in the log the next tick reads.
    fn crash(app: &mut App, player: Entity, at: DVec2) {
        let rider = rider(app, player);
        let world = app.world_mut();
        *world.get_mut::<Pose>(rider).unwrap() = Pose::new(at, Vec2::X);
        crate::rider::stop(world, &[rider]);
        world.resource_mut::<DeathLog>().0.push(DeathRecord {
            tick: None,
            victim: rider,
            cause: DeathCause::Wall,
        });
    }

    fn soldier(app: &App, player: Entity) -> Option<Entity> {
        soldier_of(app.world(), player)
    }

    fn riding(app: &App, player: Entity) -> bool {
        app.world().get::<Life>(rider(app, player)).unwrap().alive
    }

    fn east(size: ArenaSize) -> f64 {
        f64::from(size.width * 0.5)
    }

    #[test]
    fn a_human_whose_rider_dies_goes_on_foot_where_it_died() {
        let (mut app, players) = app(open_round(false, 10_000), true, &[true, false]);
        until(&mut app, MatchPhase::Playing);
        let at = DVec2::new(30.0, -40.0);
        crash(&mut app, players[0], at);
        crash(&mut app, players[1], DVec2::new(-30.0, 40.0));
        tick(&mut app);
        let s = soldier(&app, players[0]).expect("the human is on foot");
        let world = app.world();
        assert_eq!(world.get::<Footing>(s).unwrap().position, at);
        assert_eq!(
            *world.get::<SoldierState>(s).unwrap(),
            SoldierState::armed(1)
        );
        assert!(on_foot(world, players[0]));
        // Bots stay dead (soldier.md, Open questions).
        assert_eq!(soldier(&app, players[1]), None);
        assert!(!crate::player::is_alive(app.world(), players[1]));
    }

    #[test]
    fn nobody_goes_on_foot_in_a_room_without_it() {
        let (mut app, players) = app(open_round(false, 10_000), false, &[true]);
        until(&mut app, MatchPhase::Playing);
        crash(&mut app, players[0], DVec2::ZERO);
        tick(&mut app);
        assert_eq!(soldier(&app, players[0]), None);
    }

    #[test]
    fn a_soldier_counts_as_alive_until_it_falls_then_the_round_ends() {
        let (mut app, players) = app(open_round(true, 10_000), true, &[true, false]);
        until(&mut app, MatchPhase::Playing);
        crash(&mut app, players[0], DVec2::ZERO);
        for _ in 0..5 {
            tick(&mut app);
        }
        assert_eq!(
            phase(&app),
            MatchPhase::Playing,
            "on foot is alive (SOL-11)"
        );
        let s = soldier(&app, players[0]).unwrap();
        // The soldier falls: the player is dead, with no second soldier.
        let world = app.world_mut();
        world.get_mut::<SoldierState>(s).unwrap().alive = false;
        world.resource_mut::<DeathLog>().0.push(DeathRecord {
            tick: None,
            victim: s,
            cause: DeathCause::Wall,
        });
        tick(&mut app);
        assert_ne!(phase(&app), MatchPhase::Playing, "last standing");
        assert!(!on_foot(app.world(), players[0]));
        // No second soldier (SOL-10): the fallen one, or none once retired.
        assert!(soldier(&app, players[0]).is_none_or(|left| left == s));
    }

    #[test]
    fn a_soldier_reaching_a_wall_rides_again_from_it_in_a_new_life() {
        let (mut app, players) = app(open_round(false, 10_000), true, &[true]);
        until(&mut app, MatchPhase::Playing);
        let human = players[0];
        let life = app
            .world()
            .get::<Life>(rider(&app, human))
            .unwrap()
            .generation;
        let size = ArenaSize::default();
        crash(&mut app, human, DVec2::new(east(size) - 20.0, 10.0));
        tick(&mut app);
        let s = soldier(&app, human).unwrap();
        app.world_mut()
            .get_mut::<ActionState<PlayerInput>>(s)
            .unwrap()
            .0
            .walk = Walk { x: 127, y: 0 };
        for _ in 0..200 {
            tick(&mut app);
            if riding(&app, human) {
                break;
            }
        }
        assert!(riding(&app, human), "back on its cycle");
        assert_eq!(soldier(&app, human), None);
        let world = app.world();
        let pose = world.get::<Pose>(rider(&app, human)).unwrap();
        let margin = f64::from(shared::spawn::SPAWN_WALL_MARGIN);
        assert_eq!(pose.heading, Vec2::NEG_X, "facing into the arena (SOL-9)");
        assert_eq!(pose.position, DVec2::new(east(size) - margin, 10.0));
        let next = world.get::<Life>(rider(&app, human)).unwrap().generation;
        assert_eq!(next, life.and_then(LifeGeneration::next));
    }

    #[test]
    fn a_soldier_who_shoots_a_soldier_rides_again_from_the_nearest_wall() {
        let (mut app, players) = app(open_round(false, 10_000), true, &[true, true]);
        until(&mut app, MatchPhase::Playing);
        let (a, b) = (players[0], players[1]);
        // Nearer the south wall than any other.
        crash(&mut app, a, DVec2::new(0.0, -300.0));
        crash(&mut app, b, DVec2::new(0.0, -200.0));
        tick(&mut app);
        let (sa, sb) = (soldier(&app, a).unwrap(), soldier(&app, b).unwrap());
        app.world_mut()
            .resource_mut::<ShotOrders>()
            .0
            .push((sa, Aim::along(Vec2::Y)));
        tick(&mut app);
        assert!(!app.world().get::<SoldierState>(sb).unwrap().alive);
        assert!(riding(&app, a), "GUN-11");
        assert_eq!(soldier(&app, a), None);
        let pose = *app.world().get::<Pose>(rider(&app, a)).unwrap();
        assert_eq!(pose.heading, Vec2::Y);
        assert!(pose.position.y < -300.0, "{pose:?}");
        // The one shot is dead (SOL-10).
        assert!(!crate::player::is_alive(app.world(), b));
    }

    /// A mode that gives a kill that many points.
    #[derive(Debug)]
    struct KillPoints(i32);

    impl ModeController for KillPoints {
        fn on_tick(&mut self, api: &mut ModeApi) {
            let killers: Vec<_> = api
                .view()
                .deaths
                .iter()
                .filter_map(|death| death.killer.filter(|&killer| killer != death.victim))
                .collect();
            for killer in killers {
                api.add_score(killer, self.0);
            }
        }
    }

    #[test]
    fn a_soldier_who_shoots_a_soldier_earns_the_modes_kill_points() {
        let kill = 5;
        let (mut app, players) = app(open_round(false, 10_000), true, &[true, true]);
        let mut setup = ModeSetup {
            match_config: Some(MatchSetup {
                rounds: 2,
                intermission_secs: 0.1,
                end_screen_secs: 0.1,
                ..MatchSetup::default()
            }),
            ..ModeSetup::default()
        };
        setup.arena.physics.on_foot = true;
        add_mode_systems(&mut app);
        let setup = setup.validate(shared::TICK_HZ).unwrap();
        let controller = Box::new(KillPoints(kill));
        begin_mode(
            app.world_mut(),
            setup,
            controller,
            shared::TICK_HZ,
            true,
            None,
        );
        until(&mut app, MatchPhase::Playing);
        let (a, b) = (players[0], players[1]);
        crash(&mut app, a, DVec2::new(0.0, -300.0));
        crash(&mut app, b, DVec2::new(0.0, -200.0));
        tick(&mut app);
        let sa = soldier(&app, a).unwrap();
        app.world_mut()
            .resource_mut::<ShotOrders>()
            .0
            .push((sa, Aim::along(Vec2::Y)));
        tick(&mut app);
        assert!(riding(&app, a), "GUN-11: the shooter's soldier is gone");
        let points = |player| app.world().get::<Standing>(player).unwrap().score.points;
        assert_eq!(points(a), kill, "the mode credits the shooter's player");
        assert_eq!(points(b), 0);
    }

    #[test]
    fn a_soldier_owed_a_ride_waits_on_foot_for_a_safe_spot() {
        let (mut app, players) = app(open_round(false, 10_000), true, &[true, true, true]);
        until(&mut app, MatchPhase::Playing);
        let (a, b, c) = (players[0], players[1], players[2]);
        crash(&mut app, a, DVec2::new(0.0, -300.0));
        crash(&mut app, b, DVec2::new(0.0, -200.0));
        tick(&mut app);
        // `c` rides where `a` would ride again: the south wall's spot is unsafe.
        let size = ArenaSize::default();
        let margin = f64::from(shared::spawn::SPAWN_WALL_MARGIN);
        let spot = DVec2::new(-10.0, -f64::from(size.height * 0.5) + margin);
        let blocker = rider(&app, c);
        app.world_mut()
            .entity_mut(blocker)
            .insert((Pose::new(spot, Vec2::X), shared::Trail::new(spot)));
        let sa = soldier(&app, a).unwrap();
        app.world_mut()
            .resource_mut::<ShotOrders>()
            .0
            .push((sa, Aim::along(Vec2::Y)));
        tick(&mut app);
        assert!(!riding(&app, a), "no safe spot: still on foot");
        assert!(on_foot(app.world(), a));
        tick(&mut app);
        assert!(!riding(&app, a), "still owed, still blocked");
        // The way clears: the owed ride is taken from the nearest wall.
        crate::rider::stop(app.world_mut(), &[blocker]);
        tick(&mut app);
        assert!(riding(&app, a), "GUN-11 retried");
        assert_eq!(soldier(&app, a), None);
    }

    #[test]
    fn a_human_on_foot_cannot_respawn_its_rider() {
        let (mut app, players) = app(open_round(false, 10_000), true, &[true]);
        until(&mut app, MatchPhase::Playing);
        crash(&mut app, players[0], DVec2::ZERO);
        tick(&mut app);
        let rider = rider(&app, players[0]);
        let life = app.world().get::<Life>(rider).unwrap().generation.unwrap();
        let outcome = crate::respawn::place_human(app.world_mut(), players[0], life.0, 0);
        assert_eq!(outcome, RespawnOutcome::NotEligible);
        assert!(!riding(&app, players[0]));
    }

    #[test]
    fn every_soldier_is_retired_at_the_break() {
        let (mut app, players) = app(open_round(false, 60), true, &[true, true]);
        until(&mut app, MatchPhase::Playing);
        crash(&mut app, players[0], DVec2::ZERO);
        crash(&mut app, players[1], DVec2::new(0.0, 100.0));
        tick(&mut app);
        let fallen = soldier(&app, players[1]).unwrap();
        app.world_mut()
            .get_mut::<SoldierState>(fallen)
            .unwrap()
            .alive = false;
        assert!(soldier(&app, players[0]).is_some());
        until(&mut app, MatchPhase::Break);
        let left = app
            .world_mut()
            .query_filtered::<(), With<Soldier>>()
            .iter(app.world())
            .count();
        assert_eq!(left, 0, "alive or dead, none stays (SOL-12)");
    }
}
