//! Player chat: receive lines from admitted clients, label them with the
//! server-known name of the sender and broadcast them to everyone admitted.
//! Also the kill feed: each death goes out the same way.

use bevy::prelude::*;
use lightyear::prelude::*;
use shared::protocol::{
    ChatChannel, ChatLine, ChatSend, KillLine, ModeCueChannel, ModeCueNotice, sanitize_chat,
};
use shared::{DeathLog, ModeCue, Profile};

use crate::admission::AwaitingHello;
use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;
use game::player::Human;

/// Tell every admitted link about this tick's deaths (the kill feed). Reads
/// the death log (`game` drains it at the end of the tick); names are the
/// display names of the pawns' players.
pub fn broadcast_kills(
    deaths: Res<DeathLog>,
    owners: game::rider::PawnOwners,
    names: Query<&Profile>,
    mut outgoing: Query<&mut MessageSender<KillLine>, (With<Connected>, Without<AwaitingHello>)>,
) {
    for line in game::rider::kill_lines(&deaths.0, &owners, &names) {
        for mut sender in &mut outgoing {
            sender.send::<ChatChannel>(line.clone());
        }
    }
}

/// Tell every admitted link about the sounds the mode asked for.
pub fn broadcast_cues(
    mut cues: MessageReader<ModeCue>,
    mut outgoing: Query<
        &mut MessageSender<ModeCueNotice>,
        (With<Connected>, Without<AwaitingHello>),
    >,
) {
    for &cue in cues.read() {
        for mut sender in &mut outgoing {
            sender.send::<ModeCueChannel>(ModeCueNotice(cue));
        }
    }
}

/// Collect this frame's chat lines from all admitted links and broadcast them.
///
/// The sender is never client-supplied: the name comes from the link's player.
/// Messages over the soft rate limit, empty after sanitizing, or from a link
/// without a player yet are dropped silently; a flood far above any human rate
/// closes the link like the other message kinds.
pub fn collect_chat(
    time: Res<Time<Real>>,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<ChatSend>,
            &mut LinkBudget,
            &mut SessionLease,
        ),
        (With<Connected>, Without<AwaitingHello>),
    >,
    players: Query<(&ControlledBy, &Profile), With<Human>>,
    mut outgoing: Query<&mut MessageSender<ChatLine>, (With<Connected>, Without<AwaitingHello>)>,
) {
    let now = time.elapsed_secs_f64();
    let mut lines: Vec<ChatLine> = Vec::new();
    for (link, mut receiver, mut budget, mut lease) in &mut links {
        for message in receiver.receive() {
            if lease.is_closing() {
                break;
            }
            if !budget.spend(Meter::ChatMessages, 1, now) {
                warn!(?link, "Chat flood; closing the link");
                lease.close();
                break;
            }
            if !budget.allow_chat(now) {
                debug!(?link, "Chat over the rate limit; dropped");
                continue;
            }
            let Some(text) = sanitize_chat(&message.text) else {
                continue;
            };
            let Some((_, profile)) = players.iter().find(|(owner, ..)| owner.owner == link) else {
                continue;
            };
            lines.push(ChatLine {
                name: profile.name.clone(),
                text,
                color: profile.color.0,
            });
        }
    }
    if lines.is_empty() {
        return;
    }
    for mut sender in &mut outgoing {
        for line in &lines {
            sender.send::<ChatChannel>(line.clone());
        }
    }
}
