//! A floating panel: a small character grid of its own, drawn by the same
//! shader as the screen grid from its own cells image. Used as a world-space
//! quad (rider name tags, `GridMaterial`); the quad is the caller's.

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::atlas::{Atlases, Face};
use super::material::{GridMaterial, GridUniform};
use super::raster::{Cells, RasterParams};

/// Cell height of a panel's glyphs, in image pixels: the tallest face under it
/// (crisp when the quad is drawn smaller).
pub const TAG_CELL_H: u32 = 32;

#[derive(Component)]
pub struct Panel {
    /// The cells to show; draw into it, then [`Panel::flush`].
    pub buf: Buffer,
    cells: Cells,
    atlas: Handle<Image>,
    face: Face,
}

impl Panel {
    /// A transparent panel of `cols` x `rows` cells in `face`.
    pub fn new(
        cols: u16,
        rows: u16,
        face: Face,
        images: &mut Assets<Image>,
        atlases: &mut Atlases,
    ) -> Panel {
        Panel {
            buf: Buffer::empty(Rect::new(0, 0, cols, rows)),
            cells: Cells::new(cols, rows, images),
            atlas: atlases.image(face, images),
            face,
        }
    }

    pub fn cols(&self) -> u16 {
        self.buf.area.width
    }

    pub fn face(&self) -> Face {
        self.face
    }

    /// The material that shows this panel.
    pub fn material(&self, params: &RasterParams) -> GridMaterial {
        GridMaterial {
            uniform: GridUniform::new(
                (self.cols(), self.buf.area.height),
                self.face.cell(),
                (0, 0),
                params,
            ),
            cells: self.cells.image.clone(),
            atlas: self.atlas.clone(),
        }
    }

    /// Send the cells of `buf` that changed since the last flush; nothing
    /// is written when none did.
    pub fn flush(
        &mut self,
        images: &mut Assets<Image>,
        atlases: &mut Atlases,
        params: &RasterParams,
    ) {
        if let Some(atlas) = atlases.get_mut(self.face) {
            self.cells.update(&self.buf, atlas, params, images);
        }
    }
}
