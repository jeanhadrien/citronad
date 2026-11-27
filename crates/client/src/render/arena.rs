//! Arena boundary wall + faint grid rendering.
//!
//! The grid is always drawn (connected or not) so the overlay's 32x32 cell
//! highlights have a visible reference. Colors and line width come from the
//! active [`Theme`]; the geometry tunables live at the top.
//!
//! The grid is gizmo lines at z = 0 in its own group (its own world width),
//! redrawn every frame: sprites do not render in a 3D camera.

use bevy::gizmos::config::{
    DefaultGizmoConfigGroup, GizmoConfigGroup, GizmoConfigStore, GizmoLineJoint,
};
use bevy::prelude::*;
use shared::{Arena, ArenaSize, WallSegments};

use super::camera::CameraParams;
use super::fog::FogGizmos;
use super::smooth::RenderSet;
use crate::theme::Theme;
use crate::tui::UiCamera;

/// Grid line spacing in world units.
pub const GRID_STEP: f32 = 200.0;
/// Grid line thickness in world units.
pub const GRID_THICKNESS: f32 = 1.5;
/// Smallest grid step the draw accepts (a smaller one is raised to it).
const MIN_GRID_STEP: f32 = 1.0;
/// Most grid lines per axis: a huge arena or a tiny step grows the spacing
/// instead of drawing millions of lines.
const GRID_LINES_MAX: f32 = 400.0;
/// Pushes the grid a little behind what shares its plane (0 to 1).
const GRID_DEPTH_BIAS: f32 = 0.01;

/// The arena grid's numbers, as a resource so the workbench can edit them (the
/// fog shader keeps a copy).
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct ArenaLookParams {
    pub grid_step: f32,
    pub grid_thickness: f32,
}

impl Default for ArenaLookParams {
    fn default() -> Self {
        ArenaLookParams {
            grid_step: GRID_STEP,
            grid_thickness: GRID_THICKNESS,
        }
    }
}

/// The grid's gizmo group: lines at z = 0, behind trails and walls.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct GridGizmos;

/// Register [`ArenaLookParams`] and the grid draw.
pub fn add_arena(app: &mut App) {
    app.init_resource::<ArenaLookParams>();
    app.init_gizmo_group::<GridGizmos>();
    app.add_systems(Update, draw_grid.in_set(RenderSet::Draw));
}

/// The spacing of at most `GRID_LINES_MAX` lines over `extent`, at least `step`.
fn spacing(step: f32, extent: f32) -> f32 {
    let step = step.max(MIN_GRID_STEP);
    if extent.is_finite() {
        step.max(extent / GRID_LINES_MAX)
    } else {
        step
    }
}

/// The grid over the arena (the default size until the room's arrives).
fn draw_grid(
    params: Res<ArenaLookParams>,
    theme: Res<Theme>,
    arena: Query<&ArenaSize, With<Arena>>,
    mut gizmos: Gizmos<GridGizmos>,
) {
    let size = arena.single().copied().unwrap_or_default();
    let (half_w, half_h) = (size.width * 0.5, size.height * 0.5);
    // A non-finite or negative size draws no grid.
    if !(half_w.is_finite() && half_h.is_finite() && half_w >= 0.0 && half_h >= 0.0) {
        return;
    }
    let color = theme.grid.bevy();
    // A step of zero would never leave the loops below.
    let step_x = spacing(params.grid_step, size.width);
    let step_y = spacing(params.grid_step, size.height);
    let mut x = -half_w;
    while x <= half_w + 0.01 {
        gizmos.line_2d(Vec2::new(x, -half_h), Vec2::new(x, half_h), color);
        x += step_x;
    }
    let mut y = -half_h;
    while y <= half_h + 0.01 {
        gizmos.line_2d(Vec2::new(-half_w, y), Vec2::new(half_w, y), color);
        y += step_y;
    }
}

/// Push the theme's world tokens to the renderer: clear color and gizmo line
/// style. The clear color follows a theme change (and startup, since a freshly
/// inserted resource counts as changed); the line widths follow every frame.
pub fn apply_world_theme(
    theme: Res<Theme>,
    camera: Res<CameraParams>,
    look: Res<ArenaLookParams>,
    cameras: Query<&Camera, (With<Camera3d>, Without<UiCamera>)>,
    mut clear: ResMut<ClearColor>,
    mut gizmo_config: ResMut<GizmoConfigStore>,
) {
    if theme.is_changed() {
        clear.0 = theme.background.bevy();
    }
    let Some(pixels) = cameras.iter().find_map(Camera::physical_viewport_size) else {
        return;
    };
    let width = camera.gizmo_width(theme.line_width, pixels.y);
    let grid_width = camera.gizmo_width(look.grid_thickness, pixels.y);
    let (config, _) = gizmo_config.config_mut::<DefaultGizmoConfigGroup>();
    if config.line.width != width {
        config.line.width = width;
        // Sharp corners where a trail turns, however thick the line.
        config.line.joints = GizmoLineJoint::Miter;
        config.line.perspective = true;
        let line = config.line.clone();
        gizmo_config.config_mut::<FogGizmos>().0.line = line;
    }
    let (grid, _) = gizmo_config.config_mut::<GridGizmos>();
    if grid.line.width != grid_width {
        grid.line.width = grid_width;
        grid.line.perspective = true;
        grid.depth_bias = GRID_DEPTH_BIAS;
    }
}

/// Draw the boundary walls when replicated state is present, above any fog.
pub fn draw_arena(
    walls: Query<&WallSegments, With<Arena>>,
    theme: Res<Theme>,
    mut gizmos: Gizmos<FogGizmos>,
) {
    let Ok(segments) = walls.single() else {
        return;
    };
    let color = theme.wall.bevy();
    for seg in &segments.0 {
        gizmos.line_2d(Vec2::new(seg[0], seg[1]), Vec2::new(seg[2], seg[3]), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines drawn along one axis for `extent` at `step`.
    fn lines(step: f32, extent: f32) -> usize {
        let spacing = spacing(step, extent);
        (extent / spacing).floor() as usize + 1
    }

    #[test]
    fn the_default_arena_keeps_its_grid() {
        let width = ArenaSize::default().width;
        assert_eq!(spacing(GRID_STEP, width), GRID_STEP);
        // The lines span the axis, a partial step included.
        let n = lines(GRID_STEP, width) as f32;
        assert!((n - 1.0) * GRID_STEP <= width && width < n * GRID_STEP);
    }

    #[test]
    fn a_huge_arena_or_a_tiny_step_is_capped_to_a_line_count() {
        assert!(lines(GRID_STEP, 1.0e7) as f32 <= GRID_LINES_MAX + 1.0);
        assert!(lines(0.0, 2000.0) as f32 <= GRID_LINES_MAX + 1.0);
        assert!(lines(f32::NAN, 2000.0) as f32 <= GRID_LINES_MAX + 1.0);
        assert_eq!(spacing(GRID_STEP, f32::INFINITY), GRID_STEP);
    }
}
