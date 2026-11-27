//! Lightcycle + trail rendering.

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::style::{Color as Tint, Style};
use ratatui::text::Line;
use shared::{Direction, DisplayName, IsAlive, Player, PlayerColor, RiderShape};

use super::camera::CameraAngle;
use super::shape;
use super::smooth::Rendered;
use crate::theme::{Rgb, Theme};
use crate::tui::panel::{K as PANEL_K, Panel};
use crate::tui::raster::RasterParams;

/// Radius of the outline drawn for a lightcycle, in world units.
pub(super) const RIDER_RADIUS: f32 = 9.0;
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
    pub name_y_offset: f32,
    pub name_cell_h: f32,
    /// Font scale of a name tag's image (`tui::panel::K`).
    pub panel_k: u32,
}

impl Default for RiderLookParams {
    fn default() -> Self {
        RiderLookParams {
            rider_radius: RIDER_RADIUS,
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

/// Draw trail line segments for every player, from the smoothed render pose.
pub fn draw_trails(
    players: Query<(&Rendered, &PlayerColor, &IsAlive), With<Player>>,
    theme: Res<Theme>,
    mut gizmos: Gizmos,
) {
    for (rendered, color, alive) in &players {
        if !rendered.is_finite() {
            continue;
        }
        let trail_color = if alive.0 {
            Color::srgb_u32(color.0)
        } else {
            theme.dead_trail.bevy()
        };
        // One strip, not loose segments, so the corners get joints.
        gizmos.linestrip_2d(without_repeated_points(&rendered.trail), trail_color);
    }
}

/// The trail points without exact repeats (right after a turn the head sits on
/// the corner), which give a line joint no direction. A short leg is never
/// dropped: it is what makes a U-turn two right angles, and the miter joint of
/// the reversal left without it is infinitely long.
fn without_repeated_points(points: &[Vec2]) -> impl Iterator<Item = Vec2> + '_ {
    let mut last = None;
    points
        .iter()
        .copied()
        .filter(move |&point| last.replace(point) != Some(point))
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

    #[test]
    fn coincident_points_are_dropped_but_corners_stay() {
        let points = [
            Vec2::new(0.0, 0.0),
            Vec2::new(100.0, 0.0),
            Vec2::new(100.0, 0.0),
            Vec2::new(100.0, 50.0),
            Vec2::new(100.0, 50.0),
        ];
        let kept: Vec<Vec2> = without_repeated_points(&points).collect();
        assert_eq!(
            kept,
            vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(100.0, 0.0),
                Vec2::new(100.0, 50.0)
            ]
        );
    }

    /// A U-turn squeezed against a wall: without its tiny middle leg it would
    /// be a full reversal, whose miter joint is infinitely long.
    #[test]
    fn the_tiny_middle_leg_of_a_u_turn_is_kept() {
        for gap in [0.002, 0.000_2] {
            let points = [
                Vec2::new(1200.0 - gap, 0.0),
                Vec2::new(1200.0 - gap, 815.0),
                Vec2::new(1200.0, 815.0),
                Vec2::new(1200.0, 378.0),
            ];
            let kept: Vec<Vec2> = without_repeated_points(&points).collect();
            assert_eq!(kept, points, "gap {gap}");
        }
    }
}
