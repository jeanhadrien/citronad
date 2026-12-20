//! The kill feed of a local game: this tick's deaths as chat-log lines, the
//! same lines the server sends online.

use bevy::prelude::*;
use shared::{DeathLog, Profile};

use crate::chat::{ChatLog, ChatParams, KillNotice, push_kill};

/// Log this tick's deaths. In `GameSet::Observe`, where the `DeathLog` holds
/// them (`game` drains it in `Publish`).
pub fn kill_feed(
    deaths: Res<DeathLog>,
    owners: game::rider::PawnOwners,
    names: Query<&Profile>,
    time: Res<Time<Real>>,
    params: Res<ChatParams>,
    mut log: ResMut<ChatLog>,
    mut notices: MessageWriter<KillNotice>,
) {
    for line in game::rider::kill_lines(&deaths.0, &owners, &names) {
        push_kill(&mut log, &line, time.elapsed_secs_f64(), params.log_cap);
        notices.write(KillNotice(line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::systems::rider::DeathCause;
    use shared::{DeathRecord, PawnOf};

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
            let player = app
                .world_mut()
                .spawn(Profile {
                    name: name.into(),
                    color: shared::PlayerColor(1),
                    ..Profile::default()
                })
                .id();
            app.world_mut().spawn(PawnOf(player)).id()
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
