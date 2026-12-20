//! What a dead local rider sees: spectated rider line + respawn/switch hint at
//! the bottom center (`bevy_ui` + `bevy_flair`).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use shared::protocol::RespawnOutcome;
use shared::{Life, MatchPhase, MatchStatus, Rider};

use super::scoreboard::ScoreboardShown;
use crate::shell::{OverlayLayer, ink};
use client_core::play::{
    FirstPerson, GameView, LocalRider, MenuState, RiderPlayers, SpectatorView, TutorialView,
    shown_name,
};
use client_core::settings::{TurnBindings, key_label};
use client_core::team::RiderColors;
use client_core::theme::Rgb;
use client_session::input::RespawnUi;

const HINT_SEPARATOR: &str = "  |  ";
const WAIT_TEXT: &str = "Waiting for the next round...";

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

/// The text under a dead local rider. `on_foot`: the player lives on as its
/// soldier (soldier.md SOL-1), so its rider's death says nothing: it can
/// neither respawn nor wait while it stands.
pub fn death_message(
    live: bool,
    menu_open: bool,
    alive: Option<bool>,
    on_foot: bool,
    respawn: &RespawnUi,
    round: Option<&MatchStatus>,
    key: Option<&str>,
) -> String {
    if menu_open || !live || on_foot {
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

/// The hint under a dead rider: the respawn prompt, then what the turn keys
/// do while spectating with somebody else to switch to.
fn hint_line(prompt: &str, spectating: bool, switchable: bool) -> String {
    let mut hint = Vec::new();
    if !prompt.is_empty() {
        hint.push(prompt);
    }
    if spectating && switchable {
        hint.push("Turn keys: switch rider");
    }
    hint.join(HINT_SEPARATOR)
}

#[derive(Component)]
struct DeathRoot;

#[derive(PartialEq, Eq)]
struct DeathView {
    spectating: bool,
    watching: Option<(String, u32)>,
    hint_line: String,
}

fn draw_death(
    mut commands: Commands,
    view: GameView,
    menu: Res<MenuState>,
    scoreboard: Res<ScoreboardShown>,
    tutorial: TutorialView,
    respawn: Res<RespawnUi>,
    bindings: Res<TurnBindings>,
    spectator: Res<SpectatorView>,
    first_person: Res<FirstPerson>,
    (colors, players): (RiderColors, RiderPlayers),
    round: Option<Single<&MatchStatus>>,
    local: Query<&Life, (With<Rider>, With<LocalRider>)>,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<Entity, With<DeathRoot>>,
    mut last: Local<Option<DeathView>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let hidden = scoreboard.0 || tutorial.active();
    let alive = local.iter().next().map(|l| l.alive);
    let on_foot = first_person.active();
    let msg = if hidden {
        String::new()
    } else {
        death_message(
            view.live(),
            menu.open,
            alive,
            on_foot,
            &respawn,
            round.as_deref().copied(),
            brake_label(&bindings),
        )
    };

    let spectating = !hidden
        && view.live()
        && !menu.open
        && !on_foot
        && alive == Some(false)
        && spectator.active;
    let watching = if spectating {
        spectator
            .target
            .and_then(|rider| players.of(rider))
            .map(|(p, s)| (shown_name(p).to_owned(), colors.of(p, s)))
    } else {
        None
    };

    let next = DeathView {
        spectating,
        watching,
        hint_line: hint_line(&msg, spectating, spectator.watchable > 1),
    };
    if last.as_ref() == Some(&next) {
        return;
    }

    for e in &existing {
        commands.entity(e).despawn();
    }
    let empty = !next.spectating && next.hint_line.is_empty();
    let view = last.insert(next);
    if empty {
        return;
    }

    commands.entity(layer).with_children(|root| {
        root.spawn((
            DeathRoot,
            Node::default(),
            ClassList::new("death-banner"),
            Pickable::IGNORE,
        ))
        .with_children(|wrap| {
            wrap.spawn((Node::default(), ClassList::new("card")))
                .with_children(|card| {
                    if view.spectating {
                        match &view.watching {
                            Some((name, hex)) => {
                                let c = Rgb::from_u32(*hex);
                                card.spawn((Node::default(), ClassList::new("brand-group")))
                                    .with_children(|line| {
                                        line.spawn((
                                            Text::new("SPECTATING"),
                                            ClassList::new("muted"),
                                        ));
                                        line.spawn((
                                            Text::new(name.clone()),
                                            ink(c, 1.0),
                                            ClassList::new("bold"),
                                        ));
                                    });
                            }
                            None => {
                                card.spawn((
                                    Text::new("NOBODY LEFT TO WATCH"),
                                    ClassList::new("muted"),
                                ));
                            }
                        }
                    }
                    if !view.hint_line.is_empty() {
                        card.spawn(Text::new(view.hint_line.clone()));
                    }
                });
        });
    });
}

pub fn add_death(app: &mut App) {
    app.add_systems(Update, draw_death);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_gives_the_prompt_then_what_the_keys_do() {
        let prompt = "Press Space to respawn";
        assert_eq!(
            hint_line(prompt, true, true),
            "Press Space to respawn  |  Turn keys: switch rider"
        );
        // One rider left: nothing to switch to. Between rounds: no prompt.
        assert_eq!(hint_line("", true, false), "");
        assert_eq!(hint_line("", true, true), "Turn keys: switch rider");
        // Before the spectator starts only the prompt shows.
        assert_eq!(hint_line(prompt, false, true), prompt);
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
                client_core::settings::KeyAction::Brake,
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
                false,
                &respawn,
                Some(&status(phase, respawn_now)),
                Some("Space"),
            )
        };
        assert!(text(MatchPhase::Playing, false).contains("next round"));
        assert!(text(MatchPhase::Countdown, false).is_empty());
        assert!(text(MatchPhase::MatchOver, false).is_empty());
        // Waiting for players is free riding: the brake key respawns.
        assert!(text(MatchPhase::Free, true).contains("Press Space"));
        // A match with respawns: it brings the rider back mid-round.
        assert!(text(MatchPhase::Playing, true).contains("Press Space"));
        let mut refused = RespawnUi::default();
        refused.outcome = Some(RespawnOutcome::WaitForNextRound);
        assert!(prompt(false, &refused, Some("Space")).contains("next round"));
        // Hidden over the menu and outside a game.
        let over_menu = death_message(
            true,
            true,
            Some(false),
            false,
            &respawn,
            None,
            Some("Space"),
        );
        assert!(over_menu.is_empty());
        assert!(death_message(false, false, Some(false), false, &respawn, None, None).is_empty());
    }

    #[test]
    fn a_player_on_foot_sees_no_death_card() {
        let respawn = RespawnUi::default();
        let status = |phase, respawn_now| MatchStatus {
            rounds: 3,
            round: 1,
            phase,
            respawn_now,
            ..MatchStatus::default()
        };
        // Its rider is dead, but the player stands: neither the wait nor the
        // respawn prompt is true while it does.
        for respawn_now in [false, true] {
            let on_foot = death_message(
                true,
                false,
                Some(false),
                true,
                &respawn,
                Some(&status(MatchPhase::Playing, respawn_now)),
                Some("Space"),
            );
            assert!(on_foot.is_empty(), "{respawn_now}: {on_foot}");
        }
        // Once the soldier falls, the card is back.
        let fallen = death_message(
            true,
            false,
            Some(false),
            false,
            &respawn,
            Some(&status(MatchPhase::Playing, false)),
            Some("Space"),
        );
        assert!(fallen.contains("next round"));
    }
}
