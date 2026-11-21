//! Follow camera: setup + per-frame tracking.

use bevy::camera::ScalingMode;
use bevy::prelude::*;

use super::layers::{CAMERA_FAR, CAMERA_Z};
use super::smooth::{OwnRider, Rendered};
use crate::tui::UiCamera;

/// Vertical world-units visible in the follow camera.
pub(super) const CAMERA_VIEW_HEIGHT: f32 = 800.0;
/// Duration of the camera glide after the rider respawns somewhere else.
const RESPAWN_EASE_SECS: f32 = 0.2;

/// The camera's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct CameraParams {
    pub view_height: f32,
    pub respawn_ease_secs: f32,
}

impl Default for CameraParams {
    fn default() -> Self {
        CameraParams {
            view_height: CAMERA_VIEW_HEIGHT,
            respawn_ease_secs: RESPAWN_EASE_SECS,
        }
    }
}

/// Register [`CameraParams`], the camera spawn and the projection update.
pub fn add_camera(app: &mut App) {
    app.init_resource::<CameraParams>();
    app.add_systems(Startup, setup_camera);
    app.add_systems(Update, apply_camera_params);
}

/// Spawn a 2D orthographic follow camera centred on the origin.
pub fn setup_camera(mut commands: Commands, params: Res<CameraParams>) {
    commands.spawn((
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: params.view_height,
            },
            far: CAMERA_FAR,
            ..OrthographicProjection::default_2d()
        }),
        Transform::from_xyz(0.0, 0.0, CAMERA_Z),
    ));
}

/// A changed `view_height` rewrites the projection of every world camera (the
/// fog adds two more, copied from the main one).
pub fn apply_camera_params(
    params: Res<CameraParams>,
    mut cameras: Query<&mut Projection, (With<Camera2d>, Without<UiCamera>)>,
) {
    if !params.is_changed() {
        return;
    }
    for mut projection in &mut cameras {
        if let Projection::Orthographic(ortho) = &mut *projection {
            ortho.scaling_mode = ScalingMode::FixedVertical {
                viewport_height: params.view_height,
            };
        }
    }
}

/// Glide in progress after a respawn teleport.
#[derive(Default)]
pub struct RespawnEase {
    from: Vec2,
    left: f32,
}

/// Lock the camera to the local rider's render head (the same value the body
/// is drawn at, so it never jitters against it). Only a respawn teleport is
/// eased; death, resync and first sight snap.
pub fn follow_player(
    time: Res<Time>,
    params: Res<CameraParams>,
    player: Query<(&Rendered, &OwnRider)>,
    mut camera: Query<&mut Transform, (With<Camera2d>, Without<UiCamera>)>,
    mut ease: Local<RespawnEase>,
) {
    let (target, teleported) = match player.single() {
        Ok((rendered, _)) if !rendered.is_finite() => return,
        Ok((rendered, own)) => (rendered.head, own.teleported()),
        Err(_) => (Vec2::ZERO, false),
    };
    // One position for every camera (fog adds more), eased from the first.
    let Some(shown) = camera.iter().next().map(|t| t.translation.truncate()) else {
        return;
    };
    if teleported {
        *ease = RespawnEase {
            from: shown,
            left: params.respawn_ease_secs,
        };
    }
    let at = if ease.left > 0.0 {
        ease.left = (ease.left - time.delta_secs()).max(0.0);
        let progress = 1.0 - ease.left / params.respawn_ease_secs;
        ease.from.lerp(target, smoothstep(progress))
    } else {
        target
    };
    for mut transform in &mut camera {
        transform.translation.x = at.x;
        transform.translation.y = at.y;
    }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}
