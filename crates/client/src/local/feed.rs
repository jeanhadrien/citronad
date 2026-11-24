//! The kill feed of a local game: this tick's deaths as chat-log lines, the
//! same lines the server sends online.

use bevy::prelude::*;
use shared::protocol::KillLine;
use shared::{DeathLog, DisplayName, PlayerColor};

use crate::chat::{ChatLog, ChatParams, push_kill};

/// Log this tick's deaths. In `GameSet::Observe`, where the `DeathLog` holds
/// them (`game` drains it in `Publish`).
pub fn kill_feed(
    deaths: Res<DeathLog>,
    names: Query<(&DisplayName, &PlayerColor)>,
    time: Res<Time<Real>>,
    params: Res<ChatParams>,
    mut log: ResMut<ChatLog>,
) {
    let name = |entity: Entity| names.get(entity).ok().map(|(n, c)| (n.0.clone(), c.0));
    for record in &deaths.0 {
        if let Some(line) = KillLine::of(record, name) {
            push_kill(&mut log, &line, time.elapsed_secs_f64(), params.log_cap);
        }
    }
}
