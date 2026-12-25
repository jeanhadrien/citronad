//! Arena Command main menu on `bevy_ui` + `bevy_flair`.
//! Spec: `docs/specs/menu.md`.
//!
//! Persistent top navigation bar (`PLAY`, `SERVERS`, `HOST`, `BOARD`,
//! `HISTORY`, the player's name, plus `Settings` and `Quit`) over the live 3D
//! arena. When opened
//! over a live game, collapses to a slim top bar + upper pause dock with no
//! Resume button (`OPEN-9`: Escape is the only way back to the game).
//!
//! Rebuilds the menu subtree only when the visible state snapshot changes;
//! text fields edit in place (`fields`).

mod actions;
mod board;
mod fields;
mod host;
pub mod host_configs;
mod host_import;
mod input;
mod play;
mod player;
mod replays;
mod rooms;
mod settings;
mod state;

use bevy::input_focus::pointer_focus::PointerFocusPlugin;
use bevy::input_focus::{InputDispatchPlugin, InputFocusPlugin};
use bevy::prelude::*;
use bevy::text::EditableTextSystems;
use bevy::ui::UiSystems;
use bevy::ui_widgets::TextInputPlugin;
use bevy_flair::prelude::ClassList;
use client_core::play::HostCommand;
pub use client_core::play::{MenuScreen, MenuState, UiSound, add_menu_follow, begin_input_frame};
use client_lobby::browser;

use crate::icons::Icon;
use crate::notice::AlertResolved;
use crate::shell::{MenuLayer, UiFonts};
use crate::widgets::{spawn_box, spawn_button, spawn_icon_button};
pub use fields::FieldFocus;
use host_configs::{HostConfigStore, HostRoomsDir};
pub use input::menu_controls;
pub(crate) use replays::clock;
pub use state::MenuUiState;
use state::{Ctx, MenuButtonAction, Scroll, UiAction, can_quit, state_hash, top_tabs};

/// Register the Arena Command menu resources, messages, and systems.
pub fn add_menu(app: &mut App) {
    // Text fields: focus, keys to the focused field, click to focus, editing.
    // `DefaultPlugins` brings them when Bevy's `bevy_ui_widgets` is on.
    if !app.is_plugin_added::<InputFocusPlugin>() {
        app.add_plugins(InputFocusPlugin);
    }
    if !app.is_plugin_added::<InputDispatchPlugin>() {
        app.add_plugins(InputDispatchPlugin);
    }
    if !app.is_plugin_added::<PointerFocusPlugin>() {
        app.add_plugins(PointerFocusPlugin);
    }
    if !app.is_plugin_added::<TextInputPlugin>() {
        app.add_plugins(TextInputPlugin);
    }
    app.add_message::<UiSound>();
    app.add_message::<HostCommand>();
    app.add_message::<AlertResolved>();
    app.init_resource::<MenuUiState>();
    app.init_resource::<input::PendingMenuClicks>();
    app.init_resource::<HostConfigStore>();
    app.init_resource::<HostRoomsDir>();
    app.init_resource::<host_import::HostImport>();
    app.add_observer(input::on_menu_button_press);
    app.add_observer(fields::on_field_escape);
    add_menu_follow(app);
    app.add_systems(First, begin_input_frame);
    app.add_systems(Startup, host::load_saved_host_configs);
    app.add_systems(
        Update,
        (
            input::reset_editing_on_transitions,
            input::blur_fields_under_alert,
            input::menu_keyboard_and_clicks,
            (host::resolve_host_discard, host_import::poll_import_dialog).run_if(menu_open),
            replays::resolve_delete.run_if(menu_open),
            input::drag_sliders,
            input::scroll_menu,
            fields::push_fields.run_if(menu_open),
            rebuild_menu_ui,
            replays::reveal_selected.run_if(menu_open),
        )
            .chain(),
    );
    app.add_systems(
        Update,
        host_import::open_import_dialog
            .after(input::menu_keyboard_and_clicks)
            .run_if(|import: Res<host_import::HostImport>| import.busy()),
    );
    // Right after Bevy applies the fields' edits, before they are laid out.
    app.add_systems(
        PostUpdate,
        (
            fields::pull_fields,
            host::update_host_indicators,
            player::update_tab_label,
        )
            .chain()
            .after(EditableTextSystems)
            .before(UiSystems::PostLayout)
            .run_if(menu_open),
    );
    // After layout, so the slot's rect is this frame's (no stale viewport for
    // a frame when the screen changes), before the preview camera reads it.
    app.add_systems(
        PostUpdate,
        input::sync_look_preview_viewport
            .after(bevy::ui::UiSystems::Layout)
            .before(client_core::ui::LookPreviewSet),
    );
}

fn menu_open(menu: Res<MenuState>) -> bool {
    menu.open
}

fn rebuild_menu_ui(
    mut commands: Commands,
    menu: Res<MenuState>,
    mut ui: ResMut<MenuUiState>,
    mut ctx: Ctx,
    fields: FieldFocus,
    fonts: Option<Res<UiFonts>>,
    layers: Query<Entity, With<MenuLayer>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let Some(fonts) = fonts else {
        return;
    };

    if !menu.open {
        if ui.last_hash.take().is_some() || ui.dirty {
            commands.entity(layer).despawn_children();
            ui.dirty = false;
        }
        return;
    }

    // Only merge room rows while the Servers tab is actually active.
    let rooms = if menu.screen == MenuScreen::Rooms {
        browser::merge_rows(browser::local_rows(&ctx.local_servers), &ctx.browser.rows)
    } else {
        Vec::new()
    };
    if ctx.replay_downloads.take_list_refresh() && menu.screen == MenuScreen::History {
        replays::refresh(&mut ui, ctx.replays.as_deref());
    }
    let hash = state_hash(&menu, &ui, &ctx, &rooms);
    if !ui.dirty && ui.last_hash == Some(hash) {
        return;
    }
    ui.last_hash = Some(hash);
    ui.dirty = false;
    // A rebuild the player did not ask for (a status changed) keeps the
    // field being edited focused; the caret goes to its end.
    ui.restore_focus = fields.focused();

    commands.entity(layer).despawn_children();

    let activity = ctx.activity();
    let in_game = activity.game();

    commands.entity(layer).with_children(|root| {
        spawn_box(root, "menu-scrim", |scrim| {
            spawn_top_bar(scrim, &menu, &ctx, &fonts);

            scrim
                .spawn((
                    Node::default(),
                    ClassList::new("menu-stage"),
                    Scroll::Stage,
                    ScrollPosition(Vec2::new(0.0, ui.scroll[Scroll::Stage as usize])),
                ))
                .with_children(|stage| {
                    if in_game && menu.screen == MenuScreen::Main {
                        // Live-game overlay: compact pause dock, NO Resume
                        // button (`OPEN-9`: Escape returns to game).
                        play::spawn_live_pause_dock(stage, activity, &ctx, &fonts);
                    } else {
                        match menu.screen {
                            MenuScreen::Main => {
                                play::spawn_play_tab(stage, activity, &ui, &ctx, &fonts);
                            }
                            MenuScreen::Rooms => {
                                rooms::spawn_rooms_tab(stage, activity, &ui, &ctx, &rooms, &fonts);
                            }
                            MenuScreen::Host => {
                                let host_view = ctx.host_view();
                                host::spawn_host_tab(
                                    stage, activity, &host_view, &ui, &ctx, &fonts,
                                );
                            }
                            MenuScreen::Leaderboard => {
                                board::spawn_board_tab(stage, &ctx, &fonts);
                            }
                            MenuScreen::Player => {
                                player::spawn_player_tab(stage, activity, &mut ui, &ctx, &fonts);
                            }
                            MenuScreen::History => {
                                replays::spawn_replays_screen(
                                    stage,
                                    activity,
                                    &ui,
                                    &ctx.replay_downloads,
                                    &fonts,
                                );
                            }
                            MenuScreen::Settings | MenuScreen::Audio => {
                                settings::spawn_settings_tab(stage, &ui, &ctx, &fonts);
                            }
                        }
                    }
                });

            if ui.host_dropdown && menu.screen == MenuScreen::Host {
                host::spawn_dropdown_backdrop(scrim);
            }

            spawn_box(scrim, "footer-hints", |foot| {
                let hint = if activity.replay {
                    "[Esc] Return to Replay   [Q/E] Switch Tab"
                } else if in_game {
                    "[Esc] Return to Game   [Q/E] Switch Tab"
                } else {
                    "[Q/E] Switch Tab   [Esc] Back"
                };
                foot.spawn(Text::new(hint));
            });
        });
    });
}

fn spawn_top_bar(parent: &mut ChildSpawnerCommands, menu: &MenuState, ctx: &Ctx, fonts: &UiFonts) {
    spawn_box(parent, "top-bar", |bar| {
        // Left: Brand + Tabs
        spawn_box(bar, "brand-group", |left| {
            left.spawn((Text::new("CITRONAD"), ClassList::new("brand-title")));
            spawn_box(left, "nav-tabs", |tabs| {
                for screen in top_tabs(ctx.replays.is_some()) {
                    let cls = if menu.screen == screen {
                        "nav-tab active"
                    } else {
                        "nav-tab"
                    };
                    let action = UiAction::SwitchScreen(screen);
                    let (icon, label) = match screen {
                        MenuScreen::Rooms => (Icon::Globe, "SERVERS"),
                        MenuScreen::Host => (Icon::Server, "HOST"),
                        MenuScreen::Leaderboard => (Icon::Trophy, "BOARD"),
                        MenuScreen::History => (Icon::RotateCcw, "HISTORY"),
                        MenuScreen::Player => {
                            player::spawn_tab(tabs, cls, action, &ctx.name, fonts);
                            continue;
                        }
                        _ => (Icon::Play, "PLAY"),
                    };
                    spawn_button(
                        tabs,
                        icon,
                        label,
                        cls,
                        MenuButtonAction::enabled(action),
                        fonts,
                    );
                }
            });
        });

        // Right: Settings + Quit
        spawn_box(bar, "top-bar-right", |right| {
            let settings_active = matches!(menu.screen, MenuScreen::Settings | MenuScreen::Audio);
            spawn_icon_button(
                right,
                Icon::Settings,
                "icon",
                if settings_active {
                    "icon-btn active"
                } else {
                    "icon-btn"
                },
                MenuButtonAction::enabled(UiAction::SwitchScreen(MenuScreen::Settings)),
                fonts,
            );

            if can_quit() {
                spawn_icon_button(
                    right,
                    Icon::Power,
                    "icon",
                    "icon-btn danger",
                    MenuButtonAction::enabled(UiAction::Quit),
                    fonts,
                );
            }
        });
    });
}

/// Convenience wrapper for a menu action button with leading icon.
fn action_btn(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    label: &str,
    class: &str,
    action: UiAction,
    enabled: bool,
    fonts: &UiFonts,
) {
    spawn_button(
        parent,
        icon,
        label,
        class,
        MenuButtonAction::new(action, enabled),
        fonts,
    );
}
