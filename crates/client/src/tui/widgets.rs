//! The few pieces every screen shares. Pure functions on a ratatui `Buffer`,
//! so tests read cells, not pixels.

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};

use super::raster::BACKING;
use crate::theme::{Rgb, Theme};

/// Cells of a gauge bar.
const GAUGE_CELLS: usize = 8;

/// A text span in a theme colour.
pub fn text(s: impl Into<String>, color: Rgb) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(color.into()))
}

/// In-game text: no panel, but a translucent dark box so it stays legible
/// over the arena.
pub fn backed(spans: Vec<Span<'static>>) -> Line<'static> {
    Line::from(spans).bg(BACKING)
}

/// `RUB [▓▓▓▓░░░░] 50%`: the filled part snaps to whole cells, so the line
/// only changes (and re-rasterises) when a cell does.
pub fn gauge(label: &str, fraction: f32, value: &str, fill: Rgb, theme: &Theme) -> Line<'static> {
    let on = (fraction.clamp(0.0, 1.0) * GAUGE_CELLS as f32).round() as usize;
    backed(vec![
        text(format!("{label} ["), theme.body),
        text("\u{2593}".repeat(on), fill),
        text("\u{2591}".repeat(GAUGE_CELLS - on), theme.track),
        text("] ", theme.body),
        text(value, fill),
    ])
}

/// Draw `lines` one per row inside `area`, aligned horizontally, stacked down
/// from the top or (with `bottom`) up from the bottom. Each line is only as
/// wide as its text, so its backing hugs it.
pub fn stack(
    buf: &mut Buffer,
    area: Rect,
    align: Alignment,
    bottom: bool,
    lines: Vec<Line<'static>>,
) {
    let count = lines.len() as u16;
    for (i, line) in lines.into_iter().enumerate() {
        let w = (line.width() as u16).min(area.width);
        let x = match align {
            Alignment::Left => area.x,
            Alignment::Center => area.x + (area.width - w) / 2,
            Alignment::Right => area.right() - w,
        };
        let row = if bottom {
            count - i as u16
        } else {
            i as u16 + 1
        };
        let y = if bottom {
            area.bottom().saturating_sub(row)
        } else {
            area.y + row - 1
        };
        if y < area.y || y >= area.bottom() {
            continue;
        }
        line.render(Rect::new(x, y, w, 1), buf);
    }
}

/// An opaque boxed panel (menus, banners), wiping what was drawn under it.
/// Returns the area inside the border.
pub fn panel(buf: &mut Buffer, area: Rect, theme: &Theme) -> Rect {
    let block = Block::bordered()
        .border_style(Style::new().fg(theme.panel_edge.into()))
        .style(Style::new().bg(theme.panel_fill.into()));
    let inner = block.inner(area);
    Clear.render(area, buf);
    block.render(area, buf);
    inner
}

#[cfg(test)]
pub fn row_text(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gauge_snaps_to_whole_cells() {
        let theme = Theme::default();
        let line = |f| gauge("RUB", f, "50%", theme.accent, &theme).to_string();
        assert_eq!(
            line(0.5),
            "RUB [\u{2593}\u{2593}\u{2593}\u{2593}\u{2591}\u{2591}\u{2591}\u{2591}] 50%"
        );
        assert_eq!(line(0.0), line(0.05));
        assert_ne!(line(0.0), line(0.07));
        assert_eq!(line(7.0), line(1.0));
    }

    #[test]
    fn lines_stack_from_the_chosen_edge_and_hug_their_text() {
        let area = Rect::new(0, 0, 20, 5);
        let mut buf = Buffer::empty(area);
        let a = || backed(vec![text("ab", Rgb(1, 2, 3))]);
        stack(&mut buf, area, Alignment::Right, true, vec![a(), a()]);
        assert_eq!(row_text(&buf, 3).trim(), "ab");
        assert_eq!(row_text(&buf, 4).trim(), "ab");
        assert_eq!(buf[(18, 4)].symbol(), "a");
        assert_eq!(buf[(17, 4)].symbol(), " ");
        assert_eq!(buf[(18, 4)].bg, BACKING);
        // Only the text carries the backing.
        assert_eq!(buf[(17, 4)].bg, ratatui::style::Color::Reset);

        let mut top = Buffer::empty(area);
        stack(&mut top, area, Alignment::Center, false, vec![a()]);
        assert_eq!(top[(9, 0)].symbol(), "a");
    }

    #[test]
    fn a_panel_is_boxed_and_opaque() {
        let theme = Theme::default();
        let area = Rect::new(2, 1, 10, 4);
        let mut buf = Buffer::empty(Rect::new(0, 0, 14, 6));
        let inner = panel(&mut buf, area, &theme);
        assert_eq!(inner, Rect::new(3, 2, 8, 2));
        assert_eq!(buf[(2, 1)].symbol(), "\u{250c}");
        assert_eq!(buf[(4, 2)].bg, theme.panel_fill.into());
    }
}
