//! PLAY tab (Ranked Match and Tutorial, Solo Practice) and the compact
//! live-game pause dock (`OPEN-9`).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_session::connection::IDLE_STATUS;

use super::action_btn;
use super::host_configs::presets;
use super::state::{Activity, Ctx, MenuButtonAction, MenuUiState, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{ControlState, spawn_box, spawn_card_header, spawn_selectable_row};

pub(super) fn spawn_live_pause_dock(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let mode_label = if activity.replay {
        "REPLAY PAUSED  ·  PRESS ESC TO RETURN"
    } else if activity.local {
        "LOCAL MATCH PAUSED  ·  PRESS ESC TO RETURN"
    } else {
        "ONLINE MATCH LIVE  ·  PRESS ESC TO RETURN"
    };
    spawn_box(parent, "pause-dock", |dock| {
        dock.spawn((Text::new(mode_label), ClassList::new("bold")));
        spawn_leave_btn(dock, activity, fonts);
        // MAIN-7: the queue goes on behind a local game, and can be left
        // without leaving the game.
        if activity.local && activity.queued {
            action_btn(
                dock,
                Icon::X,
                "CANCEL QUEUE",
                "btn btn-danger",
                UiAction::LeaveQueue,
                ControlState::Ready,
                fonts,
            );
        }
        if !ctx.session.status.is_empty() && ctx.session.status != IDLE_STATUS {
            dock.spawn((
                Text::new(ctx.session.status.clone()),
                ClassList::new("muted"),
            ));
        }
    });
}

pub(super) fn spawn_play_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    // Only reachable without a leave button while a connection closes.
    let ranked = if activity.idle() {
        ControlState::Ready
    } else {
        ControlState::Busy("DISCONNECTING...".into())
    };
    let local = ControlState::ready_if(
        activity.can_play_local(),
        "Not available during a match or a connection.",
    );

    // MAIN-3: why the last tutorial or practice start failed.
    if let Some(error) = ctx.tutorial.error() {
        parent.spawn((
            Text::new(error.to_owned()),
            ClassList::new("banner-error stage-banner"),
        ));
    }

    spawn_box(parent, "stage-container stage-play", |row| {
        // Column 1: Ranked Match + Tutorial
        spawn_box(row, "stage-column col-play-left", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                let elo = ctx
                    .standing
                    .me
                    .as_ref()
                    .map_or_else(|| "UNRANKED".into(), |m| m.summary());
                spawn_card_header(card, Icon::Zap, "RANKED MATCH", &elo, fonts);
                card.spawn((
                    Text::new(
                        "Auto-match into an official ranked arena. Climb the global leaderboard.",
                    ),
                    ClassList::new("muted"),
                ));
                // One toggle (MAIN-6, MAIN-7): it plays, or cancels what is under way.
                // A direct child of the card, so its width does not follow
                // the label.
                if activity.leave().is_some() {
                    spawn_leave_btn(card, activity, fonts);
                } else {
                    action_btn(
                        card,
                        Icon::Play,
                        "PLAY RANKED",
                        "btn btn-primary",
                        UiAction::PlayRanked,
                        ranked,
                        fonts,
                    );
                }
                if !ctx.session.status.is_empty() && ctx.session.status != IDLE_STATUS {
                    card.spawn((
                        Text::new(ctx.session.status.clone()),
                        ClassList::new("banner-info"),
                    ));
                }
            });

            spawn_box(col, "card card-fill", |card| {
                spawn_card_header(card, Icon::BookOpen, "TUTORIAL", "LOCAL", fonts);
                card.spawn((
                    Text::new("Learn grinding, rubber buffer, and braking in 2 minutes."),
                    ClassList::new("muted"),
                ));
                action_btn(
                    card,
                    Icon::Play,
                    "START TUTORIAL",
                    "btn",
                    UiAction::Tutorial,
                    local.clone(),
                    fonts,
                );
            });
        });

        // Column 2: Solo Practice
        spawn_box(row, "stage-column col-play-right", |col| {
            spawn_box(col, "card card-live-top card-fill", |card| {
                spawn_card_header(card, Icon::Swords, "SOLO PRACTICE", "BOTS", fonts);
                let count = presets().count();
                for (idx, preset) in presets().enumerate() {
                    let selected = ui.practice_mode % count == idx;
                    spawn_selectable_row(
                        card,
                        preset.label,
                        selected,
                        MenuButtonAction(UiAction::SelectPracticeMode(idx)),
                        fonts,
                    );
                }
                action_btn(
                    card,
                    Icon::Play,
                    "START PRACTICE",
                    "btn btn-primary",
                    UiAction::Practice,
                    local,
                    fonts,
                );
            });
        });
    });
}

/// The button that leaves the game on screen, or cancels the
/// connection or the queue (MAIN-7), named for what it leaves. Nothing shows
/// while there is nothing to leave.
fn spawn_leave_btn(parent: &mut ChildSpawnerCommands, activity: Activity, fonts: &UiFonts) {
    let Some(action) = activity.leave() else {
        return;
    };
    let label = match action {
        UiAction::LeaveQueue => "CANCEL QUEUE",
        UiAction::CancelConnect => "CANCEL CONNECTION",
        UiAction::LeaveLocal if activity.replay => "CLOSE REPLAY",
        _ => "LEAVE MATCH",
    };
    action_btn(
        parent,
        Icon::X,
        label,
        "btn btn-danger",
        action,
        ControlState::Ready,
        fonts,
    );
}
