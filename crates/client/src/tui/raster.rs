//! Buffer cells to RGBA pixels, only for the cells that changed.
//!
//! `soft_ratatui` draws cells into an RGB pixmap with the embedded font. This
//! module adds what it lacks: a diff against the last painted frame, a `?` for
//! glyphs the font has not, and per-cell alpha for the RGBA image.
//!
//! Alpha comes from the cell's background, never from the pixels:
//! * `Color::Reset` (the empty cell): transparent, the glyph shows alone;
//! * [`BACKING`] (`Color::Black`): a translucent dark box, for in-game text
//!   that must stay legible over bright trails;
//! * `Color::Rgb`: opaque (menus and panels).
//!
//! Do not use `Modifier::REVERSED` or blink on transparent cells: the alpha
//! maths below reads the glyph colour from `fg`.

use bevy::prelude::{Reflect, Resource};
use ratatui::backend::Backend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::Color;
use soft_ratatui::rusttype::Font;
use soft_ratatui::{EmbeddedTTF, SoftBackend};

use super::grid::Grid;

/// Terminus TTF (SIL OFL 1.1, licence next to it). Its outlines are traced
/// from the bitmaps, so sizes that are multiples of 16 px stay sharp.
static FONT: &[u8] = include_bytes!("../../assets/fonts/TerminusTTF.ttf");
/// Font size in pixels at scale 1 (an 8x16 cell).
const FONT_PX: u32 = 16;
/// Background of in-game text: a translucent dark box (see the module doc).
pub const BACKING: Color = Color::Black;
/// Opacity of [`BACKING`], out of 255.
const BACKING_ALPHA: f32 = 150.0;
/// Glyph colour when a cell has no explicit RGB foreground.
const DEFAULT_FG: [u8; 3] = [204, 204, 255];

/// The rasteriser's numbers, as a resource so the workbench can edit them. A
/// change shows on the cells painted from then on (not on a cell that stays
/// as it is). `default_fg` is shown read-only: the panel edits no `u8`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct RasterParams {
    #[reflect(@0.0..=255.0)]
    pub backing_alpha: f32,
    pub default_fg: [u8; 3],
}

impl Default for RasterParams {
    fn default() -> Self {
        RasterParams {
            backing_alpha: BACKING_ALPHA,
            default_fg: DEFAULT_FG,
        }
    }
}

fn font() -> Font<'static> {
    // The bytes are embedded and checked by the tests.
    #[expect(clippy::expect_used, reason = "embedded font, checked by a test")]
    Font::try_from_bytes(FONT).expect("embedded font parses")
}

/// Native cell (pixels) of the font at scale 1; a test checks the font agrees.
pub const NATIVE_CELL: (u32, u32) = (8, 16);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fill {
    Clear,
    Backing,
    Solid,
}

impl Fill {
    fn of(bg: Color) -> Fill {
        match bg {
            Color::Reset => Fill::Clear,
            BACKING => Fill::Backing,
            _ => Fill::Solid,
        }
    }
}

fn rgb(color: Color, default_fg: [u8; 3]) -> [u8; 3] {
    match color {
        Color::Rgb(r, g, b) => [r, g, b],
        _ => default_fg,
    }
}

/// A changed cell: position and the cell as the draw code wrote it.
pub type Dirty = (u16, u16, Cell);

pub struct Raster {
    backend: SoftBackend<EmbeddedTTF>,
    /// What the pixels show now.
    shown: Buffer,
}

impl Raster {
    pub fn new(grid: &Grid) -> Raster {
        let backend = SoftBackend::<EmbeddedTTF>::new(
            grid.cols,
            grid.rows,
            FONT_PX * grid.k,
            font(),
            None,
            None,
        );
        Raster {
            shown: Buffer::empty(backend.buffer.area),
            backend,
        }
    }

    /// Pixel size of the image `paint` fills.
    pub fn size_px(&self) -> (usize, usize) {
        (
            self.backend.get_pixmap_width(),
            self.backend.get_pixmap_height(),
        )
    }

    /// The cells of `frame` that differ from what is shown. Glyphs the font
    /// lacks are replaced by `?` in `frame` first. Empty: nothing to upload.
    pub fn diff(&self, frame: &mut Buffer) -> Vec<Dirty> {
        let font = &self.backend.raster_backend.font_regular;
        for cell in &mut frame.content {
            if !cell.symbol().is_ascii() && cell.symbol().chars().any(|c| font.glyph(c).id().0 == 0)
            {
                cell.set_symbol("?");
            }
        }
        self.shown
            .diff(frame)
            .into_iter()
            .map(|(x, y, cell)| (x, y, cell.clone()))
            .collect()
    }

    /// Rasterise `dirty` into `rgba` (the image data, `size_px` wide, 4 bytes
    /// per pixel, zeroed at the start).
    pub fn paint(&mut self, dirty: &[Dirty], rgba: &mut [u8], params: &RasterParams) {
        // The backend knows nothing of alpha: it gets the glyph over black.
        let drawn: Vec<Dirty> = dirty
            .iter()
            .map(|(x, y, cell)| {
                let mut c = cell.clone();
                if Fill::of(cell.bg) != Fill::Solid {
                    c.bg = Color::Rgb(0, 0, 0);
                    let [r, g, b] = rgb(cell.fg, params.default_fg);
                    c.fg = Color::Rgb(r, g, b);
                }
                (*x, *y, c)
            })
            .collect();
        // Infallible backend.
        let _ = self
            .backend
            .draw(drawn.iter().map(|(x, y, cell)| (*x, *y, cell)));
        for (x, y, cell) in dirty {
            self.blit(*x, *y, cell, rgba, params);
            self.shown[(*x, *y)] = cell.clone();
        }
    }

    /// Copy one cell's pixels from the RGB pixmap to RGBA, adding alpha.
    fn blit(&self, x: u16, y: u16, cell: &Cell, rgba: &mut [u8], params: &RasterParams) {
        let (cw, ch) = (self.backend.char_width, self.backend.char_height);
        let width = self.backend.get_pixmap_width();
        let pixmap = self.backend.get_pixmap_data();
        let fill = Fill::of(cell.bg);
        let fg = rgb(cell.fg, params.default_fg);
        // Glyph coverage is read from the brightest foreground channel.
        let key = (0..3).max_by_key(|&i| fg[i]).unwrap_or(0);
        let backing = if fill == Fill::Backing {
            params.backing_alpha / 255.0
        } else {
            0.0
        };
        for py in y as usize * ch..(y as usize + 1) * ch {
            for px in x as usize * cw..(x as usize + 1) * cw {
                let src = 3 * (py * width + px);
                let p = &pixmap[src..src + 3];
                let out = &mut rgba[4 * (py * width + px)..][..4];
                if fill == Fill::Solid {
                    out.copy_from_slice(&[p[0], p[1], p[2], 255]);
                    continue;
                }
                // Glyph pixels are `fg * cov` over the black the backend used.
                let cov = if fg[key] == 0 {
                    0.0
                } else {
                    (f32::from(p[key]) / f32::from(fg[key])).min(1.0)
                };
                let alpha = cov + (1.0 - cov) * backing;
                for i in 0..3 {
                    out[i] = if alpha > 0.0 {
                        (cov * f32::from(fg[i]) / alpha).round() as u8
                    } else {
                        0
                    };
                }
                out[3] = (alpha * 255.0).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(raster: &Raster) -> Buffer {
        Buffer::empty(raster.backend.buffer.area)
    }

    fn alphas(raster: &Raster, rgba: &[u8], x: u16, y: u16) -> Vec<u8> {
        let (cw, ch) = (raster.backend.char_width, raster.backend.char_height);
        let width = raster.size_px().0;
        let mut out = vec![];
        for py in y as usize * ch..(y as usize + 1) * ch {
            for px in x as usize * cw..(x as usize + 1) * cw {
                out.push(rgba[4 * (py * width + px) + 3]);
            }
        }
        out
    }

    fn setup(cols: u16, rows: u16) -> (Raster, Vec<u8>) {
        let raster = Raster::new(&Grid {
            cols,
            rows,
            k: 1,
            cell: NATIVE_CELL,
            margin: (0, 0),
        });
        let (w, h) = raster.size_px();
        (raster, vec![0; w * h * 4])
    }

    #[test]
    fn the_font_cell_is_eight_by_sixteen_at_every_scale() {
        let b = SoftBackend::<EmbeddedTTF>::new(1, 1, FONT_PX, font(), None, None);
        assert_eq!((b.char_width as u32, b.char_height as u32), NATIVE_CELL);
        for k in 1..=3 {
            let b = SoftBackend::<EmbeddedTTF>::new(1, 1, FONT_PX * k, font(), None, None);
            assert_eq!((b.char_width as u32, b.char_height as u32), (8 * k, 16 * k));
        }
    }

    #[test]
    fn only_changed_cells_are_painted() {
        let (mut raster, mut rgba) = setup(10, 3);
        let mut buf = frame(&raster);
        assert!(raster.diff(&mut buf).is_empty());

        buf.set_string(1, 1, "Hi", ratatui::style::Style::new());
        let dirty = raster.diff(&mut buf);
        assert_eq!(dirty.len(), 2);
        raster.paint(&dirty, &mut rgba, &RasterParams::default());
        assert!(raster.diff(&mut buf).is_empty());

        buf[(1, 1)].set_char('o');
        assert_eq!(raster.diff(&mut buf).len(), 1);
    }

    #[test]
    fn missing_glyphs_become_a_question_mark() {
        let (raster, _) = setup(4, 1);
        let mut buf = frame(&raster);
        buf[(0, 0)].set_symbol("\u{4e2d}");
        buf[(1, 0)].set_symbol("\u{2593}");
        raster.diff(&mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "?");
        assert_eq!(buf[(1, 0)].symbol(), "\u{2593}");
    }

    #[test]
    fn alpha_follows_the_cell_background() {
        let (mut raster, mut rgba) = setup(3, 1);
        let mut buf = frame(&raster);
        let white = Color::Rgb(255, 255, 255);
        // Clear: glyph only. Backing: glyph over a translucent box.
        // Solid: everything opaque.
        buf[(0, 0)].set_char('\u{2588}').set_fg(white);
        buf[(1, 0)].set_char(' ').set_bg(BACKING);
        buf[(2, 0)].set_char(' ').set_bg(Color::Rgb(10, 20, 30));
        let dirty = raster.diff(&mut buf);
        raster.paint(&dirty, &mut rgba, &RasterParams::default());

        // A full block is solid glyph: opaque white.
        assert!(alphas(&raster, &rgba, 0, 0).iter().all(|&a| a == 255));
        assert_eq!(&rgba[..4], &[255, 255, 255, 255]);
        let backing = alphas(&raster, &rgba, 1, 0);
        assert!(backing.iter().all(|&a| a == BACKING_ALPHA as u8));
        assert!(alphas(&raster, &rgba, 2, 0).iter().all(|&a| a == 255));
    }

    #[test]
    fn empty_cells_stay_transparent_and_text_is_partly_opaque() {
        let (mut raster, mut rgba) = setup(3, 1);
        let mut buf = frame(&raster);
        buf[(1, 0)].set_char('A').set_fg(Color::Rgb(0, 255, 204));
        let dirty = raster.diff(&mut buf);
        raster.paint(&dirty, &mut rgba, &RasterParams::default());
        assert!(alphas(&raster, &rgba, 0, 0).iter().all(|&a| a == 0));
        let a = alphas(&raster, &rgba, 1, 0);
        assert!(a.iter().any(|&a| a > 0) && a.contains(&0));
    }
}
