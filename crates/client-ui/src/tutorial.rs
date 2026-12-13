//! The tutorial, started from the menu: a local game (`local`), on desktop and
//! in the browser. The `game` crate runs it in this world, so there is no
//! server to start or poll; this module starts it, shows its status (the
//! `TutorialStatus` resource: prompt, clock, result) and the goal area, and
//! hides the round bar and death panel while it runs. Leaving is
//! `local::stop`.

use bevy::prelude::*;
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
    app.add_systems(Update, (sync_goal, draw_panel));
}

/// Publish the active goal rectangle for `render` to outline.
fn sync_goal(status: Option<Res<TutorialStatus>>, mut goal: ResMut<TutorialGoal>) {
    let next = status
        .filter(|s| matches!(s.phase, Phase::Countdown | Phase::Playing))
        .and_then(|s| s.goal_area);
    if goal.0 != next {
        goal.0 = next;
    }
}

mod panel {
    use game::tutorial::{Phase, TutorialStatus};

    /// Title and detail line of the panel for a status.
    pub fn lines(status: &TutorialStatus) -> (String, String) {
        let secs = status.ticks_left.div_ceil(shared::TICK_HZ as u32);
        let step = format!("STEP {} / {}", status.step + 1, status.steps);
        match status.phase {
            Phase::Waiting => ("TUTORIAL".into(), "Get ready...".into()),
            Phase::Countdown => (step, format!("{}   Go in {secs}", status.prompt)),
            Phase::Playing => (step, format!("{}   {secs}s", status.prompt)),
            Phase::Passed => (step, "Well done!".into()),
            Phase::Failed => (
                step,
                format!(
                    "{} Try again.",
                    status
                        .fail
                        .as_ref()
                        .map_or("Failed.".into(), |fail| fail.label())
                ),
            ),
            Phase::Done => (
                "TUTORIAL COMPLETE".into(),
                "Open the menu (Escape) to leave.".into(),
            ),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use game::tutorial::Fail;

        #[test]
        fn the_panel_says_what_the_director_said() {
            let status = TutorialStatus {
                step: 0,
                steps: 2,
                phase: Phase::Playing,
                ticks_left: 121,
                prompt: "Reach it.".into(),
                ..TutorialStatus::default()
            };
            assert_eq!(
                lines(&status),
                ("STEP 1 / 2".into(), "Reach it.   2s".into())
            );
            let failed = TutorialStatus {
                phase: Phase::Failed,
                fail: Some(Fail::Timeout),
                ..status
            };
            assert!(lines(&failed).1.starts_with("Out of time."));
        }
    }
}

#[derive(Component)]
struct TutorialRoot;

/// The tutorial card at the top-right of the screen, hidden under the menu.
fn draw_panel(
    mut commands: Commands,
    status: Option<Res<TutorialStatus>>,
    menu: Res<MenuState>,
    layers: Query<Entity, With<crate::shell::OverlayLayer>>,
    existing: Query<Entity, With<TutorialRoot>>,
    mut last: Local<Option<(String, String)>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let next = status.filter(|_| !menu.open).map(|s| panel::lines(&s));
    if *last == next {
        return;
    }
    *last = next.clone();

    for e in &existing {
        commands.entity(e).despawn();
    }
    let Some((title, detail)) = next else {
        return;
    };
    commands.entity(layer).with_children(|root| {
        root.spawn((
            TutorialRoot,
            Node::default(),
            bevy_flair::prelude::ClassList::new("tutorial-card"),
            Pickable::IGNORE,
        ))
        .with_children(|card| {
            card.spawn((
                Text::new(title),
                bevy_flair::prelude::ClassList::new("text-accent bold"),
            ));
            card.spawn(Text::new(detail));
        });
    });
}
