//! A floating panel: a small character grid of its own, drawn by the same
//! shader as the screen grid from its own cells image. Used as a world-space
//! quad (rider name tags, `GridMaterial`); the quad is the caller's.

use bevy::prelude::*;
use client_core::theme::Rgb;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use super::atlas::{Atlases, Face};
use super::material::GridUniform;
use super::raster::{Cells, RasterParams};
use super::rgb;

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

    /// Uniform values for the grid shader showing this panel.
    pub fn uniform(&self, params: &RasterParams) -> GridUniform {
        GridUniform::new(
            (self.cols(), self.buf.area.height),
            self.face.cell(),
            (0, 0),
            params,
        )
    }

    pub fn cells_image(&self) -> Handle<Image> {
        self.cells.image.clone()
    }

    pub fn atlas_image(&self) -> Handle<Image> {
        self.atlas.clone()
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

    /// Cell width of a single-line string (at least 1).
    pub fn text_cols(text: &str) -> u16 {
        Line::from(text).width().max(1) as u16
    }

    /// Clear `buf` and write `text` in `fg` across its first row.
    pub fn set_text(&mut self, text: &str, fg: Rgb) {
        draw_line(&mut self.buf, text, fg);
    }
}

fn draw_line(buf: &mut Buffer, text: &str, fg: Rgb) {
    buf.reset();
    buf.set_string(0, 0, text, Style::new().fg(rgb(fg)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color as Tint;

    #[test]
    fn the_name_fills_the_tag_in_its_colour() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        buf.set_string(0, 0, "old", Style::new());
        draw_line(&mut buf, "jh", Rgb(1, 2, 3));
        assert_eq!(buf[(0, 0)].symbol(), "j");
        assert_eq!(buf[(1, 0)].fg, Tint::Rgb(1, 2, 3));
        assert_eq!(buf[(2, 0)].symbol(), " ");
    }
}
