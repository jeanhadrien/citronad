//! Grid size and cell pixels: how many character cells fit the window, and how
//! big each one is.
//!
//! The font is a bitmap-style face, so the cell is a whole multiple `k` of its
//! native cell (8x16 at 1x). `k` is the largest that still fits the minimum
//! design grid (80x24 cells) in the window; bigger windows get more cells, not
//! blurry scaling. The leftover pixels (less than one cell) become a margin
//! that centres the grid.

use bevy::prelude::*;
use ratatui::layout::Rect;

/// Smallest grid every screen must fit in.
pub const MIN_COLS: u32 = 80;
pub const MIN_ROWS: u32 = 24;

/// The smallest design grid, as a resource so the workbench can edit it. Read
/// every frame by `tui::begin`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq, Eq)]
pub struct GridParams {
    pub min_cols: u32,
    pub min_rows: u32,
}

impl Default for GridParams {
    fn default() -> Self {
        GridParams {
            min_cols: MIN_COLS,
            min_rows: MIN_ROWS,
        }
    }
}

impl GridParams {
    /// `(columns, rows)`, as [`Grid::fit`] takes it.
    pub fn min(&self) -> (u32, u32) {
        (self.min_cols, self.min_rows)
    }
}

/// Register [`GridParams`].
pub fn add_grid(app: &mut App) {
    app.init_resource::<GridParams>();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    /// Multiple of the native cell.
    pub k: u32,
    /// Cell size in window pixels.
    pub cell: (u32, u32),
    /// Pixels left of and above the grid.
    pub margin: (u32, u32),
}

impl Grid {
    /// The grid for a window of `win` physical pixels and a font whose native
    /// cell is `native`, that must show at least `min` (columns, rows) cells
    /// at 1x. `None` while the window is smaller than one cell.
    pub fn fit(win: (u32, u32), native: (u32, u32), min: (u32, u32)) -> Option<Grid> {
        let k = (win.0 / (min.0 * native.0).max(1))
            .min(win.1 / (min.1 * native.1).max(1))
            .max(1);
        let cell = (native.0 * k, native.1 * k);
        let cols = u16::try_from(win.0 / cell.0).unwrap_or(u16::MAX);
        let rows = u16::try_from(win.1 / cell.1).unwrap_or(u16::MAX);
        if cols == 0 || rows == 0 {
            return None;
        }
        Some(Grid {
            cols,
            rows,
            k,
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

    /// Where `r` lies in camera space for a window of `win` physical pixels at
    /// `scale`: centre and size in logical units, y up, origin at the window
    /// centre (the default 2D camera). Used to put Bevy drawing into a hole of
    /// the grid.
    pub fn world_rect(&self, win: (u32, u32), scale: f32, r: Rect) -> (Vec2, Vec2) {
        let size = Vec2::new(
            f32::from(r.width) * self.cell.0 as f32,
            f32::from(r.height) * self.cell.1 as f32,
        );
        let top_left = Vec2::new(
            self.margin.0 as f32 + f32::from(r.x) * self.cell.0 as f32,
            self.margin.1 as f32 + f32::from(r.y) * self.cell.1 as f32,
        );
        let centre = top_left + size / 2.0 - Vec2::new(win.0 as f32, win.1 as f32) / 2.0;
        (Vec2::new(centre.x, -centre.y) / scale, size / scale)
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

    const NATIVE: (u32, u32) = (8, 16);
    const MIN: (u32, u32) = (MIN_COLS, MIN_ROWS);

    #[test]
    fn full_hd_gets_double_cells_and_a_wide_grid() {
        let g = Grid::fit((1920, 1080), NATIVE, MIN).unwrap();
        assert_eq!((g.k, g.cell, g.cols, g.rows), (2, (16, 32), 120, 33));
        // 1080 - 33 * 32 = 24 spare rows of pixels, split in two.
        assert_eq!(g.margin, (0, 12));
    }

    #[test]
    fn the_scale_is_limited_by_the_tighter_axis() {
        // 1920 wide would allow 3x, 1152 high is the first that does.
        assert_eq!(Grid::fit((1920, 1152), NATIVE, MIN).unwrap().k, 3);
        assert_eq!(Grid::fit((1920, 1151), NATIVE, MIN).unwrap().k, 2);
    }

    #[test]
    fn small_windows_keep_1x_and_fewer_cells() {
        let g = Grid::fit((500, 300), NATIVE, MIN).unwrap();
        assert_eq!((g.k, g.cols, g.rows), (1, 62, 18));
        assert_eq!(Grid::fit((7, 300), NATIVE, MIN), None);
        assert_eq!(Grid::fit((0, 0), NATIVE, MIN), None);
    }

    #[test]
    fn another_minimum_changes_the_scale() {
        // 1920x1080 at 80x24 gets 2x; asking for 160 columns only fits 1x.
        assert_eq!(Grid::fit((1920, 1080), NATIVE, (160, 24)).unwrap().k, 1);
        assert_eq!(Grid::fit((1920, 1080), NATIVE, (40, 12)).unwrap().k, 5);
        // A zero minimum cannot divide by zero (the grid is just huge cells).
        let _ = Grid::fit((1920, 1080), NATIVE, (0, 0));
        // The defaults are what `GridParams` holds.
        assert_eq!(GridParams::default().min(), MIN);
    }

    #[test]
    fn pixels_map_to_cells_and_the_margin_to_none() {
        let g = Grid::fit((1920, 1080), NATIVE, MIN).unwrap();
        // 16x32 cells, 12 px margin above and below.
        assert_eq!(g.cell_at(Vec2::new(0.0, 11.0)), None);
        assert_eq!(g.cell_at(Vec2::new(0.0, 12.0)), Some((0, 0)));
        assert_eq!(g.cell_at(Vec2::new(31.9, 12.0 + 64.0)), Some((1, 2)));
        assert_eq!(
            g.cell_at(Vec2::new(1919.0, 12.0 + 33.0 * 32.0 - 1.0)),
            Some((119, 32))
        );
        assert_eq!(g.cell_at(Vec2::new(1920.0, 100.0)), None);
        assert_eq!(g.cell_at(Vec2::new(-1.0, 100.0)), None);
        assert_eq!(g.cell_at(Vec2::new(5.0, 12.0 + 33.0 * 32.0)), None);
    }

    #[test]
    fn a_cell_rect_lands_in_camera_space() {
        let g = Grid::fit((1920, 1080), NATIVE, MIN).unwrap();
        // The whole grid is centred on the window centre.
        let all = Rect::new(0, 0, g.cols, g.rows);
        let (c, s) = g.world_rect((1920, 1080), 1.0, all);
        assert_eq!((c, s), (Vec2::ZERO, Vec2::new(1920.0, 1056.0)));
        // One cell at the top-left corner, on a 2x display.
        let (c, s) = g.world_rect((1920, 1080), 2.0, Rect::new(0, 0, 1, 1));
        assert_eq!(s, Vec2::new(8.0, 16.0));
        assert_eq!(
            c,
            Vec2::new((8.0 - 960.0) / 2.0, (540.0 - 12.0 - 16.0) / 2.0)
        );
    }

    #[test]
    fn the_grid_never_leaves_the_window() {
        for (w, h) in [(1280, 720), (1366, 768), (2560, 1440), (801, 599)] {
            let g = Grid::fit((w, h), NATIVE, MIN).unwrap();
            let (pw, ph) = g.size_px();
            assert!(g.margin.0 * 2 + pw <= w && g.margin.1 * 2 + ph <= h);
            assert!(w - pw < g.cell.0 && h - ph < g.cell.1);
        }
    }
}
