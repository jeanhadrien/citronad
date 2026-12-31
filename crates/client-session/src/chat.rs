//! Headless player chat: the typing state machine, received-line log and
//! kill-feed formatting. The top-left TUI overlay lives in `citronad-client::chat`.
//!
//! Everything is event-driven. `chat_controls` only acts on keyboard events,
//! `receive_chat` only on arriving messages. Text comes from raw `KeyboardInput`
//! messages (the same source as the turn keys), so there is no egui focus to
//! race against: while [`ChatState::captures_input`] is true the turn keys are
//! ignored entirely.

use std::collections::VecDeque;

use bevy::ecs::message::MessageReader;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use client_core::play::{ConnectionPhase, GameView, MenuState, SessionSnapshot};
use client_core::settings::{KeyAction, KeyBindings};
use lightyear::prelude::{Client, Connected, MessageReceiver, MessageSender};
use shared::ModeCue;
use shared::protocol::{
    ChatChannel, ChatLine, ChatSend, KillCause, KillLine, MAX_CHAT_CHARS, ModeCueNotice,
    is_chat_char, sanitize_chat,
};

pub use client_core::play::{ChatReceived, ChatState, KillNotice};

/// Lines kept in memory.
pub const LOG_CAP: usize = 50;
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
pub const FADE_STEPS: f32 = 16.0;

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

/// One received line and when it arrived (`Time<Real>` seconds).
pub struct ChatEntry {
    pub name: String,
    pub text: String,
    /// Sender color (packed RGB).
    pub color: u32,
    pub at: f64,
    /// A server notice (kill feed): `text` is the whole line, drawn with no
    /// sender in the event colour.
    pub system: bool,
}

/// The shell-log line of a death: `> escher derezzed by jh`.
pub(crate) fn kill_text(kill: &KillLine) -> String {
    let victim = &kill.victim;
    match &kill.cause {
        KillCause::Wall => format!("> {victim} hit a wall"),
        KillCause::OwnTrail => format!("> {victim} hit their own trail"),
        KillCause::Trail { killer, .. } => format!("> {victim} derezzed by {killer}"),
        KillCause::Shot { killer, .. } => format!("> {victim} shot by {killer}"),
        KillCause::Splat { killer, .. } => format!("> {victim} run over by {killer}"),
    }
}

#[derive(Resource, Default)]
pub struct ChatLog(pub VecDeque<ChatEntry>);

impl ChatLog {
    pub fn push(&mut self, entry: ChatEntry, cap: usize) {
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
pub fn apply_log_cap(params: Res<ChatParams>, mut log: ResMut<ChatLog>) {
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

/// Keyboard side of the chat: the chat key opens the box (and is not typed
/// into it, held or not), Enter sends, Escape cancels, Backspace erases and printable text is appended.
///
/// Runs in `PreUpdate` after `menu_controls` (which leaves Escape alone while
/// the box is open) and before the turn keys are read.
pub fn chat_controls(
    mut key_events: MessageReader<KeyboardInput>,
    mut chat: ResMut<ChatState>,
    mut log: ResMut<ChatLog>,
    session: Res<SessionSnapshot>,
    view: GameView,
    menu: Res<MenuState>,
    bindings: Res<KeyBindings>,
    mut senders: Query<&mut MessageSender<ChatSend>, (With<Client>, With<Connected>)>,
    mut opener: Local<Option<KeyCode>>,
) {
    chat.swallow_this_frame = false;
    // No chat in a local game or a replay: nobody to talk to.
    let alone = view.local() || view.replaying();
    if !view.live() || alone || menu.open {
        chat.close();
        // (Neither has a session: their kill feed stays.)
        if !alone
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
        // The key that opened the box stays out of it until released.
        if *opener == Some(event.key_code) && (event.repeat || !event.state.is_pressed()) {
            if !event.state.is_pressed() {
                *opener = None;
            }
            continue;
        }
        if !event.state.is_pressed() {
            continue;
        }
        if !chat.typing {
            if bindings.is(KeyAction::Chat, event.key_code)
                && !event.repeat
                && !menu.block_this_frame
            {
                chat.typing = true;
                chat.swallow_this_frame = true;
                *opener = Some(event.key_code);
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

/// Move arriving chat lines and kill notices into the log.
pub fn receive_chat(
    time: Res<Time<Real>>,
    mut clients: Query<
        (
            Option<&mut MessageReceiver<ChatLine>>,
            Option<&mut MessageReceiver<KillLine>>,
        ),
        (With<Client>, With<Connected>),
    >,
    mut log: ResMut<ChatLog>,
    params: Res<ChatParams>,
    mut notices: MessageWriter<KillNotice>,
    mut chat_received: MessageWriter<ChatReceived>,
) {
    let at = time.elapsed_secs_f64();
    for (chat, kills) in &mut clients {
        if let Some(mut chat) = chat {
            for line in chat.receive() {
                log.push(
                    ChatEntry {
                        name: line.name,
                        text: line.text,
                        color: line.color,
                        at,
                        system: false,
                    },
                    params.log_cap,
                );
                chat_received.write(ChatReceived);
            }
        }
        if let Some(mut kills) = kills {
            for kill in kills.receive() {
                push_kill(&mut log, &kill, at, params.log_cap);
                notices.write(KillNotice(kill));
            }
        }
    }
}

/// Hand the server's mode sounds on as [`ModeCue`]s, as a local game writes them.
pub fn receive_cues(
    mut clients: Query<&mut MessageReceiver<ModeCueNotice>, (With<Client>, With<Connected>)>,
    mut cues: MessageWriter<ModeCue>,
) {
    for mut receiver in &mut clients {
        cues.write_batch(receiver.receive().map(|notice| notice.0));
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
        },
        cap,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
