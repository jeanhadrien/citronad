//! PLAY tab (Ranked Match, Tutorial, Solo Practice, Your Rider pedestal) and
//! the compact live-game pause dock (`OPEN-9`).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::play::MenuScreen;
use client_session::connection::IDLE_STATUS;
use game::practice::PRESETS as MODES;

use super::action_btn;
use super::fields::{TextField, spawn_text_field};
use super::state::{Activity, Ctx, LookPreviewSlot, MenuButtonAction, MenuUiState, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{spawn_box, spawn_card_header, spawn_selectable_row};

pub(super) fn spawn_live_pause_dock(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let mode_label = if activity.replay {
        "REPLAY PAUSED  ·  PRESS ESC TO RETURN"
    } else if activity.local.is_some() {
        "LOCAL MATCH PAUSED  ·  PRESS ESC TO RETURN"
    } else {
        "ONLINE MATCH LIVE  ·  PRESS ESC TO RETURN"
    };
    spawn_box(parent, "pause-dock", |dock| {
        dock.spawn((Text::new(mode_label), ClassList::new("bold")));
        spawn_leave_btn(dock, activity, fonts);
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
    let idle = activity.idle();
    let local_ok = activity.can_play_local();

    // MAIN-3: why the last tutorial or practice start failed.
    if let Some(error) = ctx.tutorial.error() {
        parent.spawn((
            Text::new(error.to_owned()),
            ClassList::new("banner-error stage-banner"),
        ));
    }

    spawn_box(parent, "stage-container", |row| {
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
                // Both entries always show; the one that cannot act
                // now is dimmed (NAV-1, NAV-2, MAIN-21).
                spawn_box(card, "btn-row", |actions| {
                    action_btn(
                        actions,
                        Icon::Play,
                        "PLAY RANKED",
                        if idle {
                            "btn btn-primary"
                        } else {
                            "btn disabled"
                        },
                        UiAction::PlayRanked,
                        idle,
                        fonts,
                    );
                    spawn_leave_btn(actions, activity, fonts);
                });
                if !ctx.session.status.is_empty() && ctx.session.status != IDLE_STATUS {
                    card.spawn((
                        Text::new(ctx.session.status.clone()),
                        ClassList::new("banner-info"),
                    ));
                }
            });

            spawn_box(col, "card", |card| {
                spawn_card_header(card, Icon::BookOpen, "TUTORIAL", "LOCAL", fonts);
                card.spawn((
                    Text::new("Learn grinding, rubber buffer, and braking in 2 minutes."),
                    ClassList::new("muted"),
                ));
                action_btn(
                    card,
                    Icon::Play,
                    "START TUTORIAL",
                    if local_ok { "btn" } else { "btn disabled" },
                    UiAction::Tutorial,
                    local_ok,
                    fonts,
                );
            });

            // Shown dimmed while it cannot act (NAV-1).
            let watch = idle && ctx.replays.is_some();
            spawn_box(col, "card", |card| {
                spawn_card_header(card, Icon::Play, "REPLAYS", "SAVED", fonts);
                action_btn(
                    card,
                    Icon::Play,
                    "WATCH REPLAYS",
                    if watch { "btn" } else { "btn disabled" },
                    UiAction::SwitchScreen(MenuScreen::Replays),
                    watch,
                    fonts,
                );
            });
        });

        // Column 2: Solo Practice
        spawn_box(row, "stage-column col-play-mid", |col| {
            spawn_box(col, "card card-live-top", |card| {
                spawn_card_header(card, Icon::Swords, "SOLO PRACTICE", "BOTS", fonts);
                for (idx, preset) in MODES.iter().enumerate() {
                    let selected = ui.practice_mode % MODES.len() == idx;
                    spawn_selectable_row(
                        card,
                        preset.label,
                        selected,
                        MenuButtonAction::enabled(UiAction::SelectPracticeMode(idx)),
                        fonts,
                    );
                }
                action_btn(
                    card,
                    Icon::Play,
                    "START PRACTICE",
                    if local_ok {
                        "btn btn-primary"
                    } else {
                        "btn disabled"
                    },
                    UiAction::Practice,
                    local_ok,
                    fonts,
                );
            });
        });

        // Column 3: Your Rider Pedestal (Live 3D Preview)
        spawn_box(row, "stage-column col-play-right", |col| {
            spawn_box(col, "card", |card| {
                spawn_card_header(
                    card,
                    Icon::User,
                    "YOUR RIDER",
                    ctx.look.shape.label(),
                    fonts,
                );
                // Transparent slot rendered into by `LookPreview` (Camera order 2).
                card.spawn((
                    LookPreviewSlot,
                    Node::default(),
                    ClassList::new("preview-slot"),
                ));

                card.spawn((Text::new("PLAYER NAME"), ClassList::new("muted")));
                // MAIN-19: read-only (dimmed) while busy.
                spawn_text_field(
                    card,
                    TextField::PlayerName,
                    if idle {
                        "text-input"
                    } else {
                        "text-input read-only"
                    },
                    !idle,
                    (&ctx.name, &ctx.host_store, ui),
                    &ctx.theme,
                );

                action_btn(
                    card,
                    Icon::Palette,
                    "CUSTOMIZE RIDER",
                    "btn",
                    UiAction::SwitchScreen(MenuScreen::Look),
                    true,
                    fonts,
                );
            });
        });
    });
}

/// The one leave entry (MAIN-7): always shown, dimmed while there is nothing
/// to leave (MAIN-21), named for what it leaves.
fn spawn_leave_btn(parent: &mut ChildSpawnerCommands, activity: Activity, fonts: &UiFonts) {
    let action = activity.leave();
    let label = match action {
        Some(UiAction::LeaveQueue) => "LEAVE QUEUE",
        Some(UiAction::CancelConnect) => "CANCEL CONNECTION",
        Some(UiAction::LeaveLocal) if activity.replay => "CLOSE REPLAY",
        Some(UiAction::LeaveLocal | UiAction::Disconnect) => "LEAVE MATCH",
        _ => "LEAVE",
    };
    let enabled = action.is_some();
    action_btn(
        parent,
        Icon::X,
        label,
        if enabled {
            "btn btn-danger"
        } else {
            "btn disabled"
        },
        action.unwrap_or(UiAction::None),
        enabled,
        fonts,
    );
}
