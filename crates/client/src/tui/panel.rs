//! A floating panel: a small character grid of its own, rasterised with the
//! same code as the screen grid into its own image. Used as a world-space
//! sprite (rider name tags); the sprite is the caller's.

use bevy::image::ImageSampler;
use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::grid::Grid;
use super::raster::{NATIVE_CELL, Raster};

/// Font scale of a panel's image (crisp when the sprite is drawn smaller).
const K: u32 = 2;

#[derive(Component)]
pub struct Panel {
    /// The cells to show; draw into it, then [`Panel::flush`].
    pub buf: Buffer,
    pub image: Handle<Image>,
    raster: Raster,
}

impl Panel {
    /// A transparent panel of `cols` x `rows` cells.
    pub fn new(cols: u16, rows: u16, images: &mut Assets<Image>) -> Panel {
        let cell = NATIVE_CELL;
        let grid = Grid {
            cols,
            rows,
            k: K,
            cell: (cell.0 * K, cell.1 * K),
            margin: (0, 0),
        };
        let raster = Raster::new(&grid);
        let (w, h) = raster.size_px();
        // Drawn smaller than its pixels: linear sampling, not nearest, which
        // would drop rows.
        let mut image = super::blank(w as u32, h as u32);
        image.sampler = ImageSampler::linear();
        Panel {
            buf: Buffer::empty(Rect::new(0, 0, cols, rows)),
            image: images.add(image),
            raster,
        }
    }

    pub fn cols(&self) -> u16 {
        self.buf.area.width
    }

    /// Paint the cells of `buf` that changed since the last flush; nothing
    /// is uploaded when none did.
    pub fn flush(&mut self, images: &mut Assets<Image>) {
        let dirty = self.raster.diff(&mut self.buf);
        if dirty.is_empty() {
            return;
        }
        if let Some(mut image) = images.get_mut(&self.image)
            && let Some(data) = image.data.as_mut()
        {
            self.raster.paint(&dirty, data);
        }
    }
}
