//! The grid's 2D material: the cells image, the glyph atlas and the numbers
//! `grid.wgsl` reads.
//!
//! * [`GridMaterial2d`]: the screen overlay. Pixel-exact: the shader reads
//!   the atlas by framebuffer pixel, so the grid's top-left (its margin) must
//!   land on a whole window pixel.
//!
//! World-space 3D name tags share [`GridUniform`] and `grid.wgsl` from
//! `render/player.rs`.

use bevy::asset::embedded_asset;
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use bevy::shader::load_shader_library;
use bevy::sprite_render::{AlphaMode2d, Material2d, Material2dPlugin};

use super::atlas::{GUTTER, slot_cols};
use super::raster::RasterParams;

/// What `grid.wgsl` reads: three rows of four (WebGL2 wants 16-byte rows).
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct GridUniform {
    /// Columns, rows, cell width and height in pixels.
    grid: UVec4,
    /// Atlas slots per row, gutter, then the grid's top-left in window pixels.
    atlas: UVec4,
    /// Backing opacity (0 to 1).
    look: Vec4,
}

impl GridUniform {
    /// A `cols x rows` grid of `cell` pixels, at `margin` window pixels.
    pub fn new(
        (cols, rows): (u16, u16),
        cell: (u32, u32),
        margin: (u32, u32),
        params: &RasterParams,
    ) -> GridUniform {
        GridUniform {
            grid: UVec4::new(u32::from(cols), u32::from(rows), cell.0, cell.1),
            atlas: UVec4::new(slot_cols(cell.0), GUTTER, margin.0, margin.1),
            look: Vec4::new(params.backing_alpha / 255.0, 0.0, 0.0, 0.0),
        }
    }

    pub fn restyle(&mut self, params: &RasterParams) {
        self.look.x = params.backing_alpha / 255.0;
    }
}

/// The screen overlay (`grid_2d.wgsl`).
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct GridMaterial2d {
    #[uniform(0)]
    pub uniform: GridUniform,
    #[texture(1, sample_type = "u_int")]
    pub cells: Handle<Image>,
    #[texture(2)]
    #[sampler(3)]
    pub atlas: Handle<Image>,
}

impl Material2d for GridMaterial2d {
    fn fragment_shader() -> ShaderRef {
        "embedded://citronad_client_tui/grid_2d.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

/// Register the shaders and the 2D material, and keep it on [`RasterParams`].
pub fn add_materials(app: &mut App) {
    load_shader_library!(app, "grid.wgsl");
    embedded_asset!(app, "grid_2d.wgsl");
    app.add_plugins(Material2dPlugin::<GridMaterial2d>::default());
    app.add_systems(Update, apply_params);
}

/// Copy a workbench edit of [`RasterParams`] into the overlay material.
fn apply_params(params: Res<RasterParams>, mut overlay: ResMut<Assets<GridMaterial2d>>) {
    if !params.is_changed() {
        return;
    }
    for (_, m) in overlay.iter_mut() {
        m.uniform.restyle(&params);
    }
}
