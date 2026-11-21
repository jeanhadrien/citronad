//! Centered death prompt, a boxed panel in the terminal grid.

use bevy::prelude::*;
use lightyear::prelude::input::native::InputMarker;
use lightyear::prelude::{Client, Connected, ControlledBy, Predicted};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Rect};
use ratatui::text::Line;
use shared::protocol::RespawnOutcome;
use shared::{IsAlive, MatchPhase, MatchStatus, Player, PlayerInput};

use super::round::PanelParams;
use super::scoreboard::{ScoreboardShown, draw_scoreboard};
use crate::connection::{ConnectionPhase, Session};
use crate::input::RespawnUi;
use crate::menu::MenuState;
use crate::theme::Theme;
use crate::tui::fx::{Effects, Slot};
use crate::tui::widgets::{panel, stack, text};
use crate::tui::{Tui, TuiSet};
use crate::tutorial::TutorialState;

/// Narrowest panel, in cells.
pub(super) const MIN_WIDTH: u16 = 40;

pub fn prompt(alive: bool, respawn: &RespawnUi) -> &'static str {
    if alive {
        ""
    } else if respawn.pending_generation.is_some() {
        "Respawn requested — waiting for server..."
    } else {
        match respawn.outcome {
            Some(RespawnOutcome::WaitForNextRound) => WAIT_TEXT,
            Some(RespawnOutcome::NoSafeSpace) => "No safe spawn space. Press Space to retry.",
            Some(RespawnOutcome::NotEligible) => {
                "Server has not confirmed eligibility. Press Space to retry."
            }
            _ => "Press Space to respawn",
        }
    }
}

const WAIT_TEXT: &str = "Waiting for the next round...";

// Visibility + text in one pure helper so tests skip the ECS:
// hidden while the menu is open or outside Playing, else the prompt above.
// When the match forbids respawning the dead wait for the next round, and the
// round banner replaces this panel between rounds.
pub fn death_message(
    phase: ConnectionPhase,
    menu_open: bool,
    alive: Option<bool>,
    respawn: &RespawnUi,
    round: Option<&MatchStatus>,
) -> &'static str {
    if menu_open || phase != ConnectionPhase::Playing {
        return "";
    }
    match (alive, round) {
        (None | Some(true), _) => "",
        (Some(false), Some(status)) if !status.respawn_now => {
            if status.phase == MatchPhase::Playing {
                WAIT_TEXT
            } else {
                ""
            }
        }
        (Some(false), _) => prompt(false, respawn),
    }
}

// Headline of the panel: a crash when Space brings the rider back, merely
// being out when it waits for the next round (a late joiner has not crashed).
fn title(round: Option<&MatchStatus>) -> &'static str {
    if round.is_some_and(|status| !status.respawn_now) {
        "OUT OF THE ROUND"
    } else {
        "YOU DIED"
    }
}

/// A centred box: the headline in the danger colour, then the prompt.
fn draw_panel(buf: &mut Buffer, theme: &Theme, head: &str, msg: &str, min_width: u16) -> Rect {
    let lines = vec![
        Line::from(text(head, theme.danger)),
        Line::default(),
        Line::from(text(msg, theme.body)),
    ];
    let wide = lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 4;
    let area = buf.area.centered(
        Constraint::Length(wide.max(min_width)),
        Constraint::Length(lines.len() as u16 + 2),
    );
    let inner = panel(buf, area, theme);
    stack(buf, inner, Alignment::Center, false, lines);
    area
}

pub fn draw_death(
    mut tui: ResMut<Tui>,
    session: Res<Session>,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<PanelParams>,
    clients: Query<Entity, (With<Client>, With<Connected>)>,
    players: Query<
        (&IsAlive, Option<&ControlledBy>),
        (
            With<Player>,
            With<Predicted>,
            With<InputMarker<PlayerInput>>,
        ),
    >,
    respawn: Res<RespawnUi>,
    round: Option<Single<&MatchStatus>>,
    scoreboard: Res<ScoreboardShown>,
    tutorial: Res<TutorialState>,
    mut fx: ResMut<Effects>,
    mut was_up: Local<bool>,
) {
    // The scoreboard takes the middle of the screen while it is up; in a
    // tutorial the server restarts the step, nobody respawns.
    if scoreboard.0 || tutorial.active() {
        return;
    }
    let round = round.as_deref().copied();
    let local = clients.iter().next().and_then(|client| {
        players
            .iter()
            .find(|(_, controlled)| controlled.is_none_or(|c| c.owner == client))
    });
    let msg = death_message(
        session.phase(),
        menu.open,
        local.map(|(alive, _)| alive.0),
        &respawn,
        round,
    );
    if !msg.is_empty() {
        let area = draw_panel(
            &mut tui.buf,
            &theme,
            title(round),
            msg,
            params.death_min_width,
        );
        if !*was_up {
            fx.start(Slot::Death, area);
        }
    }
    *was_up = !msg.is_empty();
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
    use bevy::ecs::system::RunSystemOnce;
    use lightyear::prelude::{Controlled, PeerId, RemoteId};

    #[test]
    fn the_panel_is_a_centred_box_with_headline_and_prompt() {
        use crate::tui::widgets::row_text;
        use ratatui::layout::Rect;
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 24));
        draw_panel(
            &mut buf,
            &Theme::default(),
            "YOU DIED",
            "Press Space to respawn",
            MIN_WIDTH,
        );
        assert!(row_text(&buf, 11).contains("YOU DIED"));
        assert!(row_text(&buf, 13).contains("Press Space to respawn"));
        assert_eq!(buf[(20, 10)].symbol(), "\u{250c}");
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
            .spawn((
                Player,
                Controlled,
                Predicted,
                InputMarker::<PlayerInput>::default(),
                IsAlive(false),
            ))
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
        let mut ui = RespawnUi::default();
        assert!(prompt(false, &ui).contains("Press Space"));
        ui.pending_generation = Some(1);
        assert!(prompt(false, &ui).contains("waiting for server"));
        assert_eq!(prompt(true, &ui), "");
        ui.pending_generation = None;
        ui.outcome = Some(RespawnOutcome::NoSafeSpace);
        assert!(prompt(false, &ui).contains("No safe spawn"));
        ui.outcome = Some(RespawnOutcome::NotEligible);
        assert!(prompt(false, &ui).contains("eligibility"));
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
                ConnectionPhase::Playing,
                false,
                Some(false),
                &respawn,
                Some(&status(phase, respawn_now)),
            )
        };
        assert!(text(MatchPhase::Playing, false).contains("next round"));
        assert!(text(MatchPhase::Intermission, false).is_empty());
        assert!(text(MatchPhase::MatchOver, false).is_empty());
        // Waiting for players is free riding: Space respawns as before.
        assert!(text(MatchPhase::Free, true).contains("Press Space"));
        // A match with respawns: Space brings the rider back mid-round.
        assert!(text(MatchPhase::Playing, true).contains("Press Space"));
        let mut refused = RespawnUi::default();
        refused.outcome = Some(RespawnOutcome::WaitForNextRound);
        assert!(prompt(false, &refused).contains("next round"));
    }

    // Mirrors draw_death's lookup + visibility without a frame.
    #[derive(Resource, Default)]
    struct Probe(String);

    fn update_probe(
        session: Res<Session>,
        menu: Res<MenuState>,
        clients: Query<Entity, (With<Client>, With<Connected>)>,
        players: Query<
            (&IsAlive, Option<&ControlledBy>),
            (
                With<Player>,
                With<Predicted>,
                With<InputMarker<PlayerInput>>,
            ),
        >,
        respawn: Res<RespawnUi>,
        round: Option<Single<&MatchStatus>>,
        probe: Option<ResMut<Probe>>,
    ) {
        let local = clients.iter().next().and_then(|client| {
            players
                .iter()
                .find(|(_, controlled)| controlled.is_none_or(|c| c.owner == client))
        });
        let text = death_message(
            session.phase(),
            menu.open,
            local.map(|(alive, _)| alive.0),
            &respawn,
            round.as_deref().copied(),
        );
        if let Some(mut probe) = probe {
            probe.0 = text.to_owned();
        }
    }
}
