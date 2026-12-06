//! The few pieces every screen shares. Pure functions on a ratatui `Buffer`,
//! so tests read cells, not pixels.

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Margin, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};

use super::focus::{Focus, Kind, MenuParams, Row, Screen, spans, value_x};
use super::raster::BACKING;
use super::rgb;
use client_core::theme::{Rgb, Theme};

/// Cells of a gauge bar (default of `HudParams::gauge_cells`).
pub const GAUGE_CELLS: usize = 12;

/// A text span in a theme colour.
pub fn text(s: impl Into<String>, color: Rgb) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(rgb(color)))
}

/// In-game text: no panel, but a translucent dark box so it stays legible
/// over the arena.
pub fn backed(spans: Vec<Span<'static>>) -> Line<'static> {
    Line::from(spans).bg(BACKING)
}

/// `RUB [▓▓▓▓░░░░] 50%`: the filled part snaps to whole cells, so the line
/// only changes (and re-rasterises) when a cell does.
pub fn gauge(
    label: &str,
    fraction: f32,
    value: &str,
    fill: Rgb,
    theme: &Theme,
    cells: usize,
) -> Line<'static> {
    let on = (fraction.clamp(0.0, 1.0) * cells as f32).round() as usize;
    backed(vec![
        text(format!("{label} ["), theme.body),
        text("\u{2593}".repeat(on), fill),
        text("\u{2591}".repeat(cells.saturating_sub(on)), theme.track),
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
        .border_style(Style::new().fg(rgb(theme.panel_edge)))
        .style(Style::new().bg(rgb(theme.panel_fill)));
    let inner = block.inner(area);
    Clear.render(area, buf);
    block.render(area, buf);
    inner
}

/// Cells of a text field's background.
pub const FIELD_W: u16 = 20;

/// A colour halfway to `fill`: disabled text.
pub fn dimmed(color: Rgb, fill: Rgb) -> Rgb {
    let mix = |c: u8, f: u8| ((u16::from(c) + u16::from(f)) / 2) as u8;
    Rgb(
        mix(color.0, fill.0),
        mix(color.1, fill.1),
        mix(color.2, fill.2),
    )
}

/// Draw `line` on row `y` of `inner`, as wide as the area (so it can align).
fn put(buf: &mut Buffer, inner: Rect, y: u16, line: &Line<'static>) {
    if y < inner.bottom() {
        line.render(Rect::new(inner.x, y, inner.width, 1), buf);
    }
}

/// A menu screen: the dimmed backdrop, a centred panel with the pinned lines,
/// the rows (scrolled so the selection shows) and the pinned foot. Records
/// where each row went in `focus.hits` and the empty window in `focus.hole`.
/// `blink` is the caret's phase.
pub fn draw_screen(
    buf: &mut Buffer,
    theme: &Theme,
    screen: &Screen,
    focus: &mut Focus,
    blink: bool,
) {
    let area = buf.area;
    let params = focus.params;
    buf.reset();
    buf.set_style(area, Style::new().bg(BACKING));
    let rows = &screen.rows;
    let note_h = u16::from(rows.iter().any(|r| r.note.is_some()));
    let fixed = screen.head.len() as u16 + screen.hole + screen.foot.len() as u16 + note_h;
    let panel_h = (fixed + rows.len() as u16 + 2).min(area.height);
    // The title and a blank line above the panel, the whole block centred,
    // only when it all fits: the panel never shrinks for the title.
    let title_w = screen.title.iter().map(Line::width).max().unwrap_or(0) as u16;
    let title_h = screen.title.len() as u16;
    let lift = if title_h > 0 && title_w <= area.width && title_h + 1 + panel_h <= area.height {
        title_h + 1
    } else {
        0
    };
    let top = area.y + (area.height - panel_h - lift) / 2;
    focus.title = (lift > 0).then(|| {
        let at = Rect::new(area.x + (area.width - title_w) / 2, top, title_w, title_h);
        for (y, line) in (at.y..).zip(&screen.title) {
            line.render(Rect::new(at.x, y, at.width, 1), buf);
        }
        at
    });
    let w = screen.width.min(area.width);
    let rect = Rect::new(area.x + (area.width - w) / 2, top + lift, w, panel_h);
    let inner = panel(buf, rect, theme).inner(Margin::new(1, 0));
    focus.hole = None;
    focus.hits = vec![Rect::ZERO; rows.len()];
    if inner.is_empty() {
        return;
    }

    let mut y = inner.y;
    for line in &screen.head {
        put(buf, inner, y, line);
        y += 1;
    }
    let hole = Rect::new(inner.x, y, inner.width, screen.hole).intersection(inner);
    if !hole.is_empty() {
        focus.hole = Some(hole);
        buf.set_style(hole, Style::new().bg(rgb(theme.track)));
    }
    y += screen.hole;

    let vis = usize::from(inner.height.saturating_sub(fixed));
    if focus.sel < focus.scroll {
        focus.scroll = focus.sel;
    } else if vis > 0 && focus.sel >= focus.scroll + vis {
        focus.scroll = focus.sel + 1 - vis;
    }
    focus.scroll = focus.scroll.min(rows.len().saturating_sub(vis));
    let rows_y = y;
    for (i, row) in rows.iter().enumerate().skip(focus.scroll).take(vis) {
        let at = Rect::new(inner.x, y, inner.width, 1);
        focus.hits[i] = at;
        let selected = i == focus.sel;
        draw_row(
            buf,
            theme,
            at,
            row,
            selected.then_some(&*focus),
            blink,
            &params,
        );
        y += 1;
    }
    let arrow = Style::new().fg(rgb(theme.body));
    if vis > 0 && focus.scroll > 0 {
        buf.set_string(inner.right() - 1, rows_y, "\u{2191}", arrow);
    }
    if vis > 0 && focus.scroll + vis < rows.len() {
        buf.set_string(inner.right() - 1, y - 1, "\u{2193}", arrow);
    }
    if let Some(note) = rows
        .get(focus.sel)
        .filter(|r| r.enabled)
        .and_then(|r| r.note.as_deref())
        && y < inner.bottom()
    {
        let style = Style::new().fg(rgb(theme.danger));
        buf.set_stringn(inner.x, y, note, inner.width.into(), style);
    }
    y += note_h;
    for line in &screen.foot {
        put(buf, inner, y, line);
        y += 1;
    }
}

/// One row. `selected` carries the focus when this row has it: the label side
/// is inverted (the whole row for an action) and the caret blinks.
fn draw_row(
    buf: &mut Buffer,
    theme: &Theme,
    at: Rect,
    row: &Row,
    selected: Option<&Focus>,
    blink: bool,
    p: &MenuParams,
) {
    let fill = theme.panel_fill;
    let color = match (row.enabled, row.color) {
        (true, c) => c.unwrap_or(theme.text),
        (false, c) => dimmed(c.unwrap_or(theme.body), fill),
    };
    let plain = Style::new().fg(rgb(color)).bg(rgb(fill));
    let accent = Style::new().fg(rgb(theme.accent)).bg(rgb(fill));
    buf.set_style(at, plain);
    let label_w = match row.kind {
        Kind::Action => at.width,
        _ => p.caret_w + p.label_w - 1,
    };
    let label = Rect::new(at.x, at.y, label_w.min(at.width), 1);
    let label_style = if selected.is_some() {
        Style::new().fg(rgb(fill)).bg(rgb(theme.accent))
    } else {
        plain
    };
    buf.set_style(label, label_style);
    if selected.is_some() && blink {
        buf.set_string(at.x, at.y, ">", label_style);
    }
    let text_w = usize::from(label.width.saturating_sub(p.caret_w));
    buf.set_stringn(at.x + p.caret_w, at.y, &row.label, text_w, label_style);

    let vx = value_x(at, p);
    match &row.kind {
        Kind::Action => {}
        Kind::Choice { opts, .. } | Kind::Chips { chips: opts, .. } => {
            for (k, (opt, (off, w))) in opts.iter().zip(spans(opts)).enumerate() {
                if vx + off + w > at.right() {
                    break;
                }
                let current = match (&row.kind, selected) {
                    (Kind::Choice { cur, .. }, _) => *cur == k,
                    (_, Some(focus)) => focus.chip == k,
                    _ => false,
                };
                let text = match (row.enabled, opt.color, current) {
                    (false, ..) => plain,
                    (true, Some(c), _) => plain.fg(rgb(c)),
                    (true, None, true) => accent,
                    (true, None, false) => plain.fg(rgb(theme.body)),
                };
                let (open, close) = if current { ("[", "]") } else { (" ", " ") };
                buf.set_string(vx + off, at.y, open, accent);
                buf.set_stringn(vx + off + 1, at.y, &opt.text, usize::from(w - 2), text);
                buf.set_string(vx + off + w - 1, at.y, close, accent);
            }
        }
        Kind::Slider { frac, text } => {
            let on = ((frac.clamp(0.0, 1.0) * f32::from(p.bar_w)).round() as u16).min(p.bar_w);
            buf.set_string(vx, at.y, "\u{2588}".repeat(on.into()), accent);
            let track = plain.fg(rgb(theme.track));
            buf.set_string(
                vx + on,
                at.y,
                "\u{2591}".repeat((p.bar_w - on).into()),
                track,
            );
            let room = at.right().saturating_sub(vx + p.bar_w + 1);
            buf.set_stringn(vx + p.bar_w + 1, at.y, text, room.into(), plain);
        }
        Kind::Text { value, hint } => {
            let field = Rect::new(vx, at.y, p.field_w.min(at.right().saturating_sub(vx)), 1);
            let editing = selected.is_some_and(|f| f.editing);
            let (shown, fg) = if editing {
                (format!("{value}\u{258c}"), theme.accent)
            } else if value.is_empty() {
                (hint.clone(), dimmed(color, fill))
            } else {
                (value.clone(), color)
            };
            let style = Style::new().fg(rgb(fg)).bg(rgb(theme.track));
            buf.set_style(field, style);
            buf.set_stringn(field.x, at.y, &shown, field.width.into(), style);
        }
    }
}

/// Row `y` of `buf` as a string (used by buffer-level UI tests).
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
        let line = |f| gauge("RUB", f, "50%", theme.accent, &theme, GAUGE_CELLS).to_string();
        assert_eq!(
            line(0.5),
            "RUB [\u{2593}\u{2593}\u{2593}\u{2593}\u{2593}\u{2593}\u{2591}\u{2591}\u{2591}\u{2591}\u{2591}\u{2591}] 50%"
        );
        assert_eq!(line(0.0), line(0.04));
        assert_ne!(line(0.0), line(0.06));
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

    fn list(n: usize) -> Screen {
        Screen {
            title: vec![],
            width: 20,
            head: vec![Line::from("TITLE")],
            hole: 0,
            rows: (0..n).map(|i| Row::action(format!("row {i}"))).collect(),
            foot: vec![],
            start: 0,
        }
    }

    #[test]
    fn a_screen_inverts_the_selection_and_scrolls_to_keep_it_visible() {
        let theme = Theme::default();
        // 8 lines: border, title, 5 rows, border.
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 8));
        let screen = list(10);
        let mut focus = Focus::default();
        draw_screen(&mut buf, &theme, &screen, &mut focus, true);
        let first = focus.hits[0];
        assert!(row_text(&buf, first.y).contains("row 0"));
        assert_eq!(buf[(first.x, first.y)].symbol(), ">", "the caret is on");
        assert_eq!(buf[(first.x + 3, first.y)].bg, rgb(theme.accent));
        assert_eq!(focus.hits[9], Rect::ZERO, "scrolled out");

        focus.sel = 9;
        draw_screen(&mut buf, &theme, &screen, &mut focus, false);
        assert_eq!(focus.scroll, 5);
        let last = focus.hits[9];
        assert!(row_text(&buf, last.y).contains("row 9"));
        assert_eq!(buf[(last.x, last.y)].symbol(), " ", "the caret is off");
        assert_eq!(focus.hits[0], Rect::ZERO);
        assert_eq!(buf[(last.x + 3, last.y)].bg, rgb(theme.accent));
        assert_eq!(buf[(first.x + 3, first.y)].bg, rgb(theme.panel_fill));
    }

    #[test]
    fn a_screen_never_draws_outside_a_small_grid() {
        let theme = Theme::default();
        let tall = Screen {
            head: (0..8).map(|i| Line::from(format!("head {i}"))).collect(),
            ..list(9)
        };
        let holed = Screen {
            hole: 7,
            rows: vec![Row::action("a").note("because")],
            ..list(1)
        };
        for area in [Rect::ZERO, Rect::new(0, 0, 40, 5), Rect::new(0, 0, 3, 3)] {
            for screen in [&tall, &holed] {
                let mut focus = Focus::default();
                let mut buf = Buffer::empty(area);
                draw_screen(&mut buf, &theme, screen, &mut focus, true);
                assert_eq!(focus.hits.len(), screen.rows.len());
            }
        }
        let mut focus = Focus::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 8));
        draw_screen(&mut buf, &theme, &holed, &mut focus, true);
        assert!(
            focus.hole.is_some_and(|h| h.height < 7),
            "the hole is cut to the panel"
        );
    }

    #[test]
    fn a_screen_leaves_a_hole_and_dims_what_is_behind() {
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        buf.set_string(0, 0, "game", Style::new());
        let screen = Screen { hole: 3, ..list(2) };
        let mut focus = Focus::default();
        draw_screen(&mut buf, &theme, &screen, &mut focus, true);
        let hole = focus.hole.unwrap();
        assert_eq!((hole.width, hole.height), (16, 3));
        assert_eq!(buf[(hole.x, hole.y)].bg, rgb(theme.track));
        assert_eq!(buf[(0, 0)].symbol(), " ", "the old frame is wiped");
        assert_eq!(buf[(0, 0)].bg, BACKING);
        assert_eq!(
            buf[(hole.x + 2, hole.bottom())].symbol(),
            "r",
            "rows follow the hole"
        );
    }

    #[test]
    fn a_panel_is_boxed_and_opaque() {
        let theme = Theme::default();
        let area = Rect::new(2, 1, 10, 4);
        let mut buf = Buffer::empty(Rect::new(0, 0, 14, 6));
        let inner = panel(&mut buf, area, &theme);
        assert_eq!(inner, Rect::new(3, 2, 8, 2));
        assert_eq!(buf[(2, 1)].symbol(), "\u{250c}");
        assert_eq!(buf[(4, 2)].bg, rgb(theme.panel_fill));
    }
}
