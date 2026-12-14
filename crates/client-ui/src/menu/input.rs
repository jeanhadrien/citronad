//! Menu input and pointer systems: Escape handling, keyboard/text editing,
//! button clicks, slider drags, mouse-wheel scrolling, and 3D preview viewport
//! syncing.

use bevy::ecs::message::MessageReader;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use client_core::look::Look;
use client_core::play::{ChatState, GameView, LookPreviewViewport, MenuState, UiSound};
use client_core::settings::{AudioSettings, RebindState};
use client_session::connection::AutoConnect;
use client_session::input::PendingInput;
use shared::protocol::MAX_NAME_CHARS;

use super::actions::apply_action;
use super::host_configs::HostConfigStore;
use super::rider::{pack_hsv, sync_hsv};
use super::state::{
    Ctx, LookPreviewSlot, MenuButtonAction, MenuSlider, MenuUiState, Scroll, SliderTarget,
    UiAction, top_tabs,
};
use crate::notice::Notices;

/// Pixels scrolled per mouse-wheel line.
const SCROLL_LINE_PX: f32 = 40.0;
/// Maximum character length of a saved host config name.
const MAX_SAVE_NAME_CHARS: usize = 32;

/// Escape handling in `PreUpdate` (runs before rider input).
pub fn menu_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut menu: ResMut<MenuState>,
    view: GameView,
    mut rebind: ResMut<RebindState>,
    mut pending: ResMut<PendingInput>,
    chat: Res<ChatState>,
    mut ui_state: ResMut<MenuUiState>,
    mut host_store: ResMut<HostConfigStore>,
    mut sounds: MessageWriter<UiSound>,
) {
    if !menu.block_this_frame && keys.just_pressed(KeyCode::Escape) && !chat.typing {
        if rebind.capturing.is_some() {
            rebind.capturing = None;
            rebind.error = None;
            ui_state.dirty = true;
        } else if ui_state.any_text_editing(&host_store) {
            ui_state.stop_all_editing(&mut host_store);
            ui_state.dirty = true;
        } else {
            let screen = menu.screen;
            menu.back(view.live());
            if menu.open && menu.screen != screen {
                sounds.write(UiSound::Back);
            }
            ui_state.dirty = true;
        }
        menu.block_this_frame = true;
    }
    if menu.captures_input() {
        pending.0.clear();
    }
}

/// End text edits and key captures when the menu closes, changes screen or a
/// game comes on screen or leaves: an edit never carries over to another view.
pub(super) fn reset_editing_on_transitions(
    menu: Res<MenuState>,
    view: GameView,
    mut ui: ResMut<MenuUiState>,
    mut host: ResMut<HostConfigStore>,
    mut rebind: ResMut<RebindState>,
) {
    let now = (menu.open, menu.screen, view.live());
    if ui.seen == Some(now) {
        return;
    }
    if ui.seen.is_some() {
        ui.stop_all_editing(&mut host);
        ui.active_slider = None;
        if rebind.capturing.is_some() {
            rebind.capturing = None;
            rebind.error = None;
        }
        if ui.seen.is_some_and(|(_, screen, _)| screen != now.1) {
            ui.scroll = [0.0; Scroll::COUNT];
        }
        ui.dirty = true;
    }
    ui.seen = Some(now);
}

/// Button actions queued by [`on_menu_button_press`] and drained in
/// [`menu_keyboard_and_clicks`].
#[derive(Resource, Default)]
pub(super) struct PendingMenuClicks(Vec<UiAction>);

/// Queue primary-button presses on menu buttons so `menu_keyboard_and_clicks`
/// applies them with the usual open-menu / modal / egui guards.
pub(super) fn on_menu_button_press(
    mut ev: On<PointerPress>,
    buttons: Query<&MenuButtonAction>,
    mut pending: ResMut<PendingMenuClicks>,
) {
    if ev.button != PointerButton::Primary {
        return;
    }
    if let Ok(btn) = buttons.get(ev.entity) {
        if btn.enabled {
            pending.0.push(btn.action.clone());
        }
        ev.propagate(false);
    }
}

/// Handle keyboard shortcuts, text/TOML editing, key-rebind capture, and
/// button clicks queued by [`on_menu_button_press`].
pub(super) fn menu_keyboard_and_clicks(
    mut commands: Commands,
    mut menu: ResMut<MenuState>,
    mut ui: ResMut<MenuUiState>,
    mut ctx: Ctx,
    mut key_events: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    mut pending_clicks: ResMut<PendingMenuClicks>,
    egui: Option<Res<EguiWantsInput>>,
    notices: Option<Res<Notices>>,
    mut auto: Option<ResMut<AutoConnect>>,
    mut sounds: MessageWriter<UiSound>,
    time: Res<Time>,
) {
    // Taken every frame, so a press ignored below (closed menu, alert, rebind
    // capture, egui) never fires on a later frame.
    let click = pending_clicks.0.drain(..).next();
    if !menu.open || notices.as_deref().is_some_and(Notices::has_alert) {
        key_events.clear();
        return;
    }

    let now = time.elapsed_secs_f64();
    let egui_keys = egui.as_deref().is_some_and(|e| e.wants_keyboard_input());
    let egui_ptr = egui.as_deref().is_some_and(|e| e.wants_pointer_input());

    // 1. Key-rebind capture takes priority over all other keys.
    if let Some((side, idx)) = ctx.rebind.capturing {
        if !egui_keys {
            for ev in key_events.read() {
                if !ev.state.is_pressed() || ev.repeat || ev.key_code == KeyCode::Escape {
                    continue;
                }
                match ctx
                    .bindings
                    .apply_capture(side, idx, ev.key_code, &ev.logical_key)
                {
                    Ok(()) => {
                        ctx.rebind.capturing = None;
                        ctx.rebind.error = None;
                        sounds.write(UiSound::Confirm);
                    }
                    Err(err) => ctx.rebind.error = Some(err.to_owned()),
                }
                ui.dirty = true;
                break;
            }
        }
        return;
    }

    // 2. Active text input (Player Name, Host Save Name, or Multiline TOML).
    if ui.any_text_editing(&ctx.host_store) {
        if !egui_keys {
            for ev in key_events.read() {
                if !ev.state.is_pressed() {
                    continue;
                }
                if ui.editing_name {
                    edit_single_line(&mut ctx.name.0, &mut ui.editing_name, ev, MAX_NAME_CHARS);
                } else if ctx.host_store.editing_save_name {
                    let host = &mut *ctx.host_store;
                    edit_single_line(
                        &mut host.save_name,
                        &mut host.editing_save_name,
                        ev,
                        MAX_SAVE_NAME_CHARS,
                    );
                } else if ctx.host_store.editing_toml {
                    edit_multiline(&mut ctx.host_store.editor_text, ev);
                    ctx.host_store.revalidate();
                }
                ui.dirty = true;
            }
        }
    } else if !egui_keys {
        // 3. Global tab navigation (`Q` / `E`) when not editing text.
        key_events.clear();
        let tabs = top_tabs();
        if keys.just_pressed(KeyCode::KeyQ) || keys.just_pressed(KeyCode::KeyE) {
            let dir = if keys.just_pressed(KeyCode::KeyE) {
                1isize
            } else {
                -1isize
            };
            let cur = tabs.iter().position(|t| *t == menu.screen).unwrap_or(0) as isize;
            let next = tabs[(cur + dir).rem_euclid(tabs.len() as isize) as usize];
            apply_action(
                UiAction::SwitchScreen(next),
                &mut ctx,
                &mut menu,
                &mut ui,
                &mut commands,
                &mut sounds,
                auto.as_deref_mut(),
                now,
            );
        }
    }

    // 4. Button clicks from `bevy_picking`.
    if !egui_ptr && let Some(action) = click {
        apply_action(
            action,
            &mut ctx,
            &mut menu,
            &mut ui,
            &mut commands,
            &mut sounds,
            auto.as_deref_mut(),
            now,
        );
    }
}

fn edit_single_line(buf: &mut String, editing: &mut bool, ev: &KeyboardInput, max_chars: usize) {
    match &ev.logical_key {
        Key::Enter => *editing = false,
        Key::Backspace => {
            buf.pop();
        }
        _ => {
            for ch in ev.text.as_deref().unwrap_or_default().chars() {
                if !ch.is_control() && buf.chars().count() < max_chars {
                    buf.push(ch);
                }
            }
        }
    }
}

fn edit_multiline(buf: &mut String, ev: &KeyboardInput) {
    match &ev.logical_key {
        Key::Enter => buf.push('\n'),
        Key::Backspace => {
            buf.pop();
        }
        Key::Tab => buf.push_str("  "),
        _ => {
            for ch in ev.text.as_deref().unwrap_or_default().chars() {
                if !ch.is_control() {
                    buf.push(ch);
                }
            }
        }
    }
}

/// Click or drag any [`MenuSlider`] track to set its continuous value.
/// Tracking the active slider by [`SliderTarget`] in [`MenuUiState`] keeps the
/// drag uninterrupted even as the menu tree rebuilds beneath the cursor.
#[allow(clippy::too_many_arguments)]
pub(super) fn drag_sliders(
    menu: Res<MenuState>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    egui: Option<Res<EguiWantsInput>>,
    notices: Option<Res<Notices>>,
    mut ui: ResMut<MenuUiState>,
    mut look: ResMut<Look>,
    mut audio: ResMut<AudioSettings>,
    mut sounds: MessageWriter<UiSound>,
    sliders: Query<(&MenuSlider, &ComputedNode, &UiGlobalTransform)>,
) {
    if !menu.open
        || egui.is_some_and(|e| e.wants_pointer_input())
        || notices.as_deref().is_some_and(Notices::has_alert)
        || !mouse.pressed(MouseButton::Left)
    {
        if ui.active_slider.take().is_some() {
            ui.dirty = true;
        }
        return;
    }
    let Some(cursor) = windows
        .single()
        .ok()
        .and_then(|w| w.physical_cursor_position())
    else {
        return;
    };

    if mouse.just_pressed(MouseButton::Left)
        && let Some((slider, ..)) = sliders
            .iter()
            .find(|(_, node, at)| node.contains_point(**at, cursor))
    {
        ui.active_slider = Some(slider.0);
        ui.dirty = true;
        sounds.write(UiSound::Toggle);
    }

    let Some(target) = ui.active_slider else {
        return;
    };
    let Some((_, node, at)) = sliders.iter().find(|(s, ..)| s.0 == target) else {
        return;
    };
    let width = node.size().x;
    if width <= 1.0 {
        return;
    }
    let left = at.translation.x - width * 0.5;
    let frac = ((cursor.x - left) / width).clamp(0.0, 1.0);

    match target {
        SliderTarget::Hsv(channel) => {
            let mut hsv = sync_hsv(&mut ui.hsv, look.color);
            match channel {
                0 => hsv.hue = (frac * 360.0).clamp(0.0, 360.0),
                1 => hsv.saturation = frac,
                _ => hsv.value = frac,
            }
            ui.hsv = Some(hsv);
            let color = pack_hsv(hsv);
            look.set_if_neq(Look { color, ..*look });
        }
        SliderTarget::Fader(fader) => {
            if (audio.level(fader) - frac).abs() > 1e-4 {
                audio.set_level(fader, frac);
            }
        }
    }
}

/// Mouse wheel: scroll the innermost [`Scroll`] area under the cursor, within
/// its content.
pub(super) fn scroll_menu(
    menu: Res<MenuState>,
    mut wheel: MessageReader<MouseWheel>,
    windows: Query<&Window, With<PrimaryWindow>>,
    egui: Option<Res<EguiWantsInput>>,
    mut ui: ResMut<MenuUiState>,
    mut areas: Query<(
        &Scroll,
        &ComputedNode,
        &UiGlobalTransform,
        &mut ScrollPosition,
    )>,
) {
    let lines: f32 = wheel
        .read()
        .map(|ev| match ev.unit {
            MouseScrollUnit::Line => ev.y * SCROLL_LINE_PX,
            MouseScrollUnit::Pixel => ev.y,
        })
        .sum();
    if lines == 0.0 || !menu.open || egui.is_some_and(|e| e.wants_pointer_input()) {
        return;
    }
    let Some(cursor) = windows
        .single()
        .ok()
        .and_then(|w| w.physical_cursor_position())
    else {
        return;
    };
    // The innermost area is the smallest one that holds the cursor.
    let hit = areas
        .iter_mut()
        .filter(|(_, node, at, _)| node.contains_point(**at, cursor))
        .min_by(|a, b| {
            let area = |n: &ComputedNode| n.size().x * n.size().y;
            area(a.1).total_cmp(&area(b.1))
        });
    let Some((area, node, _, mut position)) = hit else {
        return;
    };
    let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
    let next = (position.y - lines).clamp(0.0, max);
    if position.y != next {
        position.y = next;
    }
    ui.scroll[*area as usize] = next;
}

/// Sync the physical pixel rect of [`LookPreviewSlot`] into
/// [`LookPreviewViewport`] so `client-render::preview` renders the 3D rider
/// cleanly inside the transparent UI slot.
pub(super) fn sync_look_preview_viewport(
    menu: Res<MenuState>,
    slots: Query<(&ComputedNode, &UiGlobalTransform), With<LookPreviewSlot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut viewport: ResMut<LookPreviewViewport>,
) {
    let Some((computed, transform)) = menu.open.then(|| slots.iter().next()).flatten() else {
        if viewport.0.is_some() {
            viewport.0 = None;
        }
        return;
    };
    let size = computed.size();
    if size.x <= 1.0 || size.y <= 1.0 {
        return;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    let win_w = window.physical_width();
    let win_h = window.physical_height();
    let center = transform.translation;
    let min_x = (center.x - size.x * 0.5).max(0.0) as u32;
    let min_y = (center.y - size.y * 0.5).max(0.0) as u32;
    let w = (size.x as u32).min(win_w.saturating_sub(min_x));
    let h = (size.y as u32).min(win_h.saturating_sub(min_y));
    let next = (w > 0 && h > 0).then_some((UVec2::new(min_x, min_y), UVec2::new(w, h)));
    if viewport.0 != next {
        viewport.0 = next;
    }
}
