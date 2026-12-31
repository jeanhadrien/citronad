//! Menu-local state, activity model, actions, system context, and state hash.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use bevy::color::Hsva;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use client_core::look::Look;
use client_core::play::{
    HostCommand, HostView, LocalSession, MenuScreen, MenuState, ReplayView, UiSound,
};
use client_core::replays::{ReplayEntry, ReplayStore};
use client_core::settings::{
    AimSettings, AudioSettings, CameraSettings, DisplaySettings, Fader, KeyAction, KeyBindings,
    KeyGroup, Monitors, OverlayLevel, PlayerName, RebindState, key_label,
};
use client_core::theme::{Theme, ThemeId};
use client_core::ui::InterfaceScale;
use client_lobby::account::{Accounts, RankedJoin, Standing};
use client_lobby::browser::{BrowserRow, BrowserState, ManagerConfig};
use client_lobby::local_scan::LocalServers;
use client_lobby::replays::ReplayDownloads;
use client_lobby::telemetry::{TelemetryChoice, TelemetryExport};
use client_session::connection::{ConnectionPhase, Endpoint, Session, SessionParams};

use super::fields::TextField;
use super::host_configs::{HostConfigStore, HostRoomsDir, HostSelection};
use crate::notice::Notices;
use crate::overlay::tutorial::TutorialState;

/// What the player is busy with, in the words of `docs/specs/menu.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Activity {
    pub phase: ConnectionPhase,
    pub local: bool,
    pub queued: bool,
    /// A replay is open.
    pub replay: bool,
}

impl Activity {
    pub fn game(self) -> bool {
        self.local || self.replay || self.phase == ConnectionPhase::Playing
    }

    pub fn idle(self) -> bool {
        self.can_play_local() && !self.queued
    }

    pub fn can_play_local(self) -> bool {
        self.phase == ConnectionPhase::Offline && !self.local && !self.replay
    }

    pub fn leave(self) -> Option<UiAction> {
        if self.local || self.replay {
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
    /// Desktop only.
    Graphics,
    Audio,
    Client,
    Telemetry,
}

impl SettingsTab {
    /// The tabs this build shows, in order.
    pub fn shown() -> impl Iterator<Item = Self> {
        [
            Self::General,
            Self::Controls,
            Self::Graphics,
            Self::Audio,
            Self::Client,
            Self::Telemetry,
        ]
        .into_iter()
        .filter(|tab| *tab != Self::Graphics || cfg!(not(target_family = "wasm")))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "GENERAL",
            Self::Controls => "CONTROLS",
            Self::Graphics => "GRAPHICS",
            Self::Audio => "AUDIO",
            Self::Client => "CLIENT",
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
    /// Mouse sensitivity on foot.
    Sensitivity,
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
/// cursor, and its offset survives the menu's rebuilds. (Text fields scroll
/// themselves.)
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scroll {
    /// The whole stage under the top bar.
    Stage,
    /// The HOST tab's open preset / saved config list.
    HostList,
    /// The SETTINGS panel's scrollable right body.
    SettingsBody,
}

impl Scroll {
    pub const COUNT: usize = 3;
}

/// How the HOST tab hosts a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum HostMode {
    /// A server inside this app (desktop only).
    SelfHost,
    /// A room on the lobby's servers (not available yet).
    Online,
}

impl Default for HostMode {
    fn default() -> Self {
        if can_host() {
            Self::SelfHost
        } else {
            Self::Online
        }
    }
}

/// The ONLINE HOST form, kept while the app runs (nothing is sent yet).
#[derive(Clone, Debug, Default)]
pub(super) struct OnlineDraft {
    pub room_name: String,
    pub private: bool,
    pub password: String,
    pub show_password: bool,
}

/// UI-local menu state (not persisted).
#[derive(Resource, Default)]
pub struct MenuUiState {
    pub(super) settings_tab: SettingsTab,
    /// One-shot section jump requested from the Controls sidebar sub-nav.
    pub(super) controls_jump: Option<KeyGroup>,
    pub(super) practice_mode: usize,
    /// The room picked on the SERVERS tab, by id: the list reorders and rows
    /// come and go.
    pub(super) selected_room: Option<String>,
    pub(super) host_mode: HostMode,
    /// A file picker is open.
    pub(super) picking_file: bool,
    /// The HOST tab's preset / saved config list is open.
    pub(super) host_dropdown: bool,
    pub(super) online: OnlineDraft,
    /// The text field that had the keyboard when the tree was last rebuilt:
    /// its replacement takes it back.
    pub(super) restore_focus: Option<TextField>,
    /// The HISTORY screen's list, read when the screen opens.
    pub(super) replays: Vec<ReplayEntry>,
    pub(super) replay_selected: usize,
    /// Why the last replay would not open.
    pub(super) replay_error: Option<String>,
    /// The selection moved by key: scroll it into view.
    pub(super) replay_reveal: bool,
    pub(super) hsv: Option<Hsva>,
    pub(super) active_slider: Option<SliderTarget>,
    pub(super) last_hash: Option<u64>,
    pub(super) dirty: bool,
    /// The menu closed since it was last built: the input still queued is
    /// the game's, not the menu's.
    pub(super) reopened: bool,
    /// Scroll offsets (UI units) of the [`Scroll`] areas, kept across rebuilds.
    pub(super) scroll: [f32; Scroll::COUNT],
    /// What the editing flags were last reset for: menu open, screen, game on
    /// screen.
    pub(super) seen: Option<(bool, MenuScreen, bool)>,
}

/// Action bound to a clickable `bevy_ui` control in the menu. Its
/// [`crate::widgets::ControlState`] says whether it can act now.
#[derive(Component, Clone)]
pub(super) struct MenuButtonAction(pub UiAction);

#[derive(Clone)]
pub(super) enum UiAction {
    None,
    SwitchScreen(MenuScreen),
    SwitchSettingsTab(SettingsTab),
    JumpControlsSection(KeyGroup),
    PlayRanked,
    LeaveQueue,
    LeaveLocal,
    CancelConnect,
    Disconnect,
    Quit,
    Tutorial,
    Practice,
    SelectPracticeMode(usize),
    RefreshRooms,
    SelectRoom(String),
    ConnectRoom(Endpoint),
    ConnectRanked(Endpoint, String),
    RefreshBoard,
    // Replays
    #[cfg(not(target_family = "wasm"))]
    OpenReplayFile,
    PlayReplay(usize),
    DownloadReplay(usize),
    AskDeleteReplay(usize),
    // Host tab
    SetHostMode(HostMode),
    ToggleHostDropdown,
    CloseHostDropdown,
    SelectHostEntry(HostSelection),
    LoadHostFile,
    HostStart,
    AskHostStop,
    JoinMine(u16),
    SaveHostCopy,
    DeleteHostSaved(String),
    ToggleOnlinePrivate,
    ToggleShowPassword,
    // Player page
    SetLookColor(u32),
    RandomizeLook,
    // Settings
    SetTheme(ThemeId),
    SetCameraRotation(bool),
    SetInvertY(bool),
    SetFullscreen(bool),
    StepMonitor(i32),
    SetVsync(bool),
    StepFpsCap(i32),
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
            | Self::AskDeleteReplay(_)
            | Self::SwitchSettingsTab(_)
            | Self::JumpControlsSection(_)
            | Self::ResetSettingsTab
            | Self::SelectPracticeMode(_)
            | Self::SelectRoom(_)
            | Self::SetHostMode(_)
            | Self::ToggleHostDropdown
            | Self::CloseHostDropdown
            | Self::SelectHostEntry(_) => Some(UiSound::Move),
            Self::SetTheme(_)
            | Self::SetCameraRotation(_)
            | Self::SetInvertY(_)
            | Self::SetFullscreen(_)
            | Self::StepMonitor(_)
            | Self::SetVsync(_)
            | Self::StepFpsCap(_)
            | Self::StepInterfaceScale(_)
            | Self::StepOverlay(_)
            | Self::SetLookColor(_)
            | Self::SetMute(_)
            | Self::ToggleOnlinePrivate
            | Self::ToggleShowPassword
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
    pub bindings: ResMut<'w, KeyBindings>,
    pub name: ResMut<'w, PlayerName>,
    pub rebind: ResMut<'w, RebindState>,
    pub theme: ResMut<'w, Theme>,
    pub aim: ResMut<'w, AimSettings>,
    pub display: ResMut<'w, DisplaySettings>,
    /// Empty where the app does not manage its window.
    pub monitors: Option<Res<'w, Monitors>>,
    pub camera: ResMut<'w, CameraSettings>,
    pub interface: ResMut<'w, InterfaceScale>,
    pub overlay: ResMut<'w, OverlayLevel>,
    pub telemetry: ResMut<'w, TelemetryChoice>,
    pub telemetry_export: Res<'w, TelemetryExport>,
    pub look: ResMut<'w, Look>,
    pub audio: ResMut<'w, AudioSettings>,
    pub session_params: ResMut<'w, SessionParams>,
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
    pub local: Option<Res<'w, LocalSession>>,
    pub rate: Option<Res<'w, shared::TickRate>>,
    pub tutorial: Res<'w, TutorialState>,
    pub notices: Option<ResMut<'w, Notices>>,
    pub replays: Option<Res<'w, ReplayStore>>,
    pub replay_downloads: ResMut<'w, ReplayDownloads>,
    pub replay_view: Option<Res<'w, ReplayView>>,
}

impl Ctx<'_> {
    pub fn activity(&self) -> Activity {
        Activity {
            phase: self.session.phase(),
            local: self.local.is_some(),
            queued: self.ranked.busy(),
            replay: self.replay_view.is_some(),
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

/// The top bar's tabs, in `Q` / `E` order. HISTORY only where the app keeps
/// replays.
pub(super) fn top_tabs(replays: bool) -> impl Iterator<Item = MenuScreen> {
    [
        MenuScreen::Main,
        MenuScreen::Rooms,
        MenuScreen::Host,
        MenuScreen::Leaderboard,
        MenuScreen::History,
        MenuScreen::Player,
    ]
    .into_iter()
    .filter(move |screen| replays || *screen != MenuScreen::History)
}

/// Compute a fast, allocation-free hash of all state shown in the menu so the
/// `bevy_ui` tree rebuilds only when something visible actually changes.
///
/// What the player types into a text field is left out (the field shows it
/// already, and a rebuild would drop the caret): the player name, the host
/// file name and TOML, the online room name and password. What those values
/// drive (the dirty mark, Save, the TOML banner) is updated in place by
/// `host::update_host_indicators`.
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
    ui.host_mode.hash(&mut h);
    ui.host_dropdown.hash(&mut h);
    ui.picking_file.hash(&mut h);
    ui.online.private.hash(&mut h);
    ui.online.show_password.hash(&mut h);
    ui.active_slider
        .map(|t| match t {
            SliderTarget::Hsv(c) => (0u8, c),
            SliderTarget::Fader(f) => (1u8, f as u8),
            SliderTarget::Sensitivity => (2u8, 0),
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
    act.local.hash(&mut h);
    act.queued.hash(&mut h);
    act.replay.hash(&mut h);
    ctx.replays.is_some().hash(&mut h);
    ctx.replay_downloads.generation().hash(&mut h);
    ui.replay_selected.hash(&mut h);
    ui.replay_error.hash(&mut h);
    for entry in &ui.replays {
        (entry.match_id, entry.truth.is_some()).hash(&mut h);
    }
    ctx.session.status.hash(&mut h);
    ctx.look.color.hash(&mut h);
    (ctx.theme.id as u8).hash(&mut h);
    ctx.aim.sensitivity.to_bits().hash(&mut h);
    ctx.aim.invert_y.hash(&mut h);
    ctx.display.fullscreen.hash(&mut h);
    ctx.display.vsync.hash(&mut h);
    ctx.display.fps_cap.hash(&mut h);
    ctx.display
        .monitor
        .as_ref()
        .map(|m| (&m.name, m.x, m.y))
        .hash(&mut h);
    for monitor in ctx.monitors.iter().flat_map(|m| &m.0) {
        (&monitor.name, monitor.x, monitor.y).hash(&mut h);
    }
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
    for action in KeyAction::ALL {
        for binding in ctx.bindings.keys(action) {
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
    (ctx.browser.status as u8).hash(&mut h);
    ctx.browser.error.hash(&mut h);
    rooms.len().hash(&mut h);
    for r in rooms {
        let room = &r.room;
        (&room.id, &room.display_name, &room.host).hash(&mut h);
        (room.player_count, room.max_players, room.bot_count).hash(&mut h);
        (room.ranked, r.is_local, r.play_port()).hash(&mut h);
        (r.endpoint.is_some(), &r.problem).hash(&mut h);
    }
    ctx.standing
        .me
        .as_ref()
        .map(|me| (&me.id, me.rating.to_bits(), me.rank, me.rated_events))
        .hash(&mut h);
    // Only where it shows: a fetch must not rebuild a screen under a name
    // being typed.
    if menu.screen == MenuScreen::Leaderboard {
        for entry in &ctx.standing.board {
            (entry.rank, &entry.id, &entry.display_name, &entry.kind).hash(&mut h);
            entry.rating.to_bits().hash(&mut h);
        }
        ctx.standing.loading().hash(&mut h);
        ctx.standing.error.hash(&mut h);
    }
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
    fn host_tab_opens_on_self_host_only_where_the_app_can_host() {
        let ui = MenuUiState::default();
        let expected = if cfg!(target_family = "wasm") {
            HostMode::Online
        } else {
            HostMode::SelfHost
        };
        assert_eq!(ui.host_mode, expected);
    }

    #[test]
    fn queued_leaves_local_play_available_per_main_20() {
        let a = Activity {
            phase: ConnectionPhase::Offline,
            local: false,
            queued: true,
            replay: false,
        };
        assert!(!a.idle());
        assert!(a.can_play_local());
        assert!(matches!(a.leave(), Some(UiAction::LeaveQueue)));
    }

    #[test]
    fn an_open_replay_is_a_game_that_the_leave_entry_closes() {
        let a = Activity {
            phase: ConnectionPhase::Offline,
            local: false,
            queued: false,
            replay: true,
        };
        assert!(a.game());
        assert!(!a.idle() && !a.can_play_local());
        assert!(matches!(a.leave(), Some(UiAction::LeaveLocal)));
    }
}
