//! Arena boundary wall + faint grid rendering.
//!
//! The grid is always drawn (connected or not) so the overlay's 32x32 cell
//! highlights have a visible reference. Colors and line width come from the
//! active [`Theme`]; the geometry tunables live at the top.
//!
//! The grid is made of sprites at a negative z: gizmos (trails, riders, walls)
//! ignore depth in 2D and are always sorted after sprites, so the grid can
//! only stay behind them if it is not a gizmo itself.

use bevy::gizmos::config::{DefaultGizmoConfigGroup, GizmoConfigStore, GizmoLineJoint};
use bevy::prelude::*;
use shared::{Arena, ArenaSize, WallSegments};

use super::camera::CameraParams;
use super::fog::FogGizmos;
use super::layers::Z_GRID;
use crate::theme::Theme;
use crate::tui::UiCamera;

/// Grid line spacing in world units.
pub const GRID_STEP: f32 = 200.0;
/// Grid line thickness in world units.
pub const GRID_THICKNESS: f32 = 1.5;
/// Smallest grid step the spawn accepts (a smaller one is raised to it).
const MIN_GRID_STEP: f32 = 1.0;
/// Most grid lines per axis: a huge arena or a tiny step grows the spacing
/// instead of spawning millions of sprites.
const GRID_LINES_MAX: f32 = 400.0;

/// The arena grid's numbers, as a resource so the workbench can edit them. A
/// change respawns the grid sprites (and updates the fog shader's copy).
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

/// Register [`ArenaLookParams`], the grid spawn and its respawn on change.
pub fn add_arena(app: &mut App) {
    app.init_resource::<ArenaLookParams>();
    app.init_resource::<GridDrawn>();
    app.add_systems(Startup, spawn_grid);
    app.add_systems(Update, respawn_grid);
}

/// Marks a grid line sprite so a theme change can recolor it.
#[derive(Component)]
pub struct GridLine;

/// The arena size the grid sprites were made for.
#[derive(Resource, Default)]
struct GridDrawn(ArenaSize);

/// The grid is made for one arena size and one set of numbers; a new size
/// (the room's tuning replicates it) or new numbers replace it.
fn respawn_grid(
    mut commands: Commands,
    params: Res<ArenaLookParams>,
    theme: Res<Theme>,
    arena: Query<&ArenaSize, With<Arena>>,
    mut drawn: ResMut<GridDrawn>,
    lines: Query<Entity, With<GridLine>>,
) {
    let size = arena.single().copied().unwrap_or(drawn.0);
    let params_changed = params.is_changed() && !params.is_added();
    if !params_changed && size == drawn.0 {
        return;
    }
    drawn.0 = size;
    for line in &lines {
        commands.entity(line).despawn();
    }
    spawn_lines(&mut commands, &params, &theme, size);
}

/// Spawn the grid as thin sprites covering the default arena (the room's own
/// size replaces it when it arrives).
pub fn spawn_grid(mut commands: Commands, params: Res<ArenaLookParams>, theme: Res<Theme>) {
    spawn_lines(&mut commands, &params, &theme, ArenaSize::default());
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

fn spawn_lines(commands: &mut Commands, params: &ArenaLookParams, theme: &Theme, size: ArenaSize) {
    let (half_w, half_h) = (size.width * 0.5, size.height * 0.5);
    let color = theme.grid.bevy();
    // A step of zero would never leave the loop below.
    let (step_x, step_y) = (
        spacing(params.grid_step, size.width),
        spacing(params.grid_step, size.height),
    );
    // A non-finite or negative size draws no grid.
    if !(half_w.is_finite() && half_h.is_finite() && half_w >= 0.0 && half_h >= 0.0) {
        return;
    }
    let line = |center: Vec2, size: Vec2| {
        (
            GridLine,
            Sprite::from_color(color, size),
            Transform::from_translation(center.extend(Z_GRID)),
        )
    };
    let mut x = -half_w;
    while x <= half_w + 0.01 {
        commands.spawn(line(
            Vec2::new(x, 0.0),
            Vec2::new(params.grid_thickness, size.height),
        ));
        x += step_x;
    }
    let mut y = -half_h;
    while y <= half_h + 0.01 {
        commands.spawn(line(
            Vec2::new(0.0, y),
            Vec2::new(size.width, params.grid_thickness),
        ));
        y += step_y;
    }
}

/// Push the theme's world tokens to the renderer: clear color, grid color and
/// gizmo line style. Colors follow a theme change (and startup, since a freshly
/// inserted resource counts as changed); the line width follows every frame.
pub fn apply_world_theme(
    theme: Res<Theme>,
    camera: Res<CameraParams>,
    cameras: Query<&Camera, (With<Camera2d>, Without<UiCamera>)>,
    mut clear: ResMut<ClearColor>,
    mut grid: Query<&mut Sprite, With<GridLine>>,
    mut gizmo_config: ResMut<GizmoConfigStore>,
) {
    if theme.is_changed() {
        clear.0 = theme.background.bevy();
        let color = theme.grid.bevy();
        for mut sprite in &mut grid {
            sprite.color = color;
        }
    }
    // Gizmo widths are in viewport pixels, and an orthographic camera never
    // scales them: convert so a line keeps its world width at any zoom.
    let Some(pixels) = cameras.iter().find_map(Camera::physical_viewport_size) else {
        return;
    };
    let width = theme.line_width * pixels.y as f32 / camera.view_height;
    let (config, _) = gizmo_config.config_mut::<DefaultGizmoConfigGroup>();
    if config.line.width == width {
        return;
    }
    config.line.width = width;
    // Sharp corners where a trail turns, however thick the line.
    config.line.joints = GizmoLineJoint::Miter;
    let line = config.line.clone();
    gizmo_config.config_mut::<FogGizmos>().0.line = line;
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

    fn lines_in(world: &mut World) -> usize {
        world.query::<&GridLine>().iter(world).count()
    }

    /// The grid follows the replicated arena size: a new size replaces it, an
    /// unchanged one leaves it alone.
    #[test]
    fn the_grid_is_remade_when_the_arena_size_changes() {
        let mut world = World::new();
        world.init_resource::<ArenaLookParams>();
        world.init_resource::<GridDrawn>();
        world.init_resource::<Theme>();
        let arena = world.spawn((Arena, ArenaSize::default())).id();
        world.run_system_cached(spawn_grid).unwrap();
        let first = lines_in(&mut world);
        let size = ArenaSize::default();
        assert_eq!(
            first,
            lines(GRID_STEP, size.width) + lines(GRID_STEP, size.height)
        );
        world.run_system_cached(respawn_grid).unwrap();
        assert_eq!(lines_in(&mut world), first);

        *world.get_mut::<ArenaSize>(arena).unwrap() = ArenaSize {
            width: 1000.0,
            height: 500.0,
        };
        world.run_system_cached(respawn_grid).unwrap();
        let small = lines(GRID_STEP, 1000.0) + lines(GRID_STEP, 500.0);
        assert_ne!(small, first);
        assert_eq!(lines_in(&mut world), small);
        world.run_system_cached(respawn_grid).unwrap();
        assert_eq!(lines_in(&mut world), small);
    }
}
