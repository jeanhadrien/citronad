//! Lightcycle + trail rendering. A trail is a solid mesh (`wall`).

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::style::{Color as Tint, Style};
use ratatui::text::Line;
use shared::{Direction, DisplayName, IsAlive, Player, PlayerColor, RiderShape};

use super::camera::CameraAngle;
use super::shape;
use super::smooth::Rendered;
use super::wall;
use crate::theme::{Rgb, Theme};
use crate::tui::panel::{K as PANEL_K, Panel};
use crate::tui::raster::RasterParams;

/// Radius of the outline drawn for a lightcycle, in world units.
pub(super) const RIDER_RADIUS: f32 = 9.0;
/// Height of a trail above the plane, in world units.
pub const TRAIL_HEIGHT: f32 = 6.0;
/// Thickness of a trail, in world units: visible from a steep top view.
pub const TRAIL_THICKNESS: f32 = 3.0;
/// Depth of the name tags: sprites, which a 3D camera does not draw yet.
const Z_LABEL: f32 = 10.0;
/// World-space Y offset of the name label above the rider.
const NAME_Y_OFFSET: f32 = 30.0;
/// World height of a name tag's cell (twice its width); small relative to the
/// 13-unit rider radius.
const NAME_CELL_H: f32 = 20.0;
/// Fallback label when `DisplayName` is missing or empty (pre-replication).
const FALLBACK_NAME: &str = "Player";

/// How a rider and its name tag look, as a resource so the workbench can edit
/// it. A new `panel_k` rebuilds the tags' images.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct RiderLookParams {
    pub rider_radius: f32,
    /// How far a trail rises above the plane.
    pub trail_height: f32,
    /// Across a trail; 0 is a flat vertical strip.
    pub trail_thickness: f32,
    pub name_y_offset: f32,
    pub name_cell_h: f32,
    /// Font scale of a name tag's image (`tui::panel::K`).
    pub panel_k: u32,
}

impl Default for RiderLookParams {
    fn default() -> Self {
        RiderLookParams {
            rider_radius: RIDER_RADIUS,
            trail_height: TRAIL_HEIGHT,
            trail_thickness: TRAIL_THICKNESS,
            name_y_offset: NAME_Y_OFFSET,
            name_cell_h: NAME_CELL_H,
            panel_k: PANEL_K,
        }
    }
}

/// Register [`RiderLookParams`].
pub fn add_rider_look(app: &mut App) {
    app.init_resource::<RiderLookParams>();
}

/// Local-only name tag entity tracking its rider.
#[derive(Component)]
pub struct NameLabel {
    rider: Entity,
}

/// Local-only entity drawing one rider's trail as a solid mesh.
#[derive(Component)]
pub struct TrailMesh {
    rider: Entity,
}

/// Spawn, rewrite and despawn one trail mesh per rider, from the smoothed
/// render pose. The mesh asset is reused every frame.
pub fn sync_trails(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    look: Res<RiderLookParams>,
    theme: Res<Theme>,
    riders: Query<(Entity, &Rendered, &PlayerColor, &IsAlive), With<Player>>,
    trails: Query<(
        Entity,
        &TrailMesh,
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
    )>,
) {
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, trail, mesh, material) in &trails {
        by_rider.insert(trail.rider, (entity, mesh.0.clone(), material.0.clone()));
    }

    for (rider, rendered, color, alive) in &riders {
        let color = if alive.0 {
            Color::srgb_u32(color.0)
        } else {
            theme.dead_trail.bevy()
        };
        let (mesh, material) = match by_rider.remove(&rider) {
            Some((_, mesh, material)) => (mesh, material),
            None => {
                let mesh = meshes.add(wall::empty_mesh());
                let material = materials.add(StandardMaterial {
                    base_color: color,
                    unlit: true,
                    ..default()
                });
                commands.spawn((
                    TrailMesh { rider },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                ));
                (mesh, material)
            }
        };
        if materials
            .get(&material)
            .is_some_and(|m| m.base_color != color)
            && let Some(mut m) = materials.get_mut(&material)
        {
            m.base_color = color;
        }
        if !rendered.is_finite() {
            continue;
        }
        let mut boxes = wall::Boxes::default();
        boxes.polyline(
            rendered.trail.iter().copied(),
            0.0,
            look.trail_height,
            look.trail_thickness,
        );
        if let Some(mut mesh) = meshes.get_mut(&mesh) {
            boxes.write(&mut mesh);
        }
    }

    // Despawn trails whose rider is gone.
    for (_, (leftover, ..)) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// Draw every living lightcycle's shape outline; a dead rider is not drawn.
pub fn draw_players(
    players: Query<(&Rendered, &Direction, &PlayerColor, &RiderShape, &IsAlive), With<Player>>,
    look: Res<RiderLookParams>,
    mut gizmos: Gizmos,
) {
    for (rendered, dir, color, rider_shape, alive) in &players {
        if !alive.0 || !rendered.is_finite() {
            continue;
        }
        let head = rendered.head;
        let heading = rendered.heading(dir.0);
        gizmos.linestrip_2d(
            shape::placed(*rider_shape, head, heading, look.rider_radius),
            Color::srgb_u32(color.0),
        );
    }
}

/// Spawn/update one world-space name tag (a floating [`Panel`]) per rider.
///
/// Local-only: tags are never replicated. Text comes from the replicated
/// `DisplayName` (server-set; the chosen name for humans, the build's name for
/// bots) with a hardcoded `"Player"` fallback while it is missing. A tag is
/// repainted only when its cells change; a new name of another width gets a
/// new panel.
pub fn sync_name_labels(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    look: Res<RiderLookParams>,
    raster: Res<RasterParams>,
    angle: Res<CameraAngle>,
    riders: Query<
        (
            Entity,
            Option<&DisplayName>,
            &Rendered,
            &PlayerColor,
            &IsAlive,
        ),
        With<Player>,
    >,
    mut labels: Query<(
        Entity,
        &NameLabel,
        &mut Transform,
        &mut Panel,
        &mut Sprite,
        &mut Visibility,
    )>,
) {
    // Index existing labels by rider.
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, label, ..) in &labels {
        by_rider.insert(label.rider, entity);
    }

    for (rider, name, rendered, color, alive) in &riders {
        let text = name.map_or(FALLBACK_NAME, |name| {
            if name.0.is_empty() {
                FALLBACK_NAME
            } else {
                name.0.as_str()
            }
        });
        if !rendered.is_finite() {
            continue;
        }
        let tint = Rgb::from_u32(color.0).into();
        // The tag sits "above" the rider on screen and stays upright, so its
        // offset and its roll follow the camera's.
        let upright = Quat::from_rotation_z(angle.0);
        let above = (upright * Vec3::new(0.0, look.name_y_offset, 0.0)).truncate();
        let translation = Vec3::new(
            rendered.head.x + above.x,
            rendered.head.y + above.y,
            Z_LABEL,
        );
        let visibility = if alive.0 {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        let cols = Line::from(text).width().max(1) as u16;

        if let Some(label_entity) = by_rider.remove(&rider) {
            let Ok((_, _, mut transform, mut panel, mut sprite, mut vis)) =
                labels.get_mut(label_entity)
            else {
                continue;
            };
            if panel.cols() != cols || panel.k() != look.panel_k.max(1) {
                *panel = Panel::new(cols, 1, look.panel_k, &mut images);
                sprite.image = panel.image.clone();
            }
            // Cheap: keeps a changed `name_cell_h` in step with the tag.
            sprite.custom_size = Some(tag_size(cols, look.name_cell_h));
            draw_name(&mut panel.buf, text, tint);
            panel.flush(&mut images, &raster);
            transform.translation = translation;
            transform.rotation = upright;
            *vis = visibility;
        } else {
            let mut panel = Panel::new(cols, 1, look.panel_k, &mut images);
            draw_name(&mut panel.buf, text, tint);
            panel.flush(&mut images, &raster);
            commands.spawn((
                NameLabel { rider },
                Sprite {
                    image: panel.image.clone(),
                    custom_size: Some(tag_size(cols, look.name_cell_h)),
                    ..default()
                },
                panel,
                Transform::from_translation(translation).with_rotation(upright),
                visibility,
            ));
        }
    }

    // Despawn labels whose rider is gone (disconnect / bot cycle).
    for (_, leftover) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// World size of a tag `cols` cells wide.
fn tag_size(cols: u16, cell_h: f32) -> Vec2 {
    Vec2::new(f32::from(cols) * cell_h / 2.0, cell_h)
}

/// The name in the tag's single row.
fn draw_name(buf: &mut Buffer, text: &str, color: Tint) {
    buf.reset();
    buf.set_string(0, 0, text, Style::new().fg(color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_fills_the_tag_in_its_colour() {
        let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 3, 1));
        buf.set_string(0, 0, "old", Style::new());
        draw_name(&mut buf, "jh", Tint::Rgb(1, 2, 3));
        assert_eq!(buf[(0, 0)].symbol(), "j");
        assert_eq!(buf[(1, 0)].fg, Tint::Rgb(1, 2, 3));
        assert_eq!(buf[(2, 0)].symbol(), " ");
    }
}
