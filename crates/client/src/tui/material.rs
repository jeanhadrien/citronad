//! The grid's materials: the cells image, the glyph atlas and the numbers
//! `grid.wgsl` reads.
//!
//! * [`GridMaterial2d`]: the screen overlay. Pixel-exact: the shader reads
//!   the atlas by framebuffer pixel, so the grid's top-left (its margin) must
//!   land on a whole window pixel.
//! * [`GridMaterial`]: a world-space name tag, an unlit quad. The atlas is
//!   sampled filtered through the mesh UV (tags are drawn smaller than their
//!   pixels).

use bevy::asset::embedded_asset;
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use bevy::shader::load_shader_library;
use bevy::sprite_render::{AlphaMode2d, Material2d, Material2dPlugin};

use super::atlas::{GUTTER, slot_cols};
use super::raster::{NATIVE_CELL, RasterParams};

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
    /// A `cols x rows` grid of font scale `k`, at `margin` window pixels.
    pub fn new(
        (cols, rows): (u16, u16),
        k: u32,
        margin: (u32, u32),
        params: &RasterParams,
    ) -> GridUniform {
        GridUniform {
            grid: UVec4::new(
                u32::from(cols),
                u32::from(rows),
                NATIVE_CELL.0 * k,
                NATIVE_CELL.1 * k,
            ),
            atlas: UVec4::new(slot_cols(k), GUTTER, margin.0, margin.1),
            look: Vec4::new(params.backing_alpha / 255.0, 0.0, 0.0, 0.0),
        }
    }

    fn restyle(&mut self, params: &RasterParams) {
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
        "embedded://tron_zero_client/tui/grid_2d.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

/// A name tag (`grid_3d.wgsl`).
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct GridMaterial {
    #[uniform(0)]
    pub uniform: GridUniform,
    #[texture(1, sample_type = "u_int")]
    pub cells: Handle<Image>,
    #[texture(2)]
    #[sampler(3)]
    pub atlas: Handle<Image>,
}

impl Material for GridMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://tron_zero_client/tui/grid_3d.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
}

/// Register the shaders and both materials, and keep them on [`RasterParams`].
pub fn add_materials(app: &mut App) {
    load_shader_library!(app, "grid.wgsl");
    embedded_asset!(app, "grid_2d.wgsl");
    embedded_asset!(app, "grid_3d.wgsl");
    app.add_plugins((
        Material2dPlugin::<GridMaterial2d>::default(),
        MaterialPlugin::<GridMaterial>::default(),
    ));
    app.add_systems(Update, apply_params);
}

/// Copy a workbench edit of [`RasterParams`] into the materials.
fn apply_params(
    params: Res<RasterParams>,
    mut overlay: ResMut<Assets<GridMaterial2d>>,
    mut tags: ResMut<Assets<GridMaterial>>,
) {
    if !params.is_changed() {
        return;
    }
    for (_, m) in overlay.iter_mut() {
        m.uniform.restyle(&params);
    }
    for (_, m) in tags.iter_mut() {
        m.uniform.restyle(&params);
    }
}
