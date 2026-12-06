//! The kill feed of a local game: this tick's deaths as chat-log lines, the
//! same lines the server sends online.

use bevy::prelude::*;
use shared::protocol::KillLine;
use shared::{DeathLog, Profile};

use crate::chat::{ChatLog, ChatParams, KillNotice, push_kill};

/// Log this tick's deaths. In `GameSet::Observe`, where the `DeathLog` holds
/// them (`game` drains it in `Publish`).
pub fn kill_feed(
    deaths: Res<DeathLog>,
    names: Query<&Profile>,
    time: Res<Time<Real>>,
    params: Res<ChatParams>,
    mut log: ResMut<ChatLog>,
    mut notices: MessageWriter<KillNotice>,
) {
    let name = |entity: Entity| names.get(entity).ok().map(|p| (p.name.clone(), p.color.0));
    for record in &deaths.0 {
        if let Some(line) = KillLine::of(record, name) {
            push_kill(&mut log, &line, time.elapsed_secs_f64(), params.log_cap);
            notices.write(KillNotice(line));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::DeathRecord;
    use shared::systems::player::DeathCause;

    #[test]
    fn one_notice_per_death_line() {
        let mut app = App::new();
        app.init_resource::<Time<Real>>()
            .init_resource::<ChatParams>()
            .init_resource::<ChatLog>()
            .init_resource::<DeathLog>()
            .add_message::<KillNotice>()
            .add_systems(Update, kill_feed);
        let mut rider = |name: &str| {
            app.world_mut()
                .spawn(Profile {
                    name: name.into(),
                    color: shared::PlayerColor(1),
                    ..Profile::default()
                })
                .id()
        };
        let (a, b) = (rider("a"), rider("b"));
        let death = |victim, cause| DeathRecord {
            tick: None,
            victim,
            cause,
        };
        app.world_mut().resource_mut::<DeathLog>().0 =
            vec![death(a, DeathCause::Trail(b)), death(b, DeathCause::Wall)];
        app.update();
        let notices = app
            .world_mut()
            .resource_mut::<Messages<KillNotice>>()
            .drain()
            .count();
        assert_eq!(notices, 2);
    }
}
