//! SERVERS tab: room list and room inspector (`NAV-4` unjoinable reasons).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_lobby::browser::{BrowserRow, FetchStatus};

use super::action_btn;
use super::state::{Activity, Ctx, MenuButtonAction, MenuUiState, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{ControlState, UiButton, spawn_box, spawn_card_header};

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
                let refresh = if ctx.browser.status == FetchStatus::Loading {
                    ControlState::Busy("LOADING...".into())
                } else {
                    ControlState::Ready
                };
                action_btn(
                    card,
                    Icon::RefreshCw,
                    "REFRESH",
                    "btn",
                    UiAction::RefreshRooms,
                    refresh,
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
                    // The row stays clickable: it shows why (NAV-4).
                    let unjoinable = join_state(r, activity).0 != ControlState::Ready;
                    let cls = match (is_sel, unjoinable) {
                        (true, true) => "row-item selected unavailable",
                        (true, false) => "row-item selected",
                        (false, true) => "row-item unavailable",
                        (false, false) => "row-item",
                    };
                    card.spawn((
                        UiButton,
                        Node::default(),
                        ClassList::new(cls),
                        MenuButtonAction(UiAction::SelectRoom(idx)),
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
                let (state, fault) = join_state(r, activity);
                let why = state.reason().map(str::to_owned);
                let join = match &r.endpoint {
                    Some(ep) if r.room.ranked => {
                        UiAction::ConnectRanked(ep.clone(), r.room.id.clone())
                    }
                    Some(ep) => UiAction::ConnectRoom(ep.clone()),
                    None => UiAction::None,
                };
                action_btn(
                    card,
                    Icon::Play,
                    "JOIN ROOM",
                    "btn btn-primary",
                    join,
                    state,
                    fonts,
                );
                if let Some(why) = why {
                    card.spawn((
                        Text::new(format!("Cannot join: {why}")),
                        ClassList::new(if fault {
                            "banner-error"
                        } else {
                            "banner-neutral"
                        }),
                    ));
                }
            });
        });
    });
}

/// Whether the room can be joined now, and whether the reason it cannot is a
/// fault of the room (being busy is not).
fn join_state(r: &BrowserRow, activity: Activity) -> (ControlState, bool) {
    let fault = match (&r.endpoint, &r.problem) {
        (_, Some(problem)) => Some(problem.as_str()),
        (None, None) => Some("No address to connect to."),
        (Some(_), None) if r.room.is_full() => Some("Room is full."),
        (Some(_), None) => None,
    };
    match fault {
        Some(why) => (ControlState::Disabled(Some(why.to_owned())), true),
        None => (
            ControlState::ready_if(activity.idle(), "Not available while in a match or queue."),
            false,
        ),
    }
}
