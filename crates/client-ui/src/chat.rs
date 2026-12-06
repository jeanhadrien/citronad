//! Top-left TUI chat overlay. Headless chat state, protocol and typing live in
//! `citronad-client-session::chat`.

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Margin, Rect};
use ratatui::text::{Line, Span};

pub use client_session::chat::*;

use client_core::look::Look;
use client_core::play::{GameView, MenuState};
use client_core::theme::{Rgb, Theme};
use client_session::connection::Session;
use client_tui::fx::{Effects, Slot};
use client_tui::widgets::{backed, stack, text};
use client_tui::{Tui, TuiDrawSet};

/// Top-left chat: no panel, a translucent backing behind the text keeps it
/// legible over the arena. The caret is a plain block; blinking comes with
/// the menu's text fields.
// Bevy injects each resource as its own parameter; the count is structural.
pub fn draw_chat(
    mut tui: ResMut<Tui>,
    time: Res<Time<Real>>,
    session: Res<Session>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    chat: Res<ChatState>,
    log: Res<ChatLog>,
    params: Res<ChatParams>,
    look: Res<Look>,
    mut fx: ResMut<Effects>,
    mut newest: Local<f64>,
) {
    if !view.live() || menu.open {
        return;
    }
    let lines = visible_lines(&log, time.elapsed_secs_f64(), chat.typing, &params);
    let prompt = chat.typing.then(|| {
        (
            session.name(),
            Rgb::from_u32(look.color),
            chat.buffer.as_str(),
        )
    });
    if lines.is_empty() && prompt.is_none() {
        return;
    }
    let area = tui.area().inner(Margin::new(1, 1));
    let last = draw_lines(&mut tui.buf, area, &theme, &params, &lines, prompt);
    // A line that arrived since the last frame fades in.
    let at = lines.last().map_or(0.0, |(entry, _)| entry.at);
    if let Some(last) = last
        && at > *newest
    {
        fx.start(Slot::Chat, last);
    }
    *newest = at;
}

/// Wrap the entries and the typing prompt to `params.width` cells and stack them
/// from the top of `area`; when they do not all fit, the oldest are dropped.
/// Returns where the newest entry went.
fn draw_lines(
    buf: &mut Buffer,
    area: Rect,
    theme: &Theme,
    params: &ChatParams,
    entries: &[(&ChatEntry, f32)],
    prompt: Option<(&str, Rgb, &str)>,
) -> Option<Rect> {
    let area = Rect::new(area.x, area.y, area.width.min(params.width), area.height);
    let wrapped: Vec<Vec<Line<'static>>> = entries
        .iter()
        .map(|(entry, alpha)| {
            let spans = if entry.system {
                vec![text(
                    entry.text.clone(),
                    faded(theme.accent, *alpha, params.fade_steps),
                )]
            } else {
                vec![
                    text(
                        format!("{}: ", entry.name),
                        faded(Rgb::from_u32(entry.color), *alpha, params.fade_steps),
                    ),
                    text(
                        entry.text.clone(),
                        faded(theme.body, *alpha, params.fade_steps),
                    ),
                ]
            };
            wrap(spans, area.width)
        })
        .collect();
    let last_len = wrapped.last().map_or(0, Vec::len);
    let mut lines: Vec<Line<'static>> = wrapped.into_iter().flatten().collect();
    // The newest entry ends where the prompt starts.
    let prompt_at = lines.len();
    if let Some((name, color, typed)) = prompt {
        lines.extend(wrap(
            vec![
                text(format!("{name}: "), color),
                text(format!("{typed}\u{258c}"), theme.body),
            ],
            area.width,
        ));
    }
    let skip = lines.len().saturating_sub(area.height as usize);
    let lines = lines
        .into_iter()
        .skip(skip)
        .map(|line| backed(line.spans))
        .collect();
    stack(buf, area, Alignment::Left, false, lines);
    let end = prompt_at.saturating_sub(skip);
    let start = end.saturating_sub(last_len);
    (end > start).then(|| {
        Rect::new(
            area.x,
            area.y + start as u16,
            area.width,
            (end - start) as u16,
        )
    })
}

/// A colour dimmed to the current step of a fade: `steps` distinct
/// values, so a fading line re-rasterises a few times, not every frame.
fn faded(color: Rgb, alpha: f32, steps: f32) -> Rgb {
    let k = (alpha * steps).ceil() / steps;
    let dim = |c: u8| (f32::from(c) * k).round() as u8;
    Rgb(dim(color.0), dim(color.1), dim(color.2))
}

/// Break styled text into lines of at most `width` cells, at spaces when it
/// can and in the middle of a word when a word is wider than a line.
fn wrap(spans: Vec<Span<'static>>, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width.max(1));
    let mut lines = vec![];
    let mut line = Line::default();
    let mut x = 0;
    for span in spans {
        for word in span.content.split_inclusive(' ') {
            // A word that fits on a fresh line moves there whole.
            let w = Span::raw(word.trim_end()).width();
            if x + w > width && x > 0 && w <= width {
                lines.push(std::mem::take(&mut line));
                x = 0;
            }
            for c in word.chars() {
                let cw = Span::raw(c.to_string()).width();
                if x + cw > width {
                    if c == ' ' {
                        continue;
                    }
                    lines.push(std::mem::take(&mut line));
                    x = 0;
                }
                x += cw;
                match line.spans.last_mut() {
                    Some(last) if last.style == span.style => last.content.to_mut().push(c),
                    _ => line.spans.push(Span::styled(c.to_string(), span.style)),
                }
            }
        }
    }
    lines.push(line);
    lines
}

pub fn add_chat(app: &mut App) {
    app.init_resource::<ChatParams>();
    app.add_systems(Update, apply_log_cap);
    // Before the round bar: where they overlap on a narrow grid, the bar wins.
    app.add_systems(Update, draw_chat.in_set(TuiDrawSet::Chat));
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::protocol::{KillCause, KillLine};

    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| client_tui::widgets::row_text(buf, y).trim_end().to_owned())
            .collect()
    }

    fn log_with(arrivals: &[f64]) -> ChatLog {
        let mut log = ChatLog::default();
        for (i, at) in arrivals.iter().enumerate() {
            log.push(
                ChatEntry {
                    name: "a".into(),
                    text: i.to_string(),
                    color: 0,
                    at: *at,
                    system: false,
                },
                LOG_CAP,
            );
        }
        log
    }

    #[test]
    fn lines_wrap_to_the_width_at_spaces_and_inside_long_words() {
        let plain = |s: &str| wrap(vec![Span::raw(s.to_owned())], 10);
        let text_of = |lines: Vec<Line<'static>>| -> Vec<String> {
            lines.iter().map(ToString::to_string).collect()
        };
        assert_eq!(text_of(plain("hello big world")), ["hello big ", "world"]);
        assert_eq!(text_of(plain("abcdefghijklmnop")), ["abcdefghij", "klmnop"]);
        assert_eq!(text_of(plain("")), [""]);
        // Styles survive the cut.
        let lines = wrap(
            vec![
                text("ann: ", Rgb(1, 2, 3)),
                text("a long message here", Rgb(4, 5, 6)),
            ],
            12,
        );
        assert_eq!(text_of(lines.clone()), ["ann: a long ", "message here"]);
        assert_eq!(lines[1].spans[0].style, text("", Rgb(4, 5, 6)).style);
    }

    #[test]
    fn fading_is_stepped_and_the_typing_prompt_is_always_shown() {
        let c = Rgb(200, 100, 40);
        assert_eq!(faded(c, 1.0, FADE_STEPS), c);
        assert_eq!(faded(c, 0.9, FADE_STEPS), faded(c, 0.88, FADE_STEPS));
        assert_ne!(faded(c, 0.7, FADE_STEPS), faded(c, 0.88, FADE_STEPS));
        assert_eq!(faded(c, 0.0, FADE_STEPS), Rgb(0, 0, 0));

        let theme = Theme::default();
        let log = log_with(&[0.0, 1.0, 2.0, 3.0]);
        let entries = visible_lines(&log, 4.0, false, &ChatParams::default());
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 3));
        let area = buf.area;
        let newest = draw_lines(
            &mut buf,
            area,
            &theme,
            &ChatParams::default(),
            &entries,
            Some(("me", Rgb(9, 9, 9), "hi")),
        );
        // Three rows for four lines and a prompt: the newest are kept.
        assert_eq!(rows(&buf), ["a: 2", "a: 3", "me: hi\u{258c}"]);
        assert_eq!(newest, Some(Rect::new(0, 1, 30, 1)));
    }

    #[test]
    fn only_a_player_line_carries_its_sender_color() {
        let rider = 0x11_22_33;
        let mut log = ChatLog::default();
        push_kill(
            &mut log,
            &KillLine {
                victim: "jh".into(),
                victim_color: rider,
                cause: KillCause::Trail {
                    killer: "escher".into(),
                    color: rider,
                },
            },
            0.0,
            LOG_CAP,
        );
        log.push(
            ChatEntry {
                name: "jh".into(),
                text: "gg".into(),
                color: rider,
                at: 0.0,
                system: false,
            },
            LOG_CAP,
        );
        let theme = Theme::default();
        let entries: Vec<_> = log.0.iter().map(|entry| (entry, 1.0)).collect();
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 2));
        let area = buf.area;
        draw_lines(
            &mut buf,
            area,
            &theme,
            &ChatParams::default(),
            &entries,
            None,
        );
        let fg = |x, y| buf[(x, y)].fg;
        let event = fg(0, 0);
        let width = log.0[0].text.len() as u16;
        assert!(
            (0..width).all(|x| fg(x, 0) == event),
            "one colour, names too"
        );
        assert_ne!(event, client_tui::rgb(Rgb::from_u32(rider)));
        assert_eq!(
            fg(0, 1),
            client_tui::rgb(Rgb::from_u32(rider)),
            "the sender's name"
        );
        assert_ne!(fg(4, 1), event, "a message is not an event");
    }
}
