//! The shared selection of a menu screen: what a row is, how keys and the
//! pointer move the selection and what they ask for.
//!
//! A screen is a list of [`Row`]s built from state every frame; [`Focus`] only
//! holds the selection and the hit-boxes the draw step recorded, so a click
//! lands on what the player saw. Nothing here knows what a row does: input
//! returns an [`Act`] and the menu turns it into a change.

use bevy::prelude::{Reflect, Resource, Vec2};
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::widgets::FIELD_W;
use client_core::theme::Rgb;

/// Panel width of the small screens and of the ones with wide rows (cells).
pub const NARROW: u16 = 62;
pub const WIDE: u16 = 78;
/// Height of the look preview window (rows).
pub const PREVIEW_ROWS: u16 = 10;
/// Trail samples behind the preview rider, and the time between them (s).
pub const PREVIEW_TRAIL_POINTS: usize = 56;
pub const PREVIEW_TRAIL_STEP: f32 = 0.035;
/// World units the preview camera sees vertically at the origin.
pub const PREVIEW_VIEW_HEIGHT: f32 = 105.0;

/// Left/Right step of a slider, as a fraction of its range.
pub const SLIDER_STEP: f32 = 0.02;
/// Cells of a slider bar.
pub const BAR_W: u16 = 35;
/// Cells before a row's label (the caret column).
pub const CARET_W: u16 = 2;
/// Cells a label takes before its value (choice, chips, slider, text).
pub const LABEL_W: u16 = 18;

/// The menu's layout numbers, as a resource so the workbench can edit them
/// (widths in cells). `menu_frame` copies it into `Focus::params` for the
/// selection and drawing code. `PRESETS` and `GLYPHS` are content, not here.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq)]
pub struct MenuParams {
    /// Panel width of the small screens.
    #[reflect(@30.0..=120.0)]
    pub narrow: u16,
    /// Panel width of the screens with wide rows.
    #[reflect(@30.0..=120.0)]
    pub wide: u16,
    #[reflect(@1.0..=16.0)]
    pub preview_rows: u16,
    #[reflect(@2.0..=100.0)]
    pub preview_trail_points: usize,
    #[reflect(@0.001..=0.2)]
    pub preview_trail_step: f32,
    /// World units the preview camera sees vertically at the origin; its tilt
    /// and field of view are the game camera's.
    #[reflect(@20.0..=300.0)]
    pub preview_view_height: f32,
    #[reflect(@0.001..=0.2)]
    pub slider_step: f32,
    #[reflect(@4.0..=60.0)]
    pub bar_w: u16,
    #[reflect(@0.0..=8.0)]
    pub caret_w: u16,
    #[reflect(@4.0..=40.0)]
    pub label_w: u16,
    #[reflect(@4.0..=60.0)]
    pub field_w: u16,
}

impl Default for MenuParams {
    fn default() -> Self {
        MenuParams {
            narrow: NARROW,
            wide: WIDE,
            preview_rows: PREVIEW_ROWS,
            preview_trail_points: PREVIEW_TRAIL_POINTS,
            preview_trail_step: PREVIEW_TRAIL_STEP,
            preview_view_height: PREVIEW_VIEW_HEIGHT,
            slider_step: SLIDER_STEP,
            bar_w: BAR_W,
            caret_w: CARET_W,
            label_w: LABEL_W,
            field_w: FIELD_W,
        }
    }
}

/// One option of a choice row or one chip of a chip row.
pub struct Opt {
    pub text: String,
    pub color: Option<Rgb>,
}

impl Opt {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: None,
        }
    }

    pub fn colored(text: impl Into<String>, color: Rgb) -> Self {
        Self {
            text: text.into(),
            color: Some(color),
        }
    }
}

pub enum Kind {
    /// Enter (or a click) does it.
    Action,
    /// Inline options; Left/Right change the current one.
    Choice { opts: Vec<Opt>, cur: usize },
    /// Inline chips; Left/Right move across them, Enter acts on the focused
    /// one, Delete removes it when it is one of the first `keys`.
    Chips { chips: Vec<Opt>, keys: usize },
    /// A bar from 0 to 1 with a value text; Left/Right step it.
    Slider { frac: f32, text: String },
    /// Text edited in place (the edit itself is the caller's).
    Text { value: String, hint: String },
}

pub struct Row {
    pub label: String,
    pub kind: Kind,
    /// Disabled rows are dimmed and skipped by the selection.
    pub enabled: bool,
    /// Text colour (default: the theme's).
    pub color: Option<Rgb>,
    /// Shown in the danger colour under the list while the row is selected.
    pub note: Option<String>,
}

impl Row {
    pub fn new(label: impl Into<String>, kind: Kind) -> Self {
        Self {
            label: label.into(),
            kind,
            enabled: true,
            color: None,
            note: None,
        }
    }

    pub fn action(label: impl Into<String>) -> Self {
        Self::new(label, Kind::Action)
    }

    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }

    pub fn color(mut self, color: Rgb) -> Self {
        self.color = Some(color);
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
}

/// A whole screen: art above the panel, then in the panel pinned lines on
/// top, an optional empty window (for drawing that is not text), the rows
/// (they scroll) and pinned lines at the bottom.
pub struct Screen {
    /// Drawn above the panel, on the backdrop; left out when it does not fit.
    pub title: Vec<Line<'static>>,
    pub width: u16,
    pub head: Vec<Line<'static>>,
    /// Height of the empty window under `head`.
    pub hole: u16,
    pub rows: Vec<Row>,
    pub foot: Vec<Line<'static>>,
    /// Row selected when the screen opens.
    pub start: usize,
}

impl Act {
    /// The row the act is about.
    pub fn row(self) -> Option<usize> {
        match self {
            Act::None => None,
            Act::Press(i, _) | Act::Pick(i, _) | Act::Slide(i, _) | Act::Remove(i, _) => Some(i),
        }
    }
}

/// The keys the selection understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Delete,
}

/// What input asks for. Indices are rows (and chips or options of that row).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    None,
    /// An action row, or a chip (`.1`) of a chip row.
    Press(usize, usize),
    /// Option `.1` of a choice row.
    Pick(usize, usize),
    /// A slider's new value, 0 to 1.
    Slide(usize, f32),
    /// Chip `.1` of a chip row.
    Remove(usize, usize),
}

/// Where the value of a row starts, for a row drawn in `rect`.
pub fn value_x(rect: Rect, p: &MenuParams) -> u16 {
    rect.x + p.caret_w + p.label_w
}

/// Offset and width of each option of an inline row, from [`value_x`]. An
/// option is its text with a cell of padding on each side (the brackets of
/// the current one).
pub fn spans(opts: &[Opt]) -> Vec<(u16, u16)> {
    let mut x = 0;
    opts.iter()
        .map(|o| {
            let w = ratatui::text::Span::raw(o.text.as_str()).width() as u16 + 2;
            x += w;
            (x - w, w)
        })
        .collect()
}

fn span_at(opts: &[Opt], value_x: u16, x: u16) -> Option<usize> {
    let at = x.checked_sub(value_x)?;
    spans(opts)
        .iter()
        .position(|&(from, w)| at >= from && at < from + w)
}

fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

/// The selection of the open screen and where its rows were drawn.
#[derive(Resource, Default)]
pub struct Focus {
    pub sel: usize,
    /// Focused chip of the selected chip row.
    pub chip: usize,
    /// A text field has the keyboard.
    pub editing: bool,
    /// First visible row.
    pub scroll: usize,
    /// Where each row was drawn last frame (empty when scrolled out).
    pub hits: Vec<Rect>,
    /// The empty window of the screen, if it has one.
    pub hole: Option<Rect>,
    /// Where the screen's title went, if it has one and it fit.
    pub title: Option<Rect>,
    /// Pointer position last frame, to tell a moving mouse from a resting one.
    pub cursor: Option<Vec2>,
    /// The menu layout numbers, copied from the [`MenuParams`] resource by the
    /// menu each frame (the default until then).
    pub params: MenuParams,
}

impl Focus {
    /// A new screen: select `start`, forget the old layout.
    pub fn reset(&mut self, start: usize) {
        self.sel = start;
        self.chip = 0;
        self.editing = false;
        self.scroll = 0;
        self.hits.clear();
    }

    /// After the rows changed: stay in range and on an enabled row.
    pub fn settle(&mut self, rows: &[Row]) {
        self.sel = self.sel.min(rows.len().saturating_sub(1));
        if rows.get(self.sel).is_some_and(|r| !r.enabled) {
            self.step(rows, 1);
        }
    }

    /// Move to the next enabled row in `dir` (wrapping).
    fn step(&mut self, rows: &[Row], dir: isize) {
        let n = rows.len() as isize;
        for k in 1..=n {
            let i = (self.sel as isize + dir * k).rem_euclid(n) as usize;
            if rows[i].enabled {
                self.sel = i;
                self.chip = 0;
                return;
            }
        }
    }

    /// A key on the selected row.
    pub fn key(&mut self, rows: &[Row], nav: Nav) -> Act {
        let sel = self.sel;
        let Some(row) = rows.get(sel).filter(|r| r.enabled) else {
            return Act::None;
        };
        let side = match nav {
            Nav::Left => -1,
            Nav::Right => 1,
            _ => 0,
        };
        match (nav, &row.kind) {
            (Nav::Up, _) => self.step(rows, -1),
            (Nav::Down, _) => self.step(rows, 1),
            (Nav::Left | Nav::Right, Kind::Choice { opts, cur }) => {
                // A `cur` past the end means "none of them": any key picks the first.
                let to = if *cur >= opts.len() {
                    0
                } else {
                    (*cur as isize + side).clamp(0, opts.len() as isize - 1) as usize
                };
                return if to == *cur {
                    Act::None
                } else {
                    Act::Pick(sel, to)
                };
            }
            (Nav::Left | Nav::Right, Kind::Chips { chips, .. }) => {
                self.chip = (self.chip as isize + side).clamp(0, chips.len() as isize - 1) as usize;
            }
            (Nav::Left | Nav::Right, Kind::Slider { frac, .. }) => {
                let to = (frac + side as f32 * self.params.slider_step).clamp(0.0, 1.0);
                return if to == *frac {
                    Act::None
                } else {
                    Act::Slide(sel, to)
                };
            }
            // Nothing to change on an action or a text entry (NAV-11).
            (Nav::Left | Nav::Right, _) => {}
            (Nav::Enter, Kind::Action) => return Act::Press(sel, 0),
            (Nav::Enter, Kind::Chips { .. }) => return Act::Press(sel, self.chip),
            (Nav::Enter, Kind::Choice { opts, cur }) => {
                let next = if *cur >= opts.len() {
                    0
                } else {
                    (cur + 1) % opts.len()
                };
                return Act::Pick(sel, next);
            }
            (Nav::Enter, Kind::Text { .. }) => self.editing = true,
            (Nav::Enter, Kind::Slider { .. }) => {}
            (Nav::Delete, Kind::Chips { keys, .. }) if self.chip < *keys => {
                return Act::Remove(sel, self.chip);
            }
            (Nav::Delete, _) => {}
        }
        Act::None
    }

    /// The pointer over `cell` (None outside the grid). `moved`: it moved
    /// since last frame; `click`: pressed this frame (a tap counts); `held`:
    /// the button is down. Hovering selects, a click selects and acts, and a
    /// slider follows the pointer while held.
    pub fn pointer(
        &mut self,
        rows: &[Row],
        cell: Option<(u16, u16)>,
        moved: bool,
        click: bool,
        held: bool,
    ) -> Act {
        let hit = cell.and_then(|(x, y)| {
            self.hits
                .iter()
                .position(|r| contains(*r, x, y))
                .filter(|&i| rows.get(i).is_some_and(|r| r.enabled))
                .map(|i| (i, x))
        });
        if click && hit.is_none_or(|(i, _)| i != self.sel) {
            self.editing = false;
        }
        let Some((i, x)) = hit else {
            return Act::None;
        };
        if ((moved && !held) || click) && self.sel != i {
            self.sel = i;
            self.chip = 0;
        }
        let vx = value_x(self.hits[i], &self.params);
        match &rows[i].kind {
            Kind::Action if click => Act::Press(i, 0),
            Kind::Choice { opts, cur } if click => span_at(opts, vx, x)
                .filter(|k| k != cur)
                .map_or(Act::None, |k| Act::Pick(i, k)),
            Kind::Chips { chips, .. } => match span_at(chips, vx, x) {
                Some(k) if click => {
                    self.chip = k;
                    Act::Press(i, k)
                }
                Some(k) if moved && !held => {
                    self.chip = k;
                    Act::None
                }
                _ => Act::None,
            },
            Kind::Slider { .. } if (click || held) && self.sel == i => {
                match x.checked_sub(vx).filter(|at| *at < self.params.bar_w) {
                    Some(at) => Act::Slide(
                        i,
                        f32::from(at) / f32::from(self.params.bar_w.saturating_sub(1).max(1)),
                    ),
                    None => Act::None,
                }
            }
            Kind::Text { .. } if click => {
                self.editing = true;
                Act::None
            }
            _ => Act::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chips(n: usize, keys: usize) -> Kind {
        Kind::Chips {
            chips: (0..n).map(|i| Opt::new(i.to_string())).collect(),
            keys,
        }
    }

    fn rows() -> Vec<Row> {
        vec![
            Row::action("a"),
            Row::action("b").enabled(false),
            Row::new(
                "choice",
                Kind::Choice {
                    opts: vec![Opt::new("x"), Opt::new("y"), Opt::new("z")],
                    cur: 0,
                },
            ),
            Row::new("keys", chips(3, 2)),
            Row::new(
                "bar",
                Kind::Slider {
                    frac: 0.5,
                    text: String::new(),
                },
            ),
            Row::new(
                "name",
                Kind::Text {
                    value: String::new(),
                    hint: String::new(),
                },
            ),
        ]
    }

    /// One row per line at x 0, 80 wide, as the draw step would record.
    fn laid_out(rows: &[Row]) -> Focus {
        Focus {
            hits: (0..rows.len())
                .map(|i| Rect::new(0, i as u16, 80, 1))
                .collect(),
            ..Focus::default()
        }
    }

    #[test]
    fn up_and_down_skip_disabled_rows_and_wrap() {
        let rows = rows();
        let mut f = Focus::default();
        assert_eq!(f.key(&rows, Nav::Down), Act::None);
        assert_eq!(f.sel, 2, "row 1 is disabled");
        f.sel = 5;
        f.key(&rows, Nav::Down);
        assert_eq!(f.sel, 0, "wraps");
        f.key(&rows, Nav::Up);
        assert_eq!(f.sel, 5);
    }

    #[test]
    fn left_and_right_change_values_and_nothing_else() {
        let rows = rows();
        let mut f = Focus::default();
        assert_eq!(f.key(&rows, Nav::Right), Act::None);
        assert_eq!(f.key(&rows, Nav::Left), Act::None);
        assert_eq!(f.sel, 0, "an action entry keeps the selection");
        f.sel = 2;
        assert_eq!(f.key(&rows, Nav::Right), Act::Pick(2, 1));
        assert_eq!(f.key(&rows, Nav::Left), Act::None, "already first");
        f.sel = 3;
        f.key(&rows, Nav::Right);
        f.key(&rows, Nav::Right);
        f.key(&rows, Nav::Right);
        assert_eq!((f.sel, f.chip), (3, 2), "chips clamp, the row stays");
        assert_eq!(f.key(&rows, Nav::Delete), Act::None, "chip 2 is the [+]");
        f.key(&rows, Nav::Left);
        assert_eq!(f.key(&rows, Nav::Delete), Act::Remove(3, 1));
        assert_eq!(f.key(&rows, Nav::Enter), Act::Press(3, 1));
        f.key(&rows, Nav::Down);
        let Act::Slide(4, to) = f.key(&rows, Nav::Right) else {
            panic!("a slider steps");
        };
        assert!((to - 0.52).abs() < 1e-6);
    }

    #[test]
    fn enter_acts_per_kind() {
        let rows = rows();
        let mut f = Focus::default();
        assert_eq!(f.key(&rows, Nav::Enter), Act::Press(0, 0));
        f.sel = 2;
        assert_eq!(f.key(&rows, Nav::Enter), Act::Pick(2, 1));
        f.sel = 5;
        assert_eq!(f.key(&rows, Nav::Enter), Act::None);
        assert!(f.editing);
    }

    #[test]
    fn settle_leaves_a_disabled_or_missing_row() {
        let rows = rows();
        let mut f = Focus {
            sel: 1,
            ..Focus::default()
        };
        f.settle(&rows);
        assert_eq!(f.sel, 2);
        f.sel = 99;
        f.settle(&rows);
        assert_eq!(f.sel, 5);
    }

    #[test]
    fn hover_selects_only_when_the_pointer_moves() {
        let rows = rows();
        let mut f = laid_out(&rows);
        assert_eq!(
            f.pointer(&rows, Some((3, 3)), false, false, false),
            Act::None
        );
        assert_eq!(f.sel, 0, "a resting pointer leaves the keyboard alone");
        f.pointer(&rows, Some((3, 3)), true, false, false);
        assert_eq!(f.sel, 3);
        f.pointer(&rows, Some((3, 1)), true, false, false);
        assert_eq!(f.sel, 3, "disabled rows are not hovered");
        f.pointer(&rows, None, true, false, false);
        assert_eq!(f.sel, 3);
    }

    #[test]
    fn a_click_selects_and_acts() {
        let rows = rows();
        let mut f = laid_out(&rows);
        assert_eq!(
            f.pointer(&rows, Some((5, 0)), false, true, true),
            Act::Press(0, 0)
        );
        let vx = CARET_W + LABEL_W;
        // Choice: options are 3 cells wide here ("x" and padding).
        assert_eq!(
            f.pointer(&rows, Some((vx + 3, 2)), false, true, true),
            Act::Pick(2, 1)
        );
        assert_eq!(f.sel, 2);
        assert_eq!(
            f.pointer(&rows, Some((vx + 1, 2)), false, true, true),
            Act::None,
            "the current option"
        );
        assert_eq!(
            f.pointer(&rows, Some((vx + 3, 3)), false, true, true),
            Act::Press(3, 1)
        );
        assert_eq!(f.chip, 1);
        f.pointer(&rows, Some((5, 5)), false, true, true);
        assert!(f.editing, "a click on the text field edits it");
        f.pointer(&rows, Some((5, 0)), false, true, true);
        assert!(!f.editing, "a click elsewhere ends it");
    }

    #[test]
    fn a_slider_follows_the_pointer_while_held() {
        let rows = rows();
        let mut f = laid_out(&rows);
        let vx = CARET_W + LABEL_W;
        assert_eq!(
            f.pointer(&rows, Some((vx, 4)), true, true, true),
            Act::Slide(4, 0.0)
        );
        assert_eq!(
            f.pointer(&rows, Some((vx + BAR_W - 1, 4)), true, false, true),
            Act::Slide(4, 1.0)
        );
        assert_eq!(
            f.pointer(&rows, Some((vx + BAR_W, 4)), true, false, true),
            Act::None,
            "past the bar"
        );
        // Dragging across other rows does not steal the selection.
        f.pointer(&rows, Some((5, 0)), true, false, true);
        assert_eq!(f.sel, 4);
    }
}
