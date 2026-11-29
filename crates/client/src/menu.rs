//! The menu on the terminal grid: its state, the Esc rule, and the screens.
//! Spec: `docs/specs/menu.md`. It closes when a game comes on screen and opens
//! on Main when one leaves (`play::OnScreen`); nothing else opens or closes
//! it but the player. Opening it captures controls and never pauses an online
//! game; a local game's clock stops while it is open
//! (`local::pause_with_menu`).
//!
//! Each frame `menu_frame` builds the open screen as a list of rows from the
//! game state ([`build`]), feeds keys, mouse and touch to the shared selection
//! (`tui::focus`), turns what they ask for into a [`UiAction`] and applies it,
//! then draws the rebuilt screen. The look preview is a 3D camera whose
//! viewport is the empty window the Look screen leaves in the grid.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, Viewport};
use bevy::color::{Hsva, Srgba};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::ecs::message::MessageReader;
use bevy::ecs::system::SystemParam;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::touch::Touches;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use ratatui::text::Line;

use crate::account::{Accounts, RankedJoin, Standing};
use crate::audio::{AudioSettings, Fader};
use crate::browser::{self, BrowserRow, BrowserState, FetchStatus, ManagerConfig};
use crate::chat::ChatState;
use crate::connection::{AutoConnect, ConnectionPhase, Endpoint, IDLE_STATUS, Session};
use crate::host::{HostAction, HostPanel, HostState};
use crate::input::PendingInput;
use crate::local_scan::LocalServers;
use crate::look::{Look, random_look};
use crate::play::{GameView, LocalKind, OnScreen};
use crate::render::camera::{CameraParams, projection};
use crate::render::player::RiderLookParams;
use crate::render::rider::{self, RiderMeshes};
use crate::render::trail::{self, TrailMaterial, TrailParams};
use crate::render::{CameraSettings, FxSettings, OverlayLevel, wall};
use crate::settings::{
    KeyAction, MAX_KEYS_PER_ACTION, PlayerName, RebindState, TurnBindings, key_label,
};
use crate::telemetry::{OffReason, PRIVACY_URL, TelemetryChoice, TelemetryExport};
use crate::theme::{Rgb, Theme, ThemeId};
use crate::tui::focus::{Act, Focus, Kind, Nav, Opt, Row, Screen};
use crate::tui::fx::{Effects, Slot};
use crate::tui::grid::InterfaceScale;
use crate::tui::widgets::{dimmed, draw_screen, text};
use crate::tui::{LOOK_LAYER, Tui, TuiSet, UiCamera};
use crate::tutorial::TutorialState;
use shared::RiderShape;
use shared::protocol::{MAX_NAME_CHARS, sanitize_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuScreen {
    #[default]
    Main,
    Settings,
    /// Color and shape of the player's rider, reached from Settings.
    Look,
    /// Volumes and mute, reached from Settings.
    Audio,
    Rooms,
    /// Ranked standings.
    Leaderboard,
}

#[derive(Resource)]
pub struct MenuState {
    pub open: bool,
    pub block_this_frame: bool,
    pub screen: MenuScreen,
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            open: true,
            block_this_frame: true,
            screen: MenuScreen::Main,
        }
    }
}

impl MenuState {
    pub fn captures_input(&self) -> bool {
        self.open || self.block_this_frame
    }

    /// Escape with nothing to cancel: one screen back. From the main screen it
    /// closes the menu while a game is on screen (`playing`: an online match or
    /// a local game) and does nothing otherwise; a closed menu opens on the
    /// main screen.
    fn back(&mut self, playing: bool) {
        if !self.open {
            self.open = true;
            self.screen = MenuScreen::Main;
            return;
        }
        match self.screen {
            MenuScreen::Look | MenuScreen::Audio => self.screen = MenuScreen::Settings,
            MenuScreen::Settings | MenuScreen::Rooms | MenuScreen::Leaderboard => {
                self.screen = MenuScreen::Main;
            }
            MenuScreen::Main => self.open = !playing,
        }
    }
}

pub fn begin_input_frame(mut menu: ResMut<MenuState>) {
    menu.block_this_frame = false;
}

/// A game came on screen: the menu closes, and the closing frame stays
/// captured so the key that started it cannot turn.
fn close_over_game(mut menu: ResMut<MenuState>) {
    menu.open = false;
    menu.block_this_frame = true;
}

/// The game left the screen (ended, or lost): the menu opens on Main, where
/// the status says why.
fn open_on_main(mut menu: ResMut<MenuState>) {
    menu.open = true;
    menu.screen = MenuScreen::Main;
}

/// What the player is busy with, in the words of `docs/specs/menu.md`.
#[derive(Clone, Copy, Debug, Default)]
struct Activity {
    phase: ConnectionPhase,
    local: Option<LocalKind>,
    /// Waiting on the lobby for a ranked room (`RankedJoin`).
    queued: bool,
}

impl Activity {
    fn game(self) -> bool {
        self.local.is_some() || self.phase == ConnectionPhase::Playing
    }

    /// Nothing under way: an online start may begin (MAIN-19).
    fn idle(self) -> bool {
        self.phase == ConnectionPhase::Offline && self.local.is_none() && !self.queued
    }

    /// Tutorial and practice may start: the queue allows them (MAIN-20).
    fn can_play_local(self) -> bool {
        self.phase == ConnectionPhase::Offline && self.local.is_none()
    }

    /// What the leave entry does now (MAIN-7): the game first, then the
    /// connection, then the queue. Nothing while a session is closing.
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

// Escape only; the rest of the keys are `menu_frame`'s. A rebind capture or a
// text edit in progress eats the Escape instead of leaving the screen.
pub fn menu_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut menu: ResMut<MenuState>,
    view: GameView,
    mut rebind: ResMut<RebindState>,
    mut pending: ResMut<PendingInput>,
    chat: Res<ChatState>,
    mut focus: ResMut<Focus>,
    mut sounds: MessageWriter<UiSound>,
) {
    // Escape takes precedence over other same-frame actions, except that it
    // cancels an open chat box instead (see `chat_controls`).
    if keys.just_pressed(KeyCode::Escape) && !chat.typing {
        if rebind.capturing.is_some() {
            rebind.capturing = None;
            rebind.error = None;
        } else if focus.editing {
            focus.editing = false;
        } else {
            let screen = menu.screen;
            menu.back(view.live());
            // Closing the menu has its own cue.
            if menu.open && menu.screen != screen {
                sounds.write(UiSound::Back);
            }
        }
        menu.block_this_frame = true;
    }
    if menu.captures_input() {
        pending.0.clear();
    }
}

// Deferred UI action so the screen's rows can be read while it is resolved.
#[derive(Clone)]
enum UiAction {
    None,
    CancelConnect,
    Disconnect,
    Quit,
    GotoSettings,
    GotoRooms,
    GotoLook,
    GotoAudio,
    GotoLeaderboard,
    BackToSettings,
    SetLookColor(u32),
    SetLookHsv(Hsva),
    SetLookShape(RiderShape),
    RandomizeLook,
    /// Re-fetch the leaderboard.
    RefreshBoard,
    /// Play now: the manager picks a ranked room.
    PlayRanked,
    Back,
    Refresh,
    ConnectRoom(Endpoint),
    /// Start or stop the server this client hosts.
    Host(HostAction),
    /// Join the server this client hosts, on its port.
    JoinMine(u16),
    /// Start the tutorial (a local game, on this client).
    Tutorial,
    /// Start a practice match against the roster's bots (a local game).
    Practice,
    /// End the local game.
    LeaveLocal,
    /// Stop waiting on the lobby for a ranked room.
    LeaveQueue,
    /// A ranked room: sign in and fetch a join ticket first.
    ConnectRanked(Endpoint, String),
    StartCapture(KeyAction, usize),
    RemoveKey(KeyAction, usize),
    /// Every setting of the Settings screen to its default (SET-5).
    ResetSettings,
    /// Volumes and mute to their defaults.
    ResetAudio,
    SetTheme(ThemeId),
    SetEffects(bool),
    SetCameraRotation(bool),
    SetInterfaceScale(InterfaceScale),
    SetOverlay(OverlayLevel),
    SetTelemetry(bool),
    SetFader(Fader, f32),
    SetMute(bool),
    /// Open PRIVACY.md (what the telemetry sends) in the browser.
    OpenPrivacy,
}

impl UiAction {
    fn is_none(&self) -> bool {
        matches!(self, UiAction::None)
    }

    /// The sound of the action once applied. Sliders are silent (a drag is a
    /// burst; the audio faders preview themselves).
    fn sound(&self) -> Option<UiSound> {
        use UiAction::*;
        match self {
            SetFader(..) | SetLookHsv(_) => Option::None,
            Back | BackToSettings | CancelConnect | LeaveQueue => Some(UiSound::Back),
            SetLookColor(_) | SetLookShape(_) | SetTheme(_) | SetEffects(_)
            | SetCameraRotation(_) | SetInterfaceScale(_) | SetOverlay(_) | SetTelemetry(_)
            | SetMute(_) => Some(UiSound::Toggle),
            _ => Some(UiSound::Confirm),
        }
    }
}

/// What a row of the built screen stands for.
enum Cmd {
    /// Nothing happens (a list entry).
    Inert,
    Do(UiAction),
    Name,
    Theme,
    Effects,
    CameraRotation,
    InterfaceScale,
    Overlay,
    Telemetry,
    Fader(Fader),
    Mute,
    Keys(KeyAction),
    /// Hue, saturation or value (0 to 2).
    Hsv(usize),
    Preset,
    Shape,
}

/// Panel width of the small screens and of the ones with wide rows (cells).
const NARROW: u16 = 62;
const WIDE: u16 = 78;
/// Height of the look preview window (rows).
const PREVIEW_ROWS: u16 = 10;

/// The menu's layout numbers, as a resource so the workbench can edit them
/// (widths in cells). `menu_frame` copies it into `Focus::params` for the
/// selection and drawing code. `PRESETS` and `GLYPHS` are content, not here.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq)]
pub struct MenuParams {
    /// Panel width of the small screens.
    #[reflect(@30.0..=120.0)]
    pub narrow: u16,
    /// Panel width of the screens with wide rows.
    #[reflect(@30.0..=120.0)]
    pub wide: u16,
    #[reflect(@1.0..=16.0)]
    pub preview_rows: u16,
    #[reflect(@2.0..=100.0)]
    pub preview_trail_points: usize,
    #[reflect(@0.001..=0.2)]
    pub preview_trail_step: f32,
    /// World units the preview camera sees vertically at the origin; its tilt
    /// and field of view are the game camera's.
    #[reflect(@20.0..=300.0)]
    pub preview_view_height: f32,
    #[reflect(@0.001..=0.2)]
    pub slider_step: f32,
    #[reflect(@4.0..=60.0)]
    pub bar_w: u16,
    #[reflect(@0.0..=8.0)]
    pub caret_w: u16,
    #[reflect(@4.0..=40.0)]
    pub label_w: u16,
    #[reflect(@4.0..=60.0)]
    pub field_w: u16,
}

impl Default for MenuParams {
    fn default() -> Self {
        MenuParams {
            narrow: NARROW,
            wide: WIDE,
            preview_rows: PREVIEW_ROWS,
            preview_trail_points: PREVIEW_TRAIL_POINTS,
            preview_trail_step: PREVIEW_TRAIL_STEP,
            preview_view_height: PREVIEW_VIEW_HEIGHT,
            slider_step: crate::tui::focus::SLIDER_STEP,
            bar_w: crate::tui::focus::BAR_W,
            caret_w: crate::tui::focus::CARET_W,
            label_w: crate::tui::focus::LABEL_W,
            field_w: crate::tui::widgets::FIELD_W,
        }
    }
}
/// Colour swatches of the Look screen.
const PRESETS: [u32; 9] = [
    0xFF2D2D, 0xFF8A1F, 0xFFE81F, 0x3CFF3C, 0x00FFCC, 0x2D8CFF, 0xB04BFF, 0xFF4BC8, 0xFFFFFF,
];

/// The main screen's title art, drawn cell for cell.
const LOGO: &str = include_str!("../assets/ui/logo.txt");
/// The art's shadow cells, drawn in the `shade` colour.
const LOGO_SHADE: char = '░';

/// [`LOGO`] as centred lines padded to one width (so they stay aligned): the
/// letters in `solid`, the shadow in `shade`.
fn logo(solid: Rgb, shade: Rgb) -> Vec<Line<'static>> {
    let rows: Vec<&str> = LOGO.trim_end().lines().map(str::trim_end).collect();
    let width = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
    rows.iter()
        .map(|row| {
            let cells: Vec<char> = format!("{row:<width$}").chars().collect();
            let runs = cells.chunk_by(|a, b| (*a == LOGO_SHADE) == (*b == LOGO_SHADE));
            let spans: Vec<_> = runs
                .map(|run| {
                    let color = if run[0] == LOGO_SHADE { shade } else { solid };
                    text(run.iter().collect::<String>(), color)
                })
                .collect();
            Line::from(spans).centered()
        })
        .collect()
}

/// Everything a screen shows, borrowed from the game state.
struct View<'a> {
    theme: &'a Theme,
    activity: Activity,
    status: &'a str,
    name: &'a str,
    host: &'a HostPanel,
    tutorial_error: Option<&'a str>,
    standing: &'a Standing,
    browser: &'a BrowserState,
    rooms: &'a [BrowserRow],
    config: &'a ManagerConfig,
    effects: bool,
    /// The camera turns with the followed rider.
    camera_rotation: bool,
    interface: InterfaceScale,
    overlay: OverlayLevel,
    telemetry: bool,
    audio: AudioSettings,
    /// Set when this launch exports nothing whatever the toggle says.
    telemetry_off: Option<&'static str>,
    bindings: &'a TurnBindings,
    rebind: &'a RebindState,
    look: Look,
    hsv: Hsva,
    now: f64,
    params: MenuParams,
}

/// A screen's rows and what each one does, built together.
#[derive(Default)]
struct Rows {
    rows: Vec<Row>,
    cmds: Vec<Cmd>,
}

impl Rows {
    fn add(&mut self, row: Row, cmd: Cmd) {
        self.rows.push(row);
        self.cmds.push(cmd);
    }

    fn action(&mut self, label: &str, action: UiAction) {
        self.add(Row::action(label), Cmd::Do(action));
    }

    /// An action entry, dimmed when there is nothing it can do now.
    fn action_if(&mut self, label: &str, action: Option<UiAction>) {
        let row = Row::action(label).enabled(action.is_some());
        self.add(row, Cmd::Do(action.unwrap_or(UiAction::None)));
    }

    fn done(
        self,
        width: u16,
        head: Vec<Line<'static>>,
        hole: u16,
        foot: Vec<Line<'static>>,
        start: usize,
    ) -> (Screen, Vec<Cmd>) {
        let screen = Screen {
            title: Vec::new(),
            width,
            head,
            hole,
            rows: self.rows,
            foot,
            start,
        };
        (screen, self.cmds)
    }
}

fn centered(s: impl Into<String>, color: Rgb) -> Line<'static> {
    Line::from(text(s, color)).centered()
}

fn build(screen: MenuScreen, v: &View) -> (Screen, Vec<Cmd>) {
    match screen {
        MenuScreen::Main => main_screen(v),
        MenuScreen::Settings => settings_screen(v),
        MenuScreen::Look => look_screen(v),
        MenuScreen::Audio => audio_screen(v),
        MenuScreen::Rooms => rooms_screen(v),
        MenuScreen::Leaderboard => leaderboard_screen(v),
    }
}

fn main_screen(v: &View) -> (Screen, Vec<Cmd>) {
    let t = v.theme;
    let mut head = vec![centered(v.status, t.body)];
    if crate::platform::CAN_HOST
        && let Some(line) = &v.host.line
    {
        head.push(centered(line.as_str(), t.body));
    }
    if let Some(error) = v.tutorial_error {
        // The whole line ("Tutorial failed: ..." or "Practice failed: ...").
        head.push(centered(error, t.danger));
    }
    head.push(Line::default());

    // Every entry always shows; the ones that cannot act now are dimmed.
    // Escape is the way back to a game: there is no Resume entry.
    let a = v.activity;
    let idle = a.idle();
    let mut b = Rows::default();
    b.add(
        Row::new(
            "Name",
            Kind::Text {
                value: v.name.to_owned(),
                hint: "random name".to_owned(),
            },
        )
        .enabled(idle),
        Cmd::Name,
    );
    let play = b.rows.len();
    b.action_if("Play (ranked)", idle.then_some(UiAction::PlayRanked));
    let leave = b.rows.len();
    b.action_if("Leave", a.leave());
    let browse = b.rows.len();
    b.action("Server browser", UiAction::GotoRooms);
    b.action("Leaderboard", UiAction::GotoLeaderboard);
    let local = a.can_play_local();
    b.action_if("Tutorial", local.then_some(UiAction::Tutorial));
    b.action_if("Practice", local.then_some(UiAction::Practice));
    if crate::platform::CAN_HOST {
        b.action_if(v.host.caption, v.host.action.map(UiAction::Host));
        let join = v.host.join_port.filter(|_| idle);
        b.action_if("Join my server", join.map(UiAction::JoinMine));
    }
    b.action("Settings", UiAction::GotoSettings);
    if crate::platform::CAN_QUIT {
        b.action("Quit game", UiAction::Quit);
    }
    // Over a game, start away from Leave: Escape then Enter must not leave.
    let start = match (a.game(), idle) {
        (true, _) => browse,
        (false, true) => play,
        (false, false) => leave,
    };
    let (mut screen, cmds) = b.done(v.params.narrow, head, 0, vec![], start);
    // Over the dimmed world: the shade is halfway to the world's background.
    screen.title = logo(t.accent, dimmed(t.accent, t.background));
    (screen, cmds)
}

fn keys_row(side: KeyAction, title: &str, v: &View) -> Row {
    let keys = v.bindings.keys(side);
    let capture = |index: usize, idle: &str| {
        if v.rebind.capturing == Some((side, index)) {
            Opt::new("press key...")
        } else {
            Opt::new(idle)
        }
    };
    let mut chips: Vec<Opt> = keys
        .iter()
        .enumerate()
        .map(|(i, binding)| capture(i, key_label(binding)))
        .collect();
    if keys.len() < MAX_KEYS_PER_ACTION {
        chips.push(capture(keys.len(), "+"));
    }
    Row::new(
        format!("{title} keys"),
        Kind::Chips {
            chips,
            keys: keys.len(),
        },
    )
}

fn settings_screen(v: &View) -> (Screen, Vec<Cmd>) {
    let t = v.theme;
    let mut b = Rows::default();
    let themes = ThemeId::ALL.map(|id| Opt::new(id.label())).into();
    let cur = ThemeId::ALL.iter().position(|id| *id == t.id).unwrap_or(0);
    b.add(
        Row::new("Theme", Kind::Choice { opts: themes, cur }),
        Cmd::Theme,
    );
    b.add(
        Row::new(
            "Particle effects",
            Kind::Choice {
                opts: vec![Opt::new("Off"), Opt::new("On")],
                cur: usize::from(v.effects),
            },
        ),
        Cmd::Effects,
    );
    b.add(
        Row::new(
            "Camera rotation",
            Kind::Choice {
                opts: vec![Opt::new("Off"), Opt::new("On")],
                cur: usize::from(v.camera_rotation),
            },
        ),
        Cmd::CameraRotation,
    );
    let sizes = InterfaceScale::ALL.map(|s| Opt::new(s.label())).into();
    let cur = InterfaceScale::ALL
        .iter()
        .position(|s| *s == v.interface)
        .unwrap_or(0);
    b.add(
        Row::new("Interface size", Kind::Choice { opts: sizes, cur }),
        Cmd::InterfaceScale,
    );
    let levels = OverlayLevel::ALL.map(|l| Opt::new(l.label())).into();
    let cur = OverlayLevel::ALL
        .iter()
        .position(|l| *l == v.overlay)
        .unwrap_or(0);
    b.add(
        Row::new(
            "Performance overlay (F3)",
            Kind::Choice { opts: levels, cur },
        ),
        Cmd::Overlay,
    );
    let telemetry = Row::new(
        "Send helpful stats to devs",
        Kind::Choice {
            opts: vec![Opt::new("Off"), Opt::new("On")],
            cur: usize::from(v.telemetry),
        },
    )
    .enabled(v.telemetry_off.is_none());
    b.add(telemetry, Cmd::Telemetry);
    b.action("What is sent", UiAction::OpenPrivacy);
    b.add(
        keys_row(KeyAction::Left, "Left", v),
        Cmd::Keys(KeyAction::Left),
    );
    b.add(
        keys_row(KeyAction::Right, "Right", v),
        Cmd::Keys(KeyAction::Right),
    );
    b.add(
        keys_row(KeyAction::Brake, "Brake", v),
        Cmd::Keys(KeyAction::Brake),
    );
    b.action("Rider look", UiAction::GotoLook);
    b.action("Audio", UiAction::GotoAudio);
    b.action("Reset defaults", UiAction::ResetSettings);
    b.action("Back", UiAction::Back);
    let head = vec![centered("SETTINGS", t.accent), Line::default()];
    // Why the telemetry toggle does nothing in this launch, then a rebind error.
    let foot = v
        .telemetry_off
        .iter()
        .map(|n| Line::from(text(*n, t.body)))
        .chain(
            v.rebind
                .error
                .iter()
                .map(|e| Line::from(text(e.as_str(), t.danger))),
        )
        .collect();
    b.done(v.params.wide, head, 0, foot, 0)
}

fn audio_screen(v: &View) -> (Screen, Vec<Cmd>) {
    let mut b = Rows::default();
    for fader in Fader::ALL {
        let level = v.audio.level(fader);
        b.add(
            Row::new(
                fader.label(),
                Kind::Slider {
                    frac: level.clamp(0.0, 1.0),
                    text: format!("{:.0}%", level * 100.0),
                },
            ),
            Cmd::Fader(fader),
        );
    }
    b.add(
        Row::new(
            "Mute (F8)",
            Kind::Choice {
                opts: vec![Opt::new("Off"), Opt::new("On")],
                cur: usize::from(v.audio.muted),
            },
        ),
        Cmd::Mute,
    );
    b.action("Reset defaults", UiAction::ResetAudio);
    b.action("Back", UiAction::BackToSettings);
    let head = vec![centered("AUDIO", v.theme.accent), Line::default()];
    b.done(v.params.wide, head, 0, vec![], 0)
}

fn look_screen(v: &View) -> (Screen, Vec<Cmd>) {
    let t = v.theme;
    let mut b = Rows::default();
    let hsv = v.hsv;
    let slider = |label: &str, frac: f32, shown: f32, unit: &str| {
        Row::new(
            label,
            Kind::Slider {
                frac: frac.clamp(0.0, 1.0),
                text: format!("{shown:.0}{unit}"),
            },
        )
    };
    b.add(slider("Hue", hsv.hue / 360.0, hsv.hue, ""), Cmd::Hsv(0));
    b.add(
        slider("Saturation", hsv.saturation, hsv.saturation * 100.0, "%"),
        Cmd::Hsv(1),
    );
    b.add(
        slider("Value", hsv.value, hsv.value * 100.0, "%"),
        Cmd::Hsv(2),
    );
    let swatches = PRESETS.map(|c| Opt::colored("██", Rgb::from_u32(c))).into();
    // A colour that is no preset leaves no swatch marked (`cur` out of range).
    let cur = PRESETS
        .iter()
        .position(|c| *c == v.look.color)
        .unwrap_or(usize::MAX);
    b.add(
        Row::new(
            "Colour",
            Kind::Choice {
                opts: swatches,
                cur,
            },
        ),
        Cmd::Preset,
    );
    let shapes = RiderShape::ALL.map(|s| Opt::new(s.label())).into();
    let cur = RiderShape::ALL
        .iter()
        .position(|s| *s == v.look.shape)
        .unwrap_or(0);
    b.add(
        Row::new("Shape", Kind::Choice { opts: shapes, cur }),
        Cmd::Shape,
    );
    b.action("Randomize", UiAction::RandomizeLook);
    b.action("Back", UiAction::BackToSettings);
    let head = vec![centered("RIDER LOOK", t.accent), Line::default()];
    b.done(v.params.wide, head, v.params.preview_rows, vec![], 0)
}

fn rooms_screen(v: &View) -> (Screen, Vec<Cmd>) {
    let t = v.theme;
    let mut head = vec![
        centered("SERVERS", t.accent),
        centered(v.config.base_url.as_str(), t.body),
    ];
    match v.browser.status {
        FetchStatus::Loading => head.push(centered("Loading rooms...", t.body)),
        FetchStatus::Loaded => {
            let count = v.browser.rows.len();
            let noun = if count == 1 { "room" } else { "rooms" };
            let line = match v.browser.last_updated {
                Some(updated) => format!(
                    "{count} {noun} - updated {:.0}s ago",
                    (v.now - updated).max(0.0)
                ),
                None => format!("{count} {noun}"),
            };
            head.push(centered(line, t.body));
        }
        FetchStatus::Failed => head.push(centered(
            v.browser.error.as_deref().unwrap_or("Room fetch failed."),
            t.danger,
        )),
    }
    if v.browser.status == FetchStatus::Loaded && v.rooms.iter().all(|row| row.is_local) {
        // Local-only rows mean either an empty manager or one holding just our
        // own server (deduped): say which, so registration reads as success.
        let empty = if v.browser.manager_total == 0 {
            "No rooms found. Start a server or check the manager URL."
        } else {
            "Your server is registered - it is listed below as Localhost."
        };
        head.push(centered(empty, t.body));
    }
    head.push(Line::default());

    let mut b = Rows::default();
    b.add(
        Row::action("Refresh").enabled(v.browser.status != FetchStatus::Loading),
        Cmd::Do(UiAction::Refresh),
    );
    b.action("Back", UiAction::Back);
    let mut start = 0;
    for row in v.rooms {
        let room = &row.room;
        let full = room.is_full();
        let bots = match room.bot_count {
            0 => String::new(),
            n => format!("+{n} bots"),
        };
        let label = format!(
            "{:<18.18} {:<6} {:>2}/{:<2} {:<9} {}:{}",
            room.display_name,
            if room.ranked { "RANKED" } else { "" },
            room.player_count,
            room.max_players,
            bots,
            room.host,
            row.play_port()
        );
        // Pinned local row reads as the default; connecting still takes one
        // explicit Enter. A room that cannot be joined stays selectable so its
        // reason shows under the list, but does nothing.
        let (reason, cmd) = match (&row.endpoint, &row.problem) {
            (_, Some(problem)) => (Some(problem.as_str()), Cmd::Inert),
            (None, None) => (Some("No address to connect to."), Cmd::Inert),
            (Some(_), None) if full => (Some("Room is full."), Cmd::Inert),
            (Some(_), None) if !v.activity.idle() => (Some("Not available now."), Cmd::Inert),
            (Some(endpoint), None) => (
                None,
                Cmd::Do(if room.ranked {
                    UiAction::ConnectRanked(endpoint.clone(), room.id.clone())
                } else {
                    UiAction::ConnectRoom(endpoint.clone())
                }),
            ),
        };
        let mut item = Row::action(label);
        item = match reason {
            Some(reason) => item.color(dimmed(t.body, t.panel_fill)).note(reason),
            None if row.is_local => item.color(t.accent),
            None => item,
        };
        if start == 0 && reason.is_none() {
            start = b.rows.len();
        }
        b.add(item, cmd);
    }
    b.done(v.params.wide, head, 0, vec![], start)
}

fn leaderboard_screen(v: &View) -> (Screen, Vec<Cmd>) {
    let t = v.theme;
    let standing = v.standing;
    let rating = standing.me.as_ref().map(|me| me.summary());
    let mut head = vec![
        centered("LEADERBOARD", t.accent),
        centered(
            rating
                .as_deref()
                .unwrap_or("Play a ranked server to get a rating."),
            t.body,
        ),
    ];
    if let Some(error) = &standing.error {
        head.push(centered(error.as_str(), t.danger));
    } else if standing.loading() {
        head.push(centered("Loading...", t.body));
    }
    head.push(Line::default());
    let mut b = Rows::default();
    b.add(
        Row::action("Refresh").enabled(!standing.loading()),
        Cmd::Do(UiAction::RefreshBoard),
    );
    b.action("Back", UiAction::Back);
    for row in &standing.board {
        let bot = if row.kind == "bot" { " (bot)" } else { "" };
        let label = format!(
            "#{:<3} {:>5.0}  {}{bot}",
            row.rank, row.rating, row.display_name
        );
        b.add(Row::action(label).color(t.body), Cmd::Inert);
    }
    b.done(v.params.narrow, head, 0, vec![], 0)
}

/// The change an [`Act`] on row `cmd` asks for.
fn resolve(cmd: &Cmd, act: Act, hsv: Hsva) -> UiAction {
    match (cmd, act) {
        (Cmd::Do(action), Act::Press(..)) => action.clone(),
        (Cmd::Keys(side), Act::Press(_, chip)) => UiAction::StartCapture(*side, chip),
        (Cmd::Keys(side), Act::Remove(_, chip)) => UiAction::RemoveKey(*side, chip),
        (Cmd::Theme, Act::Pick(_, k)) => UiAction::SetTheme(ThemeId::ALL[k]),
        (Cmd::Effects, Act::Pick(_, k)) => UiAction::SetEffects(k == 1),
        (Cmd::CameraRotation, Act::Pick(_, k)) => UiAction::SetCameraRotation(k == 1),
        (Cmd::InterfaceScale, Act::Pick(_, k)) => {
            UiAction::SetInterfaceScale(InterfaceScale::ALL[k])
        }
        (Cmd::Overlay, Act::Pick(_, k)) => UiAction::SetOverlay(OverlayLevel::ALL[k]),
        (Cmd::Telemetry, Act::Pick(_, k)) => UiAction::SetTelemetry(k == 1),
        (Cmd::Fader(fader), Act::Slide(_, f)) => UiAction::SetFader(*fader, f),
        (Cmd::Mute, Act::Pick(_, k)) => UiAction::SetMute(k == 1),
        (Cmd::Preset, Act::Pick(_, k)) => UiAction::SetLookColor(PRESETS[k]),
        (Cmd::Shape, Act::Pick(_, k)) => UiAction::SetLookShape(RiderShape::ALL[k]),
        (Cmd::Hsv(part), Act::Slide(_, f)) => {
            let mut hsv = hsv;
            match part {
                0 => hsv.hue = f * 360.0,
                1 => hsv.saturation = f,
                _ => hsv.value = f,
            }
            UiAction::SetLookHsv(hsv)
        }
        _ => UiAction::None,
    }
}

fn pack(hsv: Hsva) -> u32 {
    let [r, g, b, _] = Srgba::from(hsv).to_u8_array();
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// The colour as hue, saturation and value. The sliders keep their own copy,
/// because a grey or black colour has no hue to give back: it is only taken
/// from the colour when something else (a swatch, Randomize) changed it.
fn sync_hsv(kept: &mut Option<Hsva>, color: u32) -> Hsva {
    match kept {
        Some(hsv) if pack(*hsv) == color => *hsv,
        _ => {
            let [r, g, b] = [16, 8, 0].map(|shift| (color >> shift & 0xFF) as u8);
            *kept.insert(Hsva::from(Srgba::rgb_u8(r, g, b)))
        }
    }
}

/// A typed key into the name: `true` when it ends the edit.
fn type_into(name: &mut String, key: &Key, typed: Option<&str>) -> bool {
    match key {
        Key::Enter => return true,
        Key::Backspace => {
            name.pop();
        }
        _ => {
            for c in typed.unwrap_or_default().chars() {
                if !c.is_control() && name.chars().count() < MAX_NAME_CHARS {
                    name.push(c);
                }
            }
        }
    }
    false
}

fn nav_of(key: &Key) -> Option<Nav> {
    Some(match key {
        Key::ArrowUp => Nav::Up,
        Key::ArrowDown => Nav::Down,
        Key::ArrowLeft => Nav::Left,
        Key::ArrowRight => Nav::Right,
        Key::Enter => Nav::Enter,
        Key::Delete | Key::Backspace => Nav::Delete,
        _ => return None,
    })
}

/// The state the menu reads and changes (grouped to stay under Bevy's system
/// parameter limit).
#[derive(SystemParam)]
pub struct Ctx<'w> {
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
    audio: ResMut<'w, AudioSettings>,
    export: Option<Res<'w, TelemetryExport>>,
    look: ResMut<'w, Look>,
    browser: ResMut<'w, BrowserState>,
    config: Res<'w, ManagerConfig>,
    servers: Res<'w, LocalServers>,
    host: ResMut<'w, HostState>,
    rate: Option<Res<'w, shared::TickRate>>,
    tutorial: Res<'w, TutorialState>,
    local: Option<Res<'w, LocalKind>>,
    ranked: ResMut<'w, RankedJoin>,
    standing: ResMut<'w, Standing>,
    accounts: Res<'w, Accounts>,
    params: Res<'w, MenuParams>,
}

/// A menu moment that makes a sound (`audio` turns it into a cue).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiSound {
    /// The selection moved (keys or hover).
    Move,
    /// An action row was applied.
    Confirm,
    /// One screen back, or a cancel.
    Back,
    /// A choice was picked.
    Toggle,
}

/// What `menu_frame` remembers between frames.
#[derive(Default)]
pub struct Memory {
    /// The screen the selection belongs to; `None` while the menu is closed.
    screen: Option<MenuScreen>,
    hsv: Option<Hsva>,
    /// A rebind capture was on last frame, so this frame's keys were its own.
    capturing: bool,
    /// Where the title effect runs; it restarts when the title moves.
    title: Option<ratatui::layout::Rect>,
}

impl Ctx<'_> {
    fn activity(&self) -> Activity {
        Activity {
            phase: self.session.phase(),
            local: self.local.as_deref().copied(),
            queued: self.ranked.busy(),
        }
    }

    fn build(&self, screen: MenuScreen, hsv: &mut Option<Hsva>, now: f64) -> (Screen, Vec<Cmd>) {
        let rooms = if screen == MenuScreen::Rooms {
            browser::merge_rows(browser::local_rows(&self.servers), &self.browser.rows)
        } else {
            Vec::new()
        };
        let host = self.host.view().panel();
        let view = View {
            theme: &self.theme,
            activity: self.activity(),
            status: &self.session.status,
            name: &self.name.0,
            host: &host,
            tutorial_error: self.tutorial.error(),
            standing: &self.standing,
            browser: &self.browser,
            rooms: &rooms,
            config: &self.config,
            effects: self.fx.enabled,
            camera_rotation: self.camera.rotate,
            interface: *self.interface,
            overlay: *self.overlay,
            telemetry: self.telemetry.0,
            audio: *self.audio,
            telemetry_off: self
                .export
                .as_deref()
                .and_then(TelemetryExport::off_reason)
                .map(OffReason::note),
            bindings: &self.bindings,
            rebind: &self.rebind,
            look: *self.look,
            hsv: sync_hsv(hsv, self.look.color),
            now,
            params: *self.params,
        };
        build(screen, &view)
    }
}

/// Keys, pointer and drawing of the open menu.
// Bevy injects each resource as its own parameter; the count is structural.
pub fn menu_frame(
    mut commands: Commands,
    mut menu: ResMut<MenuState>,
    mut ctx: Ctx,
    mut focus: ResMut<Focus>,
    mut tui: ResMut<Tui>,
    mut fx: ResMut<Effects>,
    mut key_events: MessageReader<KeyboardInput>,
    mouse: Res<ButtonInput<MouseButton>>,
    touches: Res<Touches>,
    egui: Option<Res<EguiWantsInput>>,
    window: Query<&Window, With<PrimaryWindow>>,
    time: Res<Time<Real>>,
    mut auto: Option<ResMut<AutoConnect>>,
    mut memory: Local<Memory>,
    mut sounds: MessageWriter<UiSound>,
) {
    // Read even when closed, so old keys do not pile up for the next opening.
    let events: Vec<KeyboardInput> = key_events.read().cloned().collect();
    // An edit that ended on a blank name (Enter, Escape, a click away, the
    // menu closing) gets a new random one.
    if !focus.editing && ctx.name.is_blank() {
        *ctx.name = PlayerName::default();
    }
    focus.hole = None;
    focus.params = *ctx.params;
    if !menu.open {
        if memory.title.take().is_some() {
            fx.stop(Slot::Title);
        }
        memory.screen = None;
        memory.capturing = false;
        focus.editing = false;
        // Keep the cursor current, so the first open frame is not "movement".
        focus.cursor = window
            .single()
            .ok()
            .and_then(|w| w.cursor_position().map(|p| p * w.scale_factor()));
        return;
    }
    let now = time.elapsed_secs_f64();
    let Memory {
        screen: seen,
        hsv,
        capturing,
        title,
    } = &mut *memory;
    let (screen, cmds) = ctx.build(menu.screen, hsv, now);
    if *seen != Some(menu.screen) {
        focus.reset(screen.start);
        *seen = Some(menu.screen);
        fx.start(Slot::Screen, tui.area());
    }
    focus.settle(&screen.rows);
    if !ctx.activity().idle() {
        focus.editing = false;
    }
    let was = (focus.sel, focus.chip);

    let mut acts = Vec::new();
    // The key that ends a rebind capture is that capture's, not the menu's.
    if !(ctx.rebind.capturing.is_some() || *capturing) {
        for ev in events.iter().filter(|e| e.state.is_pressed()) {
            if focus.editing {
                let mut name = ctx.name.0.clone();
                if type_into(&mut name, &ev.logical_key, ev.text.as_deref()) {
                    focus.editing = false;
                }
                if name != ctx.name.0 {
                    ctx.name.0 = name;
                }
            } else if let Some(nav) = nav_of(&ev.logical_key) {
                if !(ev.repeat && nav == Nav::Enter) {
                    acts.push(focus.key(&screen.rows, nav));
                }
            } else if let Some(typed) = ev
                .text
                .as_deref()
                .filter(|t| t.chars().all(|c| !c.is_control()))
            {
                // A printable key on the name field starts the edit.
                let on_text = screen
                    .rows
                    .get(focus.sel)
                    .is_some_and(|r| r.enabled && matches!(r.kind, Kind::Text { .. }));
                if on_text && !typed.is_empty() {
                    focus.editing = true;
                    let mut name = ctx.name.0.clone();
                    type_into(&mut name, &ev.logical_key, Some(typed));
                    if name != ctx.name.0 {
                        ctx.name.0 = name;
                    }
                }
            }
        }
    }

    if let Ok(window) = window.single() {
        let tap = touches.iter_just_pressed().next().map(|t| t.position());
        let cursor = tap
            .or(window.cursor_position())
            .map(|p| p * window.scale_factor());
        let moved = cursor != focus.cursor;
        focus.cursor = cursor;
        // The absorb clears clicks, not the cursor: hovering an egui window
        // must not move the selection under it.
        if !egui.is_some_and(|e| e.wants_pointer_input()) {
            let click = mouse.just_pressed(MouseButton::Left) || tap.is_some();
            let held = mouse.pressed(MouseButton::Left);
            let cell = cursor.and_then(|px| tui.cell_at(px));
            acts.push(focus.pointer(&screen.rows, cell, moved, click, held));
        }
    }

    for act in acts {
        let Some(cmd) = act.row().and_then(|row| cmds.get(row)) else {
            continue;
        };
        let action = resolve(cmd, act, sync_hsv(hsv, ctx.look.color));
        if action.is_none() {
            continue;
        }
        // Whatever the player does by hand takes over from CITRONAD_AUTOCONNECT.
        if let Some(auto) = auto.as_mut() {
            auto.disarm();
        }
        let before = menu.screen;
        sounds.write_batch(action.sound());
        apply(action, &mut ctx, &mut menu, &mut commands, hsv, now);
        if menu.screen != before || !menu.open {
            break;
        }
    }

    *capturing = ctx.rebind.capturing.is_some();
    if !menu.open {
        return;
    }
    if (focus.sel, focus.chip) != was {
        sounds.write(UiSound::Move);
    }
    let (screen, _) = ctx.build(menu.screen, hsv, now);
    if *seen != Some(menu.screen) {
        focus.reset(screen.start);
        *seen = Some(menu.screen);
        fx.start(Slot::Screen, tui.area());
    }
    focus.settle(&screen.rows);
    let blink = ((now * 4.0) as u64).is_multiple_of(2);
    draw_screen(&mut tui.buf, &ctx.theme, &screen, &mut focus, blink);
    if focus.title != *title {
        *title = focus.title;
        match *title {
            Some(at) => fx.start(Slot::Title, at),
            None => fx.stop(Slot::Title),
        }
    }
}

fn apply(
    action: UiAction,
    ctx: &mut Ctx,
    menu: &mut MenuState,
    commands: &mut Commands,
    hsv: &mut Option<Hsva>,
    now: f64,
) {
    // The rows are off when these fail; the checks guard a same-frame change.
    let activity = ctx.activity();
    let (idle, local_ok) = (activity.idle(), activity.can_play_local());
    // An action taken while the field is still blank (a click on Play).
    if ctx.name.is_blank() {
        *ctx.name = PlayerName::default();
    }
    let join_name = sanitize_name(&ctx.name.0);
    match action {
        UiAction::None => {}
        UiAction::CancelConnect => {
            menu.block_this_frame = true;
            ctx.session.disconnect(IDLE_STATUS);
        }
        UiAction::Disconnect => {
            menu.block_this_frame = true;
            ctx.session.disconnect("Disconnected from server.");
        }
        UiAction::Quit => ctx.session.request_quit(now),
        UiAction::GotoSettings => menu.screen = MenuScreen::Settings,
        UiAction::GotoRooms => {
            menu.screen = MenuScreen::Rooms;
            ctx.browser.request_refresh(&ctx.config);
        }
        UiAction::GotoLeaderboard => menu.screen = MenuScreen::Leaderboard,
        UiAction::RefreshBoard => ctx.standing.refresh(&ctx.config, &ctx.accounts),
        UiAction::Refresh => ctx.browser.request_refresh(&ctx.config),
        UiAction::ConnectRoom(endpoint) => {
            if idle {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                ctx.session.connect(endpoint, &join_name, now, commands);
            }
        }
        UiAction::Host(HostAction::Start) => {
            let hz = ctx
                .rate
                .as_deref()
                .map_or(shared::TICK_HZ, |rate| rate.hz());
            ctx.host.start(hz);
        }
        UiAction::Host(HostAction::Stop) => ctx.host.stop(&mut ctx.session),
        UiAction::JoinMine(port) => {
            if idle {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                ctx.host.joined_own();
                let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
                ctx.session.connect(addr, &join_name, now, commands);
            }
        }
        UiAction::Tutorial => {
            if local_ok {
                menu.block_this_frame = true;
                let hz = ctx
                    .rate
                    .as_deref()
                    .map_or(shared::TICK_HZ, |rate| rate.hz());
                // Queued; the menu closes once the game is on screen.
                TutorialState::start(commands, hz);
            }
        }
        UiAction::Practice => {
            if local_ok {
                menu.block_this_frame = true;
                let hz = ctx
                    .rate
                    .as_deref()
                    .map_or(shared::TICK_HZ, |rate| rate.hz());
                TutorialState::start_practice(commands, hz);
            }
        }
        UiAction::LeaveQueue => {
            ctx.ranked.cancel();
            ctx.session.status = IDLE_STATUS.into();
        }
        UiAction::LeaveLocal => {
            menu.screen = MenuScreen::Main;
            commands.queue(crate::local::stop_if_running);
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
        UiAction::PlayRanked => {
            if idle {
                menu.block_this_frame = true;
                // After a refusal (full, bad ticket), ask for a different room.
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
        UiAction::Back => menu.screen = MenuScreen::Main,
        UiAction::GotoLook => menu.screen = MenuScreen::Look,
        UiAction::GotoAudio => menu.screen = MenuScreen::Audio,
        UiAction::BackToSettings => menu.screen = MenuScreen::Settings,
        // Equality guards: a write marks `Look` changed, which sends and saves.
        UiAction::SetLookColor(color) => {
            ctx.look.set_if_neq(Look { color, ..*ctx.look });
        }
        UiAction::SetLookHsv(next) => {
            *hsv = Some(next);
            let color = pack(next);
            ctx.look.set_if_neq(Look { color, ..*ctx.look });
        }
        UiAction::SetLookShape(shape) => {
            ctx.look.set_if_neq(Look { shape, ..*ctx.look });
        }
        UiAction::RandomizeLook => {
            ctx.look.set_if_neq(random_look());
        }
        UiAction::StartCapture(side, index) => {
            ctx.rebind.capturing = Some((side, index));
            ctx.rebind.error = None;
        }
        UiAction::RemoveKey(side, index) => {
            ctx.rebind.error = ctx
                .bindings
                .remove_key(side, index)
                .err()
                .map(str::to_owned);
        }
        UiAction::SetTheme(id) => {
            // Skip a re-pick of the active theme: replacing the resource would
            // re-apply the world style and rewrite the config for nothing.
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
        // A re-pick of the active value must not rewrite the config.
        UiAction::SetInterfaceScale(scale) => {
            ctx.interface.set_if_neq(scale);
        }
        UiAction::SetOverlay(level) => {
            ctx.overlay.set_if_neq(level);
        }
        UiAction::SetTelemetry(on) => {
            ctx.telemetry.set_if_neq(TelemetryChoice(on));
        }
        UiAction::SetFader(fader, level) => {
            if ctx.audio.level(fader) != level {
                ctx.audio.set_level(fader, level);
            }
        }
        UiAction::SetMute(muted) => {
            if ctx.audio.muted != muted {
                ctx.audio.muted = muted;
            }
        }
        UiAction::OpenPrivacy => {
            if let Err(e) = webbrowser::open(PRIVACY_URL) {
                warn!("could not open {PRIVACY_URL}: {e}");
            }
        }
        UiAction::ResetSettings => {
            ctx.bindings.reset();
            ctx.rebind.capturing = None;
            ctx.rebind.error = None;
            // Through the setters, so a value already at its default is not
            // rewritten (and the config not saved for nothing).
            for reset in [
                UiAction::SetTheme(ThemeId::default()),
                UiAction::SetEffects(FxSettings::default().enabled),
                UiAction::SetCameraRotation(CameraSettings::default().rotate),
                UiAction::SetInterfaceScale(InterfaceScale::default()),
                UiAction::SetOverlay(OverlayLevel::default()),
                UiAction::SetTelemetry(TelemetryChoice::default().0),
            ] {
                apply(reset, ctx, menu, commands, hsv, now);
            }
        }
        UiAction::ResetAudio => {
            let defaults = AudioSettings::default();
            for fader in Fader::ALL {
                apply(
                    UiAction::SetFader(fader, defaults.level(fader)),
                    ctx,
                    menu,
                    commands,
                    hsv,
                    now,
                );
            }
            apply(
                UiAction::SetMute(defaults.muted),
                ctx,
                menu,
                commands,
                hsv,
                now,
            );
        }
    }
}

/// Marks everything of the look preview: its camera, rider and trail. They
/// exist while the Look screen has its empty window.
#[derive(Component)]
struct LookPreview;
#[derive(Component)]
struct PreviewRider;
#[derive(Component)]
struct PreviewTrail;

/// Trail samples behind the preview rider, and the time between them (s).
const PREVIEW_TRAIL_POINTS: usize = 56;
const PREVIEW_TRAIL_STEP: f32 = 0.035;
/// World units the preview camera sees vertically at the origin.
const PREVIEW_VIEW_HEIGHT: f32 = 105.0;

/// Position and unit heading of the preview rider at time `t` (seconds) in a
/// y-up frame centred on the preview window: a figure eight of half-width and
/// half-height `r`, so it turns both ways. Client render only, hence the trig.
fn preview_pose(t: f32, r: Vec2) -> (Vec2, Vec2) {
    let position = Vec2::new(r.x * t.sin(), r.y * (2.0 * t).sin());
    // Derivative of the path; never zero (cos t and cos 2t share no root).
    let heading = Vec2::new(r.x * t.cos(), 2.0 * r.y * (2.0 * t).cos()).normalize();
    (position, heading)
}

/// Keep the preview's camera on the Look screen's empty window: spawn it (with
/// the rider and the trail) when the window appears, follow its pixels, and
/// despawn everything when it is gone.
fn look_preview_scene(
    mut commands: Commands,
    focus: Res<Focus>,
    tui: Res<Tui>,
    params: Res<MenuParams>,
    camera_params: Res<CameraParams>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut trails: ResMut<Assets<TrailMaterial>>,
    style: Res<TrailParams>,
    mut cameras: Query<(&mut Camera, &mut Transform, &mut Projection), With<LookPreview>>,
    preview: Query<Entity, With<LookPreview>>,
) {
    let hole = focus
        .hole
        .and_then(|hole| tui.pixel_rect(hole))
        .filter(|(_, size)| size.x > 0 && size.y > 0);
    let Some((position, size)) = hole else {
        for entity in &preview {
            commands.entity(entity).despawn();
        }
        return;
    };
    let viewport = Viewport {
        physical_position: position,
        physical_size: size,
        ..default()
    };
    // The game's camera, seen from the preview's height.
    let view = CameraParams {
        view_height: params.preview_view_height,
        ..camera_params.clone()
    };
    if let Ok((mut camera, mut at, mut lens)) = cameras.single_mut() {
        if params.is_changed() || camera_params.is_changed() {
            *at = view.place(Vec2::ZERO, 0.0);
            *lens = projection(&view);
        }
        let same = camera
            .viewport
            .as_ref()
            .is_some_and(|v| v.physical_position == position && v.physical_size == size);
        if !same {
            camera.viewport = Some(viewport);
        }
        return;
    }
    let layer = RenderLayers::layer(LOOK_LAYER);
    commands.spawn((
        LookPreview,
        UiCamera,
        Camera3d::default(),
        projection(&view),
        Camera {
            order: 2,
            clear_color: ClearColorConfig::None,
            viewport: Some(viewport),
            ..default()
        },
        // Exact rider colors, as in the world.
        Tonemapping::None,
        view.place(Vec2::ZERO, 0.0),
        layer.clone(),
    ));
    commands.spawn((
        LookPreview,
        PreviewRider,
        Mesh3d(Handle::default()),
        MeshMaterial3d(materials.add(StandardMaterial {
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            ..default()
        })),
        layer.clone(),
    ));
    commands.spawn((
        LookPreview,
        PreviewTrail,
        Mesh3d(meshes.add(wall::empty_mesh())),
        MeshMaterial3d(trails.add(trail::material(Color::BLACK, &style))),
        layer,
    ));
}

/// The moving preview: the chosen shape on a short trail, in the preview's
/// own frame (origin at the window centre, world units).
fn animate_look_preview(
    look: Res<Look>,
    params: Res<MenuParams>,
    rider_look: Res<RiderLookParams>,
    shapes: Res<RiderMeshes>,
    time: Res<Time<Real>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut trails: ResMut<Assets<TrailMaterial>>,
    style: Res<TrailParams>,
    cameras: Query<&Camera, With<LookPreview>>,
    mut rider: Query<
        (
            &mut Mesh3d,
            &MeshMaterial3d<StandardMaterial>,
            &mut Transform,
        ),
        (With<PreviewRider>, Without<PreviewTrail>),
    >,
    trail: Query<
        (&Mesh3d, &MeshMaterial3d<TrailMaterial>),
        (With<PreviewTrail>, Without<PreviewRider>),
    >,
) {
    let (Ok(camera), Ok((mut mesh, material, mut at)), Ok((trail_mesh, trail_material))) =
        (cameras.single(), rider.single_mut(), trail.single())
    else {
        return;
    };
    let Some(size) = camera.physical_viewport_size() else {
        return;
    };
    let aspect = size.x as f32 / size.y as f32;
    let r = Vec2::new(0.4 * aspect, 0.3) * params.preview_view_height;
    let color = Rgb::from_u32(look.color).bevy();
    let t = time.elapsed_secs();

    let shape = shapes.get(look.shape);
    if mesh.0 != *shape {
        mesh.0 = shape.clone();
    }
    rider::recolor(&mut materials, &material.0, color);
    let (position, heading) = preview_pose(t, r);
    *at = rider::placed(position, heading, &rider_look);

    trail::restyle(&mut trails, &trail_material.0, color, &style);
    let mut boxes = wall::Boxes::default();
    boxes.polyline(
        (0..params.preview_trail_points)
            .map(|k| preview_pose(t - k as f32 * params.preview_trail_step, r).0),
        0.0,
        rider_look.trail_height,
        rider_look.trail_thickness,
    );
    if let Some(mut mesh) = meshes.get_mut(&trail_mesh.0) {
        boxes.write(&mut mesh);
    }
}

/// The menu closing over a game and opening when it leaves: the part of the
/// menu a headless client (`nettest`) needs too.
pub fn add_menu_follow(app: &mut App) {
    app.add_systems(OnEnter(OnScreen::Game), close_over_game);
    app.add_systems(OnExit(OnScreen::Game), open_on_main);
}

pub fn add_menu(app: &mut App) {
    app.init_resource::<Focus>();
    app.init_resource::<MenuParams>();
    app.add_message::<UiSound>();
    add_menu_follow(app);
    app.add_systems(
        Update,
        (
            // Last of the grid's draws: it wipes them while the menu is open.
            menu_frame.after(crate::render::death::draw_death),
            (look_preview_scene, animate_look_preview)
                .chain()
                .after(menu_frame),
        )
            .in_set(TuiSet::Draw),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn test_world() -> World {
        let mut world = World::new();
        world.insert_resource(MenuState {
            open: false,
            block_this_frame: false,
            screen: MenuScreen::Main,
        });
        world.init_resource::<Session>();
        world.init_resource::<RebindState>();
        world.init_resource::<ChatState>();
        world.init_resource::<Focus>();
        world.init_resource::<Messages<UiSound>>();
        world.init_resource::<Time<Real>>();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.insert_resource(PendingInput(
            [crate::input::keyboard::PendingPress {
                direction: shared::protocol::TurnDirection::Left,
                generation: 0,
            }]
            .into(),
        ));
        world
    }

    /// Escape pressed in the given menu state and phase.
    fn escape(open: bool, screen: MenuScreen, phase: ConnectionPhase) -> MenuState {
        let mut world = test_world();
        world.resource_mut::<Session>().force_phase(phase);
        *world.resource_mut::<MenuState>() = MenuState {
            open,
            block_this_frame: false,
            screen,
        };
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        world.remove_resource::<MenuState>().unwrap()
    }

    #[test]
    fn escape_clears_queue_and_captures_the_closing_frame() {
        let mut world = test_world();
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(world.resource::<MenuState>().open);
        assert!(world.resource::<PendingInput>().0.is_empty());
        world.run_system_once(begin_input_frame).unwrap();
        world.run_system_once(menu_controls).unwrap();
        assert!(!world.resource::<MenuState>().open);
        assert!(world.resource::<MenuState>().captures_input());
        world.run_system_once(begin_input_frame).unwrap();
        assert!(!world.resource::<MenuState>().captures_input());
    }

    #[test]
    fn escape_goes_back_one_screen_everywhere() {
        for phase in [ConnectionPhase::Playing, ConnectionPhase::Offline] {
            for screen in [
                MenuScreen::Settings,
                MenuScreen::Rooms,
                MenuScreen::Leaderboard,
            ] {
                let menu = escape(true, screen, phase);
                assert!(menu.open, "{screen:?} stays open");
                assert_eq!(menu.screen, MenuScreen::Main);
            }
            for screen in [MenuScreen::Look, MenuScreen::Audio] {
                let menu = escape(true, screen, phase);
                assert!(menu.open, "stays open");
                assert_eq!(menu.screen, MenuScreen::Settings);
            }
        }
    }

    #[test]
    fn escape_at_the_main_screen_closes_the_menu_only_during_a_match() {
        let menu = escape(true, MenuScreen::Main, ConnectionPhase::Playing);
        assert!(!menu.open);
        assert!(menu.captures_input(), "the closing frame stays captured");
        for phase in [ConnectionPhase::Offline, ConnectionPhase::Connecting] {
            assert!(escape(true, MenuScreen::Main, phase).open);
        }
    }

    #[test]
    fn escape_opens_a_closed_menu_on_the_main_screen() {
        let menu = escape(false, MenuScreen::Look, ConnectionPhase::Playing);
        assert!(menu.open);
        assert_eq!(menu.screen, MenuScreen::Main);
    }

    #[test]
    fn escape_ends_a_text_edit_instead_of_leaving_the_screen() {
        let mut world = test_world();
        world.resource_mut::<MenuState>().open = true;
        world.resource_mut::<MenuState>().screen = MenuScreen::Settings;
        world.resource_mut::<Focus>().editing = true;
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(!world.resource::<Focus>().editing);
        assert_eq!(world.resource::<MenuState>().screen, MenuScreen::Settings);
    }

    #[test]
    fn preview_rider_stays_in_bounds_facing_its_direction_of_travel() {
        let r = Vec2::new(140.0, 45.0);
        let mut previous = preview_pose(0.0, r).0;
        for i in 1..400 {
            let t = i as f32 * 0.02;
            let (position, heading) = preview_pose(t, r);
            assert!((heading.length() - 1.0).abs() < 1e-4);
            assert!(position.x.abs() <= r.x && position.y.abs() <= r.y);
            assert!((position - previous).dot(heading) > 0.0, "t = {t}");
            previous = position;
        }
    }

    #[test]
    fn escape_cannot_hide_disconnected_menu() {
        let mut world = test_world();
        world.insert_resource(MenuState::default());
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(world.resource::<MenuState>().open);
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Offline
        );
    }

    #[test]
    fn escape_cancels_capture_instead_of_toggling() {
        let mut world = test_world();
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        world.resource_mut::<RebindState>().capturing = Some((KeyAction::Left, 0));
        world.resource_mut::<RebindState>().error = Some("Key is already bound".into());
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(world.resource::<RebindState>().capturing.is_none());
        assert!(world.resource::<RebindState>().error.is_none());
        assert!(!world.resource::<MenuState>().open);
        assert!(world.resource::<MenuState>().captures_input());
    }

    /// A screen over default state, for the row tests.
    fn built(
        screen: MenuScreen,
        phase: ConnectionPhase,
        rebind: RebindState,
    ) -> (Screen, Vec<Cmd>) {
        let activity = Activity {
            phase,
            ..Activity::default()
        };
        built_with(screen, activity, rebind)
    }

    fn built_with(
        screen: MenuScreen,
        activity: Activity,
        rebind: RebindState,
    ) -> (Screen, Vec<Cmd>) {
        let theme = Theme::default();
        let host = HostPanel {
            caption: "Host a server",
            action: Some(HostAction::Start),
            join_port: None,
            line: None,
        };
        let (standing, browser, config) = (
            Standing::default(),
            BrowserState::default(),
            ManagerConfig::new("http://manager"),
        );
        let bindings = TurnBindings::default();
        let view = View {
            theme: &theme,
            activity,
            status: "",
            name: "jh",
            host: &host,
            tutorial_error: None,
            standing: &standing,
            browser: &browser,
            rooms: &[],
            config: &config,
            effects: true,
            camera_rotation: false,
            interface: InterfaceScale::default(),
            overlay: OverlayLevel::Off,
            telemetry: true,
            audio: AudioSettings::default(),
            telemetry_off: None,
            bindings: &bindings,
            rebind: &rebind,
            look: Look::default(),
            hsv: Hsva::new(120.0, 1.0, 1.0, 1.0),
            now: 0.0,
            params: MenuParams::default(),
        };
        build(screen, &view)
    }

    fn labels(screen: &Screen) -> Vec<&str> {
        screen.rows.iter().map(|r| r.label.as_str()).collect()
    }

    /// The main screen in `activity`: each entry's label, whether it is on,
    /// and the entry the screen starts on.
    fn main_in(activity: Activity) -> (Vec<(String, bool)>, Vec<Cmd>, String) {
        let (screen, cmds) = built_with(MenuScreen::Main, activity, RebindState::default());
        let rows: Vec<_> = screen
            .rows
            .iter()
            .map(|r| (r.label.clone(), r.enabled))
            .collect();
        let start = rows[screen.start].0.clone();
        (rows, cmds, start)
    }

    fn on(rows: &[(String, bool)], label: &str) -> bool {
        rows.iter().find(|(l, _)| l == label).expect(label).1
    }

    #[test]
    fn the_main_screen_shows_every_entry_and_dims_the_ones_that_cannot_act() {
        let idle = Activity::default();
        let playing = Activity {
            phase: ConnectionPhase::Playing,
            ..idle
        };
        let connecting = Activity {
            phase: ConnectionPhase::Connecting,
            ..idle
        };
        let closing = Activity {
            phase: ConnectionPhase::Disconnecting,
            ..idle
        };
        let practice = Activity {
            local: Some(LocalKind::Practice),
            ..idle
        };
        let queued = Activity {
            queued: true,
            ..idle
        };
        let queued_in_practice = Activity {
            queued: true,
            ..practice
        };
        let all = [
            idle,
            playing,
            connecting,
            closing,
            practice,
            queued,
            queued_in_practice,
        ];
        let (labels, ..) = main_in(idle);
        for activity in all {
            let (rows, ..) = main_in(activity);
            let same: Vec<_> = rows.iter().map(|(l, _)| l).collect();
            assert_eq!(same, labels.iter().map(|(l, _)| l).collect::<Vec<_>>());
        }

        // (activity, name and ranked on, tutorial and practice on, leave does)
        let cases = [
            (idle, true, true, None),
            (playing, false, false, Some("Disconnect")),
            (connecting, false, false, Some("CancelConnect")),
            (closing, false, false, None),
            (practice, false, false, Some("LeaveLocal")),
            (queued, false, true, Some("LeaveQueue")),
            (queued_in_practice, false, false, Some("LeaveLocal")),
        ];
        for (activity, online, local, leave) in cases {
            let (rows, cmds, _) = main_in(activity);
            assert_eq!(on(&rows, "Name"), online, "{activity:?}");
            assert_eq!(on(&rows, "Play (ranked)"), online, "{activity:?}");
            assert_eq!(on(&rows, "Tutorial"), local, "{activity:?}");
            assert_eq!(on(&rows, "Practice"), local, "{activity:?}");
            assert!(on(&rows, "Server browser"));
            let at = rows.iter().position(|(l, _)| l == "Leave").unwrap();
            assert_eq!(rows[at].1, leave.is_some(), "{activity:?}");
            let does = match &cmds[at] {
                Cmd::Do(UiAction::Disconnect) => Some("Disconnect"),
                Cmd::Do(UiAction::CancelConnect) => Some("CancelConnect"),
                Cmd::Do(UiAction::LeaveLocal) => Some("LeaveLocal"),
                Cmd::Do(UiAction::LeaveQueue) => Some("LeaveQueue"),
                _ => None,
            };
            assert_eq!(does, leave, "{activity:?}");
        }
        assert!(
            on(&main_in(practice).0, "Host a server"),
            "hosting does not wait for a local game"
        );
    }

    #[test]
    fn the_main_screen_starts_where_enter_is_safe() {
        assert_eq!(main_in(Activity::default()).2, "Play (ranked)");
        let queued = Activity {
            queued: true,
            ..Activity::default()
        };
        assert_eq!(main_in(queued).2, "Leave", "cancel is one key away");
        let practice = Activity {
            local: Some(LocalKind::Practice),
            ..Activity::default()
        };
        assert_eq!(
            main_in(practice).2,
            "Server browser",
            "over a game, Escape then Enter must not leave"
        );
    }

    #[test]
    fn the_menu_closes_when_a_game_comes_on_screen_and_opens_on_main_when_it_leaves() {
        let mut app = App::new();
        app.add_plugins(bevy::state::app::StatesPlugin);
        app.init_state::<OnScreen>();
        app.insert_resource(MenuState {
            open: true,
            block_this_frame: false,
            screen: MenuScreen::Settings,
        });
        add_menu_follow(&mut app);
        let show = |app: &mut App, state| {
            app.world_mut()
                .resource_mut::<NextState<OnScreen>>()
                .set(state);
            app.update();
        };
        show(&mut app, OnScreen::Game);
        let menu = app.world().resource::<MenuState>();
        assert!(!menu.open && menu.block_this_frame);
        // The player opens the menu over the game and goes to Settings.
        app.world_mut().resource_mut::<MenuState>().open = true;
        show(&mut app, OnScreen::Nothing);
        let menu = app.world().resource::<MenuState>();
        assert!(menu.open);
        assert_eq!(menu.screen, MenuScreen::Main);
    }

    #[test]
    fn the_tutorial_row_is_offered_offline_on_every_target() {
        let (offline, cmds) = built(
            MenuScreen::Main,
            ConnectionPhase::Offline,
            RebindState::default(),
        );
        let at = labels(&offline)
            .iter()
            .position(|l| *l == "Tutorial")
            .expect("a Tutorial row");
        assert!(matches!(cmds[at], Cmd::Do(UiAction::Tutorial)));
        let at = labels(&offline)
            .iter()
            .position(|l| *l == "Practice")
            .expect("a Practice row");
        assert!(matches!(cmds[at], Cmd::Do(UiAction::Practice)));
    }

    #[test]
    fn escape_at_the_main_screen_closes_the_menu_in_local_play() {
        let mut world = test_world();
        world.insert_resource(State::new(crate::play::PlayMode::Local));
        world.resource_mut::<MenuState>().open = true;
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(!world.resource::<MenuState>().open);
        assert!(world.resource::<MenuState>().captures_input());
    }

    #[test]
    fn key_chips_end_with_a_plus_until_the_side_is_full() {
        let capturing = RebindState {
            capturing: Some((KeyAction::Right, 1)),
            error: None,
        };
        let (settings, cmds) = built(MenuScreen::Settings, ConnectionPhase::Offline, capturing);
        let texts = |row: &Row| match &row.kind {
            Kind::Chips { chips, keys } => (
                chips.iter().map(|c| c.text.clone()).collect::<Vec<_>>(),
                *keys,
            ),
            _ => panic!("a chip row"),
        };
        let row = |side| {
            let at = cmds
                .iter()
                .position(|c| matches!(c, Cmd::Keys(s) if *s == side))
                .unwrap();
            texts(&settings.rows[at])
        };
        let (left, keys) = row(KeyAction::Left);
        assert_eq!((left.len(), keys), (5, 4), "four keys and the +");
        assert_eq!(left.last().unwrap(), "+");
        let (right, _) = row(KeyAction::Right);
        assert_eq!(right[1], "press key...");
    }

    #[test]
    fn picks_and_slides_become_the_changes_they_name() {
        let hsv = Hsva::new(120.0, 1.0, 0.5, 1.0);
        assert!(matches!(
            resolve(&Cmd::Theme, Act::Pick(0, 1), hsv),
            UiAction::SetTheme(id) if id == ThemeId::ALL[1]
        ));
        assert!(matches!(
            resolve(&Cmd::Effects, Act::Pick(1, 0), hsv),
            UiAction::SetEffects(false)
        ));
        assert!(matches!(
            resolve(&Cmd::Fader(Fader::Music), Act::Slide(1, 0.5), hsv),
            UiAction::SetFader(Fader::Music, 0.5)
        ));
        assert!(matches!(
            resolve(&Cmd::Mute, Act::Pick(5, 1), hsv),
            UiAction::SetMute(true)
        ));
        assert!(matches!(
            resolve(&Cmd::Keys(KeyAction::Left), Act::Remove(2, 1), hsv),
            UiAction::RemoveKey(KeyAction::Left, 1)
        ));
        assert!(matches!(
            resolve(&Cmd::Inert, Act::Press(0, 0), hsv),
            UiAction::None
        ));
        let UiAction::SetLookHsv(next) = resolve(&Cmd::Hsv(2), Act::Slide(2, 1.0), hsv) else {
            panic!("a slide sets the colour");
        };
        assert_eq!((next.hue, next.saturation, next.value), (120.0, 1.0, 1.0));
        assert_eq!(pack(next), 0x00FF00);
    }

    #[test]
    fn a_grey_keeps_its_hue_while_the_sliders_are_dragged() {
        let mut kept = None;
        let green = sync_hsv(&mut kept, 0x00FF00);
        let grey = Hsva {
            saturation: 0.0,
            ..green
        };
        assert_eq!(pack(grey), 0xFFFFFF);
        kept = Some(grey);
        assert_eq!(sync_hsv(&mut kept, 0xFFFFFF).hue, green.hue);
        // Another source (a swatch) changed the colour: take it from there.
        assert_eq!(pack(sync_hsv(&mut kept, 0xFF0000)), 0xFF0000);
    }

    #[test]
    fn the_name_takes_printable_text_up_to_the_limit() {
        let mut name = String::from("ab");
        assert!(!type_into(
            &mut name,
            &Key::Character("c".into()),
            Some("c")
        ));
        assert!(
            !type_into(&mut name, &Key::Tab, Some("\t")),
            "control keys are ignored"
        );
        assert_eq!(name, "abc");
        type_into(&mut name, &Key::Backspace, Some("\u{8}"));
        assert_eq!(name, "ab");
        type_into(
            &mut name,
            &Key::Character("x".into()),
            Some(&"x".repeat(40)),
        );
        assert_eq!(name.chars().count(), MAX_NAME_CHARS);
        assert!(type_into(&mut name, &Key::Enter, Some("\r")));
    }

    #[test]
    fn the_logo_lines_share_one_width() {
        let lines = logo(Rgb(255, 255, 255), Rgb(0, 0, 0));
        assert!(!lines.is_empty() && lines[0].width() > 0);
        assert!(lines.iter().all(|l| l.width() == lines[0].width()));
    }
}
