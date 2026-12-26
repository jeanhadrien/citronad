//! SERVERS tab: room list and room inspector (`NAV-4` unjoinable reasons).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_lobby::browser::{BrowserRow, FetchStatus};

use super::action_btn;
use super::state::{Activity, Ctx, MenuButtonAction, MenuUiState, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::tooltip::ReasonWritten;
use crate::widgets::{
    ControlState, UiButton, spawn_box, spawn_button, spawn_card_header, spawn_list_state,
};

pub(super) fn spawn_rooms_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &MenuUiState,
    ctx: &Ctx,
    rooms: &[BrowserRow],
    fonts: &UiFonts,
) {
    let selected = selected_row(ui.selected_room.as_deref(), rooms);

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
                spawn_list_state(
                    card,
                    !rooms.is_empty(),
                    ctx.browser.status == FetchStatus::Loading,
                    ctx.browser.error.as_deref(),
                    "No rooms found. Start a hosted server or refresh.",
                );
                for r in rooms {
                    let is_sel = selected.is_some_and(|s| s.room.id == r.room.id);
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
                        MenuButtonAction(UiAction::SelectRoom(r.room.id.clone())),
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
                let Some(r) = selected else {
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
                let label = state.label("JOIN ROOM").to_owned();
                spawn_button(
                    card,
                    Icon::Play,
                    &label,
                    "btn btn-primary",
                    // The reason is written under it.
                    (MenuButtonAction(join), state, ReasonWritten),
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

fn selected_row<'a>(selected: Option<&str>, rooms: &'a [BrowserRow]) -> Option<&'a BrowserRow> {
    rooms.iter().find(|r| Some(r.room.id.as_str()) == selected)
}

/// A room that left the list is no longer selected, so that the join button
/// never points at another one.
pub(super) fn drop_lost_selection(selected: &mut Option<String>, rooms: &[BrowserRow]) {
    if selected_row(selected.as_deref(), rooms).is_none() {
        *selected = None;
    }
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

#[cfg(test)]
mod tests {
    use client_lobby::browser::RoomInfo;

    use super::*;

    fn row(id: &str) -> BrowserRow {
        let room = serde_json::from_value::<RoomInfo>(serde_json::json!({
            "id": id, "host": "127.0.0.1", "port": 5000,
            "displayName": id, "playerCount": 0, "maxPlayers": 8,
        }))
        .expect("a room");
        BrowserRow {
            room,
            endpoint: None,
            problem: None,
            is_local: false,
        }
    }

    #[test]
    fn the_selection_follows_its_room_and_is_dropped_with_it() {
        let mut selected = Some("b".to_owned());
        let reordered = [row("b"), row("a")];
        drop_lost_selection(&mut selected, &reordered);
        let picked = selected_row(selected.as_deref(), &reordered);
        assert_eq!(picked.map(|r| r.room.id.as_str()), Some("b"));

        drop_lost_selection(&mut selected, &[row("a")]);
        assert_eq!(selected, None);
    }
}
