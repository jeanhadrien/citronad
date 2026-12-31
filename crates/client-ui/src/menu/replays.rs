//! HISTORY screen: the saved replays, newest first; play or delete one.

use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy_flair::prelude::ClassList;
use chrono::{DateTime, Local};
use citronad_replay::{Error, Summary};
use client_core::platform::unix_secs;
use client_core::replays::{ReplayEntry, ReplayStore};
use client_core::theme::Rgb;
use client_lobby::replays::{DownloadStatus, ReplayDownloads};
use client_session::viewer;
use tracing::warn;

use super::action_btn;
use super::state::{Activity, MenuButtonAction, MenuUiState, Scroll, UiAction};
use crate::icons::Icon;
use crate::notice::{Alert, AlertButton, AlertResolved, NoticeLevel, Notices};
use crate::shell::{UiFonts, ink};
use crate::widgets::{ControlState, UiButton, spawn_box, spawn_card_header, spawn_icon_button};

/// Tag of the alert that asks before a replay is deleted.
const DELETE_ALERT: &str = "replay-delete";
const DELETE_CHOICE: usize = 0;
/// Longest a replay stays on the lobby manager (72h official TTL).
const MAX_SERVER_REPLAY_AGE_SECS: u64 = 72 * 3600;

/// Alpha of a rider's name on a row that cannot be played.
const DIMMED_ALPHA: f32 = 0.4;

/// The selected row, for scrolling it into view.
#[derive(Component)]
pub(super) struct SelectedReplay;

/// Read the list again (the screen opened, or a replay is gone).
pub(super) fn refresh(ui: &mut MenuUiState, store: Option<&ReplayStore>) {
    ui.replays = store.map(ReplayStore::list).unwrap_or_default();
    ui.replay_selected = ui.replay_selected.min(ui.replays.len().saturating_sub(1));
    ui.replay_error = None;
    ui.dirty = true;
}

/// Load the replay at `index` and hand it to the viewer.
pub(super) fn play(
    ui: &mut MenuUiState,
    store: Option<&ReplayStore>,
    index: usize,
    commands: &mut Commands,
) {
    let (Some(store), Some(entry)) = (store, ui.replays.get(index)) else {
        return;
    };
    ui.replay_selected = index;
    match store.load(entry) {
        Ok(replay) => {
            ui.replay_error = None;
            // The client track of a truth file, for netcode debugging.
            let client = entry.truth.as_ref().and(entry.client.clone());
            commands.queue(|world: &mut World| {
                if let Err(error) = viewer::open(world, replay, client) {
                    warn!(%error, "Replay not opened");
                }
            });
        }
        Err(error) => ui.replay_error = Some(format!("Cannot open: {}.", trouble(&error))),
    }
}

pub(super) fn ask_delete(ui: &mut MenuUiState, notices: Option<&mut Notices>, index: usize) {
    let Some(entry) = ui.replays.get(index) else {
        return;
    };
    ui.replay_selected = index;
    let Some(notices) = notices else {
        return;
    };
    let when = entry.summary.as_ref().map_or_else(
        |_| "this file".to_owned(),
        |_| format!("the replay of {}", date(entry.saved)),
    );
    let mut buttons = vec![AlertButton::secondary("Cancel")];
    buttons.insert(DELETE_CHOICE, AlertButton::danger("Delete"));
    notices.push_alert(Alert::choice(
        DELETE_ALERT,
        NoticeLevel::Warning,
        "Delete replay?",
        format!("Delete {when}? This cannot be undone."),
        buttons,
    ));
}

pub(super) fn resolve_delete(
    mut resolved: MessageReader<AlertResolved>,
    mut ui: ResMut<MenuUiState>,
    store: Option<Res<ReplayStore>>,
) {
    for answer in resolved.read() {
        if answer.tag != Some(DELETE_ALERT) || answer.choice != Some(DELETE_CHOICE) {
            continue;
        }
        let Some(store) = store.as_deref() else {
            continue;
        };
        if let Some(entry) = ui.replays.get(ui.replay_selected) {
            store.delete(entry);
        }
        refresh(&mut ui, Some(store));
    }
}

/// Up and Down move the selection, Enter plays it, Delete asks to delete it.
pub(super) fn key_action(ui: &mut MenuUiState, keys: &ButtonInput<KeyCode>) -> Option<UiAction> {
    let count = ui.replays.len();
    if count == 0 {
        return None;
    }
    let step = i32::from(keys.just_pressed(KeyCode::ArrowDown))
        - i32::from(keys.just_pressed(KeyCode::ArrowUp));
    if step != 0 {
        ui.replay_selected = (ui.replay_selected as i32 + step).clamp(0, count as i32 - 1) as usize;
        ui.replay_reveal = true;
        ui.dirty = true;
    }
    if keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter]) {
        Some(UiAction::PlayReplay(ui.replay_selected))
    } else if keys.just_pressed(KeyCode::Delete) {
        Some(UiAction::AskDeleteReplay(ui.replay_selected))
    } else {
        None
    }
}

/// Scroll the stage until the row selected by key is on screen.
pub(super) fn reveal_selected(
    mut ui: ResMut<MenuUiState>,
    rows: Query<(&ComputedNode, &UiGlobalTransform), With<SelectedReplay>>,
    mut areas: Query<(
        &Scroll,
        &ComputedNode,
        &UiGlobalTransform,
        &mut ScrollPosition,
    )>,
) {
    if !ui.replay_reveal {
        return;
    }
    // A row just rebuilt is not laid out yet: next frame.
    let Some((row, at)) = rows.iter().find(|(node, _)| node.size().y > 0.0) else {
        return;
    };
    for (area, node, area_at, mut position) in &mut areas {
        if *area != Scroll::Stage {
            continue;
        }
        let scale = node.inverse_scale_factor();
        let below =
            (at.translation.y + row.size().y / 2.0) - (area_at.translation.y + node.size().y / 2.0);
        let above =
            (area_at.translation.y - node.size().y / 2.0) - (at.translation.y - row.size().y / 2.0);
        let by = if below > 0.0 {
            below
        } else if above > 0.0 {
            -above
        } else {
            0.0
        };
        position.y = (position.y + by * scale).max(0.0);
        ui.scroll[Scroll::Stage as usize] = position.y;
    }
    ui.replay_reveal = false;
}

fn date(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|secs| DateTime::from_timestamp(secs, 0))
        .map_or_else(
            || "unknown date".to_owned(),
            |at| {
                at.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            },
        )
}

/// `m:ss` of a number of ticks.
pub(crate) fn clock(ticks: u32, tick_hz: f64) -> String {
    let secs = if tick_hz > 0.0 {
        (f64::from(ticks) / tick_hz) as u64
    } else {
        0
    };
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn result(summary: &Summary) -> String {
    match &summary.winner {
        Some(winner) => format!("{winner} won"),
        None if summary.complete => "Draw".to_owned(),
        None => "Not finished".to_owned(),
    }
}

fn trouble(error: &Error) -> &'static str {
    match error {
        Error::Version(_) => "made in a format this version cannot read",
        Error::NotAReplay => "not a replay file",
        Error::Corrupt(_) => "the file is damaged",
        Error::Io(_) => "the file cannot be read",
    }
}

pub(super) fn spawn_replays_screen(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &MenuUiState,
    downloads: &ReplayDownloads,
    fonts: &UiFonts,
) {
    spawn_box(parent, "stage-container", |row| {
        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                spawn_card_header(
                    card,
                    Icon::Play,
                    "HISTORY",
                    &format!("{} SAVED", ui.replays.len()),
                    fonts,
                );
                #[cfg(not(target_family = "wasm"))]
                action_btn(
                    card,
                    Icon::FolderOpen,
                    "OPEN FILE...",
                    "btn",
                    UiAction::OpenReplayFile,
                    if ui.picking_file {
                        ControlState::Busy("OPENING...".into())
                    } else {
                        playback_state(activity)
                    },
                    fonts,
                );
                if let Some(error) = &ui.replay_error {
                    card.spawn((Text::new(error.clone()), ClassList::new("banner-error")));
                }
                if ui.replays.is_empty() {
                    card.spawn((
                        Text::new("No replays yet. Finish a match and it shows up here."),
                        ClassList::new("muted"),
                    ));
                    return;
                }
                card.spawn((
                    Text::new("[Up/Down] Select   [Enter] Play   [Del] Delete"),
                    ClassList::new("muted hint"),
                ));
                for (index, entry) in ui.replays.iter().enumerate() {
                    spawn_row(
                        card,
                        index,
                        entry,
                        downloads.status(entry.match_id),
                        index == ui.replay_selected,
                        activity,
                        fonts,
                    );
                }
            });
        });
    });
}

fn playback_state(activity: Activity) -> ControlState {
    ControlState::ready_if(
        activity.idle(),
        "Not available during a match, a connection or the queue.",
    )
}

fn spawn_row(
    card: &mut ChildSpawnerCommands,
    index: usize,
    entry: &ReplayEntry,
    download: Option<&DownloadStatus>,
    selected: bool,
    activity: Activity,
    fonts: &UiFonts,
) {
    let class = if selected {
        "row-item selected replay-row"
    } else {
        "row-item replay-row"
    };
    let mut line = card.spawn((Node::default(), ClassList::new("replay-line")));
    if selected {
        line.insert(SelectedReplay);
    }
    line.with_children(|line| {
        let state = if entry.summary.is_err() {
            // The row says why.
            ControlState::Disabled(None)
        } else {
            playback_state(activity)
        };
        // Rider colors are set inline, out of the stylesheet's reach.
        let ink_alpha = if state == ControlState::Ready {
            1.0
        } else {
            DIMMED_ALPHA
        };
        let mut pick = line.spawn((
            UiButton,
            Node::default(),
            ClassList::new(class),
            MenuButtonAction(UiAction::PlayReplay(index)),
            state,
        ));
        pick.with_children(|row| match &entry.summary {
            Ok(summary) => {
                spawn_box(row, "replay-facts", |facts| {
                    facts.spawn((Text::new(date(entry.saved)), ClassList::new("bold")));
                    facts.spawn(Text::new(clock(summary.ticks, summary.tick_hz)));
                    facts.spawn((Text::new(result(summary)), ClassList::new("text-accent")));
                    if entry.truth.is_none() {
                        facts.spawn((Text::new("PARTIAL"), ClassList::new("badge-soon")));
                    }
                });
                spawn_box(row, "replay-facts", |riders| {
                    for rider in &summary.riders {
                        riders.spawn((
                            Text::new(rider.name.clone()),
                            ink(Rgb::from_u32(rider.color), ink_alpha),
                            ClassList::new("hint"),
                        ));
                    }
                });
                if let Some(DownloadStatus::Failed(err)) = download {
                    row.spawn((Text::new(err.clone()), ClassList::new("text-danger hint")));
                } else if matches!(download, Some(DownloadStatus::Unavailable)) {
                    row.spawn((
                        Text::new("Server replay unavailable (expired or not recorded)."),
                        ClassList::new("muted hint"),
                    ));
                }
            }
            Err(error) => {
                row.spawn((
                    Text::new(format!("Unreadable replay: {}", trouble(error))),
                    ClassList::new("text-danger"),
                ));
            }
        });
        let fresh = unix_secs().saturating_sub(entry.saved) <= MAX_SERVER_REPLAY_AGE_SECS;
        if entry.truth.is_none()
            && entry.client.is_some()
            && fresh
            && !matches!(download, Some(DownloadStatus::Unavailable))
        {
            let (label, state) = match download {
                Some(DownloadStatus::Pending) => {
                    ("FULL REPLAY", ControlState::Busy("LOADING...".into()))
                }
                Some(DownloadStatus::Failed(_)) => ("RETRY", ControlState::Ready),
                _ => ("FULL REPLAY", ControlState::Ready),
            };
            action_btn(
                line,
                Icon::Download,
                label,
                "btn",
                UiAction::DownloadReplay(index),
                state,
                fonts,
            );
        }
        spawn_icon_button(
            line,
            Icon::Trash,
            "icon",
            "icon-btn danger",
            "Delete replay",
            MenuButtonAction(UiAction::AskDeleteReplay(index)),
            fonts,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_reads_as_minutes_and_seconds() {
        assert_eq!(clock(65 * 120, 120.0), "1:05");
        assert_eq!(clock(10, 0.0), "0:00");
    }

    #[test]
    fn the_keys_move_within_the_list_and_act_on_the_selection() {
        let mut ui = MenuUiState::default();
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::Enter);
        assert!(key_action(&mut ui, &keys).is_none(), "an empty list");

        let entry = ReplayEntry {
            match_id: 1,
            saved: 0,
            truth: None,
            client: None,
            summary: Err(Error::NotAReplay),
        };
        ui.replays = vec![entry.clone(), entry];
        keys.reset_all();
        keys.press(KeyCode::ArrowDown);
        keys.press(KeyCode::Enter);
        assert!(matches!(
            key_action(&mut ui, &keys),
            Some(UiAction::PlayReplay(1))
        ));
        keys.clear();
        keys.press(KeyCode::Delete);
        assert!(matches!(
            key_action(&mut ui, &keys),
            Some(UiAction::AskDeleteReplay(1))
        ));
    }
}
