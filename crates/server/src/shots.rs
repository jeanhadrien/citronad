//! Soldiers' shots (`docs/specs/gameplay/soldier.md`, GUN rules): a link's
//! `FireShot` becomes a shot order of its soldier, the sim fires it
//! (`shared::simulate_soldiers`), and every admitted link is told where it
//! went (`ShotFired`, for tracers). What a shot does is the sim's and the
//! game's; this module only resolves who fired and tells everyone.

use bevy::prelude::*;
use lightyear::prelude::*;
use shared::protocol::{FireShot, ShotChannel, ShotFired};
use shared::{Aim, MatchPhase, Profile, ShotLog, ShotOrders, Soldier, SoldierOf};

use crate::admission::AwaitingHello;
use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;

/// Shots received since the last fixed tick, as (link, aim). Lightyear clears
/// its receivers in `Last`, so they wait here for the tick.
#[derive(Resource, Default)]
pub struct PendingShots(Vec<(Entity, Aim)>);

/// Collect this frame's `FireShot`s of the admitted links. A flood far above
/// any player's clicking closes the link.
pub fn collect_shots(
    time: Res<Time<Real>>,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<FireShot>,
            &mut LinkBudget,
            &mut SessionLease,
        ),
        (With<Connected>, Without<AwaitingHello>),
    >,
    mut pending: ResMut<PendingShots>,
) {
    let now = time.elapsed_secs_f64();
    for (link, mut receiver, mut budget, mut lease) in &mut links {
        for shot in receiver.receive() {
            if lease.is_closing() {
                break;
            }
            if !budget.spend(Meter::FireShots, 1, now) {
                warn!(?link, "Shot flood; closing the link");
                lease.close();
                break;
            }
            pending.0.push((link, shot.aim));
        }
    }
}

/// Hand the tick's shots to the sim, each as an order of the soldier its link
/// owns (none: dropped). Shots sent during a countdown or a pause are dropped: no sim
/// tick runs them, and no soldier lives through one.
pub fn order_shots(
    mut pending: ResMut<PendingShots>,
    state: Option<Res<::game::MatchState>>,
    statuses: Query<&shared::WorldStatus>,
    soldiers: Query<(Entity, &ControlledBy), With<Soldier>>,
    mut orders: ResMut<ShotOrders>,
) {
    let shots = std::mem::take(&mut pending.0);
    let paused = statuses.iter().any(|status| status.paused);
    if paused || state.is_some_and(|state| state.phase() == MatchPhase::Countdown) {
        return;
    }
    for (link, aim) in shots {
        if let Some((soldier, _)) = soldiers.iter().find(|(_, owner)| owner.owner == link) {
            orders.0.push((soldier, aim));
        }
    }
}

/// Tell every admitted link about this tick's shots, in the shooter's
/// color. Reads the shot log; `game` drains it at the end of the tick.
pub fn broadcast_shots(
    shots: Res<ShotLog>,
    soldiers: Query<&SoldierOf>,
    profiles: Query<&Profile>,
    mut outgoing: Query<&mut MessageSender<ShotFired>, (With<Connected>, Without<AwaitingHello>)>,
) {
    for message in ::game::soldier::shots_fired(&shots.0, &soldiers, &profiles) {
        for mut sender in &mut outgoing {
            sender.send::<ShotChannel>(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use shared::{
        Arena, ArenaSize, DeathLog, EndRules, LifeGeneration, MatchRules, Player, Respawn,
        SimParams, Standing, WallSegments, arena_walls,
    };

    /// A soldier whose link is `link`, as `replicate_soldiers` leaves it.
    fn soldier_of(world: &mut World, link: Entity) -> Entity {
        world
            .spawn((
                Soldier,
                ControlledBy {
                    owner: link,
                    lifetime: Lifetime::SessionBased,
                },
            ))
            .id()
    }

    fn order(world: &mut World, shots: Vec<(Entity, Aim)>) -> Vec<(Entity, Aim)> {
        world.resource_mut::<PendingShots>().0 = shots;
        world.run_system_once(order_shots).unwrap();
        assert!(world.resource::<PendingShots>().0.is_empty(), "taken");
        std::mem::take(&mut world.resource_mut::<ShotOrders>().0)
    }

    #[test]
    fn a_shot_fires_the_soldier_its_link_owns_and_no_other() {
        let mut world = World::new();
        world.init_resource::<PendingShots>();
        world.init_resource::<ShotOrders>();
        let (ann, bob, cy) = (
            world.spawn_empty().id(),
            world.spawn_empty().id(),
            world.spawn_empty().id(),
        );
        let ann_soldier = soldier_of(&mut world, ann);
        let bob_soldier = soldier_of(&mut world, bob);
        let (up, left) = (Aim::along(Vec2::Y), Aim::along(Vec2::NEG_X));
        // Each link fires its own soldier; a link on its cycle (Cy) fires none.
        let orders = order(&mut world, vec![(bob, up), (cy, left), (ann, left)]);
        assert_eq!(orders, [(bob_soldier, up), (ann_soldier, left)]);
    }

    #[test]
    fn shots_sent_during_a_countdown_are_dropped() {
        let rules = MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: Some(10_000),
                last_standing: false,
                no_human_left: None,
            },
            rounds: 1,
            intermission: 100,
            wind_down: 0,
            final_intermission: 5,
            needs_human: true,
        };
        let mut app = App::new();
        app.init_resource::<DeathLog>();
        app.insert_resource(::game::Draws::Seeded(1));
        ::game::round::add_match(&mut app, ::game::MatchState::new(rules));
        let size = ArenaSize::default();
        app.world_mut().spawn((
            Arena,
            size,
            WallSegments(arena_walls(size.width, size.height)),
            SimParams::DEFAULT,
        ));
        ::game::rider::spawn_player(
            app.world_mut(),
            (
                Player,
                ::game::Human,
                ::game::JoinOrder(0),
                Standing::default(),
                Profile::named("Ann".to_owned()),
            ),
            Some(LifeGeneration(1)),
        );
        let phase = |app: &App| app.world().resource::<::game::MatchState>().phase();
        for _ in 0..10 {
            if phase(&app) == MatchPhase::Countdown {
                break;
            }
            app.world_mut().run_schedule(FixedUpdate);
        }
        assert_eq!(phase(&app), MatchPhase::Countdown);

        let world = app.world_mut();
        world.init_resource::<PendingShots>();
        world.init_resource::<ShotOrders>();
        let link = world.spawn_empty().id();
        soldier_of(world, link);
        assert!(order(world, vec![(link, Aim::default())]).is_empty());
    }
}
