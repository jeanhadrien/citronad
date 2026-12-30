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
mod file_picker;
mod host;
pub mod host_configs;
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
use bevy::ui_widgets::popover::PopoverPlugin;
use bevy::ui_widgets::{ScrollbarPlugin, TextInputPlugin};
use bevy_flair::prelude::ClassList;
use client_core::play::{HostCommand, LookPreviewViewport};
pub use client_core::play::{MenuScreen, MenuState, UiSound, add_menu_follow, begin_input_frame};
use client_core::settings::RebindState;
use client_lobby::browser;

use crate::icons::Icon;
use crate::notice::AlertResolved;
use crate::shell::{MenuLayer, UiFonts};
use crate::widgets::{ControlState, spawn_box, spawn_button, spawn_icon_button};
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
    if !app.is_plugin_added::<PopoverPlugin>() {
        app.add_plugins(PopoverPlugin);
    }
    if !app.is_plugin_added::<ScrollbarPlugin>() {
        app.add_plugins(ScrollbarPlugin);
    }
    app.add_message::<UiSound>();
    app.add_message::<HostCommand>();
    app.add_message::<AlertResolved>();
    app.init_resource::<MenuUiState>();
    app.init_resource::<input::PendingMenuClicks>();
    app.init_resource::<HostConfigStore>();
    app.init_resource::<HostRoomsDir>();
    app.init_resource::<file_picker::FilePicker>();
    app.add_observer(input::on_menu_button_press);
    app.add_observer(fields::on_field_escape);
    add_menu_follow(app);
    app.add_systems(First, begin_input_frame);
    app.add_systems(Startup, host::load_saved_host_configs);
    add_menu_systems(app);
}

/// The menu's per-frame systems. While the menu is closed none of them runs:
/// only Escape ([`menu_controls`]) and the run conditions below look at it.
fn add_menu_systems(app: &mut App) {
    app.add_systems(
        Update,
        (
            (
                input::reset_editing_on_transitions,
                input::blur_fields_under_alert,
                // Before the keys and clicks: while a capture waits for a
                // mouse button, the press that answers it drags nothing.
                input::drag_sliders,
                input::menu_keyboard_and_clicks,
                file_picker::poll.run_if(|picker: Res<file_picker::FilePicker>| picker.busy()),
                input::scroll_menu,
                fields::push_fields,
                rebuild_menu_ui,
                replays::reveal_selected,
                settings::jump_controls_section,
                input::sync_scrollbars,
                settings::sync_controls_nav_highlight,
                crate::tooltip::show_tooltips,
            )
                .chain()
                .run_if(menu_open),
            close_menu.run_if(menu_left_open),
        )
            .chain(),
    );
    // An alert outlives the menu (a game can close it under one): its answer
    // is taken whenever it comes.
    app.add_systems(
        Update,
        (
            host::resolve_host_discard,
            host::resolve_host_stop,
            replays::resolve_delete,
            settings::resolve_reset,
        )
            .after(input::menu_keyboard_and_clicks)
            .before(rebuild_menu_ui)
            .run_if(on_message::<AlertResolved>),
    );
    app.add_systems(
        Update,
        file_picker::open
            .after(input::menu_keyboard_and_clicks)
            .run_if(menu_open)
            .run_if(|picker: Res<file_picker::FilePicker>| picker.busy()),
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
            .before(client_core::ui::LookPreviewSet)
            .run_if(menu_open),
    );
}

fn menu_open(menu: Res<MenuState>) -> bool {
    menu.open
}

/// The menu closed and something of it is still there.
fn menu_left_open(menu: Res<MenuState>, ui: Res<MenuUiState>) -> bool {
    !menu.open && (ui.last_hash.is_some() || ui.seen.is_some_and(|(open, ..)| open))
}

/// Leave nothing behind: no UI, no preview viewport, no edit, capture, open
/// list or drag in progress, no click waiting.
fn close_menu(
    mut commands: Commands,
    mut ui: ResMut<MenuUiState>,
    mut clicks: ResMut<input::PendingMenuClicks>,
    mut rebind: ResMut<RebindState>,
    mut fields: FieldFocus,
    mut viewport: ResMut<LookPreviewViewport>,
    layers: Query<Entity, With<MenuLayer>>,
) {
    for layer in &layers {
        commands.entity(layer).despawn_children();
    }
    viewport.0 = None;
    fields.blur();
    input::end_capture(&mut rebind);
    rebind.text_field = false;
    *clicks = default();
    ui.host_dropdown = false;
    ui.active_slider = None;
    ui.controls_jump = None;
    ui.replay_reveal = false;
    ui.last_hash = None;
    ui.dirty = false;
    // Keys and wheel notches of the game are still queued when it reopens.
    ui.reopened = true;
    if let Some(seen) = &mut ui.seen {
        seen.0 = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_menu_ui(
    mut commands: Commands,
    menu: Res<MenuState>,
    mut ui: ResMut<MenuUiState>,
    mut ctx: Ctx,
    fields: FieldFocus,
    picker: Res<file_picker::FilePicker>,
    fonts: Option<Res<UiFonts>>,
    layers: Query<Entity, With<MenuLayer>>,
) {
    ui.reopened = false;
    let Ok(layer) = layers.single() else {
        return;
    };
    let Some(fonts) = fonts else {
        return;
    };

    // Only merge room rows while the Servers tab is actually active.
    let rooms = if menu.screen == MenuScreen::Rooms {
        browser::merge_rows(browser::local_rows(&ctx.local_servers), &ctx.browser.rows)
    } else {
        Vec::new()
    };
    if menu.screen == MenuScreen::Rooms {
        rooms::drop_lost_selection(&mut ui.selected_room, &rooms);
    }
    if ctx.replay_downloads.take_list_refresh() && menu.screen == MenuScreen::History {
        replays::refresh(&mut ui, ctx.replays.as_deref());
    }
    ui.picking_file = picker.busy();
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

            let stage_class = if matches!(menu.screen, MenuScreen::Settings | MenuScreen::Audio) {
                "menu-stage stage-fixed"
            } else {
                "menu-stage"
            };
            scrim
                .spawn((
                    Node::default(),
                    ClassList::new(stage_class),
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
                    spawn_button(tabs, icon, label, cls, MenuButtonAction(action), fonts);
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
                "Settings",
                MenuButtonAction(UiAction::SwitchScreen(MenuScreen::Settings)),
                fonts,
            );

            if can_quit() {
                spawn_icon_button(
                    right,
                    Icon::Power,
                    "icon",
                    "icon-btn danger",
                    "Quit",
                    MenuButtonAction(UiAction::Quit),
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
    state: ControlState,
    fonts: &UiFonts,
) {
    let label = state.label(label).to_owned();
    spawn_button(
        parent,
        icon,
        &label,
        class,
        (MenuButtonAction(action), state),
        fonts,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_menu_leaves_no_ui_and_runs_nothing() {
        let mut app = App::new();
        app.insert_resource(MenuState {
            open: false,
            ..default()
        })
        .insert_resource(MenuUiState {
            // As the frame it closes leaves it: a tree built while open.
            last_hash: Some(1),
            seen: Some((true, MenuScreen::Main, true)),
            ..default()
        })
        .init_resource::<input::PendingMenuClicks>()
        .init_resource::<file_picker::FilePicker>()
        .init_resource::<RebindState>()
        .init_resource::<bevy::input_focus::InputFocus>()
        .insert_resource(LookPreviewViewport(Some((UVec2::ZERO, UVec2::ONE))));
        app.add_message::<AlertResolved>();
        add_menu_systems(&mut app);
        let layer = app
            .world_mut()
            .spawn((MenuLayer, children![Node::default()]))
            .id();

        app.update();
        assert!(app.world().get::<Children>(layer).is_none());
        assert_eq!(app.world().resource::<LookPreviewViewport>().0, None);

        // None of the gated systems has what it needs here: one that ran would
        // panic, and the viewport sync would clear the rect set below.
        let rect = Some((UVec2::ZERO, UVec2::ONE));
        app.world_mut().resource_mut::<LookPreviewViewport>().0 = rect;
        app.update();
        assert_eq!(app.world().resource::<LookPreviewViewport>().0, rect);
    }

    #[test]
    fn the_server_stops_only_once_confirmed_even_with_the_menu_closed() {
        let mut app = App::new();
        app.insert_resource(MenuState {
            open: false,
            ..default()
        })
        .init_resource::<MenuUiState>()
        .init_resource::<file_picker::FilePicker>()
        .init_resource::<HostConfigStore>()
        .add_message::<AlertResolved>()
        .add_message::<HostCommand>();
        add_menu_systems(&mut app);
        let mut stops = |choice: Option<usize>| {
            app.world_mut().write_message(AlertResolved {
                tag: Some(actions::STOP_ALERT),
                choice,
            });
            app.update();
            app.world_mut()
                .resource_mut::<Messages<HostCommand>>()
                .drain()
                .count()
        };
        // Cancel is the button that is not the stop one, `None` is Escape.
        assert_eq!(stops(None), 0);
        assert_eq!(stops(Some(actions::STOP_CHOICE + 1)), 0);
        assert_eq!(stops(Some(actions::STOP_CHOICE)), 1);
    }
}
