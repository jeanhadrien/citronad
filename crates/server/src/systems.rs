//! Server systems: arena setup, connection lifecycle, respawns.

use bevy::prelude::*;
use core::net::SocketAddr;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::protocol::{RespawnChannel, RespawnOutcome, RespawnReply, RespawnRequest};

use crate::admission::{AwaitingHello, MAX_UNADMITTED_LINKS};
use crate::budget::{LinkBudget, Meter};
use crate::look::LinkLook;
use crate::session::SessionLease;
use game::draws::JoinOrder;

use game::player::{Human, InitialSpawn};

/// Address the game's UDP listener binds.
#[derive(Resource, Debug, Clone, Copy)]
pub struct UdpBind(pub SocketAddr);

#[derive(Resource, Default)]
pub struct PendingRespawns(Vec<(Entity, RespawnRequest)>);

/// Lightyear clears receivers in Last, including frames with no fixed tick.
/// Preserve requests until an authoritative fixed-tick transaction can run.
///
/// Each request is answered on a reliable channel, so a link sending more than
/// a client ever should is closed instead of being allowed to grow that buffer.
pub fn collect_respawn_requests(
    time: Res<Time<Real>>,
    mut clients: Query<
        (
            Entity,
            &mut MessageReceiver<RespawnRequest>,
            &mut LinkBudget,
            &mut SessionLease,
        ),
        With<Connected>,
    >,
    mut pending: ResMut<PendingRespawns>,
) {
    let now = time.elapsed_secs_f64();
    for (owner, mut receiver, mut budget, mut lease) in &mut clients {
        for request in receiver.receive() {
            if !budget.spend(Meter::RespawnRequests, 1, now) {
                warn!(?owner, "Respawn request flood; closing the link");
                lease.close();
                break;
            }
            pending.0.push((owner, request));
        }
    }
}

/// Spawn the arena entity with replication, then start the server listener
/// (and the WebTransport one, when configured).
pub fn spawn_server_arena_and_start(
    bind: Res<UdpBind>,
    web: Option<Res<crate::web::WebEndpoint>>,
    tuning: Option<Res<crate::tuning::Tuning>>,
    rate: Option<Res<shared::TickRate>>,
    mut commands: Commands,
) {
    // Arena: replicated to all clients; a director or the room's tuning may
    // change its values and walls, only while every rider is retired. Spawned
    // with what the room plays now (the config's values; the defaults without
    // a tuning source).
    let applied = tuning.map(|t| crate::tuning::lock(&t.0.state()).applied.clone());
    let hz = rate.map_or(shared::TICK_HZ, |rate| rate.hz());
    let (size, physics, net, interval) = applied.map_or_else(Default::default, |t| {
        (
            t.arena,
            t.physics,
            t.net,
            shared::TurnInterval::from_secs(t.turn_interval_secs, hz),
        )
    });
    let arena = game::spawn_arena(&mut commands, size, physics, net, interval);
    commands
        .entity(arena)
        .insert(Replicate::to_clients(NetworkTarget::All));

    let server = commands
        .spawn((RawServer, ServerUdpIo, LocalAddr(bind.0)))
        .id();
    commands.trigger(Start { entity: server });
    // Browser players join the same server entity over WebTransport.
    if let Some(web) = web {
        crate::web::open_listener(&mut commands, server, &web);
    }
}

/// When a new client's link-of entity becomes connected, set up its session
/// state. Nothing is replicated to it and no player is spawned yet: both happen
/// once the client's hello is accepted (`admission::handle_hello`), because a
/// raw UDP "connection" exists as soon as any packet arrives from an address.
/// Past [`MAX_UNADMITTED_LINKS`] links waiting for a hello, new ones are closed.
///
/// Observes `ClientOf` (inserted last in the connection bundle) so that
/// `Connected`, `RemoteId`, etc. are guaranteed present by the time we run.
pub fn on_client_connected(
    trigger: On<Add<ClientOf>>,
    awaiting: Query<(), With<AwaitingHello>>,
    rate: Option<Res<shared::TickRate>>,
    mut commands: Commands,
) {
    let mut lease = SessionLease::default();
    if awaiting.iter().count() >= MAX_UNADMITTED_LINKS {
        warn!(link = ?trigger.entity, "Too many links awaiting a hello; closing the new one");
        crate::admission::count_admission("unadmitted_cap");
        lease.close();
    }
    commands.entity(trigger.entity).insert((
        lease,
        LinkBudget::at(rate.map_or(shared::TICK_HZ, |rate| rate.hz())),
        crate::turns::TurnQueue::default(),
        LinkLook::default(),
        AwaitingHello::default(),
    ));
}

/// Spawn the player of an admitted client link and the rider it controls:
/// (player, rider). Spawn allocation is serialized in FixedUpdate against
/// live geometry (`InitialSpawn`); the rider exists even when the arena has no
/// safe space yet.
pub(crate) fn spawn_human(
    commands: &mut Commands,
    link: Entity,
    peer: PeerId,
    name: String,
    look: LinkLook,
    order: JoinOrder,
) -> (Entity, Entity) {
    // The link owns both: either one despawns when it disconnects.
    let owned = || ControlledBy {
        owner: link,
        lifetime: Lifetime::SessionBased,
    };
    let player = commands
        .spawn((
            shared::Player,
            Human,
            InitialSpawn,
            // Opaque: `PlayerId` is replicated to every client, so it must
            // never carry the peer's address. `JoinOrder` is unique per run.
            shared::PlayerId(format!("human-{}", order.0)),
            shared::Profile {
                name,
                color: shared::PlayerColor(look.color),
                shape: look.shape,
            },
            // A human has a link to measure: no round trip yet is 0 ms.
            shared::Standing {
                round_trip: Some(0),
                ..Default::default()
            },
            order,
            Replicate::to_clients(NetworkTarget::All),
            owned(),
        ))
        .id();
    let rider = commands
        .spawn((
            game::rider::rider(
                player,
                Some(shared::LifeGeneration::for_session(rand::random())),
            ),
            shared::SpeedMult(0.0),
            shared::Drive::DEAD,
            Replicate::to_clients(NetworkTarget::All),
            // The owning client predicts the rider.
            PredictionTarget::to_clients(NetworkTarget::Single(peer)),
            // All other clients interpolate it.
            InterpolationTarget::to_clients(NetworkTarget::AllExceptSingle(peer)),
            // Its `Drive` goes to the owner only; the owner's prediction
            // computes the tick outputs itself, so those go to the others.
            crate::replicate::DriveFor(Some(link)),
            crate::replicate::OutputsNotFor(link),
            // Routes this client's inputs to the rider's ActionState.
            owned(),
        ))
        .id();
    (player, rider)
}

/// Seconds between two updates of the players' [`shared::Standing::round_trip`]: often
/// enough for a scoreboard, rare enough not to replicate every frame.
const ROUND_TRIP_PERIOD: f64 = 1.0;

/// Copy each human's link round-trip time onto its player for the scoreboard.
pub fn publish_round_trips(
    time: Res<Time<Real>>,
    mut next: Local<f64>,
    links: Query<&Link>,
    mut riders: Query<(&ControlledBy, &mut shared::Standing), (With<Human>, With<shared::Player>)>,
) {
    let now = time.elapsed_secs_f64();
    if now < *next {
        return;
    }
    *next = now + ROUND_TRIP_PERIOD;
    for (controlled, mut standing) in &mut riders {
        let Ok(link) = links.get(controlled.owner) else {
            continue;
        };
        let ms = link.stats.rtt.as_millis().min(u128::from(u16::MAX)) as u16;
        if standing.round_trip != Some(ms) {
            standing.round_trip = Some(ms);
        }
    }
}

/// Drain queued per-link requests, deriving ownership from the link rather than
/// trusting a player identifier supplied by a client. Exclusive access makes
/// simultaneous allocations see each other's freshly reset trail and rider.
pub fn handle_respawns(world: &mut World) {
    // The match decides whether a human may be placed now; when not, the
    // round start places late joiners and the dead.
    let allowed = game::respawn::allowed(world);
    // A human player not yet placed that has no link (never the case on a
    // server) keeps waiting.
    let attempts = game::respawn::place_waiting(world, allowed, |world, entity, generation| {
        let owner = world.get::<ControlledBy>(entity)?.owner;
        Some(try_respawn(world, owner, RespawnRequest { generation }))
    });
    for (entity, outcome) in attempts {
        if outcome != RespawnOutcome::Accepted {
            let owner = world.get::<ControlledBy>(entity).map(|c| c.owner);
            warn!(
                ?owner,
                ?outcome,
                "Initial human spawn unavailable; manual retry required"
            );
        }
    }

    let requests = std::mem::take(&mut world.resource_mut::<PendingRespawns>().0);
    for (owner, request) in requests {
        // The match refuses every human alike, before the link is looked at.
        let outcome = if allowed {
            try_respawn(world, owner, request)
        } else {
            RespawnOutcome::WaitForNextRound
        };
        match outcome {
            RespawnOutcome::Accepted => info!(
                ?owner,
                generation = request.generation,
                "Human respawn accepted"
            ),
            RespawnOutcome::NoSafeSpace => {
                warn!(?owner, "Human respawn denied: no safe spawn candidate")
            }
            RespawnOutcome::NotEligible => {
                debug!(?owner, "Ignoring ineligible or stale respawn request")
            }
            RespawnOutcome::WaitForNextRound => {
                debug!(
                    ?owner,
                    "Respawn refused: the rider waits for the next round"
                )
            }
        }
        if let Some(mut sender) = world.get_mut::<MessageSender<RespawnReply>>(owner) {
            sender.send::<RespawnChannel>(RespawnReply {
                generation: request.generation,
                outcome,
            });
        }
    }
}

/// The link's player asks for its rider to live again; the caller has checked
/// the match allows it (`game::respawn::allowed`).
fn try_respawn(world: &mut World, owner: Entity, request: RespawnRequest) -> RespawnOutcome {
    if world.get::<Connected>(owner).is_none() {
        return RespawnOutcome::NotEligible;
    }
    let players: Vec<Entity> = world
        .query_filtered::<(Entity, &ControlledBy), (With<Human>, With<shared::Player>)>()
        .iter(world)
        .filter(|(_, controlled)| controlled.owner == owner)
        .map(|(entity, _)| entity)
        .collect();
    // An ambiguous/missing owner mapping must never create another rider.
    let [entity] = players.as_slice() else {
        return RespawnOutcome::NotEligible;
    };
    // The rules (dead, the current life, a safe spot) are `game`'s; without a
    // seed the spot follows the link's bits.
    game::respawn::place_human(world, *entity, request.generation, owner.to_bits())
}

/// When a client disconnects (Connected removed), find what it owns via
/// `ControlledBy.owner` (its player and rider) and despawn it. The player
/// takes its rider along, so either may already be gone.
pub fn on_client_disconnected(
    trigger: On<Remove<Connected>>,
    owned: Query<(Entity, &ControlledBy)>,
    mut commands: Commands,
) {
    for (entity, controlled_by) in &owned {
        if controlled_by.owner == trigger.entity {
            commands.entity(entity).try_despawn();
        }
    }
}

/// Despawns client links whose transport died underneath us (a browser tab
/// closed or throttled without a `Leave`). Lightyear only despawns links that
/// carry `Disconnecting`, and our lease timeout only sees `Connected` links, so
/// a link that went `Unlinked`/`Disconnected` on its own would otherwise stay
/// forever, still replicated to by replicon and buffering messages.
pub fn reap_dead_links(
    dead: Query<
        Entity,
        (
            With<LinkOf>,
            Or<(With<Unlinked>, With<Disconnected>)>,
            Without<lightyear::connection::client::Disconnecting>,
        ),
    >,
    mut commands: Commands,
) {
    for link in &dead {
        // Lightyear may despawn the same link in this `Last` pass.
        commands.entity(link).try_despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::*;

    #[test]
    fn dead_links_are_reaped_and_live_ones_are_not() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        // A relationship whose target is missing removes itself, so use a real one.
        let server = world.spawn_empty().id();
        let live = world
            .spawn((
                LinkOf { endpoint: server },
                RemoteId(PeerId::Local(1)),
                Connected,
            ))
            .id();
        let unlinked = world
            .spawn((LinkOf { endpoint: server }, Unlinked::default()))
            .id();
        let dropped = world
            .spawn((LinkOf { endpoint: server }, Disconnected::default()))
            .id();
        let closing = world
            .spawn((
                LinkOf { endpoint: server },
                Disconnected::default(),
                lightyear::connection::client::Disconnecting,
            ))
            .id();
        world.run_system_once(reap_dead_links).unwrap();
        assert!(world.get_entity(live).is_ok());
        assert!(
            world.get_entity(closing).is_ok(),
            "Lightyear's own path owns it"
        );
        assert!(world.get_entity(unlinked).is_err());
        assert!(world.get_entity(dropped).is_err());
    }

    /// A human of `owner` in life `generation`, as `spawn_human` makes one
    /// without the network: its rider.
    fn human(world: &mut World, owner: Entity, generation: u128) -> Entity {
        let owned = ControlledBy {
            owner,
            lifetime: Lifetime::SessionBased,
        };
        let (_, rider) = game::rider::spawn_player(
            world,
            (Player, Human, owned),
            Some(LifeGeneration(generation)),
        );
        world.entity_mut(rider).insert(owned);
        rider
    }

    /// The world, the link and its human's rider.
    fn setup() -> (World, Entity, Entity) {
        let mut world = World::new();
        world.init_resource::<PendingRespawns>();
        world.insert_resource(game::player::Respawns::ByMatch);
        world.insert_resource(game::round::MatchState::new(MatchRules::default()));
        world.spawn((Arena, WallSegments(arena_walls(ARENA_WIDTH, ARENA_HEIGHT))));
        let owner = world.spawn((RemoteId(PeerId::Local(1)), Connected)).id();
        let rider = human(&mut world, owner, 7);
        (world, owner, rider)
    }

    #[test]
    fn only_connected_owner_of_dead_human_can_respawn_current_life() {
        let (mut world, owner, rider) = setup();
        let stranger = world.spawn((RemoteId(PeerId::Local(2)), Connected)).id();
        let request = RespawnRequest { generation: 7 };
        assert_eq!(
            try_respawn(&mut world, stranger, request),
            RespawnOutcome::NotEligible
        );
        assert_eq!(
            try_respawn(&mut world, owner, RespawnRequest { generation: 6 }),
            RespawnOutcome::NotEligible
        );
        world.get_mut::<Life>(rider).unwrap().alive = true;
        assert_eq!(
            try_respawn(&mut world, owner, request),
            RespawnOutcome::NotEligible
        );
        world.get_mut::<Life>(rider).unwrap().alive = false;
        world.entity_mut(owner).remove::<Connected>();
        assert_eq!(
            try_respawn(&mut world, owner, request),
            RespawnOutcome::NotEligible
        );
        world.entity_mut(owner).insert(Connected);
        let seat = game::rider::player_of(&world, rider).unwrap();
        world.entity_mut(seat).remove::<Human>();
        assert_eq!(
            try_respawn(&mut world, owner, request),
            RespawnOutcome::NotEligible
        );
    }

    #[test]
    fn respawn_resets_same_entity_and_duplicate_is_ineligible_even_after_next_death() {
        let (mut world, owner, rider) = setup();
        world.entity_mut(rider).insert((
            Pose::new(bevy::math::DVec2::splat(999.0), Vec2::NEG_Y),
            SpeedMult(20.0),
            Drive {
                target_speed: 30.0,
                rubber: 0.0,
                ..Drive::default()
            },
            Grinding {
                left: Some(Contact::Wall),
                right: None,
            },
            IsColliding(true),
            ShouldHandleDeath(false),
            Trail(vec![bevy::math::DVec2::ZERO, bevy::math::DVec2::X]),
            ActionState(PlayerInput::from(Turn::LeftFor(7))),
        ));
        let seat = game::rider::player_of(&world, rider).unwrap();
        world.entity_mut(seat).insert(Profile {
            color: PlayerColor(0x123456),
            shape: RiderShape::Hexagon,
            ..Profile::default()
        });
        let request = RespawnRequest { generation: 7 };
        assert_eq!(
            try_respawn(&mut world, owner, request),
            RespawnOutcome::Accepted
        );
        let profile = world.get::<Profile>(seat).unwrap();
        assert_eq!(profile.color.0, 0x123456);
        assert_eq!(profile.shape, RiderShape::Hexagon);
        assert_eq!(
            world
                .query_filtered::<Entity, With<Player>>()
                .iter(&world)
                .count(),
            1
        );
        assert_eq!(world.get::<ControlledBy>(rider).unwrap().owner, owner);
        assert_eq!(world.get::<Life>(rider).unwrap().generation.unwrap().0, 8);
        assert!(world.get::<Life>(rider).unwrap().alive);
        assert!(world.get::<ShouldHandleDeath>(rider).unwrap().0);
        assert!(!world.get::<Grinding>(rider).unwrap().any());
        assert!(!world.get::<IsColliding>(rider).unwrap().0);
        assert_eq!(world.get::<Drive>(rider).unwrap().rubber, BASE_RUBBER);
        assert_eq!(world.get::<SpeedMult>(rider).unwrap().0, 1.0);
        assert_eq!(world.get::<Drive>(rider).unwrap().target_speed, 1.0);
        assert_eq!(
            world.get::<ActionState<PlayerInput>>(rider).unwrap().0,
            PlayerInput::default()
        );
        let pos = world.get::<Pose>(rider).unwrap().position;
        assert_eq!(world.get::<Trail>(rider).unwrap().0, Trail::new(pos).0);
        assert_eq!(
            try_respawn(&mut world, owner, request),
            RespawnOutcome::NotEligible
        );
        world.get_mut::<Life>(rider).unwrap().alive = false;
        assert_eq!(
            try_respawn(&mut world, owner, request),
            RespawnOutcome::NotEligible
        );
    }

    #[test]
    fn no_safe_space_leaves_dead_state_and_identity_unchanged() {
        let (mut world, owner, rider) = setup();
        let arena = world
            .query_filtered::<Entity, With<Arena>>()
            .single(&world)
            .unwrap();
        world.entity_mut(arena).insert(ArenaSize {
            width: 150.0,
            height: 150.0,
        });
        assert_eq!(
            try_respawn(&mut world, owner, RespawnRequest { generation: 7 }),
            RespawnOutcome::NoSafeSpace
        );
        assert!(!world.get::<Life>(rider).unwrap().alive);
        assert_eq!(world.get::<Life>(rider).unwrap().generation.unwrap().0, 7);
        assert_eq!(
            world
                .query_filtered::<Entity, With<Player>>()
                .iter(&world)
                .count(),
            1
        );
    }

    #[test]
    fn allocations_observe_freshly_spawned_riders() {
        let (mut world, owner, rider) = setup();
        let owner2 = world.spawn((RemoteId(PeerId::Local(2)), Connected)).id();
        let rider2 = human(&mut world, owner2, 0);
        assert_eq!(
            try_respawn(&mut world, owner, RespawnRequest { generation: 7 }),
            RespawnOutcome::Accepted
        );
        assert_eq!(
            try_respawn(&mut world, owner2, RespawnRequest { generation: 0 }),
            RespawnOutcome::Accepted
        );
        let pos1 = world.get::<Pose>(rider).unwrap().position;
        let pos2 = world.get::<Pose>(rider2).unwrap().position;
        assert!(pos1.distance(pos2) >= f64::from(shared::spawn::SPAWN_CLEARANCE));
    }

    #[test]
    fn queued_request_cannot_outlive_its_connected_session() {
        let (mut world, owner, rider) = setup();
        world
            .resource_mut::<PendingRespawns>()
            .0
            .push((owner, RespawnRequest { generation: 7 }));
        // A request retained across a render frame is still checked at the
        // fixed tick, not authorized when it was initially received.
        world.entity_mut(owner).remove::<Connected>();
        handle_respawns(&mut world);
        assert!(world.resource::<PendingRespawns>().0.is_empty());
        assert!(!world.get::<Life>(rider).unwrap().alive);
        assert_eq!(world.get::<Life>(rider).unwrap().generation.unwrap().0, 7);
    }

    #[test]
    fn previous_connection_life_cannot_match_reconnected_human() {
        let (mut world, owner, rider) = setup();
        let old_life = LifeGeneration::for_session(123).next().unwrap();
        let new_life = LifeGeneration::for_session(456).next().unwrap();
        world
            .entity_mut(rider)
            .insert(Life::unplaced(Some(new_life)));
        assert_eq!(
            try_respawn(
                &mut world,
                owner,
                RespawnRequest {
                    generation: old_life.0
                }
            ),
            RespawnOutcome::NotEligible
        );
        assert!(!world.get::<Life>(rider).unwrap().alive);
        assert_eq!(
            world.get::<Life>(rider).unwrap().generation.unwrap().0,
            new_life.0
        );
        assert_eq!(
            Turn::LeftFor(old_life.0).eligible_turn(Some(new_life)),
            Turn::None
        );
        assert_eq!(
            try_respawn(
                &mut world,
                owner,
                RespawnRequest {
                    generation: new_life.0
                }
            ),
            RespawnOutcome::Accepted
        );
        assert_eq!(
            world.get::<Life>(rider).unwrap().generation.unwrap().0,
            new_life.0 + 1
        );
    }

    #[test]
    fn exhausted_life_counter_is_rejected_without_changing_session_nonce() {
        let (mut world, owner, rider) = setup();
        let generation = LifeGeneration::for_session(123).0 | u64::MAX as u128;
        world
            .entity_mut(rider)
            .insert(Life::unplaced(Some(LifeGeneration(generation))));
        assert_eq!(
            try_respawn(&mut world, owner, RespawnRequest { generation }),
            RespawnOutcome::NotEligible
        );
        assert!(!world.get::<Life>(rider).unwrap().alive);
        assert_eq!(
            world.get::<Life>(rider).unwrap().generation.unwrap().0,
            generation
        );
    }

    #[test]
    fn ambiguous_owner_mapping_does_not_reset_or_create_any_rider() {
        let (mut world, owner, rider) = setup();
        let duplicate = human(&mut world, owner, 7);
        assert_eq!(
            try_respawn(&mut world, owner, RespawnRequest { generation: 7 }),
            RespawnOutcome::NotEligible
        );
        for entity in [rider, duplicate] {
            assert!(!world.get::<Life>(entity).unwrap().alive);
            assert_eq!(world.get::<Life>(entity).unwrap().generation.unwrap().0, 7);
        }
        assert_eq!(
            world
                .query_filtered::<Entity, With<Player>>()
                .iter(&world)
                .count(),
            2
        );
    }
}
