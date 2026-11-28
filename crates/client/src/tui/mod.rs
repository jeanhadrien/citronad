//! Terminal-style UI: a character grid over the whole window, drawn with
//! ratatui and shown as one sprite.
//!
//! Each frame, in [`TuiSet`] order: `Begin` follows the window size and clears
//! the frame, draw systems write their cells into [`Tui::buf`] (pure
//! `draw_*` functions on a `Buffer`), `Fx` applies the running effects
//! (`fx.rs`), `Raster` paints only the cells that
//! changed and uploads the image when something did.
//!
//! Cameras (back to front): fog -2/-1, main 0, the overlay camera here (1,
//! [`OVERLAY_LAYER`]), the look preview's (2, [`LOOK_LAYER`], in `menu`) and an
//! egui camera (3) so the debug panel stays above the grid. All are
//! [`UiCamera`]: queries over "the" world camera must exclude them.

pub mod focus;
pub mod fx;
pub mod grid;
pub mod panel;
pub mod raster;
pub mod widgets;

use bevy::asset::RenderAssetUsages;
use bevy::camera::ClearColorConfig;
use bevy::camera::visibility::RenderLayers;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::PrimaryWindow;
use bevy_egui::{EguiGlobalSettings, PrimaryEguiContext};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use grid::Grid;
use raster::Raster;

/// Render layer of the overlay camera and the grid sprite (the fog uses 1
/// and 2).
pub const OVERLAY_LAYER: usize = 3;
/// Render layer of the look preview: its camera, rider and trail, and the
/// world's light (a light only shines on the layers it is on).
pub const LOOK_LAYER: usize = 4;

/// The overlay, look preview and egui cameras: not the world camera.
#[derive(Component)]
pub struct UiCamera;

/// The ordered stages of a frame; draw systems go in `Draw`. Systems that
/// paint over the same cells must be ordered among themselves.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuiSet {
    Begin,
    Draw,
    Fx,
    Raster,
}

/// The frame being drawn and what is needed to show it.
#[derive(Resource, Default)]
pub struct Tui {
    /// Cells of this frame; empty cells are transparent.
    pub buf: Buffer,
    grid: Option<Grid>,
    raster: Option<Raster>,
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

#[derive(Component)]
struct GridSprite;

pub fn add_tui(app: &mut App) {
    // The first camera would otherwise get egui, under the grid.
    // Absorb: a click or key egui takes (workbench, debug panel) must not also
    // reach the menu and the turns. Input systems run after
    // `EguiPreUpdateSet::ProcessInput` for it to apply.
    app.insert_resource(EguiGlobalSettings {
        auto_create_primary_context: false,
        enable_absorb_bevy_input_system: true,
        ..default()
    });
    app.init_resource::<Tui>();
    app.init_resource::<raster::RasterParams>();
    grid::add_grid(app);
    fx::add_fx(app);
    app.configure_sets(
        Update,
        (TuiSet::Begin, TuiSet::Draw, TuiSet::Fx, TuiSet::Raster).chain(),
    );
    app.add_systems(Startup, spawn_cameras);
    app.add_systems(Update, begin.in_set(TuiSet::Begin));
    app.add_systems(Update, paint.in_set(TuiSet::Raster));
}

fn spawn_cameras(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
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
    commands.spawn((
        UiCamera,
        Camera2d,
        Camera {
            order: 3,
            clear_color: ClearColorConfig::None,
            ..default()
        },
        RenderLayers::none(),
        PrimaryEguiContext,
    ));
    commands.spawn((
        GridSprite,
        Sprite::from_image(images.add(blank(1, 1))),
        RenderLayers::layer(OVERLAY_LAYER),
        Visibility::Hidden,
    ));
}

/// A transparent image the grid is painted into. Both worlds keep the data:
/// it is edited on the CPU and uploaded whole when it changes.
pub(crate) fn blank(w: u32, h: u32) -> Image {
    let mut image = Image::new_fill(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::nearest();
    image
}

/// Follow the window: rebuild the grid and image when the grid changes, and
/// place the sprite whenever the window size or scale factor does (a 1 px
/// resize keeps the grid but moves the margin), then clear the frame.
fn begin(
    mut tui: ResMut<Tui>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut sprite: Query<(&mut Sprite, &mut Transform, &mut Visibility), With<GridSprite>>,
    mut images: ResMut<Assets<Image>>,
    params: Res<grid::GridParams>,
) {
    let Ok(window) = window.single() else {
        return;
    };
    let win = (window.physical_width(), window.physical_height());
    let scale = window.scale_factor();
    let grid = Grid::fit(win, raster::NATIVE_CELL, params.min());
    let rebuilt = grid != tui.grid;
    if rebuilt || (win, scale) != (tui.win, tui.scale) {
        let Ok((mut sprite, mut at, mut visibility)) = sprite.single_mut() else {
            return;
        };
        tui.win = win;
        tui.scale = scale;
        if rebuilt {
            tui.grid = grid;
            tui.raster = grid.as_ref().map(Raster::new);
            tui.buf = grid.map_or_else(Buffer::default, |g| {
                Buffer::empty(Rect::new(0, 0, g.cols, g.rows))
            });
        }
        *visibility = if grid.is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if let (Some(grid), Some(raster)) = (grid, &tui.raster) {
            let (w, h) = raster.size_px();
            if rebuilt && let Some(mut image) = images.get_mut(sprite.image.id()) {
                *image = blank(w as u32, h as u32);
            }
            // Pixel-exact: the top-left corner lands on a whole window pixel.
            let left = -(win.0 as f32) / 2.0 + grid.margin.0 as f32;
            let top = win.1 as f32 / 2.0 - grid.margin.1 as f32;
            sprite.custom_size = Some(Vec2::new(w as f32, h as f32) / scale);
            at.translation = Vec3::new(
                (left + w as f32 / 2.0) / scale,
                (top - h as f32 / 2.0) / scale,
                0.0,
            );
        }
    }
    tui.buf.reset();
}

/// Paint what changed and upload the image, or do nothing if nothing did.
fn paint(
    mut tui: ResMut<Tui>,
    sprite: Query<&Sprite, With<GridSprite>>,
    mut images: ResMut<Assets<Image>>,
    params: Res<raster::RasterParams>,
) {
    let Tui { buf, raster, .. } = &mut *tui;
    let Some(raster) = raster else {
        return;
    };
    let dirty = raster.diff(buf);
    if dirty.is_empty() {
        return;
    }
    let Ok(sprite) = sprite.single() else {
        return;
    };
    // shortcut: the whole texture is uploaded on change; write only the
    // dirty row bands if a profile on wasm shows it matters.
    let Some(mut image) = images.get_mut(&sprite.image) else {
        return;
    };
    if let Some(data) = image.data.as_mut() {
        raster.paint(&dirty, data, &params);
    }
}
