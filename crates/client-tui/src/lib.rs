//! Terminal-style UI: a character grid over the whole window, drawn with
//! ratatui and shown by the GPU as one quad.
//!
//! Each frame, in [`TuiSet`] order: `Begin` follows the window size and clears
//! the frame, draw systems write their cells into [`Tui::buf`] (pure
//! `draw_*` functions on a `Buffer`), `Fx` applies the running effects
//! (`fx.rs`), `Raster` writes the cells that changed into a small image (one
//! texel per cell, `raster.rs`). Glyph masks come from an atlas filled on
//! demand (`atlas.rs`); `grid.wgsl` draws the pixels and applies the alpha
//! rule. Name tags use the same path (`panel.rs`, `material.rs`).
//!
//! Cameras (back to front): fog -2/-1, main 0, the overlay camera here (1,
//! [`OVERLAY_LAYER`]), the look preview's (2, [`LOOK_LAYER`], in `menu`) and an
//! egui camera (3) so the debug panel stays above the grid. All are
//! [`UiCamera`]: queries over "the" world camera must exclude them.

pub mod atlas;
pub mod focus;
pub mod fx;
pub mod grid;
pub mod material;
pub mod panel;
pub mod raster;
pub mod widgets;

use bevy::camera::ClearColorConfig;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::sprite_render::MeshMaterial2d;
use bevy::window::PrimaryWindow;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color as RatatuiColor;

use atlas::Atlases;
use client_core::theme::Rgb;
use grid::Grid;
use material::{GridMaterial2d, GridUniform};
use raster::Cells;

/// Convert a theme [`Rgb`] into a ratatui color (keeps `theme` free of ratatui).
pub fn rgb(c: Rgb) -> RatatuiColor {
    RatatuiColor::Rgb(c.0, c.1, c.2)
}

/// Render layer of the overlay camera and the grid quad (the fog uses 1
/// and 2).
pub const OVERLAY_LAYER: usize = 3;
/// Render layer of the look preview: its camera, rider and trail, and the
/// world's light (a light only shines on the layers it is on).
pub const LOOK_LAYER: usize = 4;

/// The overlay, look preview and egui cameras: not the world camera.
#[derive(Component)]
pub struct UiCamera;

/// The ordered stages of a frame; draw systems go in [`TuiDrawSet`] inside
/// `Draw`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuiSet {
    Begin,
    Draw,
    Fx,
    Raster,
}

/// Ordered draw passes inside [`TuiSet::Draw`] so overlays paint over each
/// other deterministically without importing each other's system functions.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuiDrawSet {
    Chat,
    Round,
    Hud,
    Tutorial,
    Scoreboard,
    Death,
    Menu,
}

/// The frame being drawn and what is needed to show it.
#[derive(Resource, Default)]
pub struct Tui {
    /// Cells of this frame; empty cells are transparent.
    pub buf: Buffer,
    grid: Option<Grid>,
    cells: Option<Cells>,
    /// Window size (physical pixels) and scale factor the grid was fitted to.
    win: (u32, u32),
    scale: f32,
}

impl Tui {
    /// The drawable area (the whole grid).
    pub fn area(&self) -> Rect {
        self.buf.area
    }

    /// The cell under a cursor or touch position (physical window pixels).
    pub fn cell_at(&self, px: Vec2) -> Option<(u16, u16)> {
        self.grid?.cell_at(px)
    }

    /// Corner and size of `r` in physical window pixels (see [`Grid::pixel_rect`]).
    pub fn pixel_rect(&self, r: Rect) -> Option<(UVec2, UVec2)> {
        Some(self.grid?.pixel_rect(r))
    }
}

/// The quad that shows the grid.
#[derive(Component)]
struct GridQuad;

pub fn add_tui(app: &mut App) {
    app.init_resource::<Tui>();
    app.init_resource::<raster::RasterParams>();
    app.init_resource::<focus::MenuParams>();
    grid::add_grid(app);
    fx::add_fx(app);
    atlas::add_atlases(app);
    material::add_materials(app);
    app.configure_sets(
        Update,
        (TuiSet::Begin, TuiSet::Draw, TuiSet::Fx, TuiSet::Raster).chain(),
    );
    app.configure_sets(
        Update,
        (
            TuiDrawSet::Chat,
            TuiDrawSet::Round,
            TuiDrawSet::Hud,
            TuiDrawSet::Tutorial,
            TuiDrawSet::Scoreboard,
            TuiDrawSet::Death,
            TuiDrawSet::Menu,
        )
            .chain()
            .in_set(TuiSet::Draw),
    );
    app.add_systems(Startup, spawn_cameras);
    app.add_systems(Update, begin.in_set(TuiSet::Begin));
    app.add_systems(Update, paint.in_set(TuiSet::Raster));
    if !client_core::platform::IS_WEB {
        app.add_systems(Update, limit_window);
    }
}

/// Keep the window big enough for the min grid at the smallest face (desktop:
/// a browser canvas follows its page). Written only when it differs, so the
/// window doesn't count as changed every frame.
fn limit_window(
    mut window: Query<&mut Window, With<PrimaryWindow>>,
    params: Res<grid::GridParams>,
) {
    let Ok(mut window) = window.single_mut() else {
        return;
    };
    let (w, h) = atlas::ladder()[0].cell();
    let (cols, rows) = params.min();
    let min = (Vec2::new((cols * w) as f32, (rows * h) as f32) / window.scale_factor()).ceil();
    let limits = window.resize_constraints;
    if (limits.min_width, limits.min_height) != (min.x, min.y) {
        window.resize_constraints.min_width = min.x;
        window.resize_constraints.min_height = min.y;
    }
}

fn spawn_cameras(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GridMaterial2d>>,
    mut atlases: ResMut<Atlases>,
    params: Res<raster::RasterParams>,
) {
    commands.spawn((
        UiCamera,
        Camera2d,
        Camera {
            order: 1,
            clear_color: ClearColorConfig::None,
            ..default()
        },
        RenderLayers::layer(OVERLAY_LAYER),
    ));
    // Real images from the start: `begin` swaps them when a grid fits.
    let cells = Cells::new(1, 1, &mut images);
    let face = atlas::ladder()[0];
    let material = GridMaterial2d {
        uniform: GridUniform::new((1, 1), face.cell(), (0, 0), &params),
        cells: cells.image,
        atlas: atlases.image(face, &mut images),
    };
    commands.spawn((
        GridQuad,
        Mesh2d(meshes.add(Rectangle::new(1.0, 1.0))),
        MeshMaterial2d(materials.add(material)),
        RenderLayers::layer(OVERLAY_LAYER),
        Visibility::Hidden,
    ));
}

/// Follow the window: rebuild the grid and its cells when the grid changes,
/// and place the quad whenever the window size or scale factor does (a 1 px
/// resize keeps the grid but moves the margin), then clear the frame.
// Bevy injects each resource as its own parameter; the count is structural.
fn begin(
    mut tui: ResMut<Tui>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut quad: Query<
        (
            &MeshMaterial2d<GridMaterial2d>,
            &mut Transform,
            &mut Visibility,
        ),
        With<GridQuad>,
    >,
    panels: Query<&panel::Panel>,
    mut materials: ResMut<Assets<GridMaterial2d>>,
    mut images: ResMut<Assets<Image>>,
    mut atlases: ResMut<Atlases>,
    params: Res<grid::GridParams>,
    interface: Res<grid::InterfaceScale>,
    raster: Res<raster::RasterParams>,
) {
    let Ok(window) = window.single() else {
        return;
    };
    let win = (window.physical_width(), window.physical_height());
    let scale = window.scale_factor();
    let target = params.ref_cell_h * scale * interface.factor();
    let grid = Grid::fit(win, target, params.min(), atlas::ladder());
    let rebuilt = grid != tui.grid;
    if rebuilt && let Some(grid) = grid {
        atlases.retain(|f| f == grid.face || panels.iter().any(|p| p.face() == f));
    }
    if rebuilt || (win, scale) != (tui.win, tui.scale) {
        let Ok((material, mut at, mut visibility)) = quad.single_mut() else {
            return;
        };
        tui.win = win;
        tui.scale = scale;
        if rebuilt {
            tui.grid = grid;
            tui.cells = grid.map(|g| Cells::new(g.cols, g.rows, &mut images));
            tui.buf = grid.map_or_else(Buffer::default, |g| {
                Buffer::empty(Rect::new(0, 0, g.cols, g.rows))
            });
        }
        *visibility = if grid.is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if let (Some(grid), Some(cells)) = (grid, &tui.cells)
            && let Some(mut material) = materials.get_mut(&material.0)
        {
            if rebuilt {
                material.cells = cells.image.clone();
                material.atlas = atlases.image(grid.face, &mut images);
            }
            material.uniform =
                GridUniform::new((grid.cols, grid.rows), grid.cell, grid.margin, &raster);
            let (w, h) = grid.size_px();
            // Pixel-exact: the top-left corner lands on a whole window pixel.
            let left = -(win.0 as f32) / 2.0 + grid.margin.0 as f32;
            let top = win.1 as f32 / 2.0 - grid.margin.1 as f32;
            at.scale = Vec3::new(w as f32 / scale, h as f32 / scale, 1.0);
            at.translation = Vec3::new(
                (left + w as f32 / 2.0) / scale,
                (top - h as f32 / 2.0) / scale,
                0.0,
            );
        }
    }
    tui.buf.reset();
}

/// Write what changed into the cells image, or do nothing if nothing did.
fn paint(
    mut tui: ResMut<Tui>,
    mut images: ResMut<Assets<Image>>,
    mut atlases: ResMut<Atlases>,
    params: Res<raster::RasterParams>,
) {
    let Tui {
        buf, cells, grid, ..
    } = &mut *tui;
    if let (Some(cells), Some(grid)) = (cells, grid)
        && let Some(atlas) = atlases.get_mut(grid.face)
    {
        cells.update(buf, atlas, &params, &mut images);
    }
}
