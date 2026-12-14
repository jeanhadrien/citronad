//! HOST tab (desktop): built-in presets, saved local TOML configs, server
//! console, and inline multiline TOML editor.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::play::{HostAction, HostView};
use game::practice::PRESETS as MODES;

use super::action_btn;
use super::host_configs::{HostConfigStore, HostRoomsDir, HostSelection};
use super::state::{Activity, Ctx, MenuButtonAction, MenuUiState, Scroll, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{
    UiButton, spawn_box, spawn_card_header, spawn_edited_text, spawn_icon_button,
    spawn_selectable_row,
};

pub(super) fn load_saved_host_configs(dir: Res<HostRoomsDir>, mut store: ResMut<HostConfigStore>) {
    store.load_from_dir(dir.0.as_ref());
}

pub(super) fn spawn_host_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    host_view: &HostView,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let store = &ctx.host_store;
    let panel = host_view.panel();
    let running = matches!(host_view, HostView::Running { .. } | HostView::Starting);

    spawn_box(parent, "stage-container", |row| {
        // Left: Built-in Presets + Locally Saved User TOML Configs
        spawn_box(row, "stage-column col-master", |col| {
            spawn_box(col, "card", |card| {
                spawn_card_header(card, Icon::Server, "BUILT-IN PRESETS", "", fonts);
                spawn_selectable_row(
                    card,
                    "Default (local rules)",
                    store.selected == HostSelection::Default,
                    MenuButtonAction::enabled(UiAction::SelectHostEntry(HostSelection::Default)),
                    fonts,
                );
                for (idx, preset) in MODES.iter().enumerate().skip(1) {
                    let sel = HostSelection::Preset(idx);
                    spawn_selectable_row(
                        card,
                        preset.label,
                        store.selected == sel,
                        MenuButtonAction::enabled(UiAction::SelectHostEntry(sel)),
                        fonts,
                    );
                }
            });

            spawn_box(col, "card", |card| {
                spawn_card_header(
                    card,
                    Icon::FileCode,
                    "SAVED LOCAL CONFIGS",
                    &format!("{}", store.saved.len()),
                    fonts,
                );
                if store.saved.is_empty() {
                    card.spawn((
                        Text::new("No saved configs yet. Edit TOML and Save Copy."),
                        ClassList::new("muted"),
                    ));
                }
                for saved in &store.saved {
                    let is_sel = store.selected == HostSelection::Saved(saved.slug.clone());
                    let cls = if is_sel {
                        "row-item selected"
                    } else {
                        "row-item"
                    };
                    card.spawn((Node::default(), Hovered::default(), ClassList::new(cls)))
                        .with_children(|r| {
                            r.spawn((
                                UiButton,
                                Node::default(),
                                MenuButtonAction::enabled(UiAction::SelectHostEntry(
                                    HostSelection::Saved(saved.slug.clone()),
                                )),
                            ))
                            .with_children(|b| {
                                b.spawn(Text::new(format!("{}.toml", saved.slug)));
                            });
                            spawn_icon_button(
                                r,
                                Icon::Trash,
                                "icon-sm",
                                "icon-btn danger",
                                MenuButtonAction::enabled(UiAction::DeleteHostSaved(
                                    saved.slug.clone(),
                                )),
                                fonts,
                            );
                        });
                }
            });
        });

        // Right: Server Console + Inline Multiline TOML Editor + Save Copy
        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card card-live-top", |card| {
                let badge = match host_view {
                    HostView::Running { port } => format!("LIVE :{port}"),
                    HostView::Starting => "STARTING".into(),
                    HostView::Stopping => "STOPPING".into(),
                    HostView::Failed(_) => "FAILED".into(),
                    HostView::Stopped => "STOPPED".into(),
                };
                spawn_card_header(
                    card,
                    Icon::Terminal,
                    &format!("SERVER CONSOLE · {}", store.active_label()),
                    &badge,
                    fonts,
                );

                if let Some(line) = &panel.line {
                    let cls = if matches!(host_view, HostView::Failed(_)) {
                        "banner-error"
                    } else {
                        "banner-info"
                    };
                    card.spawn((Text::new(line.clone()), ClassList::new(cls)));
                }

                // Action bar: Start/Stop + Join My Server
                spawn_box(card, "brand-group", |actions| {
                    let (icon, label, cls, act) = match panel.action {
                        Some(HostAction::Start) => (
                            Icon::Play,
                            "START SERVER",
                            "btn btn-primary",
                            UiAction::HostStart,
                        ),
                        Some(HostAction::Stop) => (
                            Icon::Square,
                            "STOP SERVER",
                            "btn btn-danger",
                            UiAction::HostStop,
                        ),
                        None => (
                            Icon::RefreshCw,
                            panel.caption,
                            "btn disabled",
                            UiAction::None,
                        ),
                    };
                    action_btn(
                        actions,
                        icon,
                        label,
                        cls,
                        act,
                        panel.action.is_some(),
                        fonts,
                    );
                    if let Some(port) = panel.join_port {
                        action_btn(
                            actions,
                            Icon::Zap,
                            "JOIN MY SERVER",
                            if activity.idle() {
                                "btn btn-primary"
                            } else {
                                "btn disabled"
                            },
                            UiAction::JoinMine(port),
                            activity.idle(),
                            fonts,
                        );
                    }
                });

                // Inline Multiline TOML Editor
                card.spawn((
                    Text::new(if store.editing_toml {
                        "ROOM TOML (EDITING — ENTER NEWLINE, ESC DONE)"
                    } else {
                        "ROOM TOML (CLICK TO EDIT)"
                    }),
                    ClassList::new("muted"),
                ));
                card.spawn((
                    UiButton,
                    Node::default(),
                    ClassList::new(match (store.editing_toml, running) {
                        (true, _) => "toml-editor editing",
                        (false, false) => "toml-editor",
                        (false, true) => "toml-editor disabled",
                    }),
                    MenuButtonAction::new(UiAction::ToggleEditToml, !running),
                    Scroll::Toml,
                    ScrollPosition(Vec2::new(0.0, ui.scroll[Scroll::Toml as usize])),
                ))
                .with_children(|ed| {
                    spawn_edited_text(ed, store.editor_text.clone(), store.editing_toml);
                });

                if let Some(err) = &store.validation_error {
                    card.spawn((
                        Text::new(format!("TOML error: {err}")),
                        ClassList::new("banner-error"),
                    ));
                } else if let Some(msg) = &store.feedback {
                    card.spawn((Text::new(msg.clone()), ClassList::new("banner-info")));
                }

                // Save Local Copy bar
                spawn_box(card, "brand-group", |save_row| {
                    save_row
                        .spawn((
                            UiButton,
                            Node::default(),
                            ClassList::new(if store.editing_save_name {
                                "text-input editing"
                            } else {
                                "text-input"
                            }),
                            MenuButtonAction::enabled(UiAction::ToggleEditSaveName),
                        ))
                        .with_children(|inp| {
                            spawn_edited_text(
                                inp,
                                store.save_name.clone(),
                                store.editing_save_name,
                            );
                            inp.spawn((Text::new(".toml"), ClassList::new("muted")));
                        });
                    action_btn(
                        save_row,
                        Icon::Save,
                        "SAVE LOCAL COPY",
                        "btn",
                        UiAction::SaveHostCopy,
                        store.validation_error.is_none(),
                        fonts,
                    );
                });
            });
        });
    });
}
