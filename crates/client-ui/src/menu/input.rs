//! Menu input and pointer systems: Escape handling, keyboard shortcuts, key
//! rebind capture, button clicks, slider drags, mouse-wheel scrolling, and 3D
//! preview viewport syncing. Text fields edit themselves (`fields`).

use bevy::ecs::message::MessageReader;
use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::text::{EditableText, TextEdit};
use bevy::ui::{InteractionDisabled, UiGlobalTransform};
use bevy::ui_widgets::Scrollbar;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use client_core::look::Look;
use client_core::play::{ChatState, GameView, LookPreviewViewport, MenuScreen, MenuState, UiSound};
use client_core::settings::{
    AimSettings, AudioSettings, Binding, KeyGroup, MAX_SENSITIVITY, MIN_SENSITIVITY, RebindState,
};
use client_session::connection::AutoConnect;
use client_session::input::PendingInput;

use super::actions::apply_action;
use super::fields::{FieldFocus, TextField};
use super::host_import::HostImport;
use super::player::{pack_hsv, sync_hsv};
use super::replays;
use super::state::{
    Ctx, LookPreviewSlot, MenuButtonAction, MenuSlider, MenuUiState, Scroll, SliderTarget,
    UiAction, top_tabs,
};
use crate::notice::Notices;
use crate::widgets::set_visible;

/// Pixels scrolled per mouse-wheel line.
const SCROLL_LINE_PX: f32 = 40.0;

/// Escape handling in `PreUpdate` (runs before rider input). Escape first
/// ends a key capture or a text edit (INPUT-11, INPUT-6), and only then goes
/// back a screen or closes the menu.
#[allow(clippy::too_many_arguments)]
pub fn menu_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut menu: ResMut<MenuState>,
    view: GameView,
    mut rebind: ResMut<RebindState>,
    mut pending: ResMut<PendingInput>,
    chat: Res<ChatState>,
    mut ui_state: ResMut<MenuUiState>,
    mut fields: FieldFocus,
    mut sounds: MessageWriter<UiSound>,
) {
    if !menu.block_this_frame && keys.just_pressed(KeyCode::Escape) && !chat.typing {
        if rebind.capturing.is_some() {
            rebind.capturing = None;
            rebind.error = None;
            ui_state.dirty = true;
        } else if fields.focused().is_some() {
            fields.blur();
        } else if ui_state.host_dropdown {
            ui_state.host_dropdown = false;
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
    mut fields: FieldFocus,
    mut rebind: ResMut<RebindState>,
) {
    let now = (menu.open, menu.screen, view.live());
    if ui.seen == Some(now) {
        return;
    }
    if ui.seen.is_some() {
        fields.blur();
        ui.host_dropdown = false;
        ui.active_slider = None;
        ui.controls_jump = None;
        end_capture(&mut rebind);
        if ui.seen.is_some_and(|(_, screen, _)| screen != now.1) {
            ui.scroll = [0.0; Scroll::COUNT];
        }
        ui.dirty = true;
    }
    ui.seen = Some(now);
}

/// Stop waiting for a key to bind, if it was.
pub(super) fn end_capture(rebind: &mut ResMut<RebindState>) {
    if rebind.capturing.is_some() {
        rebind.capturing = None;
        rebind.error = None;
    }
}

/// Button actions queued by [`on_menu_button_press`] and drained in
/// [`menu_keyboard_and_clicks`].
#[derive(Resource, Default)]
pub(super) struct PendingMenuClicks {
    actions: Vec<UiAction>,
    /// The primary button went down on anything.
    pressed: bool,
}

/// Queue primary-button presses on menu buttons so `menu_keyboard_and_clicks`
/// applies them with the usual open-menu / modal / egui guards.
pub(super) fn on_menu_button_press(
    mut ev: On<PointerPress>,
    buttons: Query<(&MenuButtonAction, Has<InteractionDisabled>)>,
    mut pending: ResMut<PendingMenuClicks>,
) {
    if ev.button != PointerButton::Primary {
        return;
    }
    pending.pressed = true;
    if let Ok((button, disabled)) = buttons.get(ev.entity) {
        if !disabled {
            pending.actions.push(button.0.clone());
        }
        ev.propagate(false);
    }
}

/// A blocking alert takes the keyboard from the text field being edited.
pub(super) fn blur_fields_under_alert(notices: Option<Res<Notices>>, mut fields: FieldFocus) {
    if notices.is_some_and(|n| n.has_alert()) {
        fields.blur();
    }
}

/// Handle keyboard shortcuts, key-rebind capture, and button clicks queued by
/// [`on_menu_button_press`].
#[allow(clippy::too_many_arguments)]
pub(super) fn menu_keyboard_and_clicks(
    mut commands: Commands,
    mut menu: ResMut<MenuState>,
    mut ui: ResMut<MenuUiState>,
    mut ctx: Ctx,
    mut import: ResMut<HostImport>,
    mut fields: FieldFocus,
    mut key_events: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut pending_clicks: ResMut<PendingMenuClicks>,
    egui: Option<Res<EguiWantsInput>>,
    mut auto: Option<ResMut<AutoConnect>>,
    mut sounds: MessageWriter<UiSound>,
    time: Res<Time>,
) {
    // Taken every frame, so a press ignored below (alert, rebind capture,
    // egui) never fires on a later frame.
    let click = pending_clicks.actions.drain(..).next();
    let pressed = std::mem::take(&mut pending_clicks.pressed);
    if ui.reopened || ctx.notices.as_deref().is_some_and(Notices::has_alert) {
        key_events.clear();
        return;
    }

    let now = time.elapsed_secs_f64();
    let egui_keys = egui.as_deref().is_some_and(|e| e.wants_keyboard_input());
    let egui_ptr = egui.as_deref().is_some_and(|e| e.wants_pointer_input());

    // Typed keys are the field's, not shortcuts.
    let typing = fields.focused().is_some();
    if ctx.rebind.text_field != typing {
        ctx.rebind.text_field = typing;
    }

    // An on-foot action binds the mouse button pressed while it waits, and
    // that press acts on nothing else. The click that started the wait is from
    // an earlier frame.
    if let Some((action, idx)) = ctx.rebind.capturing
        && action.group() == KeyGroup::OnFoot
        && !egui_ptr
        && let Some(&button) = mouse.get_just_pressed().next()
    {
        match ctx
            .bindings
            .apply_capture(action, idx, Binding::mouse(button))
        {
            Ok(()) => {
                ctx.rebind.capturing = None;
                ctx.rebind.error = None;
                sounds.write(UiSound::Confirm);
            }
            Err(err) => ctx.rebind.error = Some(err.to_owned()),
        }
        ui.dirty = true;
        key_events.clear();
        return;
    }

    // A click while a key is awaited ends the wait, then acts as usual.
    if pressed
        && !egui_ptr
        && ctx
            .rebind
            .capturing
            .is_some_and(|(action, _)| action.group() != KeyGroup::OnFoot)
    {
        end_capture(&mut ctx.rebind);
        ui.dirty = true;
    }

    // 1. Key-rebind capture takes priority over all other keys.
    if let Some((side, idx)) = ctx.rebind.capturing {
        if !egui_keys {
            for ev in key_events.read() {
                if !ev.state.is_pressed() || ev.repeat || ev.key_code == KeyCode::Escape {
                    continue;
                }
                let binding = Binding::from_capture(ev.key_code, &ev.logical_key);
                match ctx.bindings.apply_capture(side, idx, binding) {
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

    key_events.clear();
    // 2. A text field has the keys (INPUT-3, INPUT-4); Enter ends a one-line
    // edit (INPUT-6).
    if let Some(field) = fields.focused() {
        if !field.multiline() && keys.just_pressed(KeyCode::Enter) {
            fields.blur();
        }
    } else if !egui_keys {
        // The replay list's own keys (Up, Down, Enter, Delete).
        if menu.screen == MenuScreen::History
            && let Some(action) = replays::key_action(&mut ui, &keys)
        {
            apply_action(
                action,
                &mut ctx,
                &mut menu,
                &mut ui,
                &mut import,
                &mut commands,
                &mut sounds,
                auto.as_deref_mut(),
                now,
            );
        }
        // 3. Global tab navigation (`Q` / `E`) when not editing text.
        let tabs: Vec<_> = top_tabs(ctx.replays.is_some()).collect();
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
                &mut import,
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
            &mut import,
            &mut commands,
            &mut sounds,
            auto.as_deref_mut(),
            now,
        );
    }
}

/// Click or drag any [`MenuSlider`] track to set its continuous value.
/// Tracking the active slider by [`SliderTarget`] in [`MenuUiState`] keeps the
/// drag uninterrupted even as the menu tree rebuilds beneath the cursor.
#[allow(clippy::too_many_arguments)]
pub(super) fn drag_sliders(
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    egui: Option<Res<EguiWantsInput>>,
    notices: Option<Res<Notices>>,
    mut ui: ResMut<MenuUiState>,
    mut look: ResMut<Look>,
    mut audio: ResMut<AudioSettings>,
    mut aim: ResMut<AimSettings>,
    rebind: Res<RebindState>,
    mut sounds: MessageWriter<UiSound>,
    sliders: Query<(&MenuSlider, &ComputedNode, &UiGlobalTransform)>,
) {
    if egui.is_some_and(|e| e.wants_pointer_input())
        || notices.as_deref().is_some_and(Notices::has_alert)
        || rebind.capturing.is_some()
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
            look.set_if_neq(Look { color });
        }
        SliderTarget::Fader(fader) => {
            if (audio.level(fader) - frac).abs() > 1e-4 {
                audio.set_level(fader, frac);
            }
        }
        SliderTarget::Sensitivity => {
            // In hundredths, as shown.
            let value = MIN_SENSITIVITY + frac * (MAX_SENSITIVITY - MIN_SENSITIVITY);
            let value = (value * 100.0).round() / 100.0;
            if aim.sensitivity != value {
                aim.sensitivity = value;
            }
        }
    }
}

/// Mouse wheel: scroll the multi-line text field under the cursor, else the
/// innermost [`Scroll`] area under it, within its content.
#[allow(clippy::type_complexity)]
pub(super) fn scroll_menu(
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
    mut text_areas: Query<(
        &TextField,
        &mut EditableText,
        &ComputedNode,
        &UiGlobalTransform,
    )>,
) {
    let lines: f32 = wheel
        .read()
        .map(|ev| match ev.unit {
            MouseScrollUnit::Line => ev.y * SCROLL_LINE_PX,
            MouseScrollUnit::Pixel => ev.y,
        })
        .sum();
    if lines == 0.0 || ui.reopened || egui.is_some_and(|e| e.wants_pointer_input()) {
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
    // An open list floats above the fields under it.
    if !hit
        .as_ref()
        .is_some_and(|(area, ..)| **area == Scroll::HostList)
        && let Some((_, mut text, node, _)) = text_areas
            .iter_mut()
            .find(|(field, _, node, at)| field.multiline() && node.contains_point(**at, cursor))
    {
        // The field scrolls in physical pixels.
        let dy = -lines / node.inverse_scale_factor();
        text.queue_edit(TextEdit::ScrollBy(Vec2::new(0.0, dy)));
        return;
    }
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

/// Persist scroll offsets changed by `Scrollbar` drags/clicks across rebuilds,
/// and hide scrollbar tracks whose viewport does not overflow vertically.
pub(super) fn sync_scrollbars(
    mut ui: ResMut<MenuUiState>,
    scrolled: Query<(&Scroll, &ScrollPosition), Changed<ScrollPosition>>,
    targets: Query<&ComputedNode>,
    mut bars: Query<(&Scrollbar, &mut Visibility)>,
) {
    for (area, pos) in &scrolled {
        ui.scroll[*area as usize] = pos.y;
    }
    for (bar, mut vis) in &mut bars {
        let overflows = targets
            .get(bar.target)
            .is_ok_and(|node| node.size().y > 0.0 && node.content_size().y > node.size().y + 1.0);
        set_visible(&mut vis, overflows);
    }
}

/// Sync the physical pixel rect of [`LookPreviewSlot`] into
/// [`LookPreviewViewport`] so `client-render::preview` renders the 3D rider
/// cleanly inside the transparent UI slot.
pub(super) fn sync_look_preview_viewport(
    slots: Query<(&ComputedNode, &UiGlobalTransform), With<LookPreviewSlot>>,
    areas: Query<(&Scroll, &ComputedNode, &UiGlobalTransform)>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut viewport: ResMut<LookPreviewViewport>,
) {
    let Some((computed, transform)) = slots.iter().next() else {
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
    let mut seen = Rect::from_center_size(transform.translation, size);
    // The camera ignores UI clipping: keep a scrolled slot inside the stage.
    for (area, node, at) in &areas {
        if *area == Scroll::Stage {
            seen = seen.intersect(Rect::from_center_size(at.translation, node.size()));
        }
    }
    let min_x = seen.min.x.max(0.0) as u32;
    let min_y = seen.min.y.max(0.0) as u32;
    let w = (seen.width() as u32).min(win_w.saturating_sub(min_x));
    let h = (seen.height() as u32).min(win_h.saturating_sub(min_y));
    let next = (w > 0 && h > 0).then_some((UVec2::new(min_x, min_y), UVec2::new(w, h)));
    if viewport.0 != next {
        viewport.0 = next;
    }
}

#[cfg(test)]
mod tests {
    use bevy::input::ButtonState;
    use bevy::input::InputPlugin;
    use bevy::input::keyboard::Key;
    use bevy::input_focus::{
        FocusedInput, InputDispatchPlugin, InputFocus, InputFocusPlugin, InputFocusSystems,
    };
    use bevy::window::PrimaryWindow;
    use client_core::play::SessionSnapshot;

    use super::super::fields::on_field_escape;
    use super::*;

    /// What Bevy's `TextInput` does with Escape: blur, and let it bubble.
    fn text_input_escape(
        ev: On<FocusedInput<KeyboardInput>>,
        inputs: Query<(), With<TextField>>,
        mut focus: ResMut<InputFocus>,
    ) {
        if inputs.contains(ev.event_target())
            && ev.input.logical_key == Key::Escape
            && ev.input.state.is_pressed()
        {
            focus.clear();
        }
    }

    /// Escape while the player name is edited, with `menu_controls` before or
    /// after Bevy hands the key to the field.
    fn escape_on_a_field(menu_first: bool) -> (MenuState, Option<Entity>) {
        let mut app = App::new();
        app.add_plugins((InputPlugin, InputFocusPlugin, InputDispatchPlugin))
            .add_message::<UiSound>()
            .init_resource::<SessionSnapshot>()
            .init_resource::<RebindState>()
            .init_resource::<PendingInput>()
            .init_resource::<ChatState>()
            .init_resource::<MenuUiState>()
            .insert_resource(MenuState {
                screen: MenuScreen::Host,
                ..Default::default()
            })
            .add_observer(on_field_escape)
            .add_observer(text_input_escape);
        let controls = menu_controls.after(bevy::input::InputSystems);
        if menu_first {
            app.add_systems(PreUpdate, controls.before(InputFocusSystems::Dispatch));
        } else {
            app.add_systems(PreUpdate, controls.after(InputFocusSystems::Dispatch));
        }
        app.world_mut().register_component::<ChildOf>();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let field = app.world_mut().spawn(TextField::PlayerName).id();
        app.insert_resource(InputFocus::from_entity(field));
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window,
        });
        app.update();
        let focus = app.world().resource::<InputFocus>().get();
        let menu = app.world_mut().remove_resource::<MenuState>().unwrap();
        (menu, focus)
    }

    #[test]
    fn escape_ends_a_text_edit_without_leaving_the_screen() {
        for menu_first in [true, false] {
            let (menu, focus) = escape_on_a_field(menu_first);
            assert_eq!(focus, None, "the edit ends (menu first: {menu_first})");
            // INPUT-12 / INPUT-13: same screen, still open.
            assert_eq!(menu.screen, MenuScreen::Host, "menu first: {menu_first}");
            assert!(menu.open);
        }
    }
}
