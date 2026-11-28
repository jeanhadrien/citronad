//! Player chat: the typing state machine, the received-line log and the
//! top-left overlay.
//!
//! Everything is event-driven. `chat_controls` only acts on keyboard events,
//! `receive_chat` only on arriving messages, and the overlay is a pure function
//! of the log. Text comes from raw `KeyboardInput` messages (the same source as
//! the turn keys), so there is no egui focus to race against: while
//! [`ChatState::captures_input`] is true the turn keys are ignored entirely.

use std::collections::VecDeque;

use bevy::ecs::message::MessageReader;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use lightyear::prelude::{Client, Connected, MessageReceiver, MessageSender};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Margin, Rect};
use ratatui::text::{Line, Span};
use shared::protocol::{
    ChatChannel, ChatLine, ChatSend, KillCause, KillLine, MAX_CHAT_CHARS, is_chat_char,
    sanitize_chat,
};

use crate::connection::{ConnectionPhase, Session};
use crate::look::Look;
use crate::menu::MenuState;
use crate::play::GameView;
use crate::theme::{Rgb, Theme};
use crate::tui::fx::{Effects, Slot};
use crate::tui::widgets::{backed, stack, text};
use crate::tui::{Tui, TuiSet};

/// Lines kept in memory.
const LOG_CAP: usize = 50;
/// Lines shown while typing (the log is the history, the screen stays small).
const SHOWN_WHILE_TYPING: usize = 8;
/// Lines shown while idle (only fresh ones).
const SHOWN_WHILE_IDLE: usize = 8;
/// A line stays fully visible this long, then fades out over [`FADE_SECS`].
const VISIBLE_SECS: f64 = 8.0;
const FADE_SECS: f64 = 2.0;
/// Wrap width of the overlay, in cells.
const WIDTH: u16 = 45;
/// A fading line dims in this many colour steps.
const FADE_STEPS: f32 = 16.0;

/// The chat's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct ChatParams {
    #[reflect(@1.0..=200.0)]
    pub log_cap: usize,
    #[reflect(@1.0..=50.0)]
    pub shown_while_typing: usize,
    #[reflect(@1.0..=50.0)]
    pub shown_while_idle: usize,
    #[reflect(@0.0..=30.0)]
    pub visible_secs: f64,
    #[reflect(@0.1..=10.0)]
    pub fade_secs: f64,
    #[reflect(@10.0..=120.0)]
    pub width: u16,
    #[reflect(@1.0..=16.0)]
    pub fade_steps: f32,
}

impl Default for ChatParams {
    fn default() -> Self {
        ChatParams {
            log_cap: LOG_CAP,
            shown_while_typing: SHOWN_WHILE_TYPING,
            shown_while_idle: SHOWN_WHILE_IDLE,
            visible_secs: VISIBLE_SECS,
            fade_secs: FADE_SECS,
            width: WIDTH,
            fade_steps: FADE_STEPS,
        }
    }
}

/// Whether the player is composing a message, and what they typed so far.
#[derive(Resource, Default)]
pub struct ChatState {
    pub typing: bool,
    pub buffer: String,
    /// A chat key was handled this frame; the turn keys must ignore it (the
    /// frame that closes the box would otherwise leak its keys into the game).
    swallow_this_frame: bool,
}

impl ChatState {
    pub fn captures_input(&self) -> bool {
        self.typing || self.swallow_this_frame
    }

    fn close(&mut self) {
        self.typing = false;
        self.buffer.clear();
    }
}

/// One received line and when it arrived (`Time<Real>` seconds).
pub struct ChatEntry {
    pub name: String,
    pub text: String,
    /// Sender color (packed RGB).
    pub color: u32,
    pub at: f64,
    /// A server notice (kill feed): `parts` is the whole line, drawn with no
    /// sender; `text` is the same line as plain text.
    pub system: bool,
    /// Pieces of a system line: `Some(rgb)` is a rider's name in its color,
    /// `None` is plain notice text in the warn colour.
    pub parts: Vec<(String, Option<u32>)>,
}

/// The shell-log line of a death, in pieces: `> escher derezzed by jh`, the
/// names carrying their rider's color.
fn kill_parts(kill: &KillLine) -> Vec<(String, Option<u32>)> {
    let plain = |s: &str| (s.to_owned(), None);
    let victim = (kill.victim.clone(), Some(kill.victim_color));
    match &kill.cause {
        KillCause::Wall => vec![plain("> "), victim, plain(" hit a wall")],
        KillCause::OwnTrail => vec![plain("> "), victim, plain(" hit their own trail")],
        KillCause::Trail { killer, color } => vec![
            plain("> "),
            victim,
            plain(" derezzed by "),
            (killer.clone(), Some(*color)),
        ],
    }
}

/// The line of [`kill_parts`] as plain text.
pub(crate) fn kill_text(kill: &KillLine) -> String {
    kill_parts(kill).into_iter().map(|(s, _)| s).collect()
}

#[derive(Resource, Default)]
pub struct ChatLog(pub VecDeque<ChatEntry>);

impl ChatLog {
    fn push(&mut self, entry: ChatEntry, cap: usize) {
        self.truncate(cap.saturating_sub(1));
        self.0.push_back(entry);
    }

    /// Drop the oldest lines until at most `cap` remain.
    fn truncate(&mut self, cap: usize) {
        while self.0.len() > cap {
            self.0.pop_front();
        }
    }
}

/// A lowered `log_cap` drops the oldest lines at once.
fn apply_log_cap(params: Res<ChatParams>, mut log: ResMut<ChatLog>) {
    if params.is_changed() && log.0.len() > params.log_cap {
        log.truncate(params.log_cap);
    }
}

/// Opacity of a line of the given age: 1 while fresh, then fading to 0.
pub fn line_alpha(age: f64, params: &ChatParams) -> f32 {
    (1.0 - (age - params.visible_secs) / params.fade_secs).clamp(0.0, 1.0) as f32
}

/// The lines to draw, oldest first, with their opacity: the recent history
/// while typing, otherwise only the lines that have not faded away.
pub fn visible_lines<'a>(
    log: &'a ChatLog,
    now: f64,
    typing: bool,
    params: &ChatParams,
) -> Vec<(&'a ChatEntry, f32)> {
    let mut lines: Vec<_> = log
        .0
        .iter()
        .rev()
        .map(|entry| {
            let alpha = if typing {
                1.0
            } else {
                line_alpha(now - entry.at, params)
            };
            (entry, alpha)
        })
        .filter(|(_, alpha)| *alpha > 0.0)
        .take(if typing {
            params.shown_while_typing
        } else {
            params.shown_while_idle
        })
        .collect();
    lines.reverse();
    lines
}

/// Append a typed character unless it is not allowed or the box is full.
fn push_char(buffer: &mut String, c: char) {
    if is_chat_char(c) && buffer.chars().count() < MAX_CHAT_CHARS {
        buffer.push(c);
    }
}

/// Keyboard side of the chat: Enter opens the box (and sends when open),
/// Escape cancels, Backspace erases and printable text is appended.
///
/// Runs in `PreUpdate` after `menu_controls` (which leaves Escape alone while
/// the box is open) and before the turn keys are read.
pub fn chat_controls(
    mut key_events: MessageReader<KeyboardInput>,
    mut chat: ResMut<ChatState>,
    mut log: ResMut<ChatLog>,
    session: Res<Session>,
    view: GameView,
    menu: Res<MenuState>,
    mut senders: Query<&mut MessageSender<ChatSend>, (With<Client>, With<Connected>)>,
) {
    chat.swallow_this_frame = false;
    // No chat in a local game: Enter does nothing (nobody to talk to).
    if !view.live() || view.local() || menu.open {
        chat.close();
        // (A local game has no session: its kill feed stays.)
        if !view.local()
            && matches!(
                session.phase(),
                ConnectionPhase::Offline | ConnectionPhase::Connecting
            )
        {
            log.0.clear();
        }
        key_events.clear();
        return;
    }
    for event in key_events.read() {
        if !event.state.is_pressed() {
            continue;
        }
        if !chat.typing {
            if event.logical_key == Key::Enter && !event.repeat && !menu.block_this_frame {
                chat.typing = true;
                chat.swallow_this_frame = true;
            }
            continue;
        }
        chat.swallow_this_frame = true;
        match &event.logical_key {
            Key::Escape => chat.close(),
            Key::Enter => {
                if let Some(text) = sanitize_chat(&chat.buffer) {
                    for mut sender in &mut senders {
                        sender.send::<ChatChannel>(ChatSend { text: text.clone() });
                    }
                }
                chat.close();
            }
            Key::Backspace => {
                chat.buffer.pop();
            }
            _ => {
                if let Some(text) = &event.text {
                    for c in text.chars() {
                        push_char(&mut chat.buffer, c);
                    }
                }
            }
        }
    }
}

/// A kill line just entered the log, once per line (online from the server's
/// feed, local from the game's own). Audio reads it.
#[derive(Message)]
pub struct KillNotice(pub KillLine);

/// Move arriving chat lines and kill notices into the log.
pub fn receive_chat(
    time: Res<Time<Real>>,
    mut clients: Query<
        (
            &mut MessageReceiver<ChatLine>,
            &mut MessageReceiver<KillLine>,
        ),
        (With<Client>, With<Connected>),
    >,
    mut log: ResMut<ChatLog>,
    params: Res<ChatParams>,
    mut notices: MessageWriter<KillNotice>,
) {
    let at = time.elapsed_secs_f64();
    for (mut chat, mut kills) in &mut clients {
        for line in chat.receive() {
            log.push(
                ChatEntry {
                    name: line.name,
                    text: line.text,
                    color: line.color,
                    at,
                    system: false,
                    parts: Vec::new(),
                },
                params.log_cap,
            );
        }
        for kill in kills.receive() {
            push_kill(&mut log, &kill, at, params.log_cap);
            notices.write(KillNotice(kill));
        }
    }
}

/// Put a death in the log as a kill-feed line (`at`: real seconds). Online it
/// comes from the server's `KillLine`; a local game builds the same line with
/// `KillLine::of`.
pub fn push_kill(log: &mut ChatLog, kill: &KillLine, at: f64, cap: usize) {
    log.push(
        ChatEntry {
            name: String::new(),
            text: kill_text(kill),
            color: 0,
            at,
            system: true,
            parts: kill_parts(kill),
        },
        cap,
    );
}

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
                entry
                    .parts
                    .iter()
                    .map(|(piece, rider)| {
                        let color = rider.map_or(theme.warn, Rgb::from_u32);
                        text(piece.clone(), faded(color, *alpha, params.fade_steps))
                    })
                    .collect()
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
    app.add_systems(
        Update,
        draw_chat
            .in_set(TuiSet::Draw)
            .before(crate::render::round::draw_round),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| crate::tui::widgets::row_text(buf, y).trim_end().to_owned())
            .collect()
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
                    parts: Vec::new(),
                },
                LOG_CAP,
            );
        }
        log
    }

    #[test]
    fn kill_lines_read_like_a_shell_log() {
        let kill = |cause| {
            kill_text(&KillLine {
                victim: "jh".into(),
                victim_color: 0x11_22_33,
                cause,
            })
        };
        assert_eq!(kill(KillCause::Wall), "> jh hit a wall");
        assert_eq!(kill(KillCause::OwnTrail), "> jh hit their own trail");
        assert_eq!(
            kill(KillCause::Trail {
                killer: "escher".into(),
                color: 0x44_55_66
            }),
            "> jh derezzed by escher"
        );
    }

    #[test]
    fn kill_line_names_carry_their_rider_color() {
        let parts = kill_parts(&KillLine {
            victim: "jh".into(),
            victim_color: 0x11_22_33,
            cause: KillCause::Trail {
                killer: "escher".into(),
                color: 0x44_55_66,
            },
        });
        let colors: Vec<_> = parts.iter().map(|(_, c)| *c).collect();
        assert_eq!(colors, [None, Some(0x11_22_33), None, Some(0x44_55_66)]);

        // Drawn: the names get their colors, the rest the warn colour.
        let theme = Theme::default();
        let entry = ChatEntry {
            name: String::new(),
            text: String::new(),
            color: 0,
            at: 0.0,
            system: true,
            parts,
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 1));
        let area = buf.area;
        draw_lines(
            &mut buf,
            area,
            &theme,
            &ChatParams::default(),
            &[(&entry, 1.0)],
            None,
        );
        let fg = |x| buf[(x, 0)].fg;
        assert_eq!(fg(0), theme.warn.into());
        assert_eq!(fg(2), Rgb::from_u32(0x11_22_33).into());
        assert_eq!(fg(17), Rgb::from_u32(0x44_55_66).into());
    }

    #[test]
    fn lines_fade_after_a_while() {
        let p = ChatParams::default();
        assert_eq!(line_alpha(0.0, &p), 1.0);
        assert_eq!(line_alpha(VISIBLE_SECS, &p), 1.0);
        assert!((line_alpha(VISIBLE_SECS + FADE_SECS / 2.0, &p) - 0.5).abs() < 1e-6);
        assert_eq!(line_alpha(VISIBLE_SECS + FADE_SECS, &p), 0.0);
    }

    #[test]
    fn idle_view_hides_old_lines_and_typing_view_shows_history() {
        let p = ChatParams::default();
        let log = log_with(&[0.0, 95.0, 99.0]);
        let idle: Vec<_> = visible_lines(&log, 100.0, false, &p)
            .iter()
            .map(|(entry, _)| entry.text.clone())
            .collect();
        assert_eq!(idle, ["1", "2"]);
        assert_eq!(visible_lines(&log, 100.0, true, &p).len(), 3);
    }

    #[test]
    fn log_is_capped() {
        let log = log_with(&vec![0.0; LOG_CAP + 10]);
        assert_eq!(log.0.len(), LOG_CAP);
        assert_eq!(log.0.front().unwrap().text, "10");
    }

    #[test]
    fn lowering_the_cap_truncates_the_log() {
        let mut app = App::new();
        app.init_resource::<ChatParams>();
        app.insert_resource(log_with(&[0.0; 10]));
        app.add_systems(Update, apply_log_cap);
        app.update();
        assert_eq!(app.world().resource::<ChatLog>().0.len(), 10);
        app.world_mut().resource_mut::<ChatParams>().log_cap = 4;
        app.update();
        assert_eq!(app.world().resource::<ChatLog>().0.len(), 4);
        assert_eq!(
            app.world().resource::<ChatLog>().0.front().unwrap().text,
            "6"
        );
    }

    #[test]
    fn typed_text_is_filtered_and_bounded() {
        let mut buffer = String::new();
        for c in "héllo\u{202E}\u{7} wörld ù$".chars() {
            push_char(&mut buffer, c);
        }
        assert_eq!(buffer, "héllo wörld ù$");
        for _ in 0..MAX_CHAT_CHARS + 5 {
            push_char(&mut buffer, 'x');
        }
        assert_eq!(buffer.chars().count(), MAX_CHAT_CHARS);
    }
}
