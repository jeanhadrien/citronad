//! Arena Command main menu on `bevy_ui` + `bevy_flair`.
//! Spec: `docs/specs/menu.md`.
//!
//! Persistent top navigation bar (`PLAY`, `SERVERS`, `HOST` [desktop], `BOARD`,
//! `RIDER`, plus `Settings` and `Quit`) over the live 3D arena. When opened
//! over a live game, collapses to a slim top bar + upper pause dock with no
//! Resume button (`OPEN-9`: Escape is the only way back to the game).
//!
//! Rebuilds the menu subtree only when the visible state snapshot changes.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use bevy::color::{Hsva, Srgba};
use bevy::ecs::message::MessageReader;
use bevy::ecs::system::SystemParam;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use bevy_flair::prelude::ClassList;

use crate::host_configs::{HostConfigStore, HostRoomsDir, HostSelection};
use crate::icons::Icon;
use crate::notice::Notices;
use crate::shell::{MenuLayer, UiFonts};
use crate::tutorial::TutorialState;
use client_core::look::{Look, random_look};
use client_core::play::{
    ChatState, GameView, HostAction, HostCommand, HostView, LocalKind, LookPreviewViewport,
    StopLocalGame,
};
pub use client_core::play::{MenuScreen, MenuState, UiSound, add_menu_follow, begin_input_frame};
use client_core::settings::{
    AudioSettings, CameraSettings, Fader, FxSettings, KeyAction, MAX_KEYS_PER_ACTION, OverlayLevel,
    PlayerName, RebindState, TurnBindings, key_label,
};
use client_core::theme::{Theme, ThemeId};
use client_core::ui::InterfaceScale;
use client_lobby::account::{Accounts, RankedJoin, Standing};
use client_lobby::browser::{self, BrowserRow, BrowserState, FetchStatus, ManagerConfig};
use client_lobby::local_scan::LocalServers;
use client_lobby::telemetry::{PRIVACY_URL, TelemetryChoice, TelemetryExport};
use client_session::connection::{AutoConnect, ConnectionPhase, Endpoint, IDLE_STATUS, Session};
use client_session::input::PendingInput;
use game::practice::PRESETS as MODES;
use shared::RiderShape;
use shared::protocol::{MAX_NAME_CHARS, sanitize_name};
use tracing::warn;

const COLOR_PRESETS: [u32; 9] = [
    0x00_FF_CC, 0xFF_F4_4F, 0xFF_3C_78, 0x38_B6_FF, 0xA2_59_FF, 0xFF_8A_00, 0x52_FF_00, 0xFF_FF_FF,
    0xFF_3C_28,
];

/// What the player is busy with, in the words of `docs/specs/menu.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Activity {
    phase: ConnectionPhase,
    local: Option<LocalKind>,
    queued: bool,
}

impl Activity {
    fn game(self) -> bool {
        self.local.is_some() || self.phase == ConnectionPhase::Playing
    }

    fn idle(self) -> bool {
        self.phase == ConnectionPhase::Offline && self.local.is_none() && !self.queued
    }

    fn can_play_local(self) -> bool {
        self.phase == ConnectionPhase::Offline && self.local.is_none()
    }

    fn leave(self) -> Option<UiAction> {
        if self.local.is_some() {
            return Some(UiAction::LeaveLocal);
        }
        match self.phase {
            ConnectionPhase::Playing => Some(UiAction::Disconnect),
            ConnectionPhase::Connecting | ConnectionPhase::Synchronizing => {
                Some(UiAction::CancelConnect)
            }
            ConnectionPhase::Disconnecting => None,
            ConnectionPhase::Offline => self.queued.then_some(UiAction::LeaveQueue),
        }
    }
}

/// Active sub-tab inside `MenuScreen::Settings`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum SettingsTab {
    #[default]
    General,
    Controls,
    Audio,
    Telemetry,
}

impl SettingsTab {
    const ALL: [Self; 4] = [Self::General, Self::Controls, Self::Audio, Self::Telemetry];

    fn label(self) -> &'static str {
        match self {
            Self::General => "GENERAL",
            Self::Controls => "CONTROLS",
            Self::Audio => "AUDIO",
            Self::Telemetry => "TELEMETRY",
        }
    }
}

/// Which continuous value a [`MenuSlider`] controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderTarget {
    /// Rider color HSV channel: 0 = Hue, 1 = Saturation, 2 = Brightness.
    Hsv(u8),
    /// Audio mixer fader.
    Fader(Fader),
}

/// Interactive slider hit area in the menu.
#[derive(Component, Clone, Copy)]
struct MenuSlider(SliderTarget);

/// UI-local menu state (not persisted).
#[derive(Resource, Default)]
pub struct MenuUiState {
    settings_tab: SettingsTab,
    practice_mode: usize,
    selected_room: usize,
    editing_name: bool,
    hsv: Option<Hsva>,
    active_slider: Option<SliderTarget>,
    last_hash: Option<u64>,
    dirty: bool,
    /// Scroll offsets (UI units) of the [`Scroll`] areas, kept across rebuilds.
    scroll: [f32; Scroll::COUNT],
    /// What the editing flags were last reset for: menu open, screen, game on
    /// screen.
    seen: Option<(bool, MenuScreen, bool)>,
}

impl MenuUiState {
    fn any_text_editing(&self, host: &HostConfigStore) -> bool {
        self.editing_name || host.editing_toml || host.editing_save_name
    }

    fn stop_all_editing(&mut self, host: &mut HostConfigStore) {
        self.editing_name = false;
        host.editing_toml = false;
        host.editing_save_name = false;
    }
}

/// Marker on the transparent `.preview-slot` container so `sync_look_preview`
/// writes its physical pixel rect into [`LookPreviewViewport`].
#[derive(Component)]
struct LookPreviewSlot;

/// A scrollable menu area: the mouse wheel scrolls the innermost one under the
/// cursor, and its offset survives the menu's rebuilds.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Scroll {
    /// The whole stage under the top bar.
    Stage,
    /// The host tab's TOML editor.
    Toml,
}

impl Scroll {
    const COUNT: usize = 2;
}

/// The blinking caret at the end of the text being edited (INPUT-5).
/// `on`: whether its inline style currently shows it.
#[derive(Component, Default)]
struct Caret {
    on: bool,
}

/// Caret blink period, in seconds (on then off).
const CARET_BLINK_SECS: f64 = 1.0;
/// Pixels scrolled per mouse-wheel line.
const SCROLL_LINE_PX: f32 = 40.0;

/// Action bound to a clickable `bevy_ui` control.
#[derive(Component, Clone)]
struct MenuButtonAction {
    action: UiAction,
    enabled: bool,
}

#[derive(Clone)]
enum UiAction {
    None,
    SwitchScreen(MenuScreen),
    SwitchSettingsTab(SettingsTab),
    PlayRanked,
    LeaveQueue,
    LeaveLocal,
    CancelConnect,
    Disconnect,
    Quit,
    Tutorial,
    Practice,
    SelectPracticeMode(usize),
    ToggleEditName,
    RefreshRooms,
    SelectRoom(usize),
    ConnectRoom(Endpoint),
    ConnectRanked(Endpoint, String),
    RefreshBoard,
    // Host tab
    SelectHostEntry(HostSelection),
    HostStart,
    HostStop,
    JoinMine(u16),
    ToggleEditToml,
    ToggleEditSaveName,
    SaveHostCopy,
    DeleteHostSaved(String),
    // Look tab
    SetLookColor(u32),
    SetLookShape(RiderShape),
    RandomizeLook,
    // Settings
    SetTheme(ThemeId),
    SetEffects(bool),
    SetCameraRotation(bool),
    StepInterfaceScale(i32),
    StepOverlay(i32),
    StartCapture(KeyAction, usize),
    RemoveKey(KeyAction, usize),
    SetMute(bool),
    SetTelemetry(bool),
    OpenPrivacy,
    ResetSettingsTab,
}

impl UiAction {
    fn sound(&self) -> Option<UiSound> {
        match self {
            Self::None => None,
            Self::SwitchScreen(_)
            | Self::SwitchSettingsTab(_)
            | Self::SelectPracticeMode(_)
            | Self::SelectRoom(_)
            | Self::SelectHostEntry(_) => Some(UiSound::Move),
            Self::SetTheme(_)
            | Self::SetEffects(_)
            | Self::SetCameraRotation(_)
            | Self::StepInterfaceScale(_)
            | Self::StepOverlay(_)
            | Self::SetLookColor(_)
            | Self::SetLookShape(_)
            | Self::SetMute(_)
            | Self::SetTelemetry(_) => Some(UiSound::Toggle),
            Self::LeaveQueue | Self::LeaveLocal | Self::CancelConnect | Self::Disconnect => {
                Some(UiSound::Back)
            }
            _ => Some(UiSound::Confirm),
        }
    }
}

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

/// Register the Arena Command menu resources, messages, and systems.
pub fn add_menu(app: &mut App) {
    app.add_message::<UiSound>();
    app.add_message::<HostCommand>();
    app.init_resource::<MenuUiState>();
    app.init_resource::<HostConfigStore>();
    app.init_resource::<HostRoomsDir>();
    add_menu_follow(app);
    app.add_systems(First, begin_input_frame);
    app.add_systems(Startup, load_saved_host_configs);
    app.add_systems(
        Update,
        (
            reset_editing_on_transitions,
            menu_keyboard_and_clicks,
            drag_sliders,
            scroll_menu,
            rebuild_menu_ui,
            blink_carets,
        )
            .chain(),
    );
    // After layout, so the slot's rect is this frame's (no stale viewport for
    // a frame when the screen changes), before the preview camera reads it.
    app.add_systems(
        PostUpdate,
        sync_look_preview_viewport
            .after(bevy::ui::UiSystems::Layout)
            .before(client_core::ui::LookPreviewSet),
    );
}

/// End text edits and key captures when the menu closes, changes screen or a
/// game comes on screen or leaves: an edit never carries over to another view.
fn reset_editing_on_transitions(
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

/// The caret shows for the first half of each blink period, in the accent.
/// Its color goes through an inline style (`shell::ink`): `bevy_flair`
/// overwrites a `TextColor` set by hand.
fn blink_carets(
    mut commands: Commands,
    time: Res<Time<Real>>,
    theme: Res<Theme>,
    mut carets: Query<(Entity, &mut Caret)>,
) {
    let on = (time.elapsed_secs_f64() / CARET_BLINK_SECS).fract() < 0.5;
    for (entity, mut caret) in &mut carets {
        if caret.on != on {
            caret.on = on;
            let alpha = if on { 1.0 } else { 0.0 };
            commands
                .entity(entity)
                .insert(crate::shell::ink(theme.accent, alpha));
        }
    }
}

/// Click or drag any [`MenuSlider`] track to set its continuous value.
/// Tracking the active slider by [`SliderTarget`] in [`MenuUiState`] keeps the
/// drag uninterrupted even as the menu tree rebuilds beneath the cursor.
#[allow(clippy::too_many_arguments)]
fn drag_sliders(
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
    {
        if ui.active_slider.take().is_some() {
            ui.dirty = true;
        }
        return;
    }
    if !mouse.pressed(MouseButton::Left) {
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
fn scroll_menu(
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

fn load_saved_host_configs(dir: Res<HostRoomsDir>, mut store: ResMut<HostConfigStore>) {
    store.load_from_dir(dir.0.as_ref());
}

#[derive(SystemParam)]
struct Ctx<'w> {
    session: ResMut<'w, Session>,
    bindings: ResMut<'w, TurnBindings>,
    name: ResMut<'w, PlayerName>,
    rebind: ResMut<'w, RebindState>,
    theme: ResMut<'w, Theme>,
    fx: ResMut<'w, FxSettings>,
    camera: ResMut<'w, CameraSettings>,
    interface: ResMut<'w, InterfaceScale>,
    overlay: ResMut<'w, OverlayLevel>,
    telemetry: ResMut<'w, TelemetryChoice>,
    telemetry_export: Res<'w, TelemetryExport>,
    look: ResMut<'w, Look>,
    audio: ResMut<'w, AudioSettings>,
    browser: ResMut<'w, BrowserState>,
    config: Res<'w, ManagerConfig>,
    local_servers: Res<'w, LocalServers>,
    host: Option<Res<'w, HostView>>,
    host_cmd: MessageWriter<'w, HostCommand>,
    host_store: ResMut<'w, HostConfigStore>,
    host_dir: Res<'w, HostRoomsDir>,
    ranked: ResMut<'w, RankedJoin>,
    accounts: Res<'w, Accounts>,
    standing: ResMut<'w, Standing>,
    local: Option<Res<'w, LocalKind>>,
    rate: Option<Res<'w, shared::TickRate>>,
    tutorial: Res<'w, TutorialState>,
}

impl Ctx<'_> {
    fn activity(&self) -> Activity {
        Activity {
            phase: self.session.phase(),
            local: self.local.as_deref().copied(),
            queued: self.ranked.busy(),
        }
    }

    fn host_view(&self) -> HostView {
        self.host.as_deref().cloned().unwrap_or_default()
    }
}

fn can_host() -> bool {
    cfg!(not(target_family = "wasm"))
}

fn can_quit() -> bool {
    cfg!(not(target_family = "wasm"))
}

fn top_tabs() -> Vec<MenuScreen> {
    let mut tabs = vec![MenuScreen::Main, MenuScreen::Rooms];
    if can_host() {
        tabs.push(MenuScreen::Host);
    }
    tabs.push(MenuScreen::Leaderboard);
    tabs.push(MenuScreen::Look);
    tabs
}

/// Handle keyboard shortcuts, text/TOML editing, key-rebind capture, and
/// `bevy_ui` button clicks.
fn menu_keyboard_and_clicks(
    mut commands: Commands,
    mut menu: ResMut<MenuState>,
    mut ui: ResMut<MenuUiState>,
    mut ctx: Ctx,
    mut key_events: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Query<(&Interaction, &MenuButtonAction), Changed<Interaction>>,
    egui: Option<Res<EguiWantsInput>>,
    notices: Option<Res<Notices>>,
    mut auto: Option<ResMut<AutoConnect>>,
    mut sounds: MessageWriter<UiSound>,
    time: Res<Time>,
) {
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
                if !ev.state.is_pressed() || ev.repeat {
                    continue;
                }
                if ev.key_code == KeyCode::Escape {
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
                    Err(err) => {
                        ctx.rebind.error = Some(err.to_owned());
                    }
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
                    match &ev.logical_key {
                        Key::Enter => ui.editing_name = false,
                        Key::Backspace => {
                            ctx.name.0.pop();
                        }
                        _ => {
                            for ch in ev.text.as_deref().unwrap_or_default().chars() {
                                if !ch.is_control() && ctx.name.0.chars().count() < MAX_NAME_CHARS {
                                    ctx.name.0.push(ch);
                                }
                            }
                        }
                    }
                    ui.dirty = true;
                } else if ctx.host_store.editing_save_name {
                    match &ev.logical_key {
                        Key::Enter => ctx.host_store.editing_save_name = false,
                        Key::Backspace => {
                            ctx.host_store.save_name.pop();
                        }
                        _ => {
                            for ch in ev.text.as_deref().unwrap_or_default().chars() {
                                if !ch.is_control() && ctx.host_store.save_name.len() < 32 {
                                    ctx.host_store.save_name.push(ch);
                                }
                            }
                        }
                    }
                    ui.dirty = true;
                } else if ctx.host_store.editing_toml {
                    match &ev.logical_key {
                        Key::Enter => {
                            ctx.host_store.editor_text.push('\n');
                            ctx.host_store.revalidate();
                        }
                        Key::Backspace => {
                            ctx.host_store.editor_text.pop();
                            ctx.host_store.revalidate();
                        }
                        Key::Tab => {
                            ctx.host_store.editor_text.push_str("  ");
                            ctx.host_store.revalidate();
                        }
                        _ => {
                            for ch in ev.text.as_deref().unwrap_or_default().chars() {
                                if !ch.is_control() {
                                    ctx.host_store.editor_text.push(ch);
                                }
                            }
                            ctx.host_store.revalidate();
                        }
                    }
                    ui.dirty = true;
                }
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

    // 4. Button clicks from `bevy_ui`.
    if !egui_ptr {
        for (interaction, btn) in &buttons {
            if *interaction == Interaction::Pressed && btn.enabled {
                apply_action(
                    btn.action.clone(),
                    &mut ctx,
                    &mut menu,
                    &mut ui,
                    &mut commands,
                    &mut sounds,
                    auto.as_deref_mut(),
                    now,
                );
                break;
            }
        }
    }
}

fn apply_action(
    action: UiAction,
    ctx: &mut Ctx,
    menu: &mut MenuState,
    ui: &mut MenuUiState,
    commands: &mut Commands,
    sounds: &mut MessageWriter<UiSound>,
    auto: Option<&mut AutoConnect>,
    now: f64,
) {
    if matches!(action, UiAction::None) {
        return;
    }
    if let Some(auto) = auto {
        auto.disarm();
    }
    if let Some(sound) = action.sound() {
        sounds.write(sound);
    }
    // Using any other control ends the text edit in progress.
    if !matches!(
        action,
        UiAction::ToggleEditName | UiAction::ToggleEditToml | UiAction::ToggleEditSaveName
    ) {
        ui.stop_all_editing(&mut ctx.host_store);
    }

    let activity = ctx.activity();
    let (idle, local_ok) = (activity.idle(), activity.can_play_local());
    if ctx.name.is_blank() && !matches!(action, UiAction::ToggleEditName) {
        *ctx.name = PlayerName::default();
    }
    let join_name = sanitize_name(&ctx.name.0);

    match action {
        UiAction::None => {}
        UiAction::SwitchScreen(target) => {
            ui.stop_all_editing(&mut ctx.host_store);
            menu.screen = target;
            if target == MenuScreen::Rooms {
                ctx.browser.request_refresh(&ctx.config);
            } else if target == MenuScreen::Leaderboard {
                ctx.standing.refresh(&ctx.config, &ctx.accounts);
            }
        }
        UiAction::SwitchSettingsTab(tab) => {
            ui.settings_tab = tab;
        }
        UiAction::PlayRanked => {
            if idle {
                menu.block_this_frame = true;
                let exclude = if ctx.session.join_rejected() {
                    ctx.ranked.last_placed.iter().cloned().collect()
                } else {
                    Vec::new()
                };
                ctx.session.status = "Finding a ranked server...".into();
                ctx.ranked
                    .start_play(exclude, join_name, &ctx.config, &ctx.accounts, now);
            }
        }
        UiAction::LeaveQueue => {
            ctx.ranked.cancel();
            ctx.session.status = IDLE_STATUS.into();
        }
        UiAction::LeaveLocal => {
            menu.screen = MenuScreen::Main;
            commands.trigger(StopLocalGame);
        }
        UiAction::CancelConnect => {
            menu.block_this_frame = true;
            ctx.session.disconnect(IDLE_STATUS);
        }
        UiAction::Disconnect => {
            menu.block_this_frame = true;
            ctx.session.disconnect("Disconnected from server.");
        }
        UiAction::Quit => ctx.session.request_quit(now),
        UiAction::Tutorial => {
            if local_ok {
                menu.block_this_frame = true;
                TutorialState::start(commands);
            }
        }
        UiAction::Practice => {
            if local_ok {
                menu.block_this_frame = true;
                let hz = ctx.rate.as_deref().map_or(shared::TICK_HZ, |r| r.hz());
                let room = MODES[ui.practice_mode % MODES.len()].text;
                TutorialState::start_practice(commands, room, hz);
            }
        }
        UiAction::SelectPracticeMode(idx) => {
            ui.practice_mode = idx % MODES.len();
        }
        UiAction::ToggleEditName => {
            let next = !ui.editing_name;
            ui.stop_all_editing(&mut ctx.host_store);
            ui.editing_name = next;
        }
        UiAction::RefreshRooms => ctx.browser.request_refresh(&ctx.config),
        UiAction::SelectRoom(idx) => ui.selected_room = idx,
        UiAction::ConnectRoom(endpoint) => {
            if idle {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                ctx.session.connect(endpoint, &join_name, now, commands);
            }
        }
        UiAction::ConnectRanked(endpoint, room_id) => {
            if idle {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                ctx.session.status = "Signing in to the ranked server...".into();
                ctx.ranked.start(
                    endpoint,
                    room_id,
                    join_name,
                    &ctx.config,
                    &ctx.accounts,
                    now,
                );
            }
        }
        UiAction::RefreshBoard => ctx.standing.refresh(&ctx.config, &ctx.accounts),
        UiAction::SelectHostEntry(sel) => {
            ui.editing_name = false;
            ctx.host_store.select(sel);
        }
        UiAction::HostStart => {
            let hz = ctx.rate.as_deref().map_or(shared::TICK_HZ, |r| r.hz());
            match ctx.host_store.room_for_start(hz) {
                Ok(room) => {
                    ctx.host_store.feedback = None;
                    ctx.host_cmd.write(HostCommand::Start { hz, room });
                }
                Err(err) => {
                    ctx.host_store.validation_error = Some(err);
                }
            }
        }
        UiAction::HostStop => {
            ctx.host_cmd.write(HostCommand::Stop);
        }
        UiAction::JoinMine(port) => {
            if idle {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                ctx.host_cmd.write(HostCommand::JoinedOwn);
                let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
                ctx.session.connect(addr, &join_name, now, commands);
            }
        }
        UiAction::ToggleEditToml => {
            let next = !ctx.host_store.editing_toml;
            ui.stop_all_editing(&mut ctx.host_store);
            ctx.host_store.editing_toml = next;
        }
        UiAction::ToggleEditSaveName => {
            let next = !ctx.host_store.editing_save_name;
            ui.stop_all_editing(&mut ctx.host_store);
            ctx.host_store.editing_save_name = next;
        }
        UiAction::SaveHostCopy => {
            ui.stop_all_editing(&mut ctx.host_store);
            if let Err(err) = ctx.host_store.save_copy(ctx.host_dir.0.as_ref()) {
                ctx.host_store.feedback = Some(err);
            }
        }
        UiAction::DeleteHostSaved(slug) => {
            // The outcome, failure included, is in `host_store.feedback`.
            let _ = ctx.host_store.delete_saved(&slug, ctx.host_dir.0.as_ref());
        }
        UiAction::SetLookColor(color) => {
            ctx.look.set_if_neq(Look { color, ..*ctx.look });
            ui.hsv = None;
        }
        UiAction::SetLookShape(shape) => {
            ctx.look.set_if_neq(Look { shape, ..*ctx.look });
        }
        UiAction::RandomizeLook => {
            ctx.look.set_if_neq(random_look());
            ui.hsv = None;
        }
        UiAction::SetTheme(id) => {
            if ctx.theme.id != id {
                *ctx.theme = Theme::from_id(id);
            }
        }
        UiAction::SetEffects(enabled) => {
            if ctx.fx.enabled != enabled {
                ctx.fx.enabled = enabled;
            }
        }
        UiAction::SetCameraRotation(rotate) => {
            if ctx.camera.rotate != rotate {
                ctx.camera.rotate = rotate;
            }
        }
        UiAction::StepInterfaceScale(delta) => {
            let cur = InterfaceScale::ALL
                .iter()
                .position(|s| *s == *ctx.interface)
                .unwrap_or(2) as i32;
            let next = (cur + delta).clamp(0, InterfaceScale::ALL.len() as i32 - 1) as usize;
            *ctx.interface = InterfaceScale::ALL[next];
        }
        UiAction::StepOverlay(delta) => {
            let cur = OverlayLevel::ALL
                .iter()
                .position(|o| *o == *ctx.overlay)
                .unwrap_or(0) as i32;
            let next = (cur + delta).clamp(0, OverlayLevel::ALL.len() as i32 - 1) as usize;
            *ctx.overlay = OverlayLevel::ALL[next];
        }
        UiAction::StartCapture(side, idx) => {
            ctx.rebind.capturing = Some((side, idx));
            ctx.rebind.error = None;
        }
        UiAction::RemoveKey(side, idx) => {
            ctx.rebind.error = ctx.bindings.remove_key(side, idx).err().map(str::to_owned);
        }
        UiAction::SetMute(muted) => {
            if ctx.audio.muted != muted {
                ctx.audio.muted = muted;
            }
        }
        UiAction::SetTelemetry(enabled) => {
            if ctx.telemetry.0 != enabled {
                ctx.telemetry.0 = enabled;
            }
        }
        UiAction::OpenPrivacy => {
            if let Err(err) = webbrowser::open(PRIVACY_URL) {
                warn!("Could not open {PRIVACY_URL}: {err}");
            }
        }
        UiAction::ResetSettingsTab => match ui.settings_tab {
            SettingsTab::General => {
                *ctx.theme = Theme::default();
                *ctx.fx = FxSettings::default();
                *ctx.camera = CameraSettings::default();
                *ctx.interface = InterfaceScale::default();
                *ctx.overlay = OverlayLevel::default();
            }
            SettingsTab::Controls => {
                *ctx.bindings = TurnBindings::default();
                ctx.rebind.capturing = None;
                ctx.rebind.error = None;
            }
            SettingsTab::Audio => {
                *ctx.audio = AudioSettings::default();
            }
            SettingsTab::Telemetry => {
                *ctx.telemetry = TelemetryChoice::default();
            }
        },
    }
    ui.dirty = true;
}

/// Compute a fast hash of all state shown in the menu so we only rebuild the
/// `bevy_ui` tree when something visible actually changes.
fn state_hash(menu: &MenuState, ui: &MenuUiState, ctx: &Ctx, rooms: &[BrowserRow]) -> u64 {
    let mut h = DefaultHasher::new();
    menu.open.hash(&mut h);
    (menu.screen as u8).hash(&mut h);
    ui.settings_tab.hash(&mut h);
    ui.practice_mode.hash(&mut h);
    ui.selected_room.hash(&mut h);
    ui.editing_name.hash(&mut h);
    ui.active_slider
        .map(|t| match t {
            SliderTarget::Hsv(c) => (0u8, c),
            SliderTarget::Fader(f) => (1u8, f as u8),
        })
        .hash(&mut h);
    if let Some(hsv) = ui.hsv {
        (
            hsv.hue.round() as i32,
            (hsv.saturation * 100.0).round() as i32,
            (hsv.value * 100.0).round() as i32,
        )
            .hash(&mut h);
    }
    let act = ctx.activity();
    (act.phase as u8).hash(&mut h);
    act.local.map(|l| l as u8).hash(&mut h);
    act.queued.hash(&mut h);
    ctx.name.0.hash(&mut h);
    ctx.session.status.hash(&mut h);
    ctx.look.color.hash(&mut h);
    (ctx.look.shape as u8).hash(&mut h);
    (ctx.theme.id as u8).hash(&mut h);
    ctx.fx.enabled.hash(&mut h);
    ctx.camera.rotate.hash(&mut h);
    ctx.interface.0.hash(&mut h);
    (*ctx.overlay as u8).hash(&mut h);
    ctx.telemetry.0.hash(&mut h);
    ctx.audio.muted.hash(&mut h);
    for f in Fader::ALL {
        ((ctx.audio.level(f) * 100.0) as i32).hash(&mut h);
    }
    ctx.telemetry_export
        .off_reason()
        .map(|reason| reason.note())
        .hash(&mut h);
    format!("{:?}", ctx.rebind.capturing).hash(&mut h);
    ctx.rebind.error.hash(&mut h);
    for side in [KeyAction::Left, KeyAction::Right, KeyAction::Brake] {
        for binding in ctx.bindings.keys(side) {
            key_label(binding).hash(&mut h);
        }
        usize::MAX.hash(&mut h);
    }
    ctx.tutorial.error().hash(&mut h);
    format!("{:?}", ctx.host_view()).hash(&mut h);
    for saved in &ctx.host_store.saved {
        saved.slug.hash(&mut h);
    }
    ctx.host_store.selected.hash(&mut h);
    ctx.host_store.editor_text.hash(&mut h);
    ctx.host_store.editing_toml.hash(&mut h);
    ctx.host_store.save_name.hash(&mut h);
    ctx.host_store.editing_save_name.hash(&mut h);
    ctx.host_store.validation_error.hash(&mut h);
    ctx.host_store.feedback.hash(&mut h);
    (ctx.browser.status as u8).hash(&mut h);
    rooms.len().hash(&mut h);
    for r in rooms {
        let room = &r.room;
        (&room.id, &room.display_name, &room.host).hash(&mut h);
        (room.player_count, room.max_players, room.bot_count).hash(&mut h);
        (room.ranked, r.is_local, r.play_port()).hash(&mut h);
        (r.endpoint.is_some(), &r.problem).hash(&mut h);
    }
    ctx.standing.me.as_ref().map(|me| me.summary()).hash(&mut h);
    for entry in &ctx.standing.board {
        (entry.rank, &entry.display_name, &entry.kind).hash(&mut h);
        entry.rating.to_bits().hash(&mut h);
    }
    ctx.standing.loading().hash(&mut h);
    ctx.standing.error.hash(&mut h);
    h.finish()
}

fn rebuild_menu_ui(
    mut commands: Commands,
    menu: Res<MenuState>,
    mut ui: ResMut<MenuUiState>,
    ctx: Ctx,
    fonts: Option<Res<UiFonts>>,
    layers: Query<Entity, With<MenuLayer>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let Some(fonts) = fonts else {
        return;
    };

    let rooms = browser::merge_rows(browser::local_rows(&ctx.local_servers), &ctx.browser.rows);
    let hash = state_hash(&menu, &ui, &ctx, &rooms);
    if !ui.dirty && ui.last_hash == Some(hash) {
        return;
    }
    ui.last_hash = Some(hash);
    ui.dirty = false;

    commands.entity(layer).despawn_children();
    if !menu.open {
        return;
    }

    let activity = ctx.activity();
    let host_view = ctx.host_view();
    let in_game = activity.game();

    commands.entity(layer).with_children(|root| {
        root.spawn((Node::default(), ClassList::new("menu-scrim")))
            .with_children(|scrim| {
                // ── Persistent Top Bar ──────────────────────────────────
                spawn_top_bar(scrim, &menu, &fonts);

                // ── Stage ───────────────────────────────────────────────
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
                            spawn_live_pause_dock(stage, activity, &ctx, &fonts);
                        } else {
                            match menu.screen {
                                MenuScreen::Main => {
                                    spawn_play_tab(stage, activity, &ui, &ctx, &fonts);
                                }
                                MenuScreen::Rooms => {
                                    spawn_rooms_tab(stage, activity, &ui, &ctx, &rooms, &fonts);
                                }
                                MenuScreen::Host => {
                                    spawn_host_tab(stage, activity, &host_view, &ui, &ctx, &fonts);
                                }
                                MenuScreen::Leaderboard => {
                                    spawn_board_tab(stage, &ctx, &fonts);
                                }
                                MenuScreen::Look => {
                                    spawn_rider_tab(stage, &mut ui, &ctx, &fonts);
                                }
                                MenuScreen::Settings | MenuScreen::Audio => {
                                    spawn_settings_tab(stage, &ui, &ctx, &fonts);
                                }
                            }
                        }
                    });

                // ── Footer Hints ────────────────────────────────────────
                scrim
                    .spawn((Node::default(), ClassList::new("footer-hints")))
                    .with_children(|foot| {
                        let left = if in_game {
                            "[Esc] Return to Game   [Q/E] Switch Tab"
                        } else {
                            "[Q/E] Switch Tab   [Esc] Back"
                        };
                        foot.spawn(Text::new(left));
                    });
            });
    });
}

fn spawn_top_bar(parent: &mut ChildSpawnerCommands, menu: &MenuState, fonts: &UiFonts) {
    parent
        .spawn((Node::default(), ClassList::new("top-bar")))
        .with_children(|bar| {
            // Left: Brand + Tabs
            bar.spawn((Node::default(), ClassList::new("brand-group")))
                .with_children(|left| {
                    left.spawn((Text::new("CITRONAD"), ClassList::new("brand-title")));
                    left.spawn((Node::default(), ClassList::new("nav-tabs")))
                        .with_children(|tabs| {
                            let mut items = vec![
                                (MenuScreen::Main, Icon::Play, "PLAY"),
                                (MenuScreen::Rooms, Icon::Globe, "SERVERS"),
                            ];
                            if can_host() {
                                items.push((MenuScreen::Host, Icon::Server, "HOST"));
                            }
                            items.push((MenuScreen::Leaderboard, Icon::Trophy, "BOARD"));
                            items.push((MenuScreen::Look, Icon::User, "RIDER"));

                            for (screen, icon, label) in items {
                                let active = menu.screen == screen;
                                let cls = if active { "nav-tab active" } else { "nav-tab" };
                                tabs.spawn((
                                    Button,
                                    Node::default(),
                                    ClassList::new(cls),
                                    MenuButtonAction {
                                        action: UiAction::SwitchScreen(screen),
                                        enabled: true,
                                    },
                                ))
                                .with_children(|tab| {
                                    tab.spawn((
                                        Text::new(icon.as_str()),
                                        TextFont {
                                            font: FontSource::Handle(fonts.icons.clone()),
                                            ..default()
                                        },
                                        ClassList::new("icon-sm"),
                                    ));
                                    tab.spawn(Text::new(label));
                                });
                            }
                        });
                });

            // Right: Settings + Quit
            bar.spawn((Node::default(), ClassList::new("top-bar-right")))
                .with_children(|right| {
                    let settings_active =
                        matches!(menu.screen, MenuScreen::Settings | MenuScreen::Audio);
                    right
                        .spawn((
                            Button,
                            Node::default(),
                            ClassList::new(if settings_active {
                                "icon-btn active"
                            } else {
                                "icon-btn"
                            }),
                            MenuButtonAction {
                                action: UiAction::SwitchScreen(MenuScreen::Settings),
                                enabled: true,
                            },
                        ))
                        .with_children(|b| {
                            b.spawn((
                                Text::new(Icon::Settings.as_str()),
                                TextFont {
                                    font: FontSource::Handle(fonts.icons.clone()),
                                    ..default()
                                },
                                ClassList::new("icon"),
                            ));
                        });

                    if can_quit() {
                        right
                            .spawn((
                                Button,
                                Node::default(),
                                ClassList::new("icon-btn danger"),
                                MenuButtonAction {
                                    action: UiAction::Quit,
                                    enabled: true,
                                },
                            ))
                            .with_children(|b| {
                                b.spawn((
                                    Text::new(Icon::Power.as_str()),
                                    TextFont {
                                        font: FontSource::Handle(fonts.icons.clone()),
                                        ..default()
                                    },
                                    ClassList::new("icon"),
                                ));
                            });
                    }
                });
        });
}

fn spawn_live_pause_dock(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let mode_label = if activity.local.is_some() {
        "LOCAL MATCH PAUSED  ·  PRESS ESC TO RETURN"
    } else {
        "ONLINE MATCH LIVE  ·  PRESS ESC TO RETURN"
    };
    parent
        .spawn((Node::default(), ClassList::new("pause-dock")))
        .with_children(|dock| {
            dock.spawn((Text::new(mode_label), ClassList::new("bold")));
            spawn_leave_btn(dock, activity, fonts);
            if !ctx.session.status.is_empty() && ctx.session.status != IDLE_STATUS {
                dock.spawn((
                    Text::new(ctx.session.status.clone()),
                    ClassList::new("muted"),
                ));
            }
        });
}

fn spawn_play_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let idle = activity.idle();
    let local_ok = activity.can_play_local();

    // MAIN-3: why the last tutorial or practice start failed.
    if let Some(error) = ctx.tutorial.error() {
        parent.spawn((
            Text::new(error.to_owned()),
            ClassList::new("banner-error stage-banner"),
        ));
    }

    parent
        .spawn((Node::default(), ClassList::new("stage-container")))
        .with_children(|row| {
            // ── Column 1: Ranked Match + Tutorial ───────────────────────
            row.spawn((Node::default(), ClassList::new("stage-column col-play-left")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-accent-top")))
                        .with_children(|card| {
                            let elo = ctx
                                .standing
                                .me
                                .as_ref()
                                .map_or_else(|| "UNRANKED".into(), |m| m.summary());
                            spawn_card_header(card, Icon::Zap, "RANKED MATCH", &elo, fonts);
                            card.spawn((
                                Text::new(
                                    "Auto-match into an official ranked arena. Climb the global leaderboard.",
                                ),
                                ClassList::new("muted"),
                            ));
                            // Both entries always show; the one that cannot act
                            // now is dimmed (NAV-1, NAV-2, MAIN-21).
                            card.spawn((Node::default(), ClassList::new("btn-row")))
                                .with_children(|actions| {
                                    spawn_btn(
                                        actions,
                                        Icon::Play,
                                        "PLAY RANKED",
                                        if idle { "btn btn-primary" } else { "btn disabled" },
                                        UiAction::PlayRanked,
                                        idle,
                                        fonts,
                                    );
                                    spawn_leave_btn(actions, activity, fonts);
                                });
                            if !ctx.session.status.is_empty() && ctx.session.status != IDLE_STATUS {
                                card.spawn((
                                    Text::new(ctx.session.status.clone()),
                                    ClassList::new("banner-info"),
                                ));
                            }
                        });

                    col.spawn((Node::default(), ClassList::new("card")))
                        .with_children(|card| {
                            spawn_card_header(card, Icon::BookOpen, "TUTORIAL", "LOCAL", fonts);
                            card.spawn((
                                Text::new("Learn grinding, rubber buffer, and braking in 2 minutes."),
                                ClassList::new("muted"),
                            ));
                            spawn_btn(
                                card,
                                Icon::Play,
                                "START TUTORIAL",
                                if local_ok { "btn" } else { "btn disabled" },
                                UiAction::Tutorial,
                                local_ok,
                                fonts,
                            );
                        });
                });

            // ── Column 2: Solo Practice ─────────────────────────────────
            row.spawn((Node::default(), ClassList::new("stage-column col-play-mid")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-live-top")))
                        .with_children(|card| {
                            spawn_card_header(card, Icon::Swords, "SOLO PRACTICE", "BOTS", fonts);
                            for (idx, preset) in MODES.iter().enumerate() {
                                let selected = ui.practice_mode % MODES.len() == idx;
                                let cls = if selected {
                                    "row-item selected"
                                } else {
                                    "row-item"
                                };
                                card.spawn((
                                    Button,
                                    Node::default(),
                                    ClassList::new(cls),
                                    MenuButtonAction {
                                        action: UiAction::SelectPracticeMode(idx),
                                        enabled: true,
                                    },
                                ))
                                .with_children(|r| {
                                    r.spawn(Text::new(preset.label));
                                    if selected {
                                        r.spawn((
                                            Text::new(Icon::Check.as_str()),
                                            TextFont {
                                            font: FontSource::Handle(fonts.icons.clone()),
                                            ..default()
                                        },
                                            ClassList::new("icon-sm text-accent"),
                                        ));
                                    }
                                });
                            }
                            spawn_btn(
                                card,
                                Icon::Play,
                                "START PRACTICE",
                                if local_ok { "btn btn-primary" } else { "btn disabled" },
                                UiAction::Practice,
                                local_ok,
                                fonts,
                            );
                        });
                });

            // ── Column 3: Your Rider Pedestal (Live 3D Preview) ─────────
            row.spawn((
                Node::default(),
                ClassList::new("stage-column col-play-right"),
            ))
            .with_children(|col| {
                col.spawn((Node::default(), ClassList::new("card")))
                    .with_children(|card| {
                        spawn_card_header(
                            card,
                            Icon::User,
                            "YOUR RIDER",
                            ctx.look.shape.label(),
                            fonts,
                        );
                        // Transparent slot rendered into by `LookPreview` (Camera order 2).
                        card.spawn((
                            LookPreviewSlot,
                            Node::default(),
                            ClassList::new("preview-slot"),
                        ));

                        card.spawn((Text::new("PLAYER NAME"), ClassList::new("muted")));
                        let name_cls = match (ui.editing_name, idle) {
                            (true, _) => "text-input editing",
                            (false, true) => "text-input",
                            (false, false) => "text-input disabled",
                        };
                        card.spawn((
                            Button,
                            Node::default(),
                            ClassList::new(name_cls),
                            MenuButtonAction {
                                action: UiAction::ToggleEditName,
                                enabled: idle,
                            },
                        ))
                        .with_children(|inp| {
                            spawn_edited_text(inp, ctx.name.0.clone(), ui.editing_name);
                        });

                        spawn_btn(
                            card,
                            Icon::Palette,
                            "CUSTOMIZE RIDER",
                            "btn",
                            UiAction::SwitchScreen(MenuScreen::Look),
                            true,
                            fonts,
                        );
                    });
            });
        });
}

fn spawn_rooms_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &MenuUiState,
    ctx: &Ctx,
    rooms: &[BrowserRow],
    fonts: &UiFonts,
) {
    let selected_idx = ui.selected_room.min(rooms.len().saturating_sub(1));

    parent
        .spawn((Node::default(), ClassList::new("stage-container")))
        .with_children(|row| {
            // Left: Room table
            row.spawn((Node::default(), ClassList::new("stage-column col-detail")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card")))
                        .with_children(|card| {
                            let status = match ctx.browser.status {
                                FetchStatus::Loading => "LOADING...",
                                FetchStatus::Loaded => "ONLINE",
                                FetchStatus::Failed => "FAILED",
                            };
                            spawn_card_header(card, Icon::Globe, "SERVERS", status, fonts);
                            spawn_btn(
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
                                    Button,
                                    Node::default(),
                                    ClassList::new(cls),
                                    MenuButtonAction {
                                        action: UiAction::SelectRoom(idx),
                                        enabled: true,
                                    },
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
                                            r.room.player_count,
                                            r.room.max_players,
                                            r.room.bot_count
                                        )),
                                        ClassList::new("muted"),
                                    ));
                                });
                            }
                        });
                });

            // Right: Room Inspector (`NAV-4` unjoinable reason clearly shown)
            row.spawn((Node::default(), ClassList::new("stage-column col-master")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-accent-top")))
                        .with_children(|card| {
                            spawn_card_header(card, Icon::Search, "ROOM INSPECTOR", "", fonts);
                            if let Some(r) = rooms.get(selected_idx) {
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
                                    spawn_btn(
                                        card,
                                        Icon::Play,
                                        "JOIN ROOM",
                                        "btn btn-primary",
                                        join_action,
                                        true,
                                        fonts,
                                    );
                                }
                            } else {
                                card.spawn((
                                    Text::new("Select a room to inspect details."),
                                    ClassList::new("muted"),
                                ));
                            }
                        });
                });
        });
}

fn spawn_host_tab(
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

    parent
        .spawn((Node::default(), ClassList::new("stage-container")))
        .with_children(|row| {
            // Left: Built-in Presets + Locally Saved User TOML Configs
            row.spawn((Node::default(), ClassList::new("stage-column col-master")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card")))
                        .with_children(|card| {
                            spawn_card_header(card, Icon::Server, "BUILT-IN PRESETS", "", fonts);
                            spawn_host_list_row(
                                card,
                                "Default (local rules)",
                                store.selected == HostSelection::Default,
                                HostSelection::Default,
                                fonts,
                            );
                            for (idx, preset) in MODES.iter().enumerate().skip(1) {
                                let sel = HostSelection::Preset(idx);
                                spawn_host_list_row(
                                    card,
                                    preset.label,
                                    store.selected == sel,
                                    sel,
                                    fonts,
                                );
                            }
                        });

                    col.spawn((Node::default(), ClassList::new("card")))
                        .with_children(|card| {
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
                                let is_sel =
                                    store.selected == HostSelection::Saved(saved.slug.clone());
                                card.spawn((
                                    Node::default(),
                                    ClassList::new(if is_sel {
                                        "row-item selected"
                                    } else {
                                        "row-item"
                                    }),
                                ))
                                .with_children(|r| {
                                    r.spawn((
                                        Button,
                                        Node::default(),
                                        MenuButtonAction {
                                            action: UiAction::SelectHostEntry(
                                                HostSelection::Saved(saved.slug.clone()),
                                            ),
                                            enabled: true,
                                        },
                                    ))
                                    .with_children(|b| {
                                        b.spawn(Text::new(format!("{}.toml", saved.slug)));
                                    });
                                    r.spawn((
                                        Button,
                                        Node::default(),
                                        ClassList::new("icon-btn danger"),
                                        MenuButtonAction {
                                            action: UiAction::DeleteHostSaved(saved.slug.clone()),
                                            enabled: true,
                                        },
                                    ))
                                    .with_children(|del| {
                                        del.spawn((
                                            Text::new(Icon::Trash.as_str()),
                                            TextFont {
                                                font: FontSource::Handle(fonts.icons.clone()),
                                                ..default()
                                            },
                                            ClassList::new("icon-sm"),
                                        ));
                                    });
                                });
                            }
                        });
                });

            // Right: Server Console + Inline Multiline TOML Editor + Save Copy
            row.spawn((Node::default(), ClassList::new("stage-column col-detail")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-live-top")))
                        .with_children(|card| {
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
                            card.spawn((Node::default(), ClassList::new("brand-group")))
                                .with_children(|actions| {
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
                                    spawn_btn(
                                        actions,
                                        icon,
                                        label,
                                        cls,
                                        act,
                                        panel.action.is_some(),
                                        fonts,
                                    );
                                    if let Some(port) = panel.join_port {
                                        spawn_btn(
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
                                Button,
                                Node::default(),
                                ClassList::new(match (store.editing_toml, running) {
                                    (true, _) => "toml-editor editing",
                                    (false, false) => "toml-editor",
                                    (false, true) => "toml-editor disabled",
                                }),
                                MenuButtonAction {
                                    action: UiAction::ToggleEditToml,
                                    enabled: !running,
                                },
                                Scroll::Toml,
                                ScrollPosition(Vec2::new(0.0, ui.scroll[Scroll::Toml as usize])),
                            ))
                            .with_children(|ed| {
                                spawn_edited_text(
                                    ed,
                                    store.editor_text.clone(),
                                    store.editing_toml,
                                );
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
                            card.spawn((Node::default(), ClassList::new("brand-group")))
                                .with_children(|save_row| {
                                    save_row
                                        .spawn((
                                            Button,
                                            Node::default(),
                                            ClassList::new(if store.editing_save_name {
                                                "text-input editing"
                                            } else {
                                                "text-input"
                                            }),
                                            MenuButtonAction {
                                                action: UiAction::ToggleEditSaveName,
                                                enabled: true,
                                            },
                                        ))
                                        .with_children(|inp| {
                                            spawn_edited_text(
                                                inp,
                                                store.save_name.clone(),
                                                store.editing_save_name,
                                            );
                                            inp.spawn((
                                                Text::new(".toml"),
                                                ClassList::new("muted"),
                                            ));
                                        });
                                    spawn_btn(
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

fn spawn_host_list_row(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    selected: bool,
    target: HostSelection,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            Button,
            Node::default(),
            ClassList::new(if selected {
                "row-item selected"
            } else {
                "row-item"
            }),
            MenuButtonAction {
                action: UiAction::SelectHostEntry(target),
                enabled: true,
            },
        ))
        .with_children(|r| {
            r.spawn(Text::new(label));
            if selected {
                r.spawn((
                    Text::new(Icon::Check.as_str()),
                    TextFont {
                        font: FontSource::Handle(fonts.icons.clone()),
                        ..default()
                    },
                    ClassList::new("icon-sm text-accent"),
                ));
            }
        });
}

fn spawn_board_tab(parent: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    parent
        .spawn((Node::default(), ClassList::new("stage-container")))
        .with_children(|row| {
            row.spawn((Node::default(), ClassList::new("stage-column col-detail")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-accent-top")))
                        .with_children(|card| {
                            let summary = ctx.standing.me.as_ref().map_or_else(
                                || "Play ranked to get a rating".into(),
                                |me| me.summary(),
                            );
                            spawn_card_header(card, Icon::Trophy, "LEADERBOARD", &summary, fonts);
                            spawn_btn(
                                card,
                                Icon::RefreshCw,
                                "REFRESH",
                                "btn",
                                UiAction::RefreshBoard,
                                !ctx.standing.loading(),
                                fonts,
                            );
                            if let Some(err) = &ctx.standing.error {
                                card.spawn((
                                    Text::new(err.clone()),
                                    ClassList::new("banner-error"),
                                ));
                            }
                            for entry in ctx.standing.board.iter().take(15) {
                                let bot = if entry.kind == "bot" { " (bot)" } else { "" };
                                card.spawn((Node::default(), ClassList::new("row-item")))
                                    .with_children(|r| {
                                        r.spawn(Text::new(format!(
                                            "#{:<3} {}{bot}",
                                            entry.rank, entry.display_name
                                        )));
                                        r.spawn((
                                            Text::new(format!("{:.0} ELO", entry.rating)),
                                            ClassList::new("text-accent"),
                                        ));
                                    });
                            }
                        });
                });
        });
}

fn spawn_rider_tab(
    parent: &mut ChildSpawnerCommands,
    ui: &mut MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let hsv = sync_hsv(&mut ui.hsv, ctx.look.color);
    parent
        .spawn((Node::default(), ClassList::new("stage-container")))
        .with_children(|row| {
            // Left: Large 3D Preview
            row.spawn((Node::default(), ClassList::new("stage-column col-master")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card")))
                        .with_children(|card| {
                            spawn_card_header(
                                card,
                                Icon::User,
                                "3D PREVIEW",
                                ctx.look.shape.label(),
                                fonts,
                            );
                            card.spawn((
                                LookPreviewSlot,
                                Node::default(),
                                ClassList::new("preview-slot-large"),
                            ));
                            spawn_btn(
                                card,
                                Icon::Shuffle,
                                "RANDOMIZE",
                                "btn",
                                UiAction::RandomizeLook,
                                true,
                                fonts,
                            );
                        });
                });

            // Right: Color Swatches, HSV steppers, Shapes
            row.spawn((Node::default(), ClassList::new("stage-column col-detail")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-accent-top")))
                        .with_children(|card| {
                            spawn_card_header(card, Icon::Palette, "RIDER LOOK", "", fonts);
                            card.spawn((Text::new("COLOR PRESETS"), ClassList::new("muted")));
                            card.spawn((Node::default(), ClassList::new("swatch-row")))
                                .with_children(|sw| {
                                    for &hex in &COLOR_PRESETS {
                                        let [r, g, b] =
                                            [16, 8, 0].map(|s| ((hex >> s) & 0xFF) as u8);
                                        let cls = if ctx.look.color == hex {
                                            "swatch selected"
                                        } else {
                                            "swatch"
                                        };
                                        sw.spawn((
                                            Button,
                                            Node::default(),
                                            BackgroundColor(Color::srgb_u8(r, g, b)),
                                            ClassList::new(cls),
                                            MenuButtonAction {
                                                action: UiAction::SetLookColor(hex),
                                                enabled: true,
                                            },
                                        ));
                                    }
                                });

                            spawn_slider_row(
                                card,
                                "Hue",
                                &format!("{:.0}°", hsv.hue),
                                hsv.hue / 360.0,
                                SliderTarget::Hsv(0),
                                ui.active_slider == Some(SliderTarget::Hsv(0)),
                            );
                            spawn_slider_row(
                                card,
                                "Saturation",
                                &format!("{:.0}%", hsv.saturation * 100.0),
                                hsv.saturation,
                                SliderTarget::Hsv(1),
                                ui.active_slider == Some(SliderTarget::Hsv(1)),
                            );
                            spawn_slider_row(
                                card,
                                "Brightness",
                                &format!("{:.0}%", hsv.value * 100.0),
                                hsv.value,
                                SliderTarget::Hsv(2),
                                ui.active_slider == Some(SliderTarget::Hsv(2)),
                            );

                            card.spawn((Text::new("CHASSIS SHAPE"), ClassList::new("muted")));
                            card.spawn((Node::default(), ClassList::new("swatch-row")))
                                .with_children(|shapes| {
                                    for shape in RiderShape::ALL {
                                        let active = ctx.look.shape == shape;
                                        spawn_btn(
                                            shapes,
                                            Icon::Shield,
                                            shape.label(),
                                            if active { "btn btn-primary" } else { "btn" },
                                            UiAction::SetLookShape(shape),
                                            true,
                                            fonts,
                                        );
                                    }
                                });
                        });
                });
        });
}

fn spawn_settings_tab(
    parent: &mut ChildSpawnerCommands,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    parent
        .spawn((Node::default(), ClassList::new("stage-container")))
        .with_children(|row| {
            row.spawn((Node::default(), ClassList::new("stage-column col-detail")))
                .with_children(|col| {
                    col.spawn((Node::default(), ClassList::new("card card-accent-top")))
                        .with_children(|card| {
                            spawn_card_header(card, Icon::Settings, "SETTINGS", "", fonts);
                            // Sub-tabs
                            card.spawn((Node::default(), ClassList::new("nav-tabs")))
                                .with_children(|tabs| {
                                    for tab in SettingsTab::ALL {
                                        let active = ui.settings_tab == tab;
                                        tabs.spawn((
                                            Button,
                                            Node::default(),
                                            ClassList::new(if active {
                                                "nav-tab active"
                                            } else {
                                                "nav-tab"
                                            }),
                                            MenuButtonAction {
                                                action: UiAction::SwitchSettingsTab(tab),
                                                enabled: true,
                                            },
                                        ))
                                        .with_children(
                                            |t| {
                                                t.spawn(Text::new(tab.label()));
                                            },
                                        );
                                    }
                                });

                            match ui.settings_tab {
                                SettingsTab::General => {
                                    let next_theme = if ctx.theme.id == ThemeId::Grid82 {
                                        ThemeId::Arcade
                                    } else {
                                        ThemeId::Grid82
                                    };
                                    spawn_toggle_row(
                                        card,
                                        "Theme",
                                        ctx.theme.id.label(),
                                        UiAction::SetTheme(next_theme),
                                    );
                                    spawn_toggle_row(
                                        card,
                                        "Particle Effects",
                                        if ctx.fx.enabled { "ON" } else { "OFF" },
                                        UiAction::SetEffects(!ctx.fx.enabled),
                                    );
                                    spawn_toggle_row(
                                        card,
                                        "Camera Rotation",
                                        if ctx.camera.rotate { "ON" } else { "OFF" },
                                        UiAction::SetCameraRotation(!ctx.camera.rotate),
                                    );
                                    spawn_stepper_row(
                                        card,
                                        "Interface Scale",
                                        &ctx.interface.label(),
                                        UiAction::StepInterfaceScale(-1),
                                        UiAction::StepInterfaceScale(1),
                                        fonts,
                                    );
                                    spawn_stepper_row(
                                        card,
                                        "Perf Overlay (F3)",
                                        ctx.overlay.label(),
                                        UiAction::StepOverlay(-1),
                                        UiAction::StepOverlay(1),
                                        fonts,
                                    );
                                }
                                SettingsTab::Controls => {
                                    if let Some(err) = &ctx.rebind.error {
                                        card.spawn((
                                            Text::new(err.clone()),
                                            ClassList::new("banner-error"),
                                        ));
                                    }
                                    for side in
                                        [KeyAction::Left, KeyAction::Right, KeyAction::Brake]
                                    {
                                        let label = match side {
                                            KeyAction::Left => "Turn Left",
                                            KeyAction::Right => "Turn Right",
                                            KeyAction::Brake => "Brake",
                                        };
                                        card.spawn((Node::default(), ClassList::new("row-item")))
                                            .with_children(|r| {
                                                r.spawn(Text::new(label));
                                                r.spawn((
                                                    Node::default(),
                                                    ClassList::new("brand-group"),
                                                ))
                                                .with_children(|chips| {
                                                    let bound = ctx.bindings.keys(side);
                                                    for (idx, b) in bound.iter().enumerate() {
                                                        let waiting = ctx.rebind.capturing
                                                            == Some((side, idx));
                                                        let text = if waiting {
                                                            "PRESS KEY...".to_owned()
                                                        } else {
                                                            key_label(b).to_owned()
                                                        };
                                                        spawn_btn(
                                                            chips,
                                                            Icon::Keyboard,
                                                            &text,
                                                            if waiting {
                                                                "btn btn-primary"
                                                            } else {
                                                                "btn"
                                                            },
                                                            UiAction::StartCapture(side, idx),
                                                            true,
                                                            fonts,
                                                        );
                                                        if bound.len() > 1
                                                            || side == KeyAction::Brake
                                                        {
                                                            chips
                                                                .spawn((
                                                                    Button,
                                                                    Node::default(),
                                                                    ClassList::new(
                                                                        "icon-btn danger",
                                                                    ),
                                                                    MenuButtonAction {
                                                                        action: UiAction::RemoveKey(
                                                                            side, idx,
                                                                        ),
                                                                        enabled: true,
                                                                    },
                                                                ))
                                                                .with_children(|x| {
                                                                    x.spawn((
                                                                        Text::new(Icon::X.as_str()),
                                                                        TextFont {
                                                                            font:
                                                                                FontSource::Handle(
                                                                                    fonts
                                                                                        .icons
                                                                                        .clone(),
                                                                                ),
                                                                            ..default()
                                                                        },
                                                                        ClassList::new("icon-sm"),
                                                                    ));
                                                                });
                                                        }
                                                    }
                                                    if bound.len() < MAX_KEYS_PER_ACTION {
                                                        spawn_btn(
                                                            chips,
                                                            Icon::Plus,
                                                            "ADD",
                                                            "btn",
                                                            UiAction::StartCapture(
                                                                side,
                                                                bound.len(),
                                                            ),
                                                            true,
                                                            fonts,
                                                        );
                                                    }
                                                });
                                            });
                                    }
                                }
                                SettingsTab::Audio => {
                                    spawn_toggle_row(
                                        card,
                                        "Mute All",
                                        if ctx.audio.muted { "MUTED" } else { "ACTIVE" },
                                        UiAction::SetMute(!ctx.audio.muted),
                                    );
                                    for fader in Fader::ALL {
                                        let level = ctx.audio.level(fader);
                                        let pct = (level * 100.0).round() as u32;
                                        let target = SliderTarget::Fader(fader);
                                        spawn_slider_row(
                                            card,
                                            fader.label(),
                                            &format!("{pct}%"),
                                            level,
                                            target,
                                            ui.active_slider == Some(target),
                                        );
                                    }
                                }
                                SettingsTab::Telemetry => {
                                    let locked = ctx.telemetry_export.off_reason();
                                    let state = match locked {
                                        Some(reason) => reason.note(),
                                        None if ctx.telemetry.0 => "ON",
                                        None => "OFF",
                                    };
                                    spawn_toggle_row(
                                        card,
                                        "Anonymous Telemetry",
                                        state,
                                        if locked.is_none() {
                                            UiAction::SetTelemetry(!ctx.telemetry.0)
                                        } else {
                                            UiAction::None
                                        },
                                    );
                                    spawn_btn(
                                        card,
                                        Icon::Globe,
                                        "WHAT IS SENT (PRIVACY.MD)",
                                        "btn",
                                        UiAction::OpenPrivacy,
                                        true,
                                        fonts,
                                    );
                                }
                            }

                            spawn_btn(
                                card,
                                Icon::RotateCcw,
                                "RESET TAB TO DEFAULTS",
                                "btn",
                                UiAction::ResetSettingsTab,
                                true,
                                fonts,
                            );
                        });
                });
        });
}

fn spawn_card_header(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    title: &str,
    badge: &str,
    fonts: &UiFonts,
) {
    parent
        .spawn((Node::default(), ClassList::new("card-header")))
        .with_children(|hdr| {
            hdr.spawn((Node::default(), ClassList::new("card-title")))
                .with_children(|t| {
                    t.spawn((
                        Text::new(icon.as_str()),
                        TextFont {
                            font: FontSource::Handle(fonts.icons.clone()),
                            ..default()
                        },
                        ClassList::new("icon-sm text-accent"),
                    ));
                    t.spawn(Text::new(title));
                });
            if !badge.is_empty() {
                hdr.spawn((Text::new(badge), ClassList::new("muted")));
            }
        });
}

fn spawn_btn(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    label: &str,
    class: &str,
    action: UiAction,
    enabled: bool,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            Button,
            Node::default(),
            ClassList::new(class),
            MenuButtonAction { action, enabled },
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(icon.as_str()),
                TextFont {
                    font: FontSource::Handle(fonts.icons.clone()),
                    ..default()
                },
                ClassList::new("icon-sm"),
            ));
            b.spawn(Text::new(label));
        });
}

/// The text of a text entry; while it is edited, a blinking [`Caret`] span
/// follows the last character (INPUT-5).
fn spawn_edited_text(parent: &mut ChildSpawnerCommands, text: String, editing: bool) {
    let mut line = parent.spawn(Text::new(text));
    if editing {
        line.with_children(|t| {
            t.spawn((
                TextSpan::new("\u{258c}"),
                crate::shell::ink(client_core::theme::Rgb(0, 0, 0), 0.0),
                Caret::default(),
            ));
        });
    }
}

/// The one leave entry (MAIN-7): always shown, dimmed while there is nothing
/// to leave (MAIN-21), named for what it leaves.
fn spawn_leave_btn(parent: &mut ChildSpawnerCommands, activity: Activity, fonts: &UiFonts) {
    let action = activity.leave();
    let label = match action {
        Some(UiAction::LeaveQueue) => "LEAVE QUEUE",
        Some(UiAction::CancelConnect) => "CANCEL CONNECTION",
        Some(UiAction::LeaveLocal | UiAction::Disconnect) => "LEAVE MATCH",
        _ => "LEAVE",
    };
    let enabled = action.is_some();
    spawn_btn(
        parent,
        Icon::X,
        label,
        if enabled {
            "btn btn-danger"
        } else {
            "btn disabled"
        },
        action.unwrap_or(UiAction::None),
        enabled,
        fonts,
    );
}

fn spawn_toggle_row(parent: &mut ChildSpawnerCommands, label: &str, value: &str, action: UiAction) {
    let enabled = !matches!(action, UiAction::None);
    parent
        .spawn((
            Button,
            Node::default(),
            ClassList::new(if enabled {
                "row-item"
            } else {
                "row-item disabled"
            }),
            MenuButtonAction { action, enabled },
        ))
        .with_children(|r| {
            r.spawn(Text::new(label));
            r.spawn((Text::new(value), ClassList::new("text-accent bold")));
        });
}

fn spawn_slider_row(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    fraction: f32,
    target: SliderTarget,
    dragging: bool,
) {
    let pct = fraction.clamp(0.0, 1.0) * 100.0;
    let hit_class = if dragging {
        "slider-hit dragging"
    } else {
        "slider-hit"
    };
    parent
        .spawn((Node::default(), ClassList::new("row-item")))
        .with_children(|r| {
            r.spawn(Text::new(label));
            r.spawn((Node::default(), ClassList::new("slider-control")))
                .with_children(|ctl| {
                    ctl.spawn((
                        MenuSlider(target),
                        Node::default(),
                        ClassList::new(hit_class),
                    ))
                    .with_children(|hit| {
                        hit.spawn((Node::default(), ClassList::new("slider-track")))
                            .with_children(|track| {
                                track.spawn((
                                    Node {
                                        width: Val::Percent(pct),
                                        ..default()
                                    },
                                    ClassList::new("slider-fill"),
                                ));
                                track.spawn((
                                    Node {
                                        left: Val::Percent(pct),
                                        ..default()
                                    },
                                    ClassList::new("slider-thumb"),
                                ));
                            });
                    });
                    ctl.spawn((Text::new(value), ClassList::new("bold slider-value")));
                });
        });
}

fn spawn_stepper_row(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    dec: UiAction,
    inc: UiAction,
    fonts: &UiFonts,
) {
    parent
        .spawn((Node::default(), ClassList::new("row-item")))
        .with_children(|r| {
            r.spawn(Text::new(label));
            r.spawn((Node::default(), ClassList::new("brand-group")))
                .with_children(|ctl| {
                    ctl.spawn((
                        Button,
                        Node::default(),
                        ClassList::new("icon-btn"),
                        MenuButtonAction {
                            action: dec,
                            enabled: true,
                        },
                    ))
                    .with_children(|b| {
                        b.spawn((
                            Text::new(Icon::ChevronLeft.as_str()),
                            TextFont {
                                font: FontSource::Handle(fonts.icons.clone()),
                                ..default()
                            },
                            ClassList::new("icon-sm"),
                        ));
                    });
                    ctl.spawn((Text::new(value), ClassList::new("bold")));
                    ctl.spawn((
                        Button,
                        Node::default(),
                        ClassList::new("icon-btn"),
                        MenuButtonAction {
                            action: inc,
                            enabled: true,
                        },
                    ))
                    .with_children(|b| {
                        b.spawn((
                            Text::new(Icon::ChevronRight.as_str()),
                            TextFont {
                                font: FontSource::Handle(fonts.icons.clone()),
                                ..default()
                            },
                            ClassList::new("icon-sm"),
                        ));
                    });
                });
        });
}

/// Sync the physical pixel rect of [`LookPreviewSlot`] into
/// [`LookPreviewViewport`] so `client-render::preview` renders the 3D rider
/// cleanly inside the transparent UI slot.
fn sync_look_preview_viewport(
    menu: Res<MenuState>,
    slots: Query<(&ComputedNode, &UiGlobalTransform), With<LookPreviewSlot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut viewport: ResMut<LookPreviewViewport>,
) {
    if !menu.open {
        if viewport.0.is_some() {
            viewport.0 = None;
        }
        return;
    }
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

fn pack_hsv(hsv: Hsva) -> u32 {
    let [r, g, b, _] = Srgba::from(hsv).to_u8_array();
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

fn sync_hsv(kept: &mut Option<Hsva>, color: u32) -> Hsva {
    match kept {
        Some(hsv) if pack_hsv(*hsv) == color => *hsv,
        _ => {
            let [r, g, b] = [16, 8, 0].map(|shift| (color >> shift & 0xFF) as u8);
            *kept.insert(Hsva::from(Srgba::rgb_u8(r, g, b)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_back_respects_open_9_and_top_level_tabs() {
        let mut menu = MenuState {
            screen: MenuScreen::Host,
            ..Default::default()
        };
        menu.back(false);
        assert_eq!(menu.screen, MenuScreen::Main);
        assert!(menu.open);

        // OPEN-10: stays open when idle.
        menu.back(false);
        assert!(menu.open);

        // OPEN-9: closes over a live game.
        menu.back(true);
        assert!(!menu.open);
    }

    #[test]
    fn queued_leaves_local_play_available_per_main_20() {
        let a = Activity {
            phase: ConnectionPhase::Offline,
            local: None,
            queued: true,
        };
        assert!(!a.idle());
        assert!(a.can_play_local());
        assert!(matches!(a.leave(), Some(UiAction::LeaveQueue)));
    }
}
