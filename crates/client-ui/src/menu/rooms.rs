//! SERVERS tab: room list and room inspector (`NAV-4` unjoinable reasons).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_lobby::browser::{BrowserRow, FetchStatus};

use super::action_btn;
use super::state::{Activity, Ctx, MenuButtonAction, MenuUiState, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{UiButton, spawn_box, spawn_card_header};

pub(super) fn spawn_rooms_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &MenuUiState,
    ctx: &Ctx,
    rooms: &[BrowserRow],
    fonts: &UiFonts,
) {
    let selected_idx = ui.selected_room.min(rooms.len().saturating_sub(1));

    spawn_box(parent, "stage-container", |row| {
        // Left: Room table
        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card", |card| {
                let status = match ctx.browser.status {
                    FetchStatus::Loading => "LOADING...",
                    FetchStatus::Loaded => "ONLINE",
                    FetchStatus::Failed => "FAILED",
                };
                spawn_card_header(card, Icon::Globe, "SERVERS", status, fonts);
                action_btn(
                    card,
                    Icon::RefreshCw,
                    "REFRESH",
                    "btn",
                    UiAction::RefreshRooms,
                    ctx.browser.status != FetchStatus::Loading,
                    fonts,
                );
                if rooms.is_empty() {
                    card.spawn((
                        Text::new("No rooms found. Start a hosted server or refresh."),
                        ClassList::new("muted"),
                    ));
                }
                for (idx, r) in rooms.iter().enumerate() {
                    let is_sel = idx == selected_idx;
                    let unjoinable = r.problem.is_some()
                        || r.endpoint.is_none()
                        || r.room.is_full()
                        || !activity.idle();
                    let cls = if is_sel {
                        "row-item selected"
                    } else if unjoinable {
                        "row-item disabled"
                    } else {
                        "row-item"
                    };
                    card.spawn((
                        UiButton,
                        Node::default(),
                        ClassList::new(cls),
                        MenuButtonAction::enabled(UiAction::SelectRoom(idx)),
                    ))
                    .with_children(|item| {
                        let tag = if r.is_local {
                            "[LAN] "
                        } else if r.room.ranked {
                            "[RANKED] "
                        } else {
                            ""
                        };
                        item.spawn(Text::new(format!("{tag}{}", r.room.display_name)));
                        item.spawn((
                            Text::new(format!(
                                "{}/{} (+{}b)",
                                r.room.player_count, r.room.max_players, r.room.bot_count
                            )),
                            ClassList::new("muted"),
                        ));
                    });
                }
            });
        });

        // Right: Room Inspector (`NAV-4` unjoinable reason clearly shown)
        spawn_box(row, "stage-column col-master", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                spawn_card_header(card, Icon::Search, "ROOM INSPECTOR", "", fonts);
                let Some(r) = rooms.get(selected_idx) else {
                    card.spawn((
                        Text::new("Select a room to inspect details."),
                        ClassList::new("muted"),
                    ));
                    return;
                };
                card.spawn((
                    Text::new(r.room.display_name.clone()),
                    ClassList::new("bold"),
                ));
                card.spawn((
                    Text::new(format!("Host: {}:{}", r.room.host, r.play_port())),
                    ClassList::new("muted"),
                ));
                card.spawn((
                    Text::new(format!(
                        "Players: {}/{} humans (+{} bots)",
                        r.room.player_count, r.room.max_players, r.room.bot_count
                    )),
                    ClassList::new("muted"),
                ));
                let reason: Option<&str> = match (&r.endpoint, &r.problem) {
                    (_, Some(p)) => Some(p.as_str()),
                    (None, None) => Some("No address to connect to."),
                    (Some(_), None) if r.room.is_full() => Some("Room is full."),
                    (Some(_), None) if !activity.idle() => {
                        Some("Not available while in a match or queue.")
                    }
                    (Some(_), None) => None,
                };
                if let Some(why) = reason {
                    card.spawn((
                        Text::new(format!("Cannot join: {why}")),
                        ClassList::new("banner-error"),
                    ));
                } else if let Some(ep) = &r.endpoint {
                    let join_action = if r.room.ranked {
                        UiAction::ConnectRanked(ep.clone(), r.room.id.clone())
                    } else {
                        UiAction::ConnectRoom(ep.clone())
                    };
                    action_btn(
                        card,
                        Icon::Play,
                        "JOIN ROOM",
                        "btn btn-primary",
                        join_action,
                        true,
                        fonts,
                    );
                }
            });
        });
    });
}
