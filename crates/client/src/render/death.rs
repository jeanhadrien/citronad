//! What a dead local rider sees: no box over the arena, two lines at the
//! bottom centre saying who is being spectated and what the keys do (the
//! respawn prompt included). The round bar and banner stay at the top.

use bevy::prelude::*;
use ratatui::layout::{Alignment, Margin, Rect};
use ratatui::text::Line;
use shared::protocol::RespawnOutcome;
use shared::{DisplayName, IsAlive, MatchPhase, MatchStatus, Player, PlayerColor};

use super::scoreboard::{ScoreboardShown, draw_scoreboard};
use super::spectate::Spectator;
use crate::input::RespawnUi;
use crate::menu::MenuState;
use crate::play::{GameView, LocalRider};
use crate::settings::{TurnBindings, key_label};
use crate::theme::{Rgb, Theme};
use crate::tui::fx::{Effects, Slot};
use crate::tui::widgets::{backed, stack, text};
use crate::tui::{Tui, TuiSet};
use crate::tutorial::TutorialView;

/// Shown for a rider whose name has not replicated yet.
const FALLBACK_NAME: &str = "Player";
/// Joins the parts of the hint line.
const HINT_SEPARATOR: &str = "  |  ";

/// The respawn prompt. `key` is the label of the player's first brake key, the
/// one it names (BRK-22); without one it says to bind one.
pub fn prompt(alive: bool, respawn: &RespawnUi, key: Option<&str>) -> String {
    let press = key.map_or_else(
        || "Bind a brake key in Settings".to_owned(),
        |key| format!("Press {key}"),
    );
    if alive {
        String::new()
    } else if respawn.pending_generation.is_some() {
        "Respawn requested — waiting for server...".to_owned()
    } else {
        match respawn.outcome {
            Some(RespawnOutcome::WaitForNextRound) => WAIT_TEXT.to_owned(),
            Some(RespawnOutcome::NoSafeSpace) => {
                format!("No safe spawn space. {press} to retry.")
            }
            Some(RespawnOutcome::NotEligible) => {
                format!("Server has not confirmed eligibility. {press} to retry.")
            }
            _ => format!("{press} to respawn"),
        }
    }
}

const WAIT_TEXT: &str = "Waiting for the next round...";

// Visibility + text in one pure helper so tests skip the ECS:
// hidden while the menu is open or no game is live, else the prompt above.
// When the match forbids respawning the dead wait for the next round, and the
// round banner replaces this panel between rounds.
pub fn death_message(
    live: bool,
    menu_open: bool,
    alive: Option<bool>,
    respawn: &RespawnUi,
    round: Option<&MatchStatus>,
    key: Option<&str>,
) -> String {
    if menu_open || !live {
        return String::new();
    }
    match (alive, round) {
        (None | Some(true), _) => String::new(),
        (Some(false), Some(status)) if !status.respawn_now => {
            if status.phase == MatchPhase::Playing {
                WAIT_TEXT.to_owned()
            } else {
                String::new()
            }
        }
        (Some(false), _) => prompt(false, respawn, key),
    }
}

/// The label of the first brake key, the one the prompt names.
fn brake_label(bindings: &TurnBindings) -> Option<&str> {
    bindings.brake.first().map(key_label)
}

/// The lines under a dead rider: who is watched (`watching` is `None` with
/// nobody alive; no line at all before the spectator has started) and the
/// hint (the respawn prompt, then what the turn keys do).
fn spectate_lines(
    theme: &Theme,
    spectating: bool,
    watching: Option<(&str, Rgb)>,
    prompt: &str,
    switchable: bool,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if spectating {
        lines.push(backed(match watching {
            Some((name, color)) => vec![
                text("SPECTATING ", theme.body),
                text(name.to_owned(), color),
            ],
            None => vec![text("NOBODY LEFT TO WATCH", theme.body)],
        }));
    }
    let mut hint = Vec::new();
    if !prompt.is_empty() {
        hint.push(prompt);
    }
    if spectating && switchable {
        hint.push("Turn keys: switch rider");
    }
    if !hint.is_empty() {
        lines.push(backed(vec![text(hint.join(HINT_SEPARATOR), theme.body)]));
    }
    lines
}

pub fn draw_death(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    players: Query<&IsAlive, (With<Player>, With<LocalRider>)>,
    watched: Query<(Option<&DisplayName>, &PlayerColor), With<Player>>,
    spectator: Res<Spectator>,
    respawn: Res<RespawnUi>,
    bindings: Res<TurnBindings>,
    round: Option<Single<&MatchStatus>>,
    scoreboard: Res<ScoreboardShown>,
    tutorial: TutorialView,
    mut fx: ResMut<Effects>,
    mut was_up: Local<bool>,
) {
    // The scoreboard takes the middle of the screen while it is up; in a
    // tutorial the server restarts the step, nobody respawns.
    if scoreboard.0 || tutorial.active() {
        return;
    }
    let round = round.as_deref().copied();
    let dead = players.iter().next().map(|alive| alive.0);
    // Between rounds the prompt is empty and the banner above says what is
    // going on; the lines below still say who is watched.
    let prompt = death_message(
        view.live(),
        menu.open,
        dead,
        &respawn,
        round,
        brake_label(&bindings),
    );
    let shown = !menu.open && view.live() && dead == Some(false);
    let lines = if shown {
        let watching = spectator
            .target()
            .and_then(|target| watched.get(target).ok())
            .map(|(name, color)| {
                let name = name.map_or(FALLBACK_NAME, |n| n.0.as_str());
                (name, Rgb::from_u32(color.0))
            });
        spectate_lines(
            &theme,
            spectator.active(),
            watching,
            &prompt,
            spectator.watchable() > 1,
        )
    } else {
        Vec::new()
    };
    let up = !lines.is_empty();
    if up {
        let area = tui.area().inner(Margin::new(1, 1));
        let top = area.bottom().saturating_sub(lines.len() as u16);
        let wide = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
        let wide = wide.min(area.width);
        let at = Rect::new(
            area.x + (area.width - wide) / 2,
            top,
            wide,
            lines.len() as u16,
        );
        stack(&mut tui.buf, area, Alignment::Center, true, lines);
        if !*was_up {
            fx.start(Slot::Death, at);
        }
    }
    *was_up = up;
}

pub fn add_death(app: &mut App) {
    // After the scoreboard, which decides whether it is up.
    app.add_systems(
        Update,
        draw_death.in_set(TuiSet::Draw).after(draw_scoreboard),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{ConnectionPhase, Session};
    use bevy::ecs::system::RunSystemOnce;
    use lightyear::prelude::{Client, Connected, Controlled, PeerId, Predicted, RemoteId};

    fn flat(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_lines_name_who_is_watched_then_say_what_the_keys_do() {
        let theme = Theme::default();
        let who = Some(("trapper", Rgb(1, 2, 3)));
        let both = spectate_lines(&theme, true, who, "Press Space to respawn", true);
        assert_eq!(
            flat(&both),
            [
                "SPECTATING trapper",
                "Press Space to respawn  |  Turn keys: switch rider"
            ]
        );
        // One rider left: nothing to switch to. Between rounds: no prompt.
        let alone = spectate_lines(&theme, true, who, "", false);
        assert_eq!(flat(&alone), ["SPECTATING trapper"]);
        let nobody = spectate_lines(&theme, true, None, "", false);
        assert_eq!(flat(&nobody), ["NOBODY LEFT TO WATCH"]);
        // Before the spectator starts only the prompt shows, and no key hint.
        let early = spectate_lines(&theme, false, None, "Press Space to respawn", true);
        assert_eq!(flat(&early), ["Press Space to respawn"]);
        assert!(spectate_lines(&theme, false, None, "", false).is_empty());
    }

    #[test]
    fn death_panel_tracks_life_menu_and_disconnect() {
        let mut world = World::new();
        world.init_resource::<Session>();
        world.init_resource::<MenuState>();
        world.init_resource::<RespawnUi>();
        world.init_resource::<Probe>();
        world.spawn((Client::default(), RemoteId(PeerId::Server), Connected));
        let rider = world
            .spawn((Player, Controlled, Predicted, LocalRider, IsAlive(false)))
            .id();
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        world.resource_mut::<MenuState>().open = false;
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0.is_empty());

        world.resource_mut::<RespawnUi>().pending_generation = Some(1);
        world.run_system_once(update_probe).unwrap();
        assert!(world.resource::<Probe>().0.contains("waiting for server"));

        world.resource_mut::<MenuState>().open = true;
        world.run_system_once(update_probe).unwrap();
        assert!(world.resource::<Probe>().0.is_empty());

        world.resource_mut::<MenuState>().open = false;
        world.entity_mut(rider).insert(IsAlive(true));
        world.run_system_once(update_probe).unwrap();
        assert!(world.resource::<Probe>().0.is_empty());

        world.entity_mut(rider).insert(IsAlive(false));
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Disconnecting);
        world.run_system_once(update_probe).unwrap();
        assert!(world.resource::<Probe>().0.is_empty());
    }

    #[test]
    fn prompt_tracks_dead_pending_rejected_and_alive_states() {
        let key = Some("Space");
        let mut ui = RespawnUi::default();
        assert!(prompt(false, &ui, key).contains("Press Space"));
        ui.pending_generation = Some(1);
        assert!(prompt(false, &ui, key).contains("waiting for server"));
        assert_eq!(prompt(true, &ui, key), "");
        ui.pending_generation = None;
        ui.outcome = Some(RespawnOutcome::NoSafeSpace);
        assert!(prompt(false, &ui, key).contains("No safe spawn"));
        ui.outcome = Some(RespawnOutcome::NotEligible);
        assert!(prompt(false, &ui, key).contains("eligibility"));
    }

    #[test]
    fn the_prompt_names_the_first_brake_key_or_asks_for_one() {
        let mut bindings = TurnBindings::default();
        bindings
            .add_key(
                crate::settings::KeyAction::Brake,
                KeyCode::KeyB,
                &bevy::input::keyboard::Key::Character("b".into()),
            )
            .unwrap();
        bindings.brake.swap(0, 1);
        let ui = RespawnUi::default();
        assert_eq!(
            prompt(false, &ui, brake_label(&bindings)),
            "Press B to respawn"
        );
        bindings.brake.clear();
        assert!(prompt(false, &ui, brake_label(&bindings)).contains("Bind a brake key"));
    }

    #[test]
    fn without_respawns_the_dead_wait_and_the_banner_covers_the_breaks() {
        let respawn = RespawnUi::default();
        let status = |phase, respawn_now| MatchStatus {
            rounds: 3,
            round: 1,
            phase,
            respawn_now,
            ..MatchStatus::default()
        };
        let text = |phase, respawn_now| {
            death_message(
                true,
                false,
                Some(false),
                &respawn,
                Some(&status(phase, respawn_now)),
                Some("Space"),
            )
        };
        assert!(text(MatchPhase::Playing, false).contains("next round"));
        assert!(text(MatchPhase::Intermission, false).is_empty());
        assert!(text(MatchPhase::MatchOver, false).is_empty());
        // Waiting for players is free riding: the brake key respawns.
        assert!(text(MatchPhase::Free, true).contains("Press Space"));
        // A match with respawns: it brings the rider back mid-round.
        assert!(text(MatchPhase::Playing, true).contains("Press Space"));
        let mut refused = RespawnUi::default();
        refused.outcome = Some(RespawnOutcome::WaitForNextRound);
        assert!(prompt(false, &refused, Some("Space")).contains("next round"));
    }

    // Mirrors draw_death's lookup + visibility without a frame.
    #[derive(Resource, Default)]
    struct Probe(String);

    fn update_probe(
        view: GameView,
        menu: Res<MenuState>,
        players: Query<&IsAlive, (With<Player>, With<LocalRider>)>,
        respawn: Res<RespawnUi>,
        round: Option<Single<&MatchStatus>>,
        probe: Option<ResMut<Probe>>,
    ) {
        let text = death_message(
            view.live(),
            menu.open,
            players.iter().next().map(|alive| alive.0),
            &respawn,
            round.as_deref().copied(),
            Some("Space"),
        );
        if let Some(mut probe) = probe {
            probe.0 = text;
        }
    }
}
