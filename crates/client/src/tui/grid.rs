//! Grid size and cell pixels: how many character cells fit the window, and how
//! big each one is.
//!
//! The cell is a [`Face`] of the font's ladder (`atlas.rs`), so glyphs stay
//! pixel-sharp. The target cell height is [`GridParams::ref_cell_h`] times the
//! OS scale factor times the player's [`InterfaceScale`]: about the same
//! physical size on any screen. The grid takes the tallest face under the
//! target that still fits the minimum design grid (80x24 cells); a bigger
//! window gets more cells, not bigger ones. The leftover pixels (less than one
//! cell) become a margin that centres the grid.

use bevy::prelude::*;
use ratatui::layout::Rect;
use serde::{Deserialize, Serialize};

use super::atlas::Face;

/// Smallest grid every screen must fit in.
pub const MIN_COLS: u32 = 80;
pub const MIN_ROWS: u32 = 24;
/// Target cell height in logical pixels (at 100% OS scale and interface size).
pub const REF_CELL_H: f32 = 32.0;

/// The grid's numbers, as a resource so the workbench can edit them. Read
/// every frame by `tui::begin`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct GridParams {
    #[reflect(@20.0..=200.0)]
    pub min_cols: u32,
    #[reflect(@8.0..=80.0)]
    pub min_rows: u32,
    #[reflect(@12.0..=128.0)]
    pub ref_cell_h: f32,
}

impl Default for GridParams {
    fn default() -> Self {
        GridParams {
            min_cols: MIN_COLS,
            min_rows: MIN_ROWS,
            ref_cell_h: REF_CELL_H,
        }
    }
}

impl GridParams {
    /// `(columns, rows)`, as [`Grid::fit`] takes it.
    pub fn min(&self) -> (u32, u32) {
        (self.min_cols, self.min_rows)
    }
}

/// The player's interface size (Settings), in eighths: 8 is 100%.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceScale(pub u8);

impl InterfaceScale {
    /// The Settings choices: eighths, so each is its own ladder step at 100% OS
    /// scale.
    pub const ALL: [InterfaceScale; 9] = [
        InterfaceScale(6),
        InterfaceScale(7),
        InterfaceScale(8),
        InterfaceScale(9),
        InterfaceScale(10),
        InterfaceScale(11),
        InterfaceScale(12),
        InterfaceScale(14),
        InterfaceScale(16),
    ];

    pub fn factor(self) -> f32 {
        f32::from(self.0) / 8.0
    }

    pub fn label(self) -> String {
        format!("{}%", (u32::from(self.0) * 100 + 4) / 8)
    }
}

impl Default for InterfaceScale {
    fn default() -> Self {
        InterfaceScale(8)
    }
}

/// Register [`GridParams`] and a default [`InterfaceScale`] (the client's
/// `main` inserts the saved one).
pub fn add_grid(app: &mut App) {
    app.init_resource::<GridParams>();
    app.init_resource::<InterfaceScale>();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    pub face: Face,
    /// Cell size in window pixels.
    pub cell: (u32, u32),
    /// Pixels left of and above the grid.
    pub margin: (u32, u32),
}

impl Grid {
    /// The grid for a window of `win` physical pixels: the tallest face of
    /// `ladder` at most `target` pixels tall that shows `min` (columns, rows)
    /// cells, else the smallest face. `None` while the window is smaller than
    /// one cell.
    pub fn fit(win: (u32, u32), target: f32, min: (u32, u32), ladder: &[Face]) -> Option<Grid> {
        let fits = |f: &&Face| {
            let (w, h) = f.cell();
            win.0 / w >= min.0 && win.1 / h >= min.1
        };
        // Half a pixel of slack: 1.25 x 32 must land on the 40 px face.
        let face = *ladder
            .iter()
            .filter(|f| f.cell().1 as f32 <= target + 0.5)
            .rfind(fits)
            .or(ladder.first())?;
        let cell = face.cell();
        let cols = u16::try_from(win.0 / cell.0).unwrap_or(u16::MAX);
        let rows = u16::try_from(win.1 / cell.1).unwrap_or(u16::MAX);
        if cols == 0 || rows == 0 {
            return None;
        }
        Some(Grid {
            cols,
            rows,
            face,
            cell,
            margin: (
                (win.0 - u32::from(cols) * cell.0) / 2,
                (win.1 - u32::from(rows) * cell.1) / 2,
            ),
        })
    }

    /// The cell under a window pixel (physical, y down), `None` in the margin.
    pub fn cell_at(&self, px: Vec2) -> Option<(u16, u16)> {
        let x = (px.x - self.margin.0 as f32) / self.cell.0 as f32;
        let y = (px.y - self.margin.1 as f32) / self.cell.1 as f32;
        let inside = x >= 0.0 && y >= 0.0 && x < f32::from(self.cols) && y < f32::from(self.rows);
        inside.then_some((x as u16, y as u16))
    }

    /// Where `r` lies in the window, in physical pixels: top-left corner and
    /// size. Used to put a Bevy camera's viewport into a hole of the grid.
    pub fn pixel_rect(&self, r: Rect) -> (UVec2, UVec2) {
        let cell = UVec2::new(self.cell.0, self.cell.1);
        let top_left = UVec2::new(self.margin.0, self.margin.1)
            + UVec2::new(u32::from(r.x), u32::from(r.y)) * cell;
        (
            top_left,
            UVec2::new(u32::from(r.width), u32::from(r.height)) * cell,
        )
    }

    /// Size in pixels of the area the grid covers.
    pub fn size_px(&self) -> (u32, u32) {
        (
            u32::from(self.cols) * self.cell.0,
            u32::from(self.rows) * self.cell.1,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tui::atlas::ladder;

    const MIN: (u32, u32) = (MIN_COLS, MIN_ROWS);
    const BIG: (u32, u32) = (100_000, 100_000);

    fn fit(win: (u32, u32), target: f32) -> Option<Grid> {
        Grid::fit(win, target, MIN, ladder())
    }

    fn h(face: Face) -> f32 {
        face.cell().1 as f32
    }

    #[test]
    fn the_cell_is_the_tallest_face_under_the_target() {
        let mid = ladder()[ladder().len() / 2];
        assert_eq!(fit(BIG, h(mid)).unwrap().face, mid);
        // Just under the next face still rounds down.
        assert_eq!(fit(BIG, h(mid) + 0.9).unwrap().face, mid);
        // Float noise under a face still reaches it.
        assert_eq!(fit(BIG, h(mid) - 0.1).unwrap().face, mid);
        assert_eq!(fit(BIG, 0.0).unwrap().face, ladder()[0]);
    }

    #[test]
    fn a_window_too_small_for_the_target_steps_down_until_the_min_grid_fits() {
        let face = ladder()[ladder().len() / 2];
        let (w, h) = face.cell();
        let win = (MIN.0 * w, MIN.1 * h);
        let g = fit(win, f32::MAX).unwrap();
        assert_eq!(g.face, face);
        assert_eq!((g.cols, g.rows), (MIN.0 as u16, MIN.1 as u16));
        // One pixel less in height: the next face down.
        let g = fit((win.0, win.1 - 1), f32::MAX).unwrap();
        assert!(g.cell.1 < h && u32::from(g.rows) >= MIN.1);
    }

    #[test]
    fn a_window_under_the_min_grid_keeps_the_smallest_face_and_fewer_cells() {
        let (w, h) = ladder()[0].cell();
        let g = fit((MIN.0 * w - 1, MIN.1 * h), f32::MAX).unwrap();
        assert_eq!(g.face, ladder()[0]);
        assert_eq!(u32::from(g.cols), MIN.0 - 1);
        assert_eq!(fit((w - 1, 300), 32.0), None);
        assert_eq!(fit((0, 0), 32.0), None);
        // A zero minimum cannot divide by zero.
        let _ = Grid::fit((1920, 1080), 32.0, (0, 0), ladder());
    }

    /// A grid with a margin on both axes.
    fn framed() -> Grid {
        let (w, h) = ladder()[ladder().len() / 2].cell();
        let g = fit((MIN.0 * w + 5, MIN.1 * h + 7), f32::MAX).unwrap();
        assert_eq!(g.margin, (2, 3));
        g
    }

    #[test]
    fn pixels_map_to_cells_and_the_margin_to_none() {
        let g = framed();
        let (m, c) = (
            Vec2::new(g.margin.0 as f32, g.margin.1 as f32),
            Vec2::new(g.cell.0 as f32, g.cell.1 as f32),
        );
        let size = Vec2::new(f32::from(g.cols), f32::from(g.rows)) * c;
        assert_eq!(g.cell_at(m - Vec2::Y), None);
        assert_eq!(g.cell_at(m - Vec2::X), None);
        assert_eq!(g.cell_at(m), Some((0, 0)));
        assert_eq!(g.cell_at(m + c * Vec2::new(1.99, 2.0)), Some((1, 2)));
        assert_eq!(
            g.cell_at(m + size - Vec2::ONE),
            Some((g.cols - 1, g.rows - 1))
        );
        assert_eq!(g.cell_at(m + size * Vec2::X), None);
        assert_eq!(g.cell_at(m + size * Vec2::Y), None);
    }

    #[test]
    fn a_cell_rect_lands_in_window_pixels() {
        let g = framed();
        let (m, c) = (
            UVec2::new(g.margin.0, g.margin.1),
            UVec2::new(g.cell.0, g.cell.1),
        );
        let all = Rect::new(0, 0, g.cols, g.rows);
        let (pw, ph) = g.size_px();
        assert_eq!(g.pixel_rect(all), (m, UVec2::new(pw, ph)));
        let (at, size) = g.pixel_rect(Rect::new(2, 3, 4, 5));
        assert_eq!((at, size), (m + UVec2::new(2, 3) * c, UVec2::new(4, 5) * c));
        // A pixel inside the rect is a cell inside it.
        assert_eq!(g.cell_at((at + size - UVec2::ONE).as_vec2()), Some((5, 7)));
    }

    #[test]
    fn the_grid_never_leaves_the_window() {
        for (w, h) in [(1280, 720), (1366, 768), (2560, 1440), (801, 599)] {
            let g = fit((w, h), 48.0).unwrap();
            let (pw, ph) = g.size_px();
            assert!(g.margin.0 * 2 + pw <= w && g.margin.1 * 2 + ph <= h);
            assert!(w - pw < g.cell.0 && h - ph < g.cell.1);
        }
    }
}
