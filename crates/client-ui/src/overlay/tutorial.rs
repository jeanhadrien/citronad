//! The tutorial, started from the menu: a local game (`local`), on desktop and
//! in the browser. The `game` crate runs it in this world, so there is no
//! server to start or poll; this module starts it, shows its status (the
//! `TutorialStatus` resource: message, objective, result), the turn keys and
//! the goal area, and hides the round bar and death panel while it runs.
//! Leaving is `local::stop`.
//!
//! The player never has to read and ride at once: a message is a card over the
//! frozen scene, a ride shows one short objective line.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::settings::{InputCode, KeyAction, KeyBindings};
use game::tutorial::{Phase, TutorialStatus};

pub use client_core::play::TutorialView;
use client_core::play::{MenuState, TutorialGoal};

/// A step file to play instead of the shipped one (authoring and tests;
/// desktop only, the browser always plays the shipped steps).
pub const TUTORIAL_FILE_ENV: &str = "CITRONAD_TUTORIAL";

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
    /// menu closes, on failure (a bad step file) [`TutorialState::error`] says
    /// why.
    pub fn start(commands: &mut Commands) {
        commands.queue(move |world: &mut World| {
            let result =
                steps().and_then(|steps| client_session::local::start_tutorial(world, steps));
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

/// The steps to play: `CITRONAD_TUTORIAL` if set (desktop), else the shipped ones.
/// Either way `game::tutorial::load` parses and checks them.
fn steps() -> Result<Vec<game::tutorial::Step>, String> {
    #[cfg(not(target_family = "wasm"))]
    if let Some(path) = std::env::var_os(TUTORIAL_FILE_ENV).filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}", std::path::Path::new(&path).display()))?;
        return game::tutorial::load(&text);
    }
    game::tutorial::load(game::tutorial::TUTORIAL)
}

/// Registers the state and the systems that draw the tutorial.
pub fn add_tutorial(app: &mut App) {
    app.init_resource::<TutorialState>();
    app.init_resource::<TutorialGoal>();
    app.add_systems(Update, (sync_goal, (draw, light_caps).chain()));
}

/// Publish the active goal rectangle for `render` to outline.
fn sync_goal(status: Option<Res<TutorialStatus>>, mut goal: ResMut<TutorialGoal>) {
    let next = status
        .filter(|s| matches!(s.phase, Phase::Message | Phase::Playing | Phase::Paused))
        .and_then(|s| s.goal_area);
    if goal.0 != next {
        goal.0 = next;
    }
}

/// Seconds left from which the objective line counts them.
const LAST_SECS: u32 = 10;

/// Everything the overlay shows, rebuilt when it changes.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    card: Option<Card>,
    /// The objective while riding, or the result of a ride.
    line: Option<String>,
    /// The left and right turn keys.
    keys: Option<[Vec<(KeyCode, String)>; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
struct Card {
    title: String,
    /// Why the last ride failed.
    fail: Option<String>,
    text: String,
    /// What to press, if the text does not say it.
    go_on: Option<String>,
}

fn shown(status: &TutorialStatus, bindings: &KeyBindings) -> Shown {
    let title = format!("STEP {} / {}", status.step + 1, status.steps);
    let message = name_keys(&status.message, bindings);
    let mut shown = Shown::default();
    match status.phase {
        Phase::Waiting => {}
        Phase::Message => {
            shown.card = Some(Card {
                title,
                fail: status.fail.as_ref().map(|fail| fail.label()),
                text: message,
                go_on: Some(name_keys("Press {brake} to continue", bindings)),
            });
        }
        Phase::Paused => {
            shown.card = Some(Card {
                title,
                fail: None,
                text: message,
                go_on: None,
            });
        }
        Phase::Playing => {
            let objective = name_keys(&status.objective, bindings);
            let secs = status.ticks_left.div_ceil(shared::TICK_HZ as u32);
            shown.line = Some(if secs <= LAST_SECS {
                format!("{objective}   {secs}s")
            } else {
                objective
            });
        }
        Phase::Passed => shown.line = Some("Well done!".into()),
        Phase::Failed => shown.line = status.fail.as_ref().map(|fail| fail.label()),
        Phase::Done => {
            shown.card = Some(Card {
                title: "TUTORIAL COMPLETE".into(),
                fail: None,
                text: "You know all the moves. Open the menu (Escape) to leave.".into(),
                go_on: None,
            });
        }
    }
    if status.show_keys && matches!(status.phase, Phase::Message | Phase::Playing) {
        shown.keys = Some([KeyAction::Left, KeyAction::Right].map(|a| caps(a, bindings)));
    }
    shown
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

/// Spawn what the tutorial shows, hidden under the menu.
fn draw(
    mut commands: Commands,
    status: Option<Res<TutorialStatus>>,
    menu: Res<MenuState>,
    bindings: Res<KeyBindings>,
    layers: Query<Entity, With<crate::shell::OverlayLayer>>,
    existing: Query<Entity, With<TutorialRoot>>,
    mut last: Local<Shown>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let next = status
        .filter(|_| !menu.open)
        .map(|status| shown(&status, &bindings))
        .unwrap_or_default();
    if *last == next {
        return;
    }
    for e in &existing {
        commands.entity(e).despawn();
    }
    commands.entity(layer).with_children(|root| {
        if next.line.is_some() || next.card.is_some() {
            // Where a match announces its rounds.
            spawn_root(root, "round-banner").with_children(|banner| {
                if let Some(line) = &next.line {
                    banner
                        .spawn((Node::default(), ClassList::new("hud-strip")))
                        .with_child((Text::new(line), ClassList::new("bold")));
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
            node.spawn((Text::new(&card.title), ClassList::new("text-accent bold")));
            if let Some(fail) = &card.fail {
                node.spawn((Text::new(fail), ClassList::new("text-warn")));
            }
            node.spawn(Text::new(&card.text));
            if let Some(go_on) = &card.go_on {
                node.spawn((Text::new(go_on), ClassList::new("muted")));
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
    use game::tutorial::Fail;

    #[test]
    fn a_ride_shows_only_its_objective_and_a_message_waits_on_a_card() {
        let bindings = KeyBindings::default();
        let playing = TutorialStatus {
            steps: 2,
            phase: Phase::Playing,
            ticks_left: 60 * shared::TICK_HZ as u32,
            message: "Read me.".into(),
            objective: "Reach it".into(),
            show_keys: true,
            ..TutorialStatus::default()
        };
        let ride = shown(&playing, &bindings);
        assert_eq!(ride.line.as_deref(), Some("Reach it"));
        assert!(ride.card.is_none() && ride.keys.is_some());
        let late = TutorialStatus {
            ticks_left: shared::TICK_HZ as u32 + 1,
            ..playing.clone()
        };
        assert_eq!(
            shown(&late, &bindings).line.as_deref(),
            Some("Reach it   2s")
        );
        let again = TutorialStatus {
            phase: Phase::Message,
            fail: Some(Fail::Timeout),
            ..playing
        };
        let read = shown(&again, &bindings);
        assert!(read.line.is_none());
        let card = read.card.unwrap();
        assert_eq!(card.text, "Read me.");
        assert_eq!(card.fail.as_deref(), Some("Out of time."));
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
