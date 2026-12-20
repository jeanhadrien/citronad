//! Player-chosen rider look (color + shape).
//!
//! The newest `SetLook` of a link is kept on the link itself, so a look sent
//! before the player exists (right after the hello) is not lost, and applied
//! to the player the link owns. Ownership comes from the link, never the
//! message.

use bevy::prelude::*;
use lightyear::prelude::*;
use shared::protocol::SetLook;
use shared::{Player, PlayerColor, Profile, RiderShape};

use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;
use game::player::Human;

/// The look a link asked for, used for its player at admission and kept in sync
/// afterwards. Lives on the link entity.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinkLook {
    pub(crate) color: u32,
    pub(crate) shape: RiderShape,
}

impl Default for LinkLook {
    fn default() -> Self {
        Self {
            color: PlayerColor::DEFAULT.0,
            shape: RiderShape::default(),
        }
    }
}

type OwnedPlayers<'w, 's> =
    Query<'w, 's, (&'static ControlledBy, &'static mut Profile), (With<Human>, With<Player>)>;

/// Drain this frame's `SetLook` messages. Runs before `admission::handle_hello`
/// so a look that arrives together with the hello is already on the link when
/// the player is spawned. Links still awaiting their hello are included for
/// the same reason; they have no player, so the look is only stashed.
///
/// A link sending far more changes than a client ever does (it coalesces to a
/// few per second) is closed, like the other message floods.
pub(crate) fn collect_looks(
    time: Res<Time<Real>>,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<SetLook>,
            &mut LinkBudget,
            &mut SessionLease,
            &mut LinkLook,
        ),
        With<Connected>,
    >,
    mut players: OwnedPlayers,
) {
    let now = time.elapsed_secs_f64();
    for (link, mut receiver, mut budget, mut lease, mut stash) in &mut links {
        if lease.is_closing() {
            continue;
        }
        let mut newest = None;
        for look in receiver.receive() {
            if !budget.spend(Meter::LookChanges, 1, now) {
                warn!(?link, "Look change flood; closing the link");
                lease.close();
                newest = None;
                break;
            }
            newest = Some(look);
        }
        if let Some(look) = newest {
            apply_look(link, look, &mut stash, &mut players);
        }
    }
}

/// Keep `look` on the link and copy it to the link's human player, if any.
fn apply_look(link: Entity, look: SetLook, stash: &mut LinkLook, players: &mut OwnedPlayers) {
    let look = LinkLook {
        color: PlayerColor::masked(look.color).0,
        shape: look.shape,
    };
    *stash = look;
    for (owner, mut profile) in players {
        if owner.owner == link {
            let color = PlayerColor(look.color);
            // One write, so one change flag, and none when nothing changed.
            if profile.color != color || profile.shape != look.shape {
                profile.color = color;
                profile.shape = look.shape;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn player_for(world: &mut World, owner: Entity) -> Entity {
        world
            .spawn((
                shared::Player,
                Human,
                ControlledBy {
                    owner,
                    lifetime: Lifetime::SessionBased,
                },
            ))
            .id()
    }

    fn send(world: &mut World, link: Entity, look: SetLook) {
        world
            .run_system_once(
                move |mut links: Query<&mut LinkLook>, mut players: OwnedPlayers| {
                    let mut stash = links.get_mut(link).unwrap();
                    apply_look(link, look, &mut stash, &mut players);
                },
            )
            .unwrap();
    }

    #[test]
    fn a_look_without_a_player_is_stashed_and_masked() {
        let mut world = World::new();
        let link = world.spawn(LinkLook::default()).id();
        send(
            &mut world,
            link,
            SetLook {
                color: 0xFF12_3456,
                shape: RiderShape::Hexagon,
            },
        );
        let stash = world.get::<LinkLook>(link).unwrap();
        assert_eq!(stash.color, 0x12_3456);
        assert_eq!(stash.shape, RiderShape::Hexagon);
    }

    #[test]
    fn a_look_only_reaches_the_players_of_its_own_link() {
        let mut world = World::new();
        let mine = world.spawn(LinkLook::default()).id();
        let other = world.spawn(LinkLook::default()).id();
        let my_player = player_for(&mut world, mine);
        let other_player = player_for(&mut world, other);
        send(
            &mut world,
            mine,
            SetLook {
                color: 0x0A0B0C,
                shape: RiderShape::Chevron,
            },
        );
        let mine = world.get::<Profile>(my_player).unwrap();
        assert_eq!(mine.color.0, 0x0A0B0C);
        assert_eq!(mine.shape, RiderShape::Chevron);
        let theirs = world.get::<Profile>(other_player).unwrap();
        assert_eq!(theirs.color, PlayerColor::default());
        assert_eq!(theirs.shape, RiderShape::Circle);
    }
}
