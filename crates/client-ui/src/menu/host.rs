//! HOST tab: how to host (SELF-HOST, desktop only, or ONLINE HOST, a
//! placeholder until the lobby can host rooms) on the left; the room config
//! editor (preset / saved file list, name, Load, Save, TOML) on the right.

use bevy::ecs::message::MessageReader;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::play::{HostAction, HostCommand, HostView};
use game::practice::PRESETS as MODES;

use super::action_btn;
use super::actions::{DISCARD_ALERT, DISCARD_CHOICE, STOP_ALERT, STOP_CHOICE};
use super::fields::{TextField, spawn_text_field};
use super::host_configs::{HostConfigStore, HostRoomsDir, HostSelection, sanitize_slug};
use super::state::{
    Activity, Ctx, HostMode, MenuButtonAction, MenuUiState, Scroll, UiAction, can_host,
};
use crate::icons::Icon;
use crate::notice::AlertResolved;
use crate::shell::UiFonts;
use crate::widgets::{
    ControlState, UiButton, spawn_box, spawn_card_header, spawn_icon, spawn_icon_button,
    spawn_toggle_row,
};

/// Paint order of the open `▾` list: above the menu, below notices
/// (`shell::NOTICE_Z`).
const DROPDOWN_Z: i32 = 20;
const _: () = assert!(DROPDOWN_Z < crate::shell::NOTICE_Z);

/// The `*` shown next to the file name while the TOML has unsaved changes.
#[derive(Component)]
pub(super) struct HostDirtyMark;

/// The `Save` button: enabled only while there is something valid to save.
#[derive(Component)]
pub(super) struct HostSaveButton;

/// The line under the TOML: its error, else the last action's outcome.
#[derive(Component)]
pub(super) struct HostBanner;

pub(super) fn load_saved_host_configs(dir: Res<HostRoomsDir>, mut store: ResMut<HostConfigStore>) {
    store.load_from_dir(dir.0.as_ref());
}

/// The player's answer to the "discard unsaved changes?" alert.
pub(super) fn resolve_host_discard(
    mut resolved: MessageReader<AlertResolved>,
    mut store: ResMut<HostConfigStore>,
    mut ui: ResMut<MenuUiState>,
) {
    for answer in resolved.read() {
        if answer.tag == Some(DISCARD_ALERT) {
            store.resolve_pending(answer.choice == Some(DISCARD_CHOICE));
            ui.dirty = true;
        }
    }
}

/// The player's answer to the "stop the server?" alert.
pub(super) fn resolve_host_stop(
    mut resolved: MessageReader<AlertResolved>,
    mut host: MessageWriter<HostCommand>,
) {
    for answer in resolved.read() {
        if answer.tag == Some(STOP_ALERT) && answer.choice == Some(STOP_CHOICE) {
            host.write(HostCommand::Stop);
        }
    }
}

/// Keep the dirty mark, Save and the banner in step with typing, without
/// rebuilding the tab (which would take the keyboard from the field).
#[allow(clippy::type_complexity)]
pub(super) fn update_host_indicators(
    mut commands: Commands,
    store: Res<HostConfigStore>,
    mut marks: Query<&mut Visibility, (With<HostDirtyMark>, Without<HostBanner>)>,
    saves: Query<(Entity, &ControlState), With<HostSaveButton>>,
    mut banners: Query<
        (&mut Text, &mut ClassList, &mut Visibility),
        (With<HostBanner>, Without<HostSaveButton>),
    >,
) {
    if !store.is_changed() {
        return;
    }
    let dirty = store.is_dirty();
    for mut vis in &mut marks {
        vis.set_if_neq(visible(dirty));
    }
    let save = save_state(&store);
    for (entity, state) in &saves {
        if *state != save {
            commands.entity(entity).insert(save.clone());
        }
    }
    let (line, class) = banner(&store);
    for (mut text, mut classes, mut vis) in &mut banners {
        vis.set_if_neq(visible(line.is_some()));
        if let Some(line) = &line
            && text.0 != *line
        {
            text.0.clone_from(line);
        }
        let other = if class == "banner-error" {
            "banner-info"
        } else {
            "banner-error"
        };
        if !classes.contains(class) {
            classes.remove(other);
            classes.add(class);
        }
    }
}

/// Whether `Save` would write something, and if not, why where the tab does
/// not already say it.
fn save_state(store: &HostConfigStore) -> ControlState {
    if store.can_save() {
        ControlState::Ready
    } else if !can_host() || store.validation_error.is_some() {
        ControlState::Disabled(None)
    } else if sanitize_slug(&store.save_name).is_empty() {
        ControlState::Disabled(Some("Enter a file name first.".into()))
    } else {
        ControlState::Disabled(Some("No unsaved changes.".into()))
    }
}

fn visible(show: bool) -> Visibility {
    if show {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

/// The banner's line and class: the TOML error first, then the last outcome.
fn banner(store: &HostConfigStore) -> (Option<String>, &'static str) {
    if let Some(err) = &store.validation_error {
        (Some(format!("TOML error: {err}")), "banner-error")
    } else {
        (store.feedback.clone(), "banner-info")
    }
}

pub(super) fn spawn_host_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    host_view: &HostView,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    spawn_box(parent, "stage-container", |row| {
        spawn_box(row, "stage-column col-host-mode", |col| {
            spawn_mode_toggle(col, ui.host_mode, fonts);
            match ui.host_mode {
                HostMode::SelfHost => spawn_self_host(col, activity, host_view, ctx, fonts),
                HostMode::Online => spawn_online_host(col, ui, ctx, fonts),
            }
        });
        spawn_box(row, "stage-column col-host-editor", |col| {
            spawn_config_editor(col, host_view, ui, ctx, fonts);
        });
    });
}

fn spawn_mode_toggle(parent: &mut ChildSpawnerCommands, mode: HostMode, fonts: &UiFonts) {
    spawn_box(parent, "host-mode", |wrap| {
        spawn_box(wrap, "segmented", |seg| {
            let segments = [
                (HostMode::SelfHost, Icon::Server, "SELF-HOST", can_host()),
                (HostMode::Online, Icon::Globe, "ONLINE HOST", true),
            ];
            for (target, icon, label, available) in segments {
                let class = if mode == target {
                    "segment active"
                } else {
                    "segment"
                };
                // Why is written under the toggle.
                let state = if available {
                    ControlState::Ready
                } else {
                    ControlState::Disabled(None)
                };
                seg.spawn((
                    UiButton,
                    Node::default(),
                    ClassList::new(class),
                    MenuButtonAction(UiAction::SetHostMode(target)),
                    state,
                ))
                .with_children(|b| {
                    spawn_icon(b, icon, "icon-sm", fonts);
                    b.spawn(Text::new(label));
                });
            }
        });
        if !can_host() {
            wrap.spawn((
                Text::new("SELF-HOST is desktop only: download the app to run a server."),
                ClassList::new("muted hint"),
            ));
        }
    });
}

fn spawn_self_host(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    host_view: &HostView,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let panel = host_view.panel();
    spawn_box(parent, "card card-live-top", |card| {
        let badge = match host_view {
            HostView::Running { port } => format!("LIVE :{port}"),
            HostView::Starting => "STARTING".into(),
            HostView::Stopping => "STOPPING".into(),
            HostView::Failed(_) => "FAILED".into(),
            HostView::Stopped => "STOPPED".into(),
        };
        spawn_card_header(card, Icon::Terminal, "SELF-HOST", &badge, fonts);
        card.spawn((
            Text::new(format!(
                "Runs a server in this app with the room config on the right ({}), saved or not.",
                ctx.host_store.active_label()
            )),
            ClassList::new("muted"),
        ));
        if let Some(line) = &panel.line {
            let cls = if matches!(host_view, HostView::Failed(_)) {
                "banner-error"
            } else {
                "banner-info"
            };
            card.spawn((Text::new(line.clone()), ClassList::new(cls)));
        }
        spawn_box(card, "btn-row", |actions| {
            let (icon, label, cls, act, state) = match panel.action {
                Some(HostAction::Start) => (
                    Icon::Play,
                    "START SERVER",
                    "btn btn-primary",
                    UiAction::HostStart,
                    ControlState::Ready,
                ),
                Some(HostAction::Stop) => (
                    Icon::Square,
                    "STOP SERVER",
                    "btn btn-danger",
                    UiAction::AskHostStop,
                    ControlState::Ready,
                ),
                None => (
                    Icon::RefreshCw,
                    panel.caption,
                    "btn",
                    UiAction::None,
                    ControlState::Busy(panel.caption.to_owned()),
                ),
            };
            action_btn(actions, icon, label, cls, act, state, fonts);
            if let Some(port) = panel.join_port {
                action_btn(
                    actions,
                    Icon::Zap,
                    "JOIN MY SERVER",
                    "btn btn-primary",
                    UiAction::JoinMine(port),
                    ControlState::ready_if(
                        activity.idle(),
                        "Not available while in a match or queue.",
                    ),
                    fonts,
                );
            }
        });
    });
}

fn spawn_online_host(
    parent: &mut ChildSpawnerCommands,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let state = (&*ctx.name, &*ctx.host_store, ui);
    spawn_box(parent, "card card-accent-top", |card| {
        spawn_box(card, "card-header", |hdr| {
            spawn_box(hdr, "card-title", |t| {
                spawn_icon(t, Icon::Globe, "icon-sm text-accent", fonts);
                t.spawn(Text::new("ONLINE HOST"));
            });
            hdr.spawn((Text::new("COMING SOON"), ClassList::new("badge-soon")));
        });
        card.spawn((
            Text::new(
                "Publish a room on the lobby's servers so anyone can join, \
                 with the room config on the right.",
            ),
            ClassList::new("muted"),
        ));

        card.spawn((Text::new("ROOM NAME"), ClassList::new("field-label")));
        spawn_text_field(
            card,
            TextField::RoomName,
            "text-input",
            false,
            state,
            &ctx.theme,
        );

        spawn_toggle_row(
            card,
            "PRIVATE (PASSWORD)",
            if ui.online.private { "ON" } else { "OFF" },
            MenuButtonAction(UiAction::ToggleOnlinePrivate),
        );
        if ui.online.private {
            card.spawn((Text::new("PASSWORD"), ClassList::new("field-label")));
            spawn_box(card, "field-row", |row| {
                spawn_text_field(
                    row,
                    TextField::RoomPassword,
                    "text-input grow",
                    false,
                    state,
                    &ctx.theme,
                );
                let (icon, cls) = if ui.online.show_password {
                    (Icon::EyeOff, "icon-btn active")
                } else {
                    (Icon::Eye, "icon-btn")
                };
                spawn_icon_button(
                    row,
                    icon,
                    "icon-sm",
                    cls,
                    if ui.online.show_password {
                        "Hide password"
                    } else {
                        "Show password"
                    },
                    MenuButtonAction(UiAction::ToggleShowPassword),
                    fonts,
                );
            });
        }

        action_btn(
            card,
            Icon::Globe,
            "CREATE ONLINE ROOM",
            "btn",
            UiAction::None,
            // Why is written under it.
            ControlState::Disabled(None),
            fonts,
        );
        card.spawn((
            Text::new("Online hosting through the server manager is coming soon."),
            ClassList::new("muted hint"),
        ));
    });
}

fn spawn_config_editor(
    parent: &mut ChildSpawnerCommands,
    host_view: &HostView,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let store = &*ctx.host_store;
    let running = matches!(host_view, HostView::Running { .. } | HostView::Starting);
    let state = (&*ctx.name, store, ui);
    spawn_box(parent, "card card-live-top host-editor", |card| {
        spawn_card_header(
            card,
            Icon::FileCode,
            "ROOM CONFIG",
            &store.active_label(),
            fonts,
        );

        // Toolbar: [ name | * | ▾ ] [ Load ] [ Save ]
        spawn_box(card, "config-toolbar", |bar| {
            spawn_box(bar, "combo", |combo| {
                spawn_text_field(
                    combo,
                    TextField::HostFileName,
                    "combo-input",
                    false,
                    state,
                    &ctx.theme,
                );
                combo.spawn((
                    Text::new("*"),
                    ClassList::new("dirty-mark"),
                    HostDirtyMark,
                    visible(store.is_dirty()),
                ));
                combo.spawn((Text::new(".toml"), ClassList::new("muted")));
                spawn_icon_button(
                    combo,
                    Icon::ChevronDown,
                    "icon-sm",
                    if ui.host_dropdown {
                        "combo-btn active"
                    } else {
                        "combo-btn"
                    },
                    "Choose a config",
                    MenuButtonAction(UiAction::ToggleHostDropdown),
                    fonts,
                );
                if ui.host_dropdown {
                    let offset = ui.scroll[Scroll::HostList as usize];
                    spawn_config_list(combo, store, offset, fonts);
                }
            });
            let load = if ui.picking_file {
                ControlState::Busy("CHOOSING FILE...".into())
            } else {
                ControlState::Ready
            };
            action_btn(
                bar,
                Icon::FolderOpen,
                "LOAD",
                "btn",
                UiAction::LoadHostFile,
                load,
                fonts,
            );
            bar.spawn((
                UiButton,
                Node::default(),
                ClassList::new("btn"),
                MenuButtonAction(UiAction::SaveHostCopy),
                save_state(store),
                HostSaveButton,
            ))
            .with_children(|b| {
                spawn_icon(b, Icon::Save, "icon-sm", fonts);
                b.spawn(Text::new("SAVE"));
            });
        });
        if !can_host() {
            card.spawn((
                Text::new("Saving configs is desktop only: Load still opens a file."),
                ClassList::new("muted hint"),
            ));
        }

        spawn_text_field(
            card,
            TextField::HostToml,
            if running {
                "toml-editor read-only"
            } else {
                "toml-editor"
            },
            running,
            state,
            &ctx.theme,
        );
        if running {
            card.spawn((
                Text::new("Read-only while your server runs: stop it to edit."),
                ClassList::new("muted hint"),
            ));
        }

        let (line, class) = banner(store);
        card.spawn((
            Text::new(line.clone().unwrap_or_default()),
            ClassList::new(class),
            HostBanner,
            visible(line.is_some()),
        ));
    });
}

/// Under the open `▾` list, over the rest of the menu: a click outside the
/// list closes it.
pub(super) fn spawn_dropdown_backdrop(parent: &mut ChildSpawnerCommands) {
    parent.spawn((
        UiButton,
        Node::default(),
        ClassList::new("dropdown-backdrop"),
        GlobalZIndex(DROPDOWN_Z - 1),
        MenuButtonAction(UiAction::CloseHostDropdown),
    ));
}

/// The `▾` list: built-in presets, then saved local configs (with delete).
/// It scrolls (mouse wheel) when there are more entries than fit.
fn spawn_config_list(
    parent: &mut ChildSpawnerCommands,
    store: &HostConfigStore,
    offset: f32,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            Node::default(),
            ClassList::new("dropdown"),
            GlobalZIndex(DROPDOWN_Z),
            Scroll::HostList,
            ScrollPosition(Vec2::new(0.0, offset)),
        ))
        .with_children(|list| {
            list.spawn((
                Text::new("BUILT-IN PRESETS"),
                ClassList::new("dropdown-head"),
            ));
            let builtins = std::iter::once((HostSelection::Default, "Default (local rules)"))
                .chain(
                    MODES
                        .iter()
                        .enumerate()
                        .skip(1)
                        .map(|(idx, p)| (HostSelection::Preset(idx), p.label)),
                );
            for (sel, label) in builtins {
                spawn_list_row(list, label, store.selected == sel, sel, None, fonts);
            }

            list.spawn((
                Text::new("SAVED LOCAL CONFIGS"),
                ClassList::new("dropdown-head"),
            ));
            if store.saved.is_empty() {
                list.spawn((
                    Text::new(if can_host() {
                        "None yet: edit a config and Save."
                    } else {
                        "Desktop only."
                    }),
                    ClassList::new("muted dropdown-note"),
                ));
            }
            for saved in &store.saved {
                let sel = HostSelection::Saved(saved.slug.clone());
                spawn_list_row(
                    list,
                    &format!("{}.toml", saved.slug),
                    store.selected == sel,
                    sel,
                    Some(saved.slug.clone()),
                    fonts,
                );
            }
        });
}

fn spawn_list_row(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    selected: bool,
    sel: HostSelection,
    delete: Option<String>,
    fonts: &UiFonts,
) {
    let cls = if selected {
        "row-item dropdown-row selected"
    } else {
        "row-item dropdown-row"
    };
    parent
        .spawn((Node::default(), Hovered::default(), ClassList::new(cls)))
        .with_children(|r| {
            r.spawn((
                UiButton,
                Node::default(),
                ClassList::new("dropdown-pick"),
                MenuButtonAction(UiAction::SelectHostEntry(sel)),
            ))
            .with_children(|b| {
                b.spawn(Text::new(label));
                if selected {
                    spawn_icon(b, Icon::Check, "icon-sm text-accent", fonts);
                }
            });
            if let Some(slug) = delete {
                spawn_icon_button(
                    r,
                    Icon::Trash,
                    "icon-sm",
                    "icon-btn danger",
                    "Delete config",
                    MenuButtonAction(UiAction::DeleteHostSaved(slug)),
                    fonts,
                );
            }
        });
}
