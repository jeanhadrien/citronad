//! The tutorial, started from the menu: a local game (`local`), on desktop and
//! in the browser. The `game` crate runs it in this world, so there is no
//! server to start or poll; this module starts it, shows its status (the
//! `TutorialStatus` resource: prompt, clock, result) and the goal area, and
//! hides the round bar and death panel while it runs. Leaving is
//! `local::stop`.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use game::tutorial::{Phase, TutorialStatus};

use crate::menu::MenuState;
use crate::play::LocalKind;

/// A step file to play instead of the shipped one (authoring and tests;
/// desktop only, the browser always plays the shipped steps).
pub const TUTORIAL_FILE_ENV: &str = "TRON_TUTORIAL";

/// What the menu shows of the last start: why it failed, if it did.
#[derive(Resource, Default)]
pub struct TutorialState {
    error: Option<String>,
}

impl TutorialState {
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Start the tutorial on this client, which runs at `hz`. The start is
    /// queued; on success the menu closes, on failure (a bad step file, another
    /// tick rate) [`TutorialState::error`] says why.
    pub fn start(commands: &mut Commands, hz: f64) {
        commands.queue(move |world: &mut World| {
            let result = steps().and_then(|steps| crate::local::start_tutorial(world, steps, hz));
            finish_start(world, "Tutorial", result);
        });
    }

    /// Start a practice match on this client (the same menu feedback as
    /// [`TutorialState::start`]; the error line names the practice).
    pub fn start_practice(commands: &mut Commands, hz: f64) {
        commands.queue(move |world: &mut World| {
            let result = crate::local::start_practice(world, hz);
            finish_start(world, "Practice", result);
        });
    }
}

/// Close the menu on success, else keep `what failed: why` for the Main screen.
fn finish_start(world: &mut World, what: &str, result: Result<(), String>) {
    let ok = result.is_ok();
    world.resource_mut::<TutorialState>().error =
        result.err().map(|e| format!("{what} failed: {e}"));
    if ok && let Some(mut menu) = world.get_resource_mut::<MenuState>() {
        menu.open = false;
        menu.screen = crate::menu::MenuScreen::Main;
        menu.block_this_frame = true;
    }
}

/// The player is in a tutorial: the match HUD (round bar, death panel) is
/// hidden.
#[derive(SystemParam)]
pub struct TutorialView<'w> {
    kind: Option<Res<'w, LocalKind>>,
}

impl TutorialView<'_> {
    pub fn active(&self) -> bool {
        self.kind.as_deref() == Some(&LocalKind::Tutorial)
    }
}

/// The steps to play: `TRON_TUTORIAL` if set (desktop), else the shipped ones.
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
    app.add_systems(Update, draw_goal.in_set(crate::render::RenderSet::Draw));
    // Same cells as the chat and the status badge: draw after them.
    app.add_systems(
        Update,
        draw_panel
            .in_set(crate::tui::TuiSet::Draw)
            .after(crate::chat::draw_chat)
            .after(crate::render::round::draw_round)
            .after(crate::render::hud::draw_status_badge)
            .before(crate::render::scoreboard::draw_scoreboard),
    );
}

/// Outline the goal area while an attempt runs.
fn draw_goal(
    status: Option<Res<TutorialStatus>>,
    theme: Res<crate::theme::Theme>,
    mut gizmos: Gizmos,
) {
    let Some(status) = status else {
        return;
    };
    let Some(area) = status.goal_area else {
        return;
    };
    if matches!(status.phase, Phase::Countdown | Phase::Playing) {
        gizmos.rect_2d(area.center(), area.size(), theme.accent.bevy());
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

/// The tutorial lines at the top of the screen, hidden under the menu.
fn draw_panel(
    mut tui: ResMut<crate::tui::Tui>,
    status: Option<Res<TutorialStatus>>,
    menu: Res<MenuState>,
    theme: Res<crate::theme::Theme>,
) {
    use crate::tui::widgets::{backed, stack, text};
    use ratatui::layout::{Alignment, Margin};

    let Some(status) = status else {
        return;
    };
    if menu.open {
        return;
    }
    let (title, detail) = panel::lines(&status);
    let area = tui.area().inner(Margin::new(1, 1));
    let lines = vec![
        backed(vec![text(title, theme.accent)]),
        backed(vec![text(detail, theme.body)]),
    ];
    stack(&mut tui.buf, area, Alignment::Center, false, lines);
}
