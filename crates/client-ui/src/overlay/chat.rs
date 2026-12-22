//! In-game chat overlay (`bevy_ui` + `bevy_flair`). Headless chat state,
//! protocol and typing live in `citronad-client-session::chat`.
//!
//! A player line is the sender's name in their color then the message; a
//! system line (kills, joins) is all in the accent. Lines fade out with age
//! (`visible_lines`), in `ChatParams::fade_steps` steps so a fading line
//! rebuilds a few times, not every frame.

use bevy::prelude::*;
use bevy_flair::prelude::{ClassList, InlineStyle};

pub use client_session::chat::*;

use crate::shell::{OverlayLayer, ink};
use client_core::look::Look;
use client_core::play::{GameView, MenuState};
use client_core::theme::{Rgb, Theme};
use client_session::connection::Session;

#[derive(Component)]
struct ChatRoot;

/// The typing caret.
const CARET: &str = "\u{258c}";

/// One span of a drawn line: text and its color (packed RGB) at an opacity.
#[derive(Clone, Debug, PartialEq)]
struct Span {
    text: String,
    color: Rgb,
    alpha: f32,
}

/// `alpha` rounded up to one of `steps` levels: a fading line changes a few
/// times, not every frame.
fn stepped(alpha: f32, steps: f32) -> f32 {
    let steps = steps.max(1.0);
    ((alpha.clamp(0.0, 1.0) * steps).ceil() / steps).clamp(0.0, 1.0)
}

/// The spans of each shown line, oldest first, and the typing prompt last.
fn lines(
    entries: &[(&ChatEntry, f32)],
    theme: &Theme,
    steps: f32,
    prompt: Option<(&str, Rgb, &str)>,
) -> Vec<Vec<Span>> {
    let span = |text: String, color, alpha| Span { text, color, alpha };
    let mut out: Vec<Vec<Span>> = entries
        .iter()
        .map(|(entry, alpha)| {
            let alpha = stepped(*alpha, steps);
            if entry.system || entry.name.is_empty() {
                vec![span(entry.text.clone(), theme.accent, alpha)]
            } else {
                vec![
                    span(
                        format!("{}: ", entry.name),
                        Rgb::from_u32(entry.color),
                        alpha,
                    ),
                    span(entry.text.clone(), theme.body, alpha),
                ]
            }
        })
        .collect();
    if let Some((name, color, typed)) = prompt {
        out.push(vec![
            span(format!("{name}: "), color, 1.0),
            span(format!("{typed}{CARET}"), theme.body, 1.0),
        ]);
    }
    out
}

fn ink_of(span: &Span) -> InlineStyle {
    ink(span.color, span.alpha)
}

fn draw_chat(
    mut commands: Commands,
    time: Res<Time<Real>>,
    session: Res<Session>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    look: Res<Look>,
    chat: Res<ChatState>,
    log: Res<ChatLog>,
    params: Res<ChatParams>,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<Entity, With<ChatRoot>>,
    mut last: Local<Option<Vec<Vec<Span>>>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let rendered = if !view.live() || menu.open {
        Vec::new()
    } else {
        let entries = visible_lines(&log, time.elapsed_secs_f64(), chat.typing, &params);
        let prompt = chat.typing.then(|| {
            (
                session.name(),
                Rgb::from_u32(look.color),
                chat.buffer.as_str(),
            )
        });
        lines(&entries, &theme, params.fade_steps, prompt)
    };
    if last.as_ref() == Some(&rendered) {
        return;
    }
    *last = Some(rendered.clone());

    for e in &existing {
        commands.entity(e).despawn();
    }
    if rendered.is_empty() {
        return;
    }
    commands.entity(layer).with_children(|root| {
        root.spawn((
            ChatRoot,
            Node::default(),
            // The viewer's controls sit under the kill feed.
            ClassList::new(if view.replaying() {
                "chat-box over-replay"
            } else {
                "chat-box"
            }),
            Pickable::IGNORE,
        ))
        .with_children(|box_node| {
            for line in rendered {
                let mut spans = line.into_iter();
                let Some(first) = spans.next() else {
                    continue;
                };
                box_node
                    .spawn((Text::new(first.text.clone()), ink_of(&first)))
                    .with_children(|text| {
                        for span in spans {
                            let style = ink_of(&span);
                            text.spawn((TextSpan::new(span.text), style));
                        }
                    });
            }
        });
    });
}

pub fn add_chat(app: &mut App) {
    app.init_resource::<ChatState>();
    app.init_resource::<ChatLog>();
    app.init_resource::<ChatParams>();
    app.add_systems(Update, (receive_chat, apply_log_cap, draw_chat).chain());
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::protocol::{KillCause, KillLine};

    #[test]
    fn fading_is_stepped() {
        assert_eq!(stepped(1.0, FADE_STEPS), 1.0);
        assert_eq!(stepped(0.9, FADE_STEPS), stepped(0.88, FADE_STEPS));
        assert_ne!(stepped(0.7, FADE_STEPS), stepped(0.88, FADE_STEPS));
        assert_eq!(stepped(0.0, FADE_STEPS), 0.0);
    }

    #[test]
    fn only_a_player_line_carries_its_sender_color_and_the_prompt_comes_last() {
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
        let entries: Vec<_> = log.0.iter().map(|entry| (entry, 0.5)).collect();
        let shown = lines(
            &entries,
            &theme,
            FADE_STEPS,
            Some(("me", Rgb(9, 9, 9), "hi")),
        );
        assert_eq!(shown.len(), 3);
        // An event is one span in the accent, names included.
        assert_eq!(shown[0].len(), 1);
        assert_eq!(shown[0][0].color, theme.accent);
        // A message: the sender's name in their color, then the text.
        assert_eq!(shown[1][0].text, "jh: ");
        assert_eq!(shown[1][0].color, Rgb::from_u32(rider));
        assert_eq!(shown[1][1].color, theme.body);
        assert_eq!(shown[1][1].alpha, 0.5);
        // The prompt never fades.
        assert_eq!(shown[2][1].text, format!("hi{CARET}"));
        assert_eq!(shown[2][1].alpha, 1.0);
    }
}
