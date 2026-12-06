//! Arena walls (solid mesh) + faint grid rendering.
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

use super::camera::LiveViewHeight;
use super::fog::FogGizmos;
use super::smooth::RenderSet;
use super::wall;
use client_core::play::TutorialGoal;
use client_core::theme::Theme;
use client_tui::UiCamera;

/// Grid line spacing in world units.
pub const GRID_STEP: f32 = 10.0;
/// Grid line thickness in world units.
pub const GRID_THICKNESS: f32 = 0.33;
/// How far the walls go down from the plane, in world units.
pub const WALL_DEPTH: f32 = -50.0;
/// Smallest grid step the draw accepts (a smaller one is raised to it).
const MIN_GRID_STEP: f32 = 1.0;
/// Most grid lines per axis: a huge arena or a tiny step grows the spacing
/// instead of drawing millions of lines.
const GRID_LINES_MAX: f32 = 400.0;
/// Pushes the grid a little behind what shares its plane (0 to 1).
const GRID_DEPTH_BIAS: f32 = 0.01;
/// Draws a gizmo group over everything, whatever stands in front (-1).
const OVERLAY_DEPTH_BIAS: f32 = -1.0;

/// The arena grid's numbers, as a resource so the workbench can edit them (the
/// fog shader keeps a copy).
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct ArenaLookParams {
    #[reflect(@10.0..=400.0)]
    pub grid_step: f32,
    #[reflect(@0.5..=10.0)]
    pub grid_thickness: f32,
    /// How far the walls go down from the plane.
    #[reflect(@0.0..=200.0)]
    pub wall_depth: f32,
    /// How far behind the plane's meshes the grid sits (0 to 1).
    #[reflect(@0.0..=1.0)]
    pub grid_depth_bias: f32,
}

impl Default for ArenaLookParams {
    fn default() -> Self {
        ArenaLookParams {
            grid_step: GRID_STEP,
            grid_thickness: GRID_THICKNESS,
            wall_depth: WALL_DEPTH,
            grid_depth_bias: GRID_DEPTH_BIAS,
        }
    }
}

/// The grid's gizmo group: lines at z = 0, behind trails and walls.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct GridGizmos;

/// Register [`ArenaLookParams`], the grid draw and the tutorial goal outline.
pub fn add_arena(app: &mut App) {
    app.init_resource::<ArenaLookParams>();
    app.init_resource::<TutorialGoal>();
    app.init_gizmo_group::<GridGizmos>();
    app.add_systems(Startup, spawn_walls);
    app.add_systems(
        Update,
        (draw_grid, sync_walls, draw_goal).in_set(RenderSet::Draw),
    );
}

/// Outline the tutorial's active goal rectangle while an attempt runs.
fn draw_goal(goal: Option<Res<TutorialGoal>>, theme: Res<Theme>, mut gizmos: Gizmos) {
    let Some(area) = goal.and_then(|g| g.0) else {
        return;
    };
    gizmos.rect_2d(area.center(), area.size(), theme.accent.bevy());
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
    view_height: Res<LiveViewHeight>,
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
    // shortcut: a line keeps the pixel width of the focus point at any depth
    // (Bevy 0.19 applies `perspective` to the fragment shader only, not to the
    // vertex shader that sets the width), upgrade when Bevy shrinks line
    // vertices by depth, or draw these lines as meshes.
    let px = |world: f32| world * pixels.y as f32 / view_height.0;
    let width = px(theme.line_width);
    let grid_width = px(look.grid_thickness);
    let (config, _) = gizmo_config.config_mut::<DefaultGizmoConfigGroup>();
    if config.line.width != width {
        config.line.width = width;
        // Sharp corners where a trail turns, however thick the line.
        config.line.joints = GizmoLineJoint::Miter;
        config.line.perspective = false;
        // Overlays (goal rect, particles, bot debug) draw over the meshes.
        config.depth_bias = OVERLAY_DEPTH_BIAS;
        let (line, bias) = (config.line.clone(), config.depth_bias);
        let (fog, _) = gizmo_config.config_mut::<FogGizmos>();
        fog.line = line;
        fog.depth_bias = bias;
    }
    let (grid, _) = gizmo_config.config_mut::<GridGizmos>();
    if grid.line.width != grid_width || grid.depth_bias != look.grid_depth_bias {
        grid.line.width = grid_width;
        grid.line.perspective = false;
        grid.depth_bias = look.grid_depth_bias;
    }
}

/// The one entity drawing the walls.
#[derive(Component)]
pub struct WallMesh;

/// Spawned once at startup so no shader compiles mid-match.
fn spawn_walls(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    theme: Res<Theme>,
) {
    commands.spawn((
        WallMesh,
        Mesh3d(meshes.add(wall::empty_mesh())),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: theme.wall.bevy(),
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            ..default()
        })),
        Visibility::Hidden,
    ));
}

/// Rebuild the wall mesh when the walls, the depth or the theme change: boxes
/// going down from the plane, the arena being the roof of a building.
fn sync_walls(
    walls: Query<Ref<WallSegments>, With<Arena>>,
    look: Res<ArenaLookParams>,
    theme: Res<Theme>,
    mut entity: Query<
        (&Mesh3d, &MeshMaterial3d<StandardMaterial>, &mut Visibility),
        With<WallMesh>,
    >,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let Ok((mesh, material, mut visibility)) = entity.single_mut() else {
        return;
    };
    let Ok(segments) = walls.single() else {
        visibility.set_if_neq(Visibility::Hidden);
        return;
    };
    visibility.set_if_neq(Visibility::Inherited);
    if !(segments.is_changed() || look.is_changed() || theme.is_changed()) {
        return;
    }
    if let Some(mut material) = materials.get_mut(&material.0) {
        material.base_color = theme.wall.bevy();
    }
    let mut boxes = wall::Boxes::default();
    for seg in &segments.0 {
        boxes.leg(
            Vec2::new(seg[0], seg[1]),
            Vec2::new(seg[2], seg[3]),
            -look.wall_depth,
            0.0,
            theme.line_width,
        );
    }
    if let Some(mut mesh) = meshes.get_mut(&mesh.0) {
        boxes.write(&mut mesh);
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
