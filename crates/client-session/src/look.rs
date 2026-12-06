//! Delivery of the player's chosen rider look (`client_core::look::Look`) to
//! the server.

use bevy::prelude::*;
pub use client_core::look::{Look, random_look};
use lightyear::prelude::{Client, MessageSender};
use shared::protocol::{SessionChannel, SetLook};

use client_core::play::SessionSnapshot;

/// Shortest pause between two `SetLook` sends while the look keeps changing
/// (dragging the color picker); the server budget allows far more.
pub(crate) const LOOK_SEND_MIN_SECS: f64 = 0.2;

/// Look replication pacing, as a resource so the workbench can edit it.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct LookParams {
    #[reflect(@0.0..=2.0)]
    pub look_send_min_secs: f64,
}

impl Default for LookParams {
    fn default() -> Self {
        Self {
            look_send_min_secs: LOOK_SEND_MIN_SECS,
        }
    }
}

/// What the server was last told, and when.
#[derive(Resource, Default, Debug)]
pub(crate) struct LookSync {
    link: Option<Entity>,
    sent: Option<Look>,
    sent_at: f64,
}

impl LookSync {
    /// Whether `look` must go out now. A link not seen yet gets it at once; on
    /// the same link only a changed value goes out, at most once per
    /// [`LOOK_SEND_MIN_SECS`]. Comparing values (not change flags) means the
    /// final value of a drag is always sent once the pause has elapsed.
    fn due(&self, link: Option<Entity>, look: Look, now: f64, min_secs: f64) -> bool {
        let Some(link) = link else {
            return false;
        };
        if self.link != Some(link) {
            return true;
        }
        self.sent != Some(look) && now - self.sent_at >= min_secs
    }

    fn record(&mut self, link: Entity, look: Look, now: f64) {
        *self = Self {
            link: Some(link),
            sent: Some(look),
            sent_at: now,
        };
    }
}

/// Sends the look to the server. Must run right after the hello was queued, so
/// `SetLook` follows it on the same ordered channel. The only `SetLook` sender.
pub(crate) fn send_look(
    session: Res<SessionSnapshot>,
    look: Res<Look>,
    time: Res<Time<Real>>,
    params: Res<LookParams>,
    mut sync: ResMut<LookSync>,
    mut senders: Query<&mut MessageSender<SetLook>, With<Client>>,
) {
    let link = session.hello_link();
    let now = time.elapsed_secs_f64();
    if !sync.due(link, *look, now, params.look_send_min_secs) {
        return;
    }
    let Some(link) = link else {
        return;
    };
    let Ok(mut sender) = senders.get_mut(link) else {
        return;
    };
    sender.send::<SessionChannel>(SetLook {
        color: look.color,
        shape: look.shape,
    });
    sync.record(link, *look, now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::RiderShape;

    fn entity(n: u32) -> Entity {
        Entity::from_raw_u32(n).unwrap()
    }

    fn look(color: u32) -> Look {
        Look {
            color,
            shape: RiderShape::Circle,
        }
    }

    #[test]
    fn nothing_is_sent_without_a_link() {
        assert!(!LookSync::default().due(None, look(1), 100.0, LOOK_SEND_MIN_SECS));
    }

    #[test]
    fn a_new_link_gets_the_look_at_once() {
        let mut sync = LookSync::default();
        assert!(sync.due(Some(entity(1)), look(1), 0.0, LOOK_SEND_MIN_SECS));
        sync.record(entity(1), look(1), 0.0);
        assert!(
            !sync.due(Some(entity(1)), look(1), 50.0, LOOK_SEND_MIN_SECS),
            "unchanged"
        );
        assert!(
            sync.due(Some(entity(2)), look(1), 0.01, LOOK_SEND_MIN_SECS),
            "reconnect"
        );
    }

    #[test]
    fn changes_are_throttled_but_the_final_value_still_goes_out() {
        let mut sync = LookSync::default();
        sync.record(entity(1), look(1), 10.0);
        assert!(!sync.due(Some(entity(1)), look(2), 10.15, LOOK_SEND_MIN_SECS));
        assert!(sync.due(Some(entity(1)), look(2), 10.25, LOOK_SEND_MIN_SECS));
        sync.record(entity(1), look(2), 10.25);
        // Drag stops on a value; it is sent once the pause is over, not lost.
        assert!(!sync.due(Some(entity(1)), look(3), 10.3, LOOK_SEND_MIN_SECS));
        assert!(sync.due(Some(entity(1)), look(3), 10.5, LOOK_SEND_MIN_SECS));
        sync.record(entity(1), look(3), 10.5);
        assert!(!sync.due(Some(entity(1)), look(3), 99.0, LOOK_SEND_MIN_SECS));
    }

    #[test]
    fn a_shape_change_counts_as_a_change() {
        let mut sync = LookSync::default();
        sync.record(entity(1), look(1), 0.0);
        let square = Look {
            shape: RiderShape::Square,
            ..look(1)
        };
        assert!(sync.due(Some(entity(1)), square, 1.0, LOOK_SEND_MIN_SECS));
    }
}
