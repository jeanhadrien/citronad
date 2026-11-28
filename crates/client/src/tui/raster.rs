//! Buffer cells to the GPU: a `Rgba32Uint` image of one texel per cell, written
//! only when the `Buffer` differs from the last one sent.
//!
//! A texel is `[slot | fill << 16, fg, bg, 0]`: the glyph's atlas slot (`atlas`),
//! how the cell fills its background, and the colours as `0xRRGGBB`. The pixels
//! are made on the GPU by `grid.wgsl`, which owns the alpha rule. It comes from
//! the cell's background, never from the glyph:
//! * `Color::Reset` (the empty cell): transparent, the glyph shows alone;
//! * [`BACKING`] (`Color::Black`): a translucent dark box, for in-game text
//!   that must stay legible over bright trails;
//! * `Color::Rgb`: opaque (menus and panels).
//!
//! Do not use `Modifier::REVERSED` or blink on transparent cells: modifiers are
//! ignored, and the glyph colour is read from `fg`. A cell shows the first char
//! of its symbol.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::Color;

use super::atlas::Atlas;

/// Background of in-game text: a translucent dark box (see the module doc).
pub const BACKING: Color = Color::Black;
/// Opacity of [`BACKING`], out of 255.
const BACKING_ALPHA: f32 = 150.0;
/// Glyph colour when a cell has no explicit RGB foreground.
const DEFAULT_FG: [u8; 3] = [204, 204, 255];

/// The grid's numbers, as a resource so the workbench can edit them. A change
/// shows at once (`backing_alpha` is read by the shader, `default_fg` repacks
/// the cells). `default_fg` is shown read-only: the panel edits no `u8`.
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

/// Native cell (pixels) of the font at scale 1; a test checks the font agrees.
pub const NATIVE_CELL: (u32, u32) = (8, 16);

/// Bytes of one cell in the image.
const TEXEL: usize = 16;

/// How a cell fills its background; the values are the shader's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fill {
    Clear = 0,
    Backing = 1,
    Solid = 2,
}

impl Fill {
    fn of(bg: Color) -> Fill {
        match bg {
            BACKING => Fill::Backing,
            Color::Rgb(..) => Fill::Solid,
            _ => Fill::Clear,
        }
    }
}

fn rgb(color: Color, default: [u8; 3]) -> u32 {
    let [r, g, b] = match color {
        Color::Rgb(r, g, b) => [r, g, b],
        _ => default,
    };
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

fn pack(cell: &Cell, atlas: &mut Atlas, default_fg: [u8; 3]) -> [u8; TEXEL] {
    let fill = Fill::of(cell.bg);
    let slot = atlas.slot(cell.symbol().chars().next().unwrap_or(' '));
    let bg = if fill == Fill::Solid {
        rgb(cell.bg, default_fg)
    } else {
        0
    };
    let words = [
        u32::from(slot) | (fill as u32) << 16,
        rgb(cell.fg, default_fg),
        bg,
        0,
    ];
    let mut out = [0; TEXEL];
    for (bytes, word) in out.chunks_exact_mut(4).zip(words) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// The cells of one grid, and the image that holds them.
pub struct Cells {
    pub image: Handle<Image>,
    /// What the image shows now, and the default colour it was packed with.
    shown: Buffer,
    default_fg: [u8; 3],
}

impl Cells {
    /// Blank cells (a zeroed image shows an empty buffer) of `cols x rows`.
    pub fn new(cols: u16, rows: u16, images: &mut Assets<Image>) -> Cells {
        let image = Image::new_fill(
            Extent3d {
                width: u32::from(cols).max(1),
                height: u32::from(rows).max(1),
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0; TEXEL],
            TextureFormat::Rgba32Uint,
            RenderAssetUsages::default(),
        );
        Cells {
            image: images.add(image),
            shown: Buffer::empty(ratatui::layout::Rect::new(0, 0, cols, rows)),
            default_fg: DEFAULT_FG,
        }
    }

    /// Show `buf` (the size this was made for): write the cells that differ
    /// from the last call, and nothing at all when none does. Returns whether
    /// the image was written.
    pub fn update(
        &mut self,
        buf: &Buffer,
        atlas: &mut Atlas,
        params: &RasterParams,
        images: &mut Assets<Image>,
    ) -> bool {
        let repack = params.default_fg != self.default_fg;
        if !repack && (buf.area != self.shown.area || buf.content == self.shown.content) {
            return false;
        }
        let Some(mut image) = images.get_mut(&self.image) else {
            return false;
        };
        let Some(data) = image.data.as_mut() else {
            return false;
        };
        self.default_fg = params.default_fg;
        let cells = buf.content.iter().zip(&mut self.shown.content);
        for ((cell, shown), texel) in cells.zip(data.chunks_exact_mut(TEXEL)) {
            if repack || cell != shown {
                texel.copy_from_slice(&pack(cell, atlas, params.default_fg));
                shown.clone_from(cell);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::atlas::Atlases;

    struct Rig {
        images: Assets<Image>,
        atlases: Atlases,
        cells: Cells,
        buf: Buffer,
    }

    fn rig(cols: u16, rows: u16) -> Rig {
        let mut images = Assets::<Image>::default();
        let mut atlases = Atlases::default();
        atlases.image(1, &mut images);
        Rig {
            cells: Cells::new(cols, rows, &mut images),
            buf: Buffer::empty(ratatui::layout::Rect::new(0, 0, cols, rows)),
            images,
            atlases,
        }
    }

    impl Rig {
        fn update(&mut self, params: &RasterParams) -> bool {
            let atlas = self.atlases.get_mut(1).unwrap();
            self.cells
                .update(&self.buf, atlas, params, &mut self.images)
        }

        /// The texel of cell `i`, as its four words.
        fn texel(&self, i: usize) -> [u32; 4] {
            let data = self.images.get(&self.cells.image).unwrap().data.as_ref();
            let bytes = &data.unwrap()[i * TEXEL..][..TEXEL];
            std::array::from_fn(|w| u32::from_le_bytes(bytes[4 * w..][..4].try_into().unwrap()))
        }

        fn slot_of(&mut self, c: char) -> u32 {
            u32::from(self.atlases.get_mut(1).unwrap().slot(c))
        }
    }

    fn fill_of(texel: [u32; 4]) -> u32 {
        texel[0] >> 16
    }

    #[test]
    fn the_fill_follows_the_background() {
        let mut r = rig(3, 1);
        r.buf[(0, 0)].set_char('A');
        r.buf[(1, 0)].set_char(' ').set_bg(BACKING);
        r.buf[(2, 0)].set_char(' ').set_bg(Color::Rgb(10, 20, 30));
        assert!(r.update(&RasterParams::default()));
        assert_eq!(fill_of(r.texel(0)), Fill::Clear as u32);
        assert_eq!(fill_of(r.texel(1)), Fill::Backing as u32);
        assert_eq!(fill_of(r.texel(2)), Fill::Solid as u32);
        assert_eq!(r.texel(2)[2], 0x0a141e);
    }

    #[test]
    fn a_foreground_that_is_not_rgb_is_the_default_one() {
        let mut r = rig(2, 1);
        r.buf[(0, 0)].set_char('A').set_fg(Color::Rgb(1, 2, 3));
        r.buf[(1, 0)].set_char('A').set_fg(Color::Red);
        let params = RasterParams::default();
        r.update(&params);
        assert_eq!(r.texel(0)[1], 0x010203);
        let [dr, dg, db] = params.default_fg.map(u32::from);
        assert_eq!(r.texel(1)[1], dr << 16 | dg << 8 | db);
    }

    #[test]
    fn a_new_default_foreground_repacks_every_cell() {
        let mut r = rig(2, 1);
        r.buf[(0, 0)].set_char('A');
        let mut params = RasterParams::default();
        r.update(&params);
        params.default_fg = [9, 8, 7];
        assert!(r.update(&params));
        assert_eq!(r.texel(0)[1], 0x090807);
    }

    #[test]
    fn a_missing_glyph_shows_the_question_mark_slot() {
        let mut r = rig(2, 1);
        r.buf[(0, 0)].set_char('\u{4e2d}');
        r.buf[(1, 0)].set_char('?');
        r.update(&RasterParams::default());
        assert_eq!(r.texel(0)[0] & 0xffff, r.texel(1)[0] & 0xffff);
    }

    #[test]
    fn the_same_char_keeps_its_slot_across_cells_and_frames() {
        let mut r = rig(3, 1);
        r.buf.set_string(0, 0, "aba", ratatui::style::Style::new());
        r.update(&RasterParams::default());
        assert_eq!(r.texel(0)[0], r.texel(2)[0]);
        assert_ne!(r.texel(0)[0], r.texel(1)[0]);
        let slot = r.slot_of('a');
        assert_eq!(r.texel(0)[0] & 0xffff, slot);
    }

    #[test]
    fn an_unchanged_buffer_writes_nothing() {
        let mut r = rig(4, 2);
        let params = RasterParams::default();
        // Nothing drawn: nothing to send.
        assert!(!r.update(&params));
        r.buf.set_string(1, 1, "Hi", ratatui::style::Style::new());
        assert!(r.update(&params));
        assert!(!r.update(&params));
        r.buf[(1, 1)].set_char('o');
        assert!(r.update(&params));
    }
}
