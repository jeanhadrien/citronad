//! Menu-local state, activity model, actions, system context, and state hash.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use bevy::color::Hsva;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use client_core::look::Look;
use client_core::play::{HostCommand, HostView, LocalKind, MenuScreen, MenuState, UiSound};
use client_core::settings::{
    AudioSettings, CameraSettings, Fader, FxSettings, KeyAction, OverlayLevel, PlayerName,
    RebindState, TurnBindings, key_label,
};
use client_core::theme::{Theme, ThemeId};
use client_core::ui::InterfaceScale;
use client_lobby::account::{Accounts, RankedJoin, Standing};
use client_lobby::browser::{BrowserRow, BrowserState, ManagerConfig};
use client_lobby::local_scan::LocalServers;
use client_lobby::telemetry::{TelemetryChoice, TelemetryExport};
use client_session::connection::{ConnectionPhase, Endpoint, Session};
use shared::RiderShape;

use super::host_configs::{HostConfigStore, HostRoomsDir, HostSelection};
use crate::overlay::tutorial::TutorialState;

/// What the player is busy with, in the words of `docs/specs/menu.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Activity {
    pub phase: ConnectionPhase,
    pub local: Option<LocalKind>,
    pub queued: bool,
}

impl Activity {
    pub fn game(self) -> bool {
        self.local.is_some() || self.phase == ConnectionPhase::Playing
    }

    pub fn idle(self) -> bool {
        self.phase == ConnectionPhase::Offline && self.local.is_none() && !self.queued
    }

    pub fn can_play_local(self) -> bool {
        self.phase == ConnectionPhase::Offline && self.local.is_none()
    }

    pub fn leave(self) -> Option<UiAction> {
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
pub(super) enum SettingsTab {
    #[default]
    General,
    Controls,
    Audio,
    Telemetry,
}

impl SettingsTab {
    pub const ALL: [Self; 4] = [Self::General, Self::Controls, Self::Audio, Self::Telemetry];

    pub fn label(self) -> &'static str {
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
pub(super) enum SliderTarget {
    /// Rider color HSV channel: 0 = Hue, 1 = Saturation, 2 = Brightness.
    Hsv(u8),
    /// Audio mixer fader.
    Fader(Fader),
}

/// Interactive slider hit area in the menu.
#[derive(Component, Clone, Copy)]
pub(super) struct MenuSlider(pub SliderTarget);

/// Marker on the transparent `.preview-slot` container so
/// `sync_look_preview_viewport` writes its physical pixel rect into
/// `LookPreviewViewport`.
#[derive(Component)]
pub(super) struct LookPreviewSlot;

/// A scrollable menu area: the mouse wheel scrolls the innermost one under the
/// cursor, and its offset survives the menu's rebuilds.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scroll {
    /// The whole stage under the top bar.
    Stage,
    /// The host tab's TOML editor.
    Toml,
}

impl Scroll {
    pub const COUNT: usize = 2;
}

/// UI-local menu state (not persisted).
#[derive(Resource, Default)]
pub struct MenuUiState {
    pub(super) settings_tab: SettingsTab,
    pub(super) practice_mode: usize,
    pub(super) selected_room: usize,
    pub(super) editing_name: bool,
    pub(super) hsv: Option<Hsva>,
    pub(super) active_slider: Option<SliderTarget>,
    pub(super) last_hash: Option<u64>,
    pub(super) dirty: bool,
    /// Scroll offsets (UI units) of the [`Scroll`] areas, kept across rebuilds.
    pub(super) scroll: [f32; Scroll::COUNT],
    /// What the editing flags were last reset for: menu open, screen, game on
    /// screen.
    pub(super) seen: Option<(bool, MenuScreen, bool)>,
}

impl MenuUiState {
    pub(super) fn any_text_editing(&self, host: &HostConfigStore) -> bool {
        self.editing_name || host.editing_toml || host.editing_save_name
    }

    pub(super) fn stop_all_editing(&mut self, host: &mut HostConfigStore) {
        self.editing_name = false;
        host.editing_toml = false;
        host.editing_save_name = false;
    }
}

/// Action bound to a clickable `bevy_ui` control in the menu.
#[derive(Component, Clone)]
pub(super) struct MenuButtonAction {
    pub action: UiAction,
    pub enabled: bool,
}

impl MenuButtonAction {
    pub fn new(action: UiAction, enabled: bool) -> Self {
        Self { action, enabled }
    }

    pub fn enabled(action: UiAction) -> Self {
        Self {
            action,
            enabled: true,
        }
    }
}

#[derive(Clone)]
pub(super) enum UiAction {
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
    pub fn sound(&self) -> Option<UiSound> {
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

/// Shared bundle of resources read and mutated by the menu's input and build
/// systems.
#[derive(SystemParam)]
pub(super) struct Ctx<'w> {
    pub session: ResMut<'w, Session>,
    pub bindings: ResMut<'w, TurnBindings>,
    pub name: ResMut<'w, PlayerName>,
    pub rebind: ResMut<'w, RebindState>,
    pub theme: ResMut<'w, Theme>,
    pub fx: ResMut<'w, FxSettings>,
    pub camera: ResMut<'w, CameraSettings>,
    pub interface: ResMut<'w, InterfaceScale>,
    pub overlay: ResMut<'w, OverlayLevel>,
    pub telemetry: ResMut<'w, TelemetryChoice>,
    pub telemetry_export: Res<'w, TelemetryExport>,
    pub look: ResMut<'w, Look>,
    pub audio: ResMut<'w, AudioSettings>,
    pub browser: ResMut<'w, BrowserState>,
    pub config: Res<'w, ManagerConfig>,
    pub local_servers: Res<'w, LocalServers>,
    pub host: Option<Res<'w, HostView>>,
    pub host_cmd: MessageWriter<'w, HostCommand>,
    pub host_store: ResMut<'w, HostConfigStore>,
    pub host_dir: Res<'w, HostRoomsDir>,
    pub ranked: ResMut<'w, RankedJoin>,
    pub accounts: Res<'w, Accounts>,
    pub standing: ResMut<'w, Standing>,
    pub local: Option<Res<'w, LocalKind>>,
    pub rate: Option<Res<'w, shared::TickRate>>,
    pub tutorial: Res<'w, TutorialState>,
}

impl Ctx<'_> {
    pub fn activity(&self) -> Activity {
        Activity {
            phase: self.session.phase(),
            local: self.local.as_deref().copied(),
            queued: self.ranked.busy(),
        }
    }

    pub fn host_view(&self) -> HostView {
        self.host.as_deref().cloned().unwrap_or_default()
    }
}

pub(super) const fn can_host() -> bool {
    cfg!(not(target_family = "wasm"))
}

pub(super) const fn can_quit() -> bool {
    cfg!(not(target_family = "wasm"))
}

pub(super) fn top_tabs() -> &'static [MenuScreen] {
    #[cfg(not(target_family = "wasm"))]
    const TABS: &[MenuScreen] = &[
        MenuScreen::Main,
        MenuScreen::Rooms,
        MenuScreen::Host,
        MenuScreen::Leaderboard,
        MenuScreen::Look,
    ];
    #[cfg(target_family = "wasm")]
    const TABS: &[MenuScreen] = &[
        MenuScreen::Main,
        MenuScreen::Rooms,
        MenuScreen::Leaderboard,
        MenuScreen::Look,
    ];
    TABS
}

/// Compute a fast, allocation-free hash of all state shown in the menu so the
/// `bevy_ui` tree rebuilds only when something visible actually changes.
pub(super) fn state_hash(
    menu: &MenuState,
    ui: &MenuUiState,
    ctx: &Ctx,
    rooms: &[BrowserRow],
) -> u64 {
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
    ctx.rebind
        .capturing
        .map(|(side, idx)| (side as u8, idx))
        .hash(&mut h);
    ctx.rebind.error.hash(&mut h);
    for side in KeyAction::ALL {
        for binding in ctx.bindings.keys(side) {
            key_label(binding).hash(&mut h);
        }
        usize::MAX.hash(&mut h);
    }
    ctx.tutorial.error().hash(&mut h);
    match ctx.host.as_deref() {
        None | Some(HostView::Stopped) => 0u8.hash(&mut h),
        Some(HostView::Starting) => 1u8.hash(&mut h),
        Some(HostView::Running { port }) => (2u8, port).hash(&mut h),
        Some(HostView::Failed(err)) => (3u8, err.as_str()).hash(&mut h),
        Some(HostView::Stopping) => 4u8.hash(&mut h),
    }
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
