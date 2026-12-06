//! Glyph masks for the grid shader (`grid.wgsl`): one `R8` atlas per [`Face`],
//! filled on demand from the embedded font's bitmap strikes.
//!
//! Every mask is 0 or 255: glyphs come from the font's hand-drawn 1-bit
//! strikes, enlarged by whole multiples only, so text is pixel-sharp at every
//! size. A slot is one cell plus a 1 px gutter right and below (the name tags
//! sample the atlas filtered). Slot 0 is blank, slot 1 is `?`: a glyph the
//! font lacks, or one that no longer fits, shows as `?`. The image never
//! changes size, so the bind groups that hold it stay valid; the glyphs drawn
//! since the last [`Atlases::flush`] are written in one go.

use ab_glyph::{Font as _, FontRef, GlyphImageFormat};
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::sync::LazyLock;
use tracing::warn;

/// Terminus TTF (SIL OFL 1.1, licence next to it). Its outlines are not used:
/// they don't sit on the pixel grid. Its embedded bitmap strikes are.
static FONT_BYTES: &[u8] = include_bytes!("../../client/assets/fonts/TerminusTTF.ttf");
static FONT: LazyLock<FontRef<'static>> = LazyLock::new(|| {
    // The bytes are embedded and checked by the tests.
    #[expect(clippy::expect_used, reason = "embedded font, checked by a test")]
    FontRef::try_from_slice(FONT_BYTES).expect("embedded font parses")
});

/// Side of an atlas image, in pixels: what WebGL2 guarantees at least.
const ATLAS_PX: u32 = 2048;
/// Tallest cell of the ladder: an atlas keeps at least 8 rows of slots.
const MAX_CELL_H: u32 = ATLAS_PX / 8;
/// Empty pixels right of and below each slot.
pub const GUTTER: u32 = 1;
/// The blank slot and the `?` slot.
const BLANK: u16 = 0;
const QUESTION: u16 = 1;
/// The glyph that measures a strike: it fills its cell.
const FULL_BLOCK: char = '\u{2588}';

/// One bitmap strike of the font.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Strike {
    ppem: u16,
    /// Cell size in pixels.
    cell: (u32, u32),
    /// Rows from the cell's top to the baseline.
    ascent: i32,
}

/// A font size: a strike, each of its pixels drawn `mult` x `mult`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    strike: Strike,
    mult: u32,
}

impl Face {
    /// Cell size in pixels.
    pub fn cell(&self) -> (u32, u32) {
        (
            self.strike.cell.0 * self.mult,
            self.strike.cell.1 * self.mult,
        )
    }
}

/// The font's strikes, measured on the full block, by ascending size.
static STRIKES: LazyLock<Vec<Strike>> = LazyLock::new(|| {
    let block = FONT.glyph_id(FULL_BLOCK);
    let mut strikes: Vec<Strike> = (1..=u16::from(u8::MAX))
        .filter_map(|ppem| FONT.glyph_raster_image2(block, ppem))
        .map(|img| Strike {
            ppem: img.pixels_per_em,
            cell: (u32::from(img.width), u32::from(img.height)),
            ascent: img.origin.y as i32 + i32::from(img.height),
        })
        .collect();
    strikes.sort_by_key(|s| (s.cell.1, s.cell.0, s.ppem));
    strikes.dedup();
    strikes
});

/// Every face, by ascending cell height. At an equal height the larger strike
/// (the finer drawing) wins over a multiple of a smaller one.
static LADDER: LazyLock<Vec<Face>> = LazyLock::new(|| {
    let mut faces: Vec<Face> = STRIKES
        .iter()
        .flat_map(|&strike| {
            (1..)
                .map(move |mult| Face { strike, mult })
                .take_while(|f| f.cell().1 <= MAX_CELL_H)
        })
        .collect();
    faces.sort_by_key(|f| (f.cell().1, f.mult));
    faces.dedup_by_key(|f| f.cell().1);
    faces
});

/// The faces the grid can use, by ascending cell height. Never empty.
pub fn ladder() -> &'static [Face] {
    &LADDER
}

/// The tallest face at most `h` pixels tall, else the smallest.
pub fn face_at_most(h: u32) -> Face {
    let ladder = ladder();
    ladder
        .iter()
        .rfind(|f| f.cell().1 <= h)
        .copied()
        .unwrap_or(ladder[0])
}

/// Slots per atlas row for cells `cell_w` wide.
pub fn slot_cols(cell_w: u32) -> u32 {
    ATLAS_PX / (cell_w + GUTTER)
}

/// Slots in an atlas of `cell` (the ones past `u16` are never used).
fn capacity(cell: (u32, u32)) -> u32 {
    let rows = ATLAS_PX / (cell.1 + GUTTER);
    (slot_cols(cell.0) * rows).min(u32::from(u16::MAX))
}

/// One face's glyph slots.
pub struct Atlas {
    pub image: Handle<Image>,
    face: Face,
    slots: HashMap<char, u16>,
    next: u16,
    cap: u32,
    /// Glyphs given a slot, not yet in the image: (slot, one cell of coverage).
    pending: Vec<(u16, Vec<u8>)>,
    full: bool,
}

impl Atlas {
    fn new(face: Face, image: Handle<Image>, cap: u32) -> Atlas {
        let mut atlas = Atlas {
            image,
            face,
            slots: HashMap::default(),
            next: QUESTION + 1,
            cap,
            pending: vec![],
            full: false,
        };
        atlas.pending.push((QUESTION, atlas.render('?')));
        atlas
    }

    /// The slot that shows `c`: drawn now if it is new.
    pub fn slot(&mut self, c: char) -> u16 {
        match c {
            ' ' => return BLANK,
            '?' => return QUESTION,
            _ => {}
        }
        if let Some(&slot) = self.slots.get(&c) {
            return slot;
        }
        if FONT.glyph_id(c).0 == 0 {
            return QUESTION;
        }
        if u32::from(self.next) >= self.cap {
            if !self.full {
                self.full = true;
                let (w, h) = self.face.cell();
                warn!("glyph atlas ({w}x{h}) is full: new glyphs show as ?");
            }
            return QUESTION;
        }
        let mask = self.render(c);
        // A glyph without pixels (a no-break space) stays blank.
        let slot = if mask.iter().any(|&v| v > 0) {
            self.pending.push((self.next, mask));
            self.next += 1;
            self.next - 1
        } else {
            BLANK
        };
        self.slots.insert(c, slot);
        slot
    }

    /// Coverage of `c` in one cell, baseline at the strike's ascent: the
    /// strike's bitmap, each pixel `mult` x `mult`. Blank if this strike has
    /// no bitmap for it.
    fn render(&self, c: char) -> Vec<u8> {
        let Face { strike, mult } = self.face;
        let (cw, ch) = self.face.cell();
        let mut mask = vec![0; (cw * ch) as usize];
        let Some(img) = FONT
            .glyph_raster_image2(FONT.glyph_id(c), strike.ppem)
            .filter(|img| img.pixels_per_em == strike.ppem)
        else {
            return mask;
        };
        let (w, h) = (u32::from(img.width), u32::from(img.height));
        // Bits per bitmap row: rows start on a byte, unless packed.
        let stride = match img.format {
            GlyphImageFormat::BitmapMono => w.div_ceil(8) * 8,
            GlyphImageFormat::BitmapMonoPacked => w,
            _ => return mask,
        };
        let top = strike.ascent - (img.origin.y as i32 + h as i32);
        let left = img.origin.x as i32;
        for y in 0..h {
            for x in 0..w {
                let bit = y * stride + x;
                if img.data[(bit / 8) as usize] >> (7 - bit % 8) & 1 == 0 {
                    continue;
                }
                let (px, py) = (left + x as i32, top + y as i32);
                let inside = (0..strike.cell.0 as i32).contains(&px)
                    && (0..strike.cell.1 as i32).contains(&py);
                if !inside {
                    continue;
                }
                for dy in 0..mult {
                    let at = ((py as u32 * mult + dy) * cw + px as u32 * mult) as usize;
                    mask[at..at + mult as usize].fill(255);
                }
            }
        }
        mask
    }

    /// Copy the pending glyphs into `data`, the atlas image's bytes.
    fn write(&mut self, data: &mut [u8]) {
        let (cw, ch) = self.face.cell();
        let cols = slot_cols(cw);
        for (slot, mask) in self.pending.drain(..) {
            let (x0, y0) = (
                u32::from(slot) % cols * (cw + GUTTER),
                u32::from(slot) / cols * (ch + GUTTER),
            );
            for (row, line) in mask.chunks_exact(cw as usize).enumerate() {
                let at = ((y0 + row as u32) * ATLAS_PX + x0) as usize;
                data[at..at + cw as usize].copy_from_slice(line);
            }
        }
    }
}

/// The atlases, by face.
#[derive(Resource, Default)]
pub struct Atlases(HashMap<Face, Atlas>);

impl Atlases {
    /// The image of the atlas for `face`, made on first use.
    pub fn image(&mut self, face: Face, images: &mut Assets<Image>) -> Handle<Image> {
        self.0
            .entry(face)
            .or_insert_with(|| {
                let mut image = Image::new_fill(
                    Extent3d {
                        width: ATLAS_PX,
                        height: ATLAS_PX,
                        depth_or_array_layers: 1,
                    },
                    TextureDimension::D2,
                    &[0],
                    TextureFormat::R8Unorm,
                    RenderAssetUsages::default(),
                );
                // Filtered: the name tags are drawn smaller than their pixels.
                image.sampler = ImageSampler::linear();
                Atlas::new(face, images.add(image), capacity(face.cell()))
            })
            .image
            .clone()
    }

    pub fn get_mut(&mut self, face: Face) -> Option<&mut Atlas> {
        self.0.get_mut(&face)
    }

    /// Drop the atlases of the faces `keep` rejects (4 MB each).
    pub fn retain(&mut self, keep: impl Fn(Face) -> bool) {
        self.0.retain(|&face, _| keep(face));
    }

    /// Write the glyphs drawn since the last call: one image edit at most.
    pub fn flush(&mut self, images: &mut Assets<Image>) {
        for atlas in self.0.values_mut() {
            if atlas.pending.is_empty() {
                continue;
            }
            if let Some(mut image) = images.get_mut(&atlas.image)
                && let Some(data) = image.data.as_mut()
            {
                atlas.write(data);
            }
        }
    }
}

/// `Update` systems draw, then this uploads what they added.
pub fn add_atlases(app: &mut App) {
    app.init_resource::<Atlases>();
    app.add_systems(
        PostUpdate,
        |mut a: ResMut<Atlases>, mut i: ResMut<Assets<Image>>| a.flush(&mut i),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas(cap: u32) -> Atlas {
        Atlas::new(ladder()[0], Handle::default(), cap)
    }

    #[test]
    fn the_ladder_grows_by_strictly_taller_faces() {
        assert!(!ladder().is_empty());
        assert!(ladder().windows(2).all(|w| w[0].cell().1 < w[1].cell().1));
    }

    #[test]
    fn every_face_is_pixel_sharp_and_the_full_block_fills_its_cell() {
        for &face in ladder() {
            let a = Atlas::new(face, Handle::default(), 100);
            for c in ['A', 'g', '@', '\u{2500}', '\u{2593}', '?'] {
                assert!(
                    a.render(c).iter().all(|&v| v == 0 || v == 255),
                    "{c} {face:?}"
                );
            }
            assert!(a.render(FULL_BLOCK).iter().all(|&v| v == 255), "{face:?}");
        }
    }

    #[test]
    fn a_height_picks_the_tallest_face_under_it() {
        let ladder = ladder();
        let mid = ladder[ladder.len() / 2];
        assert_eq!(face_at_most(mid.cell().1), mid);
        assert_eq!(face_at_most(mid.cell().1 + 1), mid);
        assert_eq!(face_at_most(0), ladder[0]);
    }

    #[test]
    fn blank_and_question_slots_are_reserved() {
        let mut a = atlas(100);
        assert_eq!(a.slot(' '), BLANK);
        assert_ne!(a.slot('A'), BLANK);
        assert_ne!(a.slot('A'), QUESTION);
    }

    #[test]
    fn the_same_char_keeps_its_slot() {
        let mut a = atlas(100);
        let (x, y) = (a.slot('x'), a.slot('y'));
        assert_ne!(x, y);
        assert_eq!(a.slot('x'), x);
        assert_eq!(a.slot('y'), y);
    }

    #[test]
    fn a_missing_glyph_maps_to_the_question_mark() {
        let mut a = atlas(100);
        assert_eq!(a.slot('\u{4e2d}'), QUESTION);
        assert_ne!(a.slot('\u{2593}'), QUESTION);
    }

    #[test]
    fn a_full_atlas_maps_to_the_question_mark() {
        // Room for the two reserved slots and one glyph.
        let mut a = atlas(u32::from(QUESTION) + 2);
        let first = a.slot('a');
        assert_ne!(first, QUESTION);
        assert_eq!(a.slot('b'), QUESTION);
        // A glyph that already has a slot keeps it.
        assert_eq!(a.slot('a'), first);
    }

    #[test]
    fn a_glyph_lands_in_its_slot_of_the_image() {
        let mut a = atlas(100);
        let (cw, ch) = a.face.cell();
        let slot = a.slot(FULL_BLOCK);
        let mut data = vec![0; (ATLAS_PX * ATLAS_PX) as usize];
        a.write(&mut data);
        assert!(a.pending.is_empty());
        let cols = slot_cols(cw);
        let (x0, y0) = (
            u32::from(slot) % cols * (cw + GUTTER),
            u32::from(slot) / cols * (ch + GUTTER),
        );
        let at = |x: u32, y: u32| data[((y0 + y) * ATLAS_PX + x0 + x) as usize];
        // A full block fills its cell and leaves the gutter empty.
        assert_eq!(at(0, 0), 255);
        assert_eq!(at(cw - 1, ch - 1), 255);
        assert_eq!(at(cw, 0), 0);
        assert_eq!(at(0, ch), 0);
    }
}
