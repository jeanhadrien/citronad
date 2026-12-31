//! The replay viewer's controls over the game, like a video player: the
//! followed rider's card, the timeline with its rounds and deaths, the
//! playback line, and the viewer's keys. Shown while a replay is open and the
//! menu is closed.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use bevy::ui::{InteractionDisabled, UiGlobalTransform};
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use bevy_flair::prelude::ClassList;
use citronad_replay::MarkerKind;
use client_core::play::{MenuState, PlayThresholds, rubber_fraction};
use client_core::settings::{KeyAction, KeyBindings};
use client_core::team::RiderColors;
use client_core::theme::{Rgb, Theme};
use client_session::viewer::{Pov, Viewer, ViewerCommand, ViewerParams};

use crate::menu::clock;
use crate::notice::Notices;
use crate::shell::{OverlayLayer, ink};
use crate::widgets::{ControlState, set_visible, spawn_text_button};

/// The command a viewer key stands for. Arrows and brackets repeat while held.
fn command_for(code: KeyCode, key: &Key, repeat: bool) -> Option<ViewerCommand> {
    let bracket = match key {
        Key::Character(c) if c.as_str() == "[" => Some(-1),
        Key::Character(c) if c.as_str() == "]" => Some(1),
        _ => match code {
            KeyCode::BracketLeft => Some(-1),
            KeyCode::BracketRight => Some(1),
            _ => None,
        },
    };
    if let Some(direction) = bracket {
        return Some(ViewerCommand::Event(direction));
    }
    match code {
        KeyCode::ArrowLeft => Some(ViewerCommand::Nudge(-1)),
        KeyCode::ArrowRight => Some(ViewerCommand::Nudge(1)),
        _ if repeat => None,
        KeyCode::Space => Some(ViewerCommand::TogglePlay),
        KeyCode::ArrowUp => Some(ViewerCommand::Speed(1)),
        KeyCode::ArrowDown => Some(ViewerCommand::Speed(-1)),
        KeyCode::KeyQ => Some(ViewerCommand::Follow(-1)),
        KeyCode::KeyE => Some(ViewerCommand::Follow(1)),
        KeyCode::F4 => Some(ViewerCommand::Debug),
        KeyCode::KeyV => Some(ViewerCommand::DebugView),
        KeyCode::KeyB => Some(ViewerCommand::Problem(-1)),
        KeyCode::KeyN => Some(ViewerCommand::Problem(1)),
        _ => None,
    }
}

fn viewer_keys(
    mut events: MessageReader<KeyboardInput>,
    viewer: Option<Res<Viewer>>,
    menu: Res<MenuState>,
    notices: Option<Res<Notices>>,
    egui: Option<Res<EguiWantsInput>>,
    mut commands: MessageWriter<ViewerCommand>,
) {
    let blocked = viewer.is_none()
        || menu.captures_input()
        || notices.is_some_and(|n| n.has_alert())
        || egui.is_some_and(|e| e.wants_keyboard_input());
    if blocked {
        events.clear();
        return;
    }
    for event in events.read() {
        if event.state.is_pressed()
            && let Some(command) = command_for(event.key_code, &event.logical_key, event.repeat)
        {
            commands.write(command);
        }
    }
}

/// The timeline's clickable strip.
#[derive(Component)]
struct Track;

/// Click or drag on the timeline moves the playhead.
fn scrub(
    viewer: Option<Res<Viewer>>,
    menu: Res<MenuState>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    tracks: Query<(&ComputedNode, &UiGlobalTransform), With<Track>>,
    mut dragging: Local<bool>,
    mut commands: MessageWriter<ViewerCommand>,
) {
    let (Some(viewer), Some(mouse)) = (viewer, mouse) else {
        return;
    };
    if menu.open || !mouse.pressed(MouseButton::Left) {
        *dragging = false;
        return;
    }
    let (Some(cursor), Ok((node, at))) = (
        windows
            .single()
            .ok()
            .and_then(Window::physical_cursor_position),
        tracks.single(),
    ) else {
        return;
    };
    if mouse.just_pressed(MouseButton::Left) && node.contains_point(*at, cursor) {
        *dragging = true;
    }
    let width = node.size().x;
    if !*dragging || width <= 1.0 {
        return;
    }
    let share = ((cursor.x - (at.translation.x - width / 2.0)) / width).clamp(0.0, 1.0);
    let position = (f64::from(share) * f64::from(viewer.len().saturating_sub(1))).round() as u32;
    if position != viewer.position() {
        commands.write(ViewerCommand::Seek(position));
    }
}

#[derive(Component)]
struct ReplayRoot;

#[derive(Component)]
struct PovButton(Pov);

fn on_pov_press(
    mut event: On<PointerPress>,
    buttons: Query<&PovButton, Without<InteractionDisabled>>,
    menu: Res<MenuState>,
    notices: Option<Res<Notices>>,
    egui: Option<Res<EguiWantsInput>>,
    mut commands: MessageWriter<ViewerCommand>,
) {
    if event.button == PointerButton::Primary
        && !menu.captures_input()
        && !notices.is_some_and(|n| n.has_alert())
        && !egui.is_some_and(|e| e.wants_pointer_input())
        && let Ok(button) = buttons.get(event.entity)
    {
        event.propagate(false);
        commands.write(ViewerCommand::Pov(button.0));
    }
}

fn update_pov(viewer: Option<Res<Viewer>>, mut buttons: Query<(&PovButton, &mut ClassList)>) {
    let Some(viewer) = viewer else { return };
    for (button, mut classes) in &mut buttons {
        let active = button.0 == viewer.pov();
        if active != classes.contains("active") {
            if active {
                classes.add("active");
            } else {
                classes.remove("active");
            }
        }
    }
}

/// A text of the HUD that follows the playhead.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Line {
    Name,
    Speed,
    Rubber,
    Tank,
    Left,
    Brake,
    Right,
    Status,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Fill {
    Rubber,
    Tank,
}

/// The tank's gauge, absent in a room without a brake.
#[derive(Component)]
struct TankGroup;

#[derive(Component)]
struct Playhead;

/// The line naming the scoreboard's key.
#[derive(Component)]
struct ScoreboardHint;

fn name_scoreboard_key(
    bindings: Res<KeyBindings>,
    mut hints: Query<(&mut Text, Ref<ScoreboardHint>)>,
) {
    for (mut text, hint) in &mut hints {
        if bindings.is_changed() || hint.is_added() {
            text.0 = bindings
                .first_label(KeyAction::Scoreboard)
                .map_or_else(String::new, |key| format!("[{key}] SCOREBOARD"));
        }
    }
}

fn percent_along(index: u32, len: u32) -> f32 {
    index as f32 / len.saturating_sub(1).max(1) as f32 * 100.0
}

/// `(round, first index, last index)` of every round of the timeline.
fn rounds(viewer: &Viewer) -> Vec<(u32, u32, u32)> {
    let mut rounds: Vec<(u32, u32, u32)> = Vec::new();
    for marker in viewer.replay().markers() {
        match marker.kind {
            MarkerKind::RoundStart(round) => {
                rounds.push((round, marker.index, viewer.len().saturating_sub(1)));
            }
            MarkerKind::RoundEnd(round) => {
                if let Some(open) = rounds.iter_mut().rfind(|r| r.0 == round) {
                    open.2 = marker.index;
                }
            }
            MarkerKind::Death(_) => {}
        }
    }
    rounds
}

fn at_percent(left: f32) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Percent(left),
        ..default()
    }
}

/// Spawn the controls when a replay opens, remove them when it closes.
fn spawn_controls(
    mut commands: Commands,
    viewer: Option<Res<Viewer>>,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<Entity, With<ReplayRoot>>,
) {
    let Some(viewer) = viewer else {
        for root in &existing {
            commands.entity(root).despawn();
        }
        return;
    };
    let Ok(layer) = layers.single() else {
        return;
    };
    // A replay opened over another's controls gets its own timeline.
    if !viewer.is_added() {
        return;
    }
    for root in &existing {
        commands.entity(root).despawn();
    }
    let summary = viewer.replay().summary();
    let mut title = "REPLAY".to_owned();
    if !summary.room.is_empty() {
        title = format!("{title}  {}", summary.room);
    }
    if summary.kind == citronad_replay::Kind::Client {
        title.push_str("  ·  PARTIAL");
    }
    let rider_keys = if viewer.scenario() {
        "[Q/E] Server rider"
    } else {
        "[Q/E] Rider"
    };
    let len = viewer.len();
    let part = |parent: &mut ChildSpawnerCommands, line: Line, class: &str| {
        parent.spawn((line, Text::new(""), ClassList::new(class)));
    };
    commands.entity(layer).with_children(|layer| {
        layer
            .spawn((
                ReplayRoot,
                Node::default(),
                ClassList::new("layer-full"),
                Visibility::Hidden,
                Pickable::IGNORE,
            ))
            .with_children(|root| {
                root.spawn((Node::default(), ClassList::new("replay-head")))
                    .with_children(|head| {
                        head.spawn((Text::new(title), ClassList::new("replay-title bold")));
                        if viewer.scenario() {
                            head.spawn((Node::default(), ClassList::new("replay-pov")))
                                .with_children(|selector| {
                                    selector
                                        .spawn((Text::new("POV"), ClassList::new("muted bold")));
                                    for pov in [Pov::Server, Pov::A, Pov::B] {
                                        spawn_text_button(
                                            selector,
                                            pov.label(),
                                            "btn replay-pov-button",
                                            (
                                                PovButton(pov),
                                                ControlState::ready_if(
                                                    viewer.has_pov(pov),
                                                    "No matching client track was loaded.",
                                                ),
                                            ),
                                        );
                                    }
                                });
                        }
                    });
                root.spawn((Node::default(), ClassList::new("replay-top-right")))
                    .with_children(|head| {
                        head.spawn((ScoreboardHint, Text::new(""), ClassList::new("muted")));
                    });
                root.spawn((Node::default(), ClassList::new("replay-panel")))
                    .with_children(|panel| {
                        panel
                            .spawn((Node::default(), ClassList::new("replay-card")))
                            .with_children(|card| {
                                part(card, Line::Name, "bold");
                                part(card, Line::Speed, "text-accent bold");
                                let gauge =
                                    |card: &mut ChildSpawnerCommands, fill: Fill, line: Line| {
                                        card.spawn((
                                            Node::default(),
                                            ClassList::new("gauge-track"),
                                        ))
                                        .with_children(
                                            |track| {
                                                track.spawn((
                                                    fill,
                                                    Node {
                                                        height: Val::Percent(100.0),
                                                        ..default()
                                                    },
                                                    BackgroundColor::default(),
                                                ));
                                            },
                                        );
                                        card.spawn((line, Text::new(""), ClassList::new("")));
                                    };
                                card.spawn((Text::new("RUB"), ClassList::new("muted bold")));
                                gauge(card, Fill::Rubber, Line::Rubber);
                                card.spawn((
                                    TankGroup,
                                    Node::default(),
                                    ClassList::new("hud-group"),
                                ))
                                .with_children(|tank| {
                                    tank.spawn((Text::new("TANK"), ClassList::new("muted bold")));
                                    gauge(tank, Fill::Tank, Line::Tank);
                                });
                                part(card, Line::Left, "replay-key");
                                part(card, Line::Brake, "replay-key");
                                part(card, Line::Right, "replay-key");
                            });
                        panel
                            .spawn((Track, Node::default(), ClassList::new("replay-track")))
                            .with_children(|track| {
                                for (round, from, to) in rounds(&viewer) {
                                    let left = percent_along(from, len);
                                    let mut node = at_percent(left);
                                    node.width = Val::Percent(percent_along(to, len) - left);
                                    track
                                        .spawn((node, ClassList::new("replay-round")))
                                        .with_children(|segment| {
                                            segment.spawn((
                                                Text::new(format!("R{round}")),
                                                ClassList::new("muted hint"),
                                            ));
                                        });
                                }
                                for &(index, color) in viewer.deaths() {
                                    track
                                        .spawn((
                                            at_percent(percent_along(index, len)),
                                            ClassList::new("replay-death"),
                                        ))
                                        .with_children(|mark| {
                                            mark.spawn((
                                                Text::new("x"),
                                                ink(Rgb::from_u32(color), 1.0),
                                                ClassList::new("bold"),
                                            ));
                                        });
                                }
                                track.spawn((
                                    Playhead,
                                    at_percent(0.0),
                                    ClassList::new("replay-playhead"),
                                ));
                            });
                        part(panel, Line::Status, "replay-status");
                        panel.spawn((
                            Text::new(format!(
                                "[Space] Play/Pause   [Left/Right] Step   [Up/Down] Speed   \
                                 Prev/Next event: [ and ]   {rider_keys}   [F4] Netcode   \
                                 [Esc] Menu",
                            )),
                            ClassList::new("muted hint"),
                        ));
                    });
            });
    });
}

/// What the card and the playback line read at the playhead.
struct Card {
    color: u32,
    rubber: Option<f32>,
    tank: Option<f32>,
    brake_room: bool,
    lit: [bool; 3],
    texts: [String; 8],
}

fn card(viewer: &Viewer, colors: &RiderColors, params: &ViewerParams) -> Card {
    const UNKNOWN: &str = "unknown";
    let sim = viewer.frame().arena.as_ref().map(|arena| arena.sim);
    let brake_room = sim.is_some_and(|sim| sim.brake_decel_per_sec != 0.0);
    let followed = viewer.followed();
    let rider = followed.and_then(|(_, player)| player.rider.as_ref());
    let drive = rider.and_then(|rider| rider.drive);
    let rubber = drive
        .zip(sim)
        .map(|(drive, sim)| rubber_fraction(drive.rubber, sim.base_rubber));
    let tank = drive.map(|drive| drive.brake_tank.clamp(0.0, 1.0));
    let input = rider.and_then(|rider| rider.input);
    let turned = viewer.turned(params);
    let braking = rider.is_some_and(|rider| rider.braking);
    let shown = |value: Option<f32>| {
        value.map_or_else(|| UNKNOWN.to_owned(), |v| format!("{:.0}%", v * 100.0))
    };
    let (name, color) = followed.map_or_else(
        || ("nobody".to_owned(), 0xFF_FF_FF),
        |(_, player)| {
            let standing = player.standing.team.map(shared::TeamId);
            let team = colors
                .teams()
                .iter()
                .find(|team| Some(team.id) == standing)
                .and_then(|team| colors.team(team.id));
            (player.info.name.clone(), team.unwrap_or(player.info.color))
        },
    );
    let speed = match rider {
        Some(rider) if rider.alive => format!("speed {:.1}x", rider.speed),
        _ => "out".to_owned(),
    };
    let unseen = input.is_none() && drive.is_none();
    let mut status = format!(
        "{}  {}x    {} / {}    tick {}    follow: {name}",
        if viewer.playing() {
            "PLAYING"
        } else {
            "PAUSED "
        },
        viewer.speed(),
        clock(viewer.position(), viewer.tick_hz()),
        clock(viewer.len().saturating_sub(1), viewer.tick_hz()),
        viewer.tick(),
    );
    if !viewer.pov_available() {
        status.push_str(&format!(
            "    POV {} unavailable at this tick",
            viewer.pov().label()
        ));
    } else if !viewer.playing()
        && let Some(clock) = viewer.pov_clock()
        && clock != viewer.tick()
    {
        status.push_str(&format!("    Last POV sample: {clock}"));
    }
    Card {
        color,
        rubber,
        tank,
        brake_room,
        lit: [turned[0], braking, turned[1]],
        texts: [
            name,
            speed,
            shown(rubber),
            shown(tank),
            "< left".to_owned(),
            if unseen {
                "inputs unknown".to_owned()
            } else {
                "brake".to_owned()
            },
            "right >".to_owned(),
            status,
        ],
    }
}

#[allow(clippy::too_many_arguments)]
fn update_controls(
    mut commands: Commands,
    viewer: Option<Res<Viewer>>,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    thresholds: Res<PlayThresholds>,
    params: Res<ViewerParams>,
    colors: RiderColors,
    mut root: Query<&mut Visibility, With<ReplayRoot>>,
    mut lines: Query<(Entity, &Line, &mut Text, &mut ClassList)>,
    mut fills: Query<(&Fill, &mut Node, &mut BackgroundColor), Without<Playhead>>,
    mut tank: Query<&mut Node, (With<TankGroup>, Without<Fill>, Without<Playhead>)>,
    mut playhead: Query<&mut Node, With<Playhead>>,
    mut inked: Local<Option<(Entity, u32)>>,
) {
    for mut vis in &mut root {
        set_visible(&mut vis, viewer.is_some() && !menu.open);
    }
    let Some(viewer) = viewer else {
        return;
    };
    let card = card(&viewer, &colors, &params);
    for mut node in &mut playhead {
        let left = Val::Percent(percent_along(viewer.position(), viewer.len()));
        if node.left != left {
            node.left = left;
        }
    }
    for mut node in &mut tank {
        let display = if card.brake_room {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    for (fill, mut node, mut background) in &mut fills {
        let (value, color) = match fill {
            Fill::Rubber => (
                card.rubber,
                theme.rubber_color(
                    card.rubber.unwrap_or(0.0),
                    thresholds.rubber_red_max,
                    thresholds.rubber_amber_max,
                ),
            ),
            Fill::Tank => (card.tank, theme.body),
        };
        let width = Val::Percent(value.unwrap_or(0.0) * 100.0);
        if node.width != width {
            node.width = width;
        }
        background.set_if_neq(BackgroundColor(Color::srgb_u8(color.0, color.1, color.2)));
    }
    for (entity, line, mut text, mut classes) in &mut lines {
        let label = &card.texts[*line as usize];
        if &text.0 != label {
            text.0.clone_from(label);
        }
        let lit = match line {
            Line::Left => Some(card.lit[0]),
            Line::Brake => Some(card.lit[1]),
            Line::Right => Some(card.lit[2]),
            _ => None,
        };
        if let Some(lit) = lit
            && classes.contains("lit") != lit
        {
            if lit {
                classes.add("lit");
            } else {
                classes.remove("lit");
            }
        }
        if *line == Line::Name && *inked != Some((entity, card.color)) {
            *inked = Some((entity, card.color));
            commands
                .entity(entity)
                .insert(ink(Rgb::from_u32(card.color), 1.0));
        }
    }
}

/// The viewer's keys, timeline and on-screen controls.
pub fn add_replay_hud(app: &mut App) {
    app.init_resource::<PlayThresholds>();
    app.init_resource::<ViewerParams>();
    app.add_message::<ViewerCommand>();
    app.add_observer(on_pov_press);
    app.add_systems(
        Update,
        (
            viewer_keys,
            scrub,
            spawn_controls,
            update_pov,
            update_controls,
            name_scoreboard_key,
        )
            .chain(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_the_bindings_keep_for_the_viewer_is_one_of_its_keys() {
        for code in client_core::settings::VIEWER_KEYS {
            let key = Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified);
            assert!(command_for(code, &key, false).is_some(), "{code:?}");
        }
    }

    #[test]
    fn held_arrows_repeat_and_space_does_not() {
        let key = Key::Space;
        assert_eq!(
            command_for(KeyCode::Space, &key, false),
            Some(ViewerCommand::TogglePlay)
        );
        assert_eq!(command_for(KeyCode::Space, &key, true), None);
        assert_eq!(
            command_for(KeyCode::ArrowLeft, &Key::ArrowLeft, true),
            Some(ViewerCommand::Nudge(-1))
        );
        // A layout that types brackets elsewhere.
        assert_eq!(
            command_for(KeyCode::Digit5, &Key::Character("[".into()), false),
            Some(ViewerCommand::Event(-1))
        );
    }
}
