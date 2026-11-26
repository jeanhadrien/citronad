//! The listener: on the drawn head of the rider the camera follows, turned
//! with the camera, so the left of the screen is the left ear.

use bevy::prelude::*;
use bevy_seedling::prelude::SpatialListener2D;
use shared::Player;

use super::AudioSet;
use crate::play::LocalRider;
use crate::render::camera::CameraAngle;
use crate::render::smooth::Rendered;
use crate::render::spectate::Spectator;
use crate::tui::UiCamera;

pub(super) fn add_voices(app: &mut App) {
    app.add_systems(Startup, spawn_listener)
        .add_systems(Update, follow_listener.in_set(AudioSet::Play));
}

fn spawn_listener(mut commands: Commands) {
    commands.spawn(SpatialListener2D);
}

/// The spectated rider, else the own one, else the camera's center. Not the
/// camera itself: it leads and lags, which would pull the own sounds off center.
fn follow_listener(
    spectator: Res<Spectator>,
    angle: Res<CameraAngle>,
    riders: Query<(&Rendered, Has<LocalRider>), With<Player>>,
    camera: Query<
        &Transform,
        (
            With<Camera2d>,
            Without<UiCamera>,
            Without<SpatialListener2D>,
        ),
    >,
    mut listener: Single<&mut Transform, With<SpatialListener2D>>,
) {
    let followed = spectator
        .target()
        .and_then(|target| riders.get(target).ok())
        .or_else(|| riders.iter().find(|(_, own)| *own))
        .map(|(rendered, _)| rendered)
        .filter(|rendered| rendered.is_finite());
    let at = followed.map(|r| r.head).unwrap_or_else(|| {
        camera
            .iter()
            .next()
            .map_or(Vec2::ZERO, |t| t.translation.truncate())
    });
    let goal =
        Transform::from_translation(at.extend(0.0)).with_rotation(Quat::from_rotation_z(angle.0));
    if **listener != goal {
        **listener = goal;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn with_the_view_rolled_the_right_of_the_screen_is_the_right_ear() {
        let mut world = World::new();
        world.init_resource::<Spectator>();
        world.insert_resource(CameraAngle(std::f32::consts::FRAC_PI_2));
        let head = Vec2::new(100.0, -50.0);
        world.spawn((
            Player,
            LocalRider,
            Rendered {
                head,
                trail: vec![head],
            },
        ));
        let listener = world.spawn(SpatialListener2D).id();
        world.run_system_once(follow_listener).unwrap();

        let ear = *world.get::<Transform>(listener).unwrap();
        assert_eq!(ear.translation.truncate(), head);
        // The camera's rotation takes the screen's axes into the world.
        let camera = Quat::from_rotation_z(world.resource::<CameraAngle>().0);
        let screen = |x: f32, y: f32| head.extend(0.0) + camera * Vec3::new(x, y, 0.0);
        // seedling's 2D offset: the world offset in the listener's frame (`spatial.rs`).
        let offset = |source: Vec3| ear.rotation.inverse() * (source - ear.translation);
        assert!(offset(screen(300.0, 0.0)).x > 0.0);
        assert!(offset(screen(-300.0, 0.0)).x < 0.0);
        assert!(
            offset(screen(0.0, 300.0)).x.abs() < 1e-3,
            "up the screen is centered"
        );
    }
}
