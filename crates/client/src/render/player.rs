//! Lightcycle, trail and name tag rendering. A trail is a solid mesh (`wall`)
//! in the trail material (`trail`), a
//! rider a solid shape (`rider`), a name tag a textured quad turned to the camera.

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::style::{Color as Tint, Style};
use ratatui::text::Line;
use shared::{Direction, DisplayName, IsAlive, Player, PlayerColor, RiderShape};

use super::rider::{self, RiderMeshes};
use super::smooth::Rendered;
use super::trail::{self, TrailMaterial, TrailParams};
use super::wall;
use crate::theme::{Rgb, Theme};
use crate::tui::UiCamera;
use crate::tui::panel::{PANEL_K, Panel};
use crate::tui::raster::RasterParams;

/// Radius of a lightcycle, in world units.
pub(super) const RIDER_RADIUS: f32 = 9.0;
/// Height of a lightcycle above the plane, in world units.
pub const RIDER_HEIGHT: f32 = 11.0;
/// Height of a trail above the plane, in world units.
pub const TRAIL_HEIGHT: f32 = 10.0;
/// Thickness of a trail, in world units: visible from a steep top view.
pub const TRAIL_THICKNESS: f32 = 0.35;
/// How far a name label floats above the rider's head, in world units.
const NAME_Y_OFFSET: f32 = 27.0;
/// World height of a name tag's cell (twice its width); small relative to the
/// 9-unit rider radius.
const NAME_CELL_H: f32 = 13.0;
/// Fallback label when `DisplayName` is missing or empty (pre-replication).
const FALLBACK_NAME: &str = "Player";

/// How a rider and its name tag look, as a resource so the workbench can edit
/// it. A new `panel_k` rebuilds the tags' images.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct RiderLookParams {
    #[reflect(@4.0..=60.0)]
    pub rider_radius: f32,
    #[reflect(@1.0..=60.0)]
    pub rider_height: f32,
    /// How far a trail rises above the plane.
    #[reflect(@0.5..=60.0)]
    pub trail_height: f32,
    /// Across a trail; 0 is a flat vertical strip.
    #[reflect(@0.0..=20.0)]
    pub trail_thickness: f32,
    #[reflect(@0.0..=100.0)]
    pub name_y_offset: f32,
    #[reflect(@8.0..=60.0)]
    pub name_cell_h: f32,
    /// Font scale of a name tag's image (`tui::panel::PANEL_K`).
    #[reflect(@1.0..=4.0)]
    pub panel_k: u32,
}

impl Default for RiderLookParams {
    fn default() -> Self {
        RiderLookParams {
            rider_radius: RIDER_RADIUS,
            rider_height: RIDER_HEIGHT,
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
    app.add_systems(Startup, rider::build_meshes);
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
    mut materials: ResMut<Assets<TrailMaterial>>,
    look: Res<RiderLookParams>,
    style: Res<TrailParams>,
    theme: Res<Theme>,
    riders: Query<(Entity, &Rendered, &PlayerColor, &IsAlive), With<Player>>,
    trails: Query<(Entity, &TrailMesh, &Mesh3d, &MeshMaterial3d<TrailMaterial>)>,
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
                let material = materials.add(trail::material(color, &style));
                commands.spawn((
                    TrailMesh { rider },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                ));
                (mesh, material)
            }
        };
        trail::restyle(&mut materials, &material, color, &style);
        // A non-finite pose draws nothing: the mesh is written empty.
        let mut boxes = wall::Boxes::default();
        if rendered.is_finite() {
            boxes.polyline(
                rendered.trail.iter().copied(),
                0.0,
                look.trail_height,
                look.trail_thickness,
            );
        }
        if let Some(mut mesh) = meshes.get_mut(&mesh) {
            boxes.write(&mut mesh);
        }
    }

    // Despawn trails whose rider is gone.
    for (_, (leftover, ..)) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// Local-only entity drawing one rider as a solid shape.
#[derive(Component)]
pub struct RiderBody {
    rider: Entity,
}

/// Spawn, place and despawn one shape mesh per rider, from the smoothed render
/// pose. A dead rider is hidden; a rider that changes look changes mesh and
/// color.
pub fn sync_riders(
    mut commands: Commands,
    shapes: Res<RiderMeshes>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    look: Res<RiderLookParams>,
    riders: Query<
        (
            Entity,
            &Rendered,
            &Direction,
            &PlayerColor,
            &RiderShape,
            &IsAlive,
        ),
        With<Player>,
    >,
    mut bodies: Query<(
        Entity,
        &RiderBody,
        &mut Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, body, ..) in &bodies {
        by_rider.insert(body.rider, entity);
    }

    for (rider, rendered, dir, color, shape, alive) in &riders {
        if !rendered.is_finite() {
            if let Some(entity) = by_rider.remove(&rider)
                && let Ok((.., mut vis)) = bodies.get_mut(entity)
            {
                *vis = Visibility::Hidden;
            }
            continue;
        }
        let color = Color::srgb_u32(color.0);
        let mesh = shapes.get(*shape);
        let transform = rider::placed(rendered.head, rendered.heading(dir.0), &look);
        let visibility = if alive.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        match by_rider.remove(&rider) {
            Some(entity) => {
                let Ok((_, _, mut current, material, mut at, mut vis)) = bodies.get_mut(entity)
                else {
                    continue;
                };
                if current.0 != *mesh {
                    current.0 = mesh.clone();
                }
                rider::recolor(&mut materials, &material.0, color);
                *at = transform;
                *vis = visibility;
            }
            None => {
                commands.spawn((
                    RiderBody { rider },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(materials.add(StandardMaterial {
                        base_color: color,
                        perceptual_roughness: 1.0,
                        reflectance: 0.0,
                        ..default()
                    })),
                    transform,
                    visibility,
                ));
            }
        }
    }

    for (_, leftover) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// Spawn/update one world-space name tag per rider: a floating [`Panel`] as the
/// texture of an unlit quad, turned every frame to the world camera.
///
/// Local-only: tags are never replicated. Text comes from the replicated
/// `DisplayName` (server-set; the chosen name for humans, the build's name for
/// bots) with a hardcoded `"Player"` fallback while it is missing. A tag is
/// repainted only when its cells change; a new name of another width gets a
/// new panel.
pub fn sync_name_labels(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    look: Res<RiderLookParams>,
    raster: Res<RasterParams>,
    camera: Query<&Transform, (With<Camera3d>, Without<UiCamera>, Without<NameLabel>)>,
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
        &MeshMaterial3d<StandardMaterial>,
        &mut Visibility,
    )>,
) {
    // Index existing labels by rider.
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, label, ..) in &labels {
        by_rider.insert(label.rider, entity);
    }
    // Parallel to the screen: upright on it, whatever the camera's roll.
    let facing = camera.single().map_or(Quat::IDENTITY, |at| at.rotation);

    for (rider, name, rendered, color, alive) in &riders {
        let text = name.map_or(FALLBACK_NAME, |name| {
            if name.0.is_empty() {
                FALLBACK_NAME
            } else {
                name.0.as_str()
            }
        });
        if !rendered.is_finite() {
            if let Some(entity) = by_rider.remove(&rider)
                && let Ok((.., mut vis)) = labels.get_mut(entity)
            {
                *vis = Visibility::Hidden;
            }
            continue;
        }
        let tint = Rgb::from_u32(color.0).into();
        // Up on the screen, whatever the pitch: a world-Z lift vanishes at pitch 0.
        let translation = rendered.head.extend(0.0) + facing * Vec3::Y * look.name_y_offset;
        let visibility = if alive.0 {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        let cols = Line::from(text).width().max(1) as u16;
        let size = tag_size(cols, look.name_cell_h).extend(1.0);

        if let Some(label_entity) = by_rider.remove(&rider) {
            let Ok((_, _, mut transform, mut panel, material, mut vis)) =
                labels.get_mut(label_entity)
            else {
                continue;
            };
            if panel.cols() != cols || panel.k() != look.panel_k.max(1) {
                *panel = Panel::new(cols, 1, look.panel_k, &mut images);
                if let Some(mut m) = materials.get_mut(&material.0) {
                    m.base_color_texture = Some(panel.image.clone());
                }
            }
            draw_name(&mut panel.buf, text, tint);
            panel.flush(&mut images, &raster);
            *transform = Transform {
                translation,
                rotation: facing,
                scale: size,
            };
            *vis = visibility;
        } else {
            let mut panel = Panel::new(cols, 1, look.panel_k, &mut images);
            draw_name(&mut panel.buf, text, tint);
            panel.flush(&mut images, &raster);
            commands.spawn((
                NameLabel { rider },
                Mesh3d(meshes.add(Rectangle::new(1.0, 1.0))),
                MeshMaterial3d(materials.add(StandardMaterial {
                    base_color_texture: Some(panel.image.clone()),
                    unlit: true,
                    alpha_mode: AlphaMode::Blend,
                    ..default()
                })),
                panel,
                Transform {
                    translation,
                    rotation: facing,
                    scale: size,
                },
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
