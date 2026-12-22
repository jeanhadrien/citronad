//! The netcode debugger's ghosts (`ReplayGhosts`): a client's version of the
//! riders, as lines over the replayed world. Each kind has its color and head
//! shape; in a "same tick" sample a white line joins a ghost to the
//! server's rider.

use bevy::gizmos::config::{GizmoConfigGroup, GizmoConfigStore};
use bevy::prelude::*;
use shared::polyline::truncate_back;

use super::smooth::RenderSet;
use client_core::play::{GhostKind, GhostParams, ReplayGhosts};

#[derive(Default, Reflect, GizmoConfigGroup)]
struct GhostGizmos;

/// The line width, and above everything: a ghost inside a trail or a rider
/// must still show.
fn style(params: Res<GhostParams>, mut config: ResMut<GizmoConfigStore>) {
    let (config, _) = config.config_mut::<GhostGizmos>();
    config.depth_bias = -1.0;
    config.line.width = params.line_width;
}

fn draw(ghosts: Res<ReplayGhosts>, params: Res<GhostParams>, mut gizmos: Gizmos<GhostGizmos>) {
    for shown in &ghosts.0 {
        let ghost = &shown.ghost;
        let rgb = params.rgb(ghost.kind);
        let color = Color::srgb(rgb.x, rgb.y, rgb.z);
        let lift = params.head_height;
        // The last stretch behind the head.
        let mut behind = ghost.trail.clone();
        behind.reverse();
        let length: f32 = behind.windows(2).map(|p| p[0].distance(p[1])).sum();
        truncate_back(&mut behind, length - params.trail_length);
        // Along the wall's top, then down to the head.
        behind.reverse();
        let top = behind.iter().map(|p| p.extend(params.trail_height));
        gizmos.linestrip(top.chain([ghost.head.extend(lift)]), color);
        // Diamond predicted, circle drawn, square received, a cross for a
        // rollback's before and after.
        let at = Isometry3d::from_translation(ghost.head.extend(lift));
        let r = params.head_radius;
        match ghost.kind {
            GhostKind::Predicted => {
                gizmos.circle(at, r, color).resolution(4);
            }
            GhostKind::Drawn => {
                gizmos.circle(at, r, color).resolution(24);
            }
            GhostKind::Received => {
                let turned = Isometry3d::new(
                    at.translation,
                    Quat::from_rotation_z(std::f32::consts::FRAC_PI_4),
                );
                gizmos.circle(turned, r, color).resolution(4);
            }
            GhostKind::Replaced | GhostKind::Corrected => {
                for arm in [Vec2::new(r, r), Vec2::new(r, -r)] {
                    gizmos.line(
                        (ghost.head - arm).extend(lift),
                        (ghost.head + arm).extend(lift),
                        color,
                    );
                }
            }
        }
        if let Some(server) = shown.server {
            gizmos.line(ghost.head.extend(lift), server.extend(lift), Color::WHITE);
        }
    }
}

pub fn add_ghosts(app: &mut App) {
    app.init_resource::<ReplayGhosts>();
    app.init_resource::<GhostParams>();
    app.init_gizmo_group::<GhostGizmos>();
    app.add_systems(
        Update,
        (style.run_if(resource_changed::<GhostParams>), draw).in_set(RenderSet::Draw),
    );
}
