//! The tutorial, started from the menu: a local game (`local`), on desktop and
//! in the browser. It is a script (`script::TUTORIAL`) run in this world, so
//! there is no server to start or poll; this module starts it, draws what the
//! script shows (the [`ModeHud`] component: message, objective, result), the
//! turn keys and the goal area. Any scripted experience is drawn the same way.
//! Leaving is `local::stop`. A scripted match mode, online or in practice,
//! shows its HUD the same way, out of the round banner's way.
use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::settings::{InputCode, KeyAction, KeyBindings};
use game::api::{BannerKind, ModeHud};

pub use client_core::play::TutorialView;
use client_core::play::{LocalKind, MenuState, StopLocalGame, TutorialGoal};

use crate::widgets::spawn_text_button;

/// A `.luau` script to play instead of the shipped tutorial (authoring and
/// tests; desktop only, the browser always plays the shipped one).
pub const TUTORIAL_FILE_ENV: &str = "CITRONAD_TUTORIAL";

/// A `.luau` experience to start with the client (desktop only).
pub const MODE_FILE_ENV: &str = "CITRONAD_MODE";

/// What the menu shows of the last start: why it failed, if it did.
#[derive(Resource, Default)]
pub struct TutorialState {
    error: Option<String>,
}

impl TutorialState {
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Start the tutorial on this client. The start is queued; on success the
    /// menu closes, on failure (a bad script file) [`TutorialState::error`]
    /// says why.
    pub fn start(commands: &mut Commands) {
        commands.queue(move |world: &mut World| {
            let result = source()
                .and_then(|source| client_session::local::start_script(world, "tutorial", &source));
            finish_start(world, "Tutorial", result);
        });
    }

    /// Start a practice match on this client (the same menu feedback as
    /// [`TutorialState::start`]; the error line names the practice).
    pub fn start_practice(commands: &mut Commands, room: &'static str, hz: f64) {
        commands.queue(move |world: &mut World| {
            let result = client_session::local::start_practice_with(world, room, hz);
            finish_start(world, "Practice", result);
        });
    }
}

/// Keep `what failed: why` for the Main screen. On success the menu closes
/// as the game comes on screen (`menu::close_over_game`).
fn finish_start(world: &mut World, what: &str, result: Result<(), String>) {
    world.resource_mut::<TutorialState>().error =
        result.err().map(|e| format!("{what} failed: {e}"));
}

/// The script to play: `CITRONAD_TUTORIAL` if set (desktop), else the shipped
/// tutorial.
fn source() -> Result<String, String> {
    #[cfg(not(target_family = "wasm"))]
    if let Some(path) = std::env::var_os(TUTORIAL_FILE_ENV).filter(|p| !p.is_empty()) {
        return std::fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}", std::path::Path::new(&path).display()));
    }
    Ok(script::TUTORIAL.to_owned())
}

/// Start the script [`MODE_FILE_ENV`] names, once.
#[cfg(not(target_family = "wasm"))]
fn start_mode_file(mut done: Local<bool>, mut commands: Commands) {
    if std::mem::replace(&mut *done, true) {
        return;
    }
    let Some(path) = std::env::var_os(MODE_FILE_ENV).filter(|p| !p.is_empty()) else {
        return;
    };
    commands.queue(move |world: &mut World| {
        let name = std::path::Path::new(&path).display().to_string();
        let result = std::fs::read_to_string(&path)
            .map_err(|e| format!("{name}: {e}"))
            .and_then(|source| client_session::local::start_script(world, &name, &source));
        finish_start(world, "Mode", result);
    });
}

/// Registers the state and the systems that draw the tutorial.
pub fn add_tutorial(app: &mut App) {
    app.init_resource::<TutorialState>();
    app.init_resource::<TutorialGoal>();
    app.add_observer(on_leave_press);
    app.add_systems(Update, (sync_goal, (draw, light_caps).chain()));
    #[cfg(not(target_family = "wasm"))]
    app.add_systems(Update, start_mode_file);
}

/// Publish the active goal rectangle for `render` to outline.
fn sync_goal(hud: Option<Single<&ModeHud>>, mut goal: ResMut<TutorialGoal>) {
    let next = hud.and_then(|hud| hud.goal_area).map(|area| area.to_rect());
    if goal.0 != next {
        goal.0 = next;
    }
}

/// Everything the overlay shows, rebuilt when it changes.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    card: Option<Card>,
    /// The objective while riding, or the result of a ride.
    line: Option<String>,
    counters: Vec<String>,
    /// Label and filled share.
    bars: Vec<(String, f32)>,
    /// The left and right turn keys.
    keys: Option<[Vec<(KeyCode, String)>; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Card {
    title: Option<String>,
    /// Why the last ride failed.
    fail: Option<String>,
    text: String,
    /// What to press, and whether the script listens yet.
    go_on: Option<(String, bool)>,
    /// A button back to the menu: nothing else will happen.
    leave: bool,
}

fn shown(hud: &ModeHud, bindings: &KeyBindings) -> Shown {
    let message = hud.message.as_deref().map(|text| name_keys(text, bindings));
    let banner = hud.banner.as_ref();
    let done = banner.is_some_and(|b| b.kind == BannerKind::Done);
    let card = if let Some(error) = &hud.error {
        Some(Card {
            title: banner.map(|b| b.text.clone()),
            text: error.clone(),
            leave: true,
            ..Card::default()
        })
    } else if done {
        Some(Card {
            title: banner.map(|b| b.text.clone()),
            text: message.unwrap_or_default(),
            leave: true,
            ..Card::default()
        })
    } else {
        message.map(|text| Card {
            title: hud.step.map(|(n, of)| format!("STEP {n} / {of}")),
            fail: banner.map(|b| b.text.clone()),
            text,
            go_on: hud
                .prompt
                .as_deref()
                .map(|prompt| (name_keys(prompt, bindings), hud.input_ready)),
            leave: false,
        })
    };
    let line = if card.is_some() {
        None
    } else if let Some(banner) = banner {
        Some(banner.text.clone())
    } else {
        let objective = hud.objective.as_deref().map(|t| name_keys(t, bindings));
        let secs = hud.secs_left.map(|secs| format!("{secs}s"));
        let parts: Vec<String> = objective.into_iter().chain(secs).collect();
        (!parts.is_empty()).then(|| parts.join("   "))
    };
    Shown {
        card,
        line,
        counters: hud
            .counters
            .iter()
            .map(|c| format!("{}: {}", c.label, c.value))
            .collect(),
        bars: hud
            .bars
            .iter()
            .map(|b| (b.label.clone(), b.fraction))
            .collect(),
        keys: hud
            .show_keys
            .then(|| [KeyAction::Left, KeyAction::Right].map(|a| caps(a, bindings))),
    }
}

/// The keyboard keys of an action and what they print, arrows last.
fn caps(action: KeyAction, bindings: &KeyBindings) -> Vec<(KeyCode, String)> {
    let mut caps: Vec<_> = bindings
        .keys(action)
        .iter()
        .filter_map(|b| match b.code {
            InputCode::Key(code) => Some((code, b.label.clone())),
            InputCode::Mouse { .. } => None,
        })
        .collect();
    caps.sort_by_key(|(code, _)| is_arrow(*code));
    caps
}

fn is_arrow(code: KeyCode) -> bool {
    use KeyCode::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    matches!(code, ArrowLeft | ArrowRight | ArrowUp | ArrowDown)
}

/// Put the player's keys in a step's text: `Q/S/D`, or the arrow if that is
/// all there is.
fn name_keys(text: &str, bindings: &KeyBindings) -> String {
    let mut text = text.to_owned();
    for (name, action) in [
        ("{left}", KeyAction::Left),
        ("{right}", KeyAction::Right),
        ("{brake}", KeyAction::Brake),
    ] {
        let mut keys = caps(action, bindings);
        if keys.iter().any(|(code, _)| !is_arrow(*code)) {
            keys.retain(|(code, _)| !is_arrow(*code));
        }
        let labels: Vec<_> = keys.into_iter().map(|(_, label)| label).collect();
        text = text.replace(name, &labels.join("/"));
    }
    text
}

#[derive(Component)]
struct TutorialRoot;

/// A key drawn on screen, lit while held.
#[derive(Component)]
struct Cap(KeyCode);

/// The button of a card that leaves the experience.
#[derive(Component)]
struct Leave;

fn on_leave_press(
    mut ev: On<PointerPress>,
    buttons: Query<(), With<Leave>>,
    menu: Res<MenuState>,
    mut commands: Commands,
) {
    if ev.button == PointerButton::Primary && !menu.open && buttons.contains(ev.entity) {
        ev.propagate(false);
        commands.trigger(StopLocalGame);
    }
}

/// Spawn what the tutorial shows, hidden under the menu.
fn draw(
    mut commands: Commands,
    hud: Option<Single<&ModeHud>>,
    kind: Option<Res<LocalKind>>,
    menu: Res<MenuState>,
    bindings: Res<KeyBindings>,
    layers: Query<Entity, With<crate::shell::OverlayLayer>>,
    existing: Query<Entity, With<TutorialRoot>>,
    mut last: Local<Shown>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    // An experience has the screen to itself; a match has its round banner.
    let experience = kind.is_some_and(|kind| *kind == LocalKind::Tutorial);
    let mut next = hud
        .filter(|_| !menu.open)
        .map(|hud| shown(&hud, &bindings))
        .unwrap_or_default();
    // A match is left from its menu, not from a mode's card.
    if let Some(card) = &mut next.card {
        card.leave &= experience;
    }
    if *last == next {
        return;
    }
    for e in &existing {
        commands.entity(e).despawn();
    }
    commands.entity(layer).with_children(|root| {
        let strips = next.line.iter().chain(&next.counters);
        if strips.clone().next().is_some() || !next.bars.is_empty() || next.card.is_some() {
            let class = if experience {
                // Where a match announces its rounds.
                "round-banner"
            } else {
                "mode-banner"
            };
            spawn_root(root, class).with_children(|banner| {
                for text in strips {
                    banner
                        .spawn((Node::default(), ClassList::new("hud-strip")))
                        .with_child((Text::new(text), ClassList::new("bold")));
                }
                for (label, fraction) in &next.bars {
                    spawn_bar(banner, label, *fraction);
                }
                if let Some(card) = &next.card {
                    spawn_card(banner, card);
                }
            });
        }
        if let Some([left, right]) = &next.keys {
            spawn_root(root, "layer-full hud-sides").with_children(|sides| {
                spawn_keys(sides, "Left", left);
                spawn_keys(sides, "Right", right);
            });
        }
    });
    *last = next;
}

fn spawn_bar(banner: &mut ChildSpawnerCommands, label: &str, fraction: f32) {
    banner
        .spawn((Node::default(), ClassList::new("hud-strip")))
        .with_children(|strip| {
            strip.spawn(Text::new(label));
            strip
                .spawn((Node::default(), ClassList::new("gauge-track")))
                .with_child((
                    Node {
                        width: Val::Percent(fraction * 100.0),
                        ..default()
                    },
                    ClassList::new("gauge-bar gauge-fill"),
                ));
        });
}

fn spawn_root<'a>(root: &'a mut ChildSpawnerCommands, class: &str) -> EntityCommands<'a> {
    root.spawn((
        TutorialRoot,
        Node::default(),
        ClassList::new(class),
        Pickable::IGNORE,
    ))
}

fn spawn_card(banner: &mut ChildSpawnerCommands, card: &Card) {
    banner
        .spawn((Node::default(), ClassList::new("card card-accent-top")))
        .with_children(|node| {
            if let Some(title) = &card.title {
                node.spawn((Text::new(title), ClassList::new("text-accent bold")));
            }
            if let Some(fail) = &card.fail {
                node.spawn((Text::new(fail), ClassList::new("text-warn")));
            }
            node.spawn(Text::new(&card.text));
            if let Some((go_on, ready)) = &card.go_on {
                let class = if *ready { "text-accent" } else { "muted" };
                node.spawn((Text::new(go_on), ClassList::new(class)));
            }
            if card.leave {
                spawn_text_button(node, "Back to menu", "btn", Leave);
            }
        });
}

fn spawn_keys(sides: &mut ChildSpawnerCommands, label: &str, keys: &[(KeyCode, String)]) {
    sides
        .spawn((Node::default(), ClassList::new("card")))
        .with_children(|node| {
            node.spawn((Text::new(label), ClassList::new("bold")));
            node.spawn((Node::default(), ClassList::new("btn-row")))
                .with_children(|row| {
                    for (i, (code, label)) in keys.iter().enumerate() {
                        if i > 0 && is_arrow(*code) {
                            row.spawn((Text::new("or"), ClassList::new("muted")));
                        }
                        row.spawn((Cap(*code), Node::default(), ClassList::new("btn")))
                            .with_child(Text::new(label));
                    }
                });
        });
}

fn light_caps(keys: Res<ButtonInput<KeyCode>>, mut caps: Query<(&Cap, &mut ClassList)>) {
    const LIT: &str = "focused";
    for (cap, mut classes) in &mut caps {
        let lit = keys.pressed(cap.0);
        if lit != classes.contains(LIT) {
            if lit {
                classes.add(LIT);
            } else {
                classes.remove(LIT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game::api::HudBanner;

    #[test]
    fn a_ride_shows_only_its_objective_and_a_message_waits_on_a_card() {
        let bindings = KeyBindings::default();
        let riding = ModeHud {
            step: Some((1, 2)),
            objective: Some("Reach it".into()),
            show_keys: true,
            ..ModeHud::default()
        };
        let ride = shown(&riding, &bindings);
        assert_eq!(ride.line.as_deref(), Some("Reach it"));
        assert!(ride.card.is_none() && ride.keys.is_some());
        let late = ModeHud {
            secs_left: Some(2),
            ..riding.clone()
        };
        assert_eq!(
            shown(&late, &bindings).line.as_deref(),
            Some("Reach it   2s")
        );
        let again = ModeHud {
            message: Some("Read me.".into()),
            banner: Some(HudBanner {
                text: "Out of time.".into(),
                kind: BannerKind::Fail,
            }),
            ..riding
        };
        let read = shown(&again, &bindings);
        assert!(read.line.is_none());
        let card = read.card.unwrap();
        assert_eq!(card.text, "Read me.");
        assert_eq!(card.fail.as_deref(), Some("Out of time."));
        assert!(!card.leave);
    }

    #[test]
    fn an_end_or_an_error_offers_the_way_back_to_the_menu() {
        let bindings = KeyBindings::default();
        let done = ModeHud {
            banner: Some(HudBanner {
                text: "DONE".into(),
                kind: BannerKind::Done,
            }),
            ..ModeHud::default()
        };
        assert!(shown(&done, &bindings).card.unwrap().leave);
        let broken = ModeHud {
            error: Some("boom".into()),
            ..ModeHud::default()
        };
        let card = shown(&broken, &bindings).card.unwrap();
        assert!(card.leave && card.text == "boom");
    }

    #[test]
    fn texts_name_the_keys_the_player_has() {
        let mut bindings = KeyBindings::default();
        bindings.rename(KeyCode::KeyA, "Q");
        assert_eq!(name_keys("Turn {left}!", &bindings), "Turn Q/S/D!");
        for _ in 0..3 {
            bindings.remove_key(KeyAction::Left, 0).unwrap();
        }
        assert_eq!(name_keys("{left} {brake}", &bindings), "← Space");
    }
}
