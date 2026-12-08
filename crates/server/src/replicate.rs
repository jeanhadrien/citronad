//! What the network needs on top of the game's entities. The `game` crate
//! spawns riders with no transport components; observers here add them, so a
//! rider seated by anyone (a bot, a scripted rider) reaches the clients.
//!
//! A rider is handled here only when `game` marked it [`Seated`] (the positive
//! marker of every non-human rider). Humans are not: `systems::spawn_human`
//! gives each its own prediction and interpolation targets (the owner
//! predicts, the others interpolate), whatever order its components arrive
//! in. The arena is replicated where `systems` spawns it.

use bevy::prelude::*;
use bevy_replicon::prelude::{AppVisibilityExt, SingleComponent, VisibilityFilter};
use game::rider::Seated;
use lightyear::prelude::*;
use shared::{Braking, Drive, Grinding, MatchStatus, SpeedMult, Zone};

/// Stands in for the filters' client component: no link ever has it, so
/// replicon asks the filters with `None` and they decide on the link alone.
#[derive(Component)]
#[component(immutable)]
pub struct NoLinkComponent;

/// Which links get a rider's [`Drive`]: only its owner, none for a bot
/// (`None`). `Drive` is the owner's predicted state; nobody else reads it.
/// Its `Entity` is the owner's link, the one `ControlledBy` names. Lightyear
/// hides `Predicted`/`Interpolated`/`Controlled` per link by its own bits;
/// replicon combines the bits, so the two do not clash.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct DriveFor(pub Option<Entity>);

impl VisibilityFilter for DriveFor {
    type ClientComponent = NoLinkComponent;
    type Scope = SingleComponent<Drive>;

    fn is_visible(&self, client: Entity, _: Option<&NoLinkComponent>) -> bool {
        self.0 == Some(client)
    }
}

/// Which link does not get a human rider's tick outputs ([`Grinding`],
/// [`Braking`], [`SpeedMult`]). Its owner recomputes them in its prediction;
/// the server's value would overwrite that with a past one. A bot has no
/// such link, so it carries no filter and everyone gets them.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct OutputsNotFor(pub Entity);

impl VisibilityFilter for OutputsNotFor {
    type ClientComponent = NoLinkComponent;
    type Scope = (Grinding, Braking, SpeedMult);

    fn is_visible(&self, client: Entity, _: Option<&NoLinkComponent>) -> bool {
        self.0 != client
    }
}

/// Register the rider filters. Call after the protocol is registered.
pub fn add_visibility_filters(app: &mut App) {
    app.add_visibility_filter::<DriveFor>()
        .add_visibility_filter::<OutputsNotFor>();
}

/// The match's status entity goes to every client, with whatever the match
/// puts on it (teams, announcements, fog).
pub fn replicate_status(add: On<Add, MatchStatus>, mut commands: Commands) {
    commands
        .entity(add.entity)
        .insert(Replicate::to_clients(NetworkTarget::All));
}

/// Every zone goes to every client: its shape, owner, meter and style.
pub fn replicate_zones(add: On<Add, Zone>, mut commands: Commands) {
    commands
        .entity(add.entity)
        .insert(Replicate::to_clients(NetworkTarget::All));
}

/// A newly seated rider (a bot, a scripted rider) is replicated to every
/// client and interpolated by all of them. Keyed on [`Seated`], not on the
/// absence of `Human`, so it does not depend on when a human's components
/// arrive.
pub fn replicate_riders(add: On<Add, Seated>, mut commands: Commands) {
    commands.entity(add.entity).insert((
        Replicate::to_clients(NetworkTarget::All),
        InterpolationTarget::to_clients(NetworkTarget::All),
        // Nobody predicts a bot: no client needs its `Drive`.
        DriveFor(None),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::LinkLook;
    use game::draws::JoinOrder;
    use game::rider::Human;

    fn app() -> App {
        let mut app = App::new();
        app.add_observer(replicate_riders);
        app
    }

    fn spawn_human(app: &mut App, peer: PeerId) -> Entity {
        let link = app.world_mut().spawn_empty().id();
        let entity = {
            let mut commands = app.world_mut().commands();
            crate::systems::spawn_human(
                &mut commands,
                link,
                peer,
                "human".into(),
                LinkLook::default(),
                JoinOrder(0),
            )
        };
        app.world_mut().flush();
        entity
    }

    #[test]
    fn a_human_keeps_the_targets_spawn_human_gave_it() {
        let mut app = app();
        let peer = PeerId::Netcode(7);
        let human = spawn_human(&mut app, peer);
        let world = app.world();
        // (The prediction and interpolation targets have no `PartialEq`; their
        // `Debug` shows the mode.)
        assert_eq!(
            format!("{:?}", world.get::<PredictionTarget>(human)),
            format!(
                "{:?}",
                Some(&PredictionTarget::to_clients(NetworkTarget::Single(peer)))
            ),
            "the owner predicts"
        );
        assert_eq!(
            format!("{:?}", world.get::<InterpolationTarget>(human)),
            format!(
                "{:?}",
                Some(&InterpolationTarget::to_clients(
                    NetworkTarget::AllExceptSingle(peer)
                ))
            ),
            "the others interpolate"
        );
    }

    #[test]
    fn a_humans_replicated_id_carries_no_network_address() {
        let mut app = app();
        let addr: core::net::SocketAddr = "203.0.113.9:40123".parse().unwrap();
        let human = spawn_human(&mut app, PeerId::Raw(addr));
        let id = &app.world().get::<shared::PlayerId>(human).unwrap().0;
        assert!(!id.contains("203.0.113.9") && !id.contains("40123"), "{id}");
    }

    #[test]
    fn a_zone_replicates_to_everyone() {
        let mut app = App::new();
        app.add_observer(replicate_zones);
        let zone = app
            .world_mut()
            .spawn(Zone {
                shape: shared::ZoneShape::Circle {
                    center: Vec2::ZERO,
                    radius: 1.0,
                },
                owner: shared::ZoneOwner::Neutral,
            })
            .id();
        assert_eq!(
            app.world().get::<Replicate>(zone),
            Some(&Replicate::to_clients(NetworkTarget::All))
        );
    }

    #[test]
    fn a_seated_rider_replicates_to_everyone() {
        let mut app = app();
        let bot = app
            .world_mut()
            .spawn(game::bot::seat("bot-1".into(), "Bot".into(), 0))
            .id();
        let world = app.world();
        assert_eq!(
            world.get::<Replicate>(bot),
            Some(&Replicate::to_clients(NetworkTarget::All))
        );
        assert_eq!(
            format!("{:?}", world.get::<InterpolationTarget>(bot)),
            format!(
                "{:?}",
                Some(&InterpolationTarget::to_clients(NetworkTarget::All))
            )
        );
        assert!(world.get::<PredictionTarget>(bot).is_none());
    }

    #[test]
    fn a_human_whose_marker_arrives_in_a_later_insert_is_not_replicated_as_a_bot() {
        let mut app = app();
        let rider = app.world_mut().spawn(shared::Player).id();
        app.world_mut().entity_mut(rider).insert(Human);
        let world = app.world();
        assert!(world.get::<Replicate>(rider).is_none());
        assert!(world.get::<InterpolationTarget>(rider).is_none());
    }
}
