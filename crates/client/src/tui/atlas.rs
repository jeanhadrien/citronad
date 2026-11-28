//! Glyph masks for the grid shader (`grid.wgsl`): one `R8` atlas per font scale
//! `k`, filled on demand from the embedded font.
//!
//! A slot is one glyph of `8k x 16k` px, plus a 1 px gutter right and below
//! (the name tags sample the atlas filtered). Slot 0 is blank, slot 1 is `?`:
//! a glyph the font lacks, or one that no longer fits, shows as `?`. The image
//! never changes size, so the bind groups that hold it stay valid; the glyphs
//! drawn since the last [`Atlases::flush`] are written in one go.

use ab_glyph::{Font as _, FontRef, PxScale, ScaleFont as _, point};
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::sync::LazyLock;

use super::raster::NATIVE_CELL;

/// Terminus TTF (SIL OFL 1.1, licence next to it). Its outlines are traced
/// from the bitmaps, so sizes that are multiples of 16 px stay sharp.
static FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/TerminusTTF.ttf");
static FONT: LazyLock<FontRef<'static>> = LazyLock::new(|| {
    // The bytes are embedded and checked by the tests.
    #[expect(clippy::expect_used, reason = "embedded font, checked by a test")]
    FontRef::try_from_slice(FONT_BYTES).expect("embedded font parses")
});

/// Side of an atlas image, in pixels: what WebGL2 guarantees at least.
const ATLAS_PX: u32 = 2048;
/// Empty pixels right of and below each slot.
pub const GUTTER: u32 = 1;
/// The blank slot and the `?` slot.
const BLANK: u16 = 0;
const QUESTION: u16 = 1;

/// Slots per atlas row at font scale `k`.
pub fn slot_cols(k: u32) -> u32 {
    ATLAS_PX / (NATIVE_CELL.0 * k + GUTTER)
}

/// Slots in an atlas at font scale `k` (the ones past `u16` are never used).
fn capacity(k: u32) -> u32 {
    let rows = ATLAS_PX / (NATIVE_CELL.1 * k + GUTTER);
    (slot_cols(k) * rows).min(u32::from(u16::MAX))
}

/// One font scale's glyph slots.
pub struct Atlas {
    pub image: Handle<Image>,
    k: u32,
    slots: HashMap<char, u16>,
    next: u16,
    cap: u32,
    /// Glyphs given a slot, not yet in the image: (slot, `8k x 16k` coverage).
    pending: Vec<(u16, Vec<u8>)>,
    full: bool,
}

impl Atlas {
    fn new(k: u32, image: Handle<Image>, cap: u32) -> Atlas {
        let mut atlas = Atlas {
            image,
            k,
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
                warn!("glyph atlas (k={}) is full: new glyphs show as ?", self.k);
            }
            return QUESTION;
        }
        let mask = self.render(c);
        // A glyph without outline (a no-break space) stays blank.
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

    /// Coverage of `c` in an `8k x 16k` cell, baseline at the ascent.
    fn render(&self, c: char) -> Vec<u8> {
        let (cw, ch) = (NATIVE_CELL.0 * self.k, NATIVE_CELL.1 * self.k);
        let scale = PxScale::from((NATIVE_CELL.1 * self.k) as f32);
        let ascent = FONT.as_scaled(scale).ascent();
        let glyph = FONT
            .glyph_id(c)
            .with_scale_and_position(scale, point(0.0, ascent));
        let mut mask = vec![0; (cw * ch) as usize];
        if let Some(outline) = FONT.outline_glyph(glyph) {
            let at = outline.px_bounds().min;
            outline.draw(|x, y, v| {
                let (x, y) = (x as i32 + at.x as i32, y as i32 + at.y as i32);
                if (0..cw as i32).contains(&x) && (0..ch as i32).contains(&y) {
                    mask[(y as u32 * cw + x as u32) as usize] = (v * 255.0) as u8;
                }
            });
        }
        mask
    }

    /// Copy the pending glyphs into `data`, the atlas image's bytes.
    fn write(&mut self, data: &mut [u8]) {
        let (cw, ch) = (NATIVE_CELL.0 * self.k, NATIVE_CELL.1 * self.k);
        let cols = slot_cols(self.k);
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

/// The atlases, by font scale.
#[derive(Resource, Default)]
pub struct Atlases(HashMap<u32, Atlas>);

impl Atlases {
    /// The image of the atlas for scale `k`, made on first use.
    pub fn image(&mut self, k: u32, images: &mut Assets<Image>) -> Handle<Image> {
        self.0
            .entry(k)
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
                Atlas::new(k, images.add(image), capacity(k))
            })
            .image
            .clone()
    }

    pub fn get_mut(&mut self, k: u32) -> Option<&mut Atlas> {
        self.0.get_mut(&k)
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
        Atlas::new(1, Handle::default(), cap)
    }

    #[test]
    fn the_font_cell_is_eight_by_sixteen_at_every_scale() {
        for k in 1..=3 {
            let scale = PxScale::from((NATIVE_CELL.1 * k) as f32);
            let scaled = FONT.as_scaled(scale);
            assert_eq!(
                scaled.h_advance(FONT.glyph_id('A')),
                (NATIVE_CELL.0 * k) as f32
            );
            assert_eq!(scaled.height().round() as u32, NATIVE_CELL.1 * k);
        }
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
        let slot = a.slot('\u{2588}');
        let mut data = vec![0; (ATLAS_PX * ATLAS_PX) as usize];
        a.write(&mut data);
        assert!(a.pending.is_empty());
        let cols = slot_cols(1);
        let (x0, y0) = (
            u32::from(slot) % cols * (NATIVE_CELL.0 + GUTTER),
            u32::from(slot) / cols * (NATIVE_CELL.1 + GUTTER),
        );
        let at = |x: u32, y: u32| data[((y0 + y) * ATLAS_PX + x0 + x) as usize];
        // A full block fills its cell and leaves the gutter empty.
        assert_eq!(at(0, 0), 255);
        assert_eq!(at(NATIVE_CELL.0 - 1, NATIVE_CELL.1 - 1), 255);
        assert_eq!(at(NATIVE_CELL.0, 0), 0);
        assert_eq!(at(0, NATIVE_CELL.1), 0);
    }
}
