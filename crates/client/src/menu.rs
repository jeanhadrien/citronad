//! egui overlay menu; opening it captures controls but never pauses the server.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};

use crate::account::{Accounts, RankedJoin, Standing};
use crate::browser::{self, BrowserRow, BrowserState, FetchStatus, ManagerConfig};
use crate::chat::ChatState;
use crate::connection::{AutoConnect, ConnectionPhase, Endpoint, IDLE_STATUS, Session};
use crate::host::{HostAction, HostPanel, HostState};
use crate::input::PendingInput;
use crate::local_scan::LocalServers;
use crate::look::{Look, random_look};
use crate::render::shape;
use crate::render::{FxSettings, OverlayLevel};
use crate::settings::{
    MAX_KEYS_PER_SIDE, PlayerName, RebindState, TurnBindings, TurnSide, key_label,
};
use crate::telemetry::{OffReason, TelemetryChoice, TelemetryExport};
use crate::theme::{self, Rgb, Theme, ThemeId};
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
    Rooms,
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
}

pub fn begin_input_frame(mut menu: ResMut<MenuState>) {
    menu.block_this_frame = false;
}

// Escape only (Tab+Enter focus activation replaces the old global Enter
// shortcut). A capture in progress eats the Escape instead of toggling.
pub fn menu_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut menu: ResMut<MenuState>,
    session: Res<Session>,
    mut rebind: ResMut<RebindState>,
    mut pending: ResMut<PendingInput>,
    chat: Res<ChatState>,
) {
    // Escape takes precedence over other same-frame actions, except that it
    // cancels an open chat box instead (see `chat_controls`).
    if keys.just_pressed(KeyCode::Escape) && !chat.typing {
        if rebind.capturing.is_some() {
            rebind.capturing = None;
            rebind.error = None;
        } else {
            if menu.screen == MenuScreen::Look {
                // A sub-screen of Settings: Escape is its Back.
                menu.screen = MenuScreen::Settings;
            } else {
                // Escape converges: in a match it closes the menu from any
                // other screen; offline it returns to the main screen. Either
                // way the menu reopens on the main screen.
                menu.open = session.phase() != ConnectionPhase::Playing || !menu.open;
                menu.screen = MenuScreen::Main;
            }
        }
        menu.block_this_frame = true;
    }
    if menu.captures_input() {
        pending.0.clear();
    }
}

// Deferred UI action so binding lists can be read while drawing their buttons.
enum UiAction {
    None,
    CancelConnect,
    Disconnect,
    Quit,
    GotoSettings,
    GotoRooms,
    GotoLook,
    BackToSettings,
    SetLookColor(u32),
    SetLookShape(RiderShape),
    RandomizeLook,
    /// Re-fetch the leaderboard panel.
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
    /// Start the tutorial (its own server, joined at once).
    Tutorial,
    /// A ranked room: sign in and fetch a join ticket first.
    ConnectRanked(Endpoint, String),
    StartCapture(TurnSide, usize),
    RemoveKey(TurnSide, usize),
    ResetBindings,
    SetTheme(ThemeId),
    SetEffects(bool),
    SetOverlay(OverlayLevel),
    SetTelemetry(bool),
}

impl UiAction {
    fn is_none(&self) -> bool {
        matches!(self, UiAction::None)
    }

    /// Records `next` unless a widget already claimed this frame's action.
    fn set_once(&mut self, next: UiAction) {
        if self.is_none() {
            *self = next;
        }
    }
}

// Theme lives in `crate::theme` so menu, HUD, and death prompt share one
// palette: near-black navy panel over a dimmed fullscreen backdrop, cyan
// headings, teal full-width action buttons.

fn heading(ui: &mut egui::Ui, theme: &Theme, text: &str, size: f32) {
    ui.label(
        egui::RichText::new(text)
            .size(size)
            .strong()
            .color(theme.accent.egui()),
    );
}

fn body_label(ui: &mut egui::Ui, theme: &Theme, text: impl Into<String>, size: f32) {
    ui.label(
        egui::RichText::new(text)
            .size(size)
            .color(theme.body.egui()),
    );
}

fn main_screen(
    ui: &mut egui::Ui,
    theme: &Theme,
    phase: ConnectionPhase,
    status: &str,
    name_edit: &mut String,
    host: &HostPanel,
    tutorial_error: Option<&str>,
    action: &mut UiAction,
) {
    heading(ui, theme, "TRON ZERO", 34.0);
    body_label(ui, theme, status, 16.0);
    ui.separator();
    ui.horizontal(|ui| {
        body_label(ui, theme, "Name", 16.0);
        ui.add_enabled(
            phase == ConnectionPhase::Offline,
            egui::TextEdit::singleline(name_edit)
                .char_limit(MAX_NAME_CHARS)
                .hint_text(shared::protocol::DEFAULT_NAME)
                .desired_width(f32::INFINITY),
        );
    });
    // The first button follows the connection: play, cancel the attempt, or
    // leave the match (Escape returns to the game).
    let (caption, next) = match phase {
        ConnectionPhase::Offline => ("Play (ranked)", UiAction::PlayRanked),
        ConnectionPhase::Connecting | ConnectionPhase::Synchronizing => {
            ("Cancel", UiAction::CancelConnect)
        }
        ConnectionPhase::Playing => ("Disconnect", UiAction::Disconnect),
        ConnectionPhase::Disconnecting => ("Disconnecting...", UiAction::None),
    };
    let enabled = phase != ConnectionPhase::Disconnecting;
    if ui
        .add_enabled_ui(enabled, |ui| theme::action_button(ui, caption))
        .inner
        .clicked()
    {
        action.set_once(next);
    }
    if theme::action_button(ui, "Server browser").clicked() {
        action.set_once(UiAction::GotoRooms);
    }
    if crate::platform::CAN_HOST {
        if phase == ConnectionPhase::Offline && theme::action_button(ui, "Tutorial").clicked() {
            action.set_once(UiAction::Tutorial);
        }
        if let Some(error) = tutorial_error {
            ui.colored_label(theme.danger.egui(), format!("Tutorial failed: {error}"));
        }
        host_buttons(ui, theme, phase, host, action);
    }
    if theme::action_button(ui, "Settings").clicked() {
        action.set_once(UiAction::GotoSettings);
    }
    if crate::platform::CAN_QUIT && theme::action_button(ui, "Quit game").clicked() {
        action.set_once(UiAction::Quit);
    }
}

/// "Host a server" / "Stop server", its status line and "Join my server".
fn host_buttons(
    ui: &mut egui::Ui,
    theme: &Theme,
    phase: ConnectionPhase,
    host: &HostPanel,
    action: &mut UiAction,
) {
    let host_click = ui
        .add_enabled_ui(host.action.is_some(), |ui| {
            theme::action_button(ui, host.caption)
        })
        .inner
        .clicked();
    if let (true, Some(next)) = (host_click, host.action) {
        action.set_once(UiAction::Host(next));
    }
    if let Some(line) = &host.line {
        body_label(ui, theme, line, 14.0);
    }
    if let Some(port) = host.join_port
        && phase == ConnectionPhase::Offline
        && theme::action_button(ui, "Join my server").clicked()
    {
        action.set_once(UiAction::JoinMine(port));
    }
}

/// The telemetry row of Settings: the toggle (or why it does nothing in
/// this launch) and the link to what is sent.
#[derive(Debug, Clone, Copy)]
struct TelemetryRow {
    on: bool,
    /// Set when this launch exports nothing whatever the toggle says.
    off_note: Option<&'static str>,
}

fn telemetry_row(ui: &mut egui::Ui, theme: &Theme, row: TelemetryRow, action: &mut UiAction) {
    ui.horizontal_wrapped(|ui| {
        let mut on = row.on;
        let toggle = ui.add_enabled(
            row.off_note.is_none(),
            egui::Checkbox::new(&mut on, "Send anonymous performance data"),
        );
        if toggle.changed() {
            action.set_once(UiAction::SetTelemetry(on));
        }
        ui.hyperlink_to("What is sent", crate::telemetry::PRIVACY_URL);
    });
    if let Some(note) = row.off_note {
        body_label(ui, theme, note, 12.0);
    }
}

fn settings_screen(
    ui: &mut egui::Ui,
    theme: &Theme,
    effects: bool,
    overlay: OverlayLevel,
    telemetry: TelemetryRow,
    bindings: &TurnBindings,
    rebind: &RebindState,
    action: &mut UiAction,
) {
    heading(ui, theme, "SETTINGS", 26.0);
    ui.separator();
    ui.label(
        egui::RichText::new("Theme")
            .size(16.0)
            .strong()
            .color(theme.body.egui()),
    );
    ui.horizontal_wrapped(|ui| {
        for id in ThemeId::ALL {
            if ui.selectable_label(theme.id == id, id.label()).clicked() {
                action.set_once(UiAction::SetTheme(id));
            }
        }
    });
    let mut effects_on = effects;
    if ui.checkbox(&mut effects_on, "Particle effects").changed() {
        action.set_once(UiAction::SetEffects(effects_on));
    }
    ui.horizontal_wrapped(|ui| {
        body_label(ui, theme, "Performance overlay (F3)", 14.0);
        for level in OverlayLevel::ALL {
            if ui
                .selectable_label(overlay == level, level.label())
                .clicked()
            {
                action.set_once(UiAction::SetOverlay(level));
            }
        }
    });
    telemetry_row(ui, theme, telemetry, action);
    ui.separator();
    for (side, title) in [(TurnSide::Left, "Left"), (TurnSide::Right, "Right")] {
        ui.label(
            egui::RichText::new(title)
                .size(16.0)
                .strong()
                .color(theme.body.egui()),
        );
        ui.horizontal_wrapped(|ui| {
            for (index, binding) in bindings.keys(side).iter().enumerate() {
                let label = if rebind.capturing == Some((side, index)) {
                    "press key...".to_owned()
                } else {
                    key_label(binding).to_owned()
                };
                let key_button = egui::RichText::new(label)
                    .family(egui::FontFamily::Monospace)
                    .size(18.0);
                if ui.button(key_button).clicked() {
                    action.set_once(UiAction::StartCapture(side, index));
                }
                if ui.small_button("x").clicked() {
                    action.set_once(UiAction::RemoveKey(side, index));
                }
            }
        });
        let len = bindings.keys(side).len();
        if rebind.capturing == Some((side, len)) {
            ui.label(
                egui::RichText::new(format!("Press a key for {title}...")).color(theme.body.egui()),
            );
        } else if ui
            .add_enabled(len < MAX_KEYS_PER_SIDE, egui::Button::new("Add key"))
            .clicked()
        {
            action.set_once(UiAction::StartCapture(side, len));
        }
    }
    if let Some(error) = &rebind.error {
        ui.colored_label(theme.danger.egui(), error.as_str());
    }
    ui.separator();
    if theme::action_button(ui, "Rider look").clicked() {
        action.set_once(UiAction::GotoLook);
    }
    if theme::action_button(ui, "Reset defaults").clicked() {
        action.set_once(UiAction::ResetBindings);
    }
    if theme::action_button(ui, "Back").clicked() {
        action.set_once(UiAction::Back);
    }
}

/// Preview box size (points).
const PREVIEW_SIZE: egui::Vec2 = egui::vec2(360.0, 150.0);
/// Half-width and half-height of the figure eight the preview rider rides (points).
const PREVIEW_RADIUS_X: f32 = 140.0;
const PREVIEW_RADIUS_Y: f32 = 45.0;
/// Rider radius in the preview and in a shape cell (points).
const PREVIEW_RADIUS: f32 = 16.0;
const CELL_SIZE: f32 = 52.0;
/// Trail samples behind the preview rider, and the time between them (s).
const PREVIEW_TRAIL_POINTS: usize = 28;
const PREVIEW_TRAIL_STEP: f32 = 0.035;

/// Position and unit heading of the preview rider at time `t` (seconds) in a
/// y-up frame centered on the preview box: a figure eight, so it turns both
/// ways. Client render only, hence the trig.
fn preview_pose(t: f32) -> (Vec2, Vec2) {
    let position = Vec2::new(
        PREVIEW_RADIUS_X * t.sin(),
        PREVIEW_RADIUS_Y * (2.0 * t).sin(),
    );
    // Derivative of the path; never zero (cos t and cos 2t share no root).
    let heading = Vec2::new(
        PREVIEW_RADIUS_X * t.cos(),
        2.0 * PREVIEW_RADIUS_Y * (2.0 * t).cos(),
    )
    .normalize();
    (position, heading)
}

/// A y-up point around `center` on the y-down egui screen.
fn to_screen(center: egui::Pos2, p: Vec2) -> egui::Pos2 {
    egui::pos2(center.x + p.x, center.y - p.y)
}

/// A shape outline as a closed egui line at `center`, facing `heading` (y-up).
fn shape_line(
    shape: RiderShape,
    center: egui::Pos2,
    heading: Vec2,
    color: egui::Color32,
) -> egui::Shape {
    let points = shape::placed(shape, Vec2::ZERO, heading, PREVIEW_RADIUS)
        .map(|p| to_screen(center, p))
        .collect();
    egui::Shape::line(points, egui::Stroke::new(2.5, color))
}

/// The moving preview: the chosen shape on a short fading trail.
fn look_preview(ui: &mut egui::Ui, look: Look, now: f64) {
    let (rect, _) = ui.allocate_exact_size(PREVIEW_SIZE, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, egui::Color32::from_black_alpha(110));
    let color = Rgb::from_u32(look.color).egui();
    let t = now as f32;
    let mut previous = None;
    for k in 0..PREVIEW_TRAIL_POINTS {
        let (p, _) = preview_pose(t - k as f32 * PREVIEW_TRAIL_STEP);
        let p = to_screen(rect.center(), p);
        if let Some(last) = previous {
            let fade = 1.0 - k as f32 / PREVIEW_TRAIL_POINTS as f32;
            painter.line_segment(
                [last, p],
                egui::Stroke::new(3.0, color.gamma_multiply(fade * 0.8)),
            );
        }
        previous = Some(p);
    }
    let (position, heading) = preview_pose(t);
    painter.add(shape_line(
        look.shape,
        to_screen(rect.center(), position),
        heading,
        color,
    ));
}

/// The six shapes in a row, each drawn in the current color.
fn shape_grid(ui: &mut egui::Ui, theme: &Theme, look: Look, action: &mut UiAction) {
    let color = Rgb::from_u32(look.color).egui();
    ui.horizontal(|ui| {
        for shape in RiderShape::ALL {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(CELL_SIZE, CELL_SIZE), egui::Sense::click());
            let painter = ui.painter_at(rect);
            if look.shape == shape || response.hovered() {
                painter.rect_filled(rect, 4.0, egui::Color32::from_white_alpha(18));
            }
            if look.shape == shape {
                painter.rect_stroke(
                    rect,
                    4.0,
                    egui::Stroke::new(2.0, theme.accent.egui()),
                    egui::StrokeKind::Inside,
                );
            }
            painter.add(shape_line(shape, rect.center(), Vec2::X, color));
            if response.on_hover_text(shape.label()).clicked() {
                action.set_once(UiAction::SetLookShape(shape));
            }
        }
    });
}

fn look_screen(ui: &mut egui::Ui, theme: &Theme, look: Look, now: f64, action: &mut UiAction) {
    heading(ui, theme, "RIDER LOOK", 26.0);
    ui.separator();
    look_preview(ui, look, now);
    let mut picked = Rgb::from_u32(look.color).egui();
    if egui::color_picker::color_picker_color32(ui, &mut picked, egui::color_picker::Alpha::Opaque)
    {
        action.set_once(UiAction::SetLookColor(
            u32::from(picked.r()) << 16 | u32::from(picked.g()) << 8 | u32::from(picked.b()),
        ));
    }
    ui.separator();
    shape_grid(ui, theme, look, action);
    ui.separator();
    if theme::action_button(ui, "Randomize").clicked() {
        action.set_once(UiAction::RandomizeLook);
    }
    if theme::action_button(ui, "Back").clicked() {
        action.set_once(UiAction::BackToSettings);
    }
}

// One parameter per piece of state the screen draws; grouping them would only
// add a struct used in a single place.
fn rooms_screen(
    ui: &mut egui::Ui,
    theme: &Theme,
    browser: &BrowserState,
    rows: &[BrowserRow],
    config: &ManagerConfig,
    joinable: bool,
    now: f64,
    action: &mut UiAction,
) {
    heading(ui, theme, "SERVERS", 26.0);
    body_label(ui, theme, config.base_url.as_str(), 14.0);
    match browser.status {
        FetchStatus::Loading => body_label(ui, theme, "Loading rooms...", 14.0),
        FetchStatus::Loaded => {
            let count = browser.rows.len();
            let noun = if count == 1 { "room" } else { "rooms" };
            let line = match browser.last_updated {
                Some(updated) => format!(
                    "{count} {noun} - updated {:.0}s ago",
                    (now - updated).max(0.0)
                ),
                None => format!("{count} {noun}"),
            };
            body_label(ui, theme, line, 14.0);
        }
        FetchStatus::Failed => {
            ui.colored_label(
                theme.danger.egui(),
                browser.error.as_deref().unwrap_or("Room fetch failed."),
            );
        }
    }
    if ui
        .add_enabled(
            browser.status != FetchStatus::Loading,
            egui::Button::new("Refresh"),
        )
        .clicked()
    {
        action.set_once(UiAction::Refresh);
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            if browser.status == FetchStatus::Loaded && rows.iter().all(|row| row.is_local) {
                // Local-only rows mean either an empty manager or one holding
                // just our own server (deduped): say which, so registration
                // reads as success.
                let empty = if browser.manager_total == 0 {
                    "No rooms found. Start a server or check the manager URL."
                } else {
                    "Your server is registered - it is listed above as Localhost."
                };
                body_label(ui, theme, empty, 14.0);
            }
            for row in rows {
                room_card(ui, theme, row, joinable, action);
            }
        });
    if theme::action_button(ui, "Back").clicked() {
        action.set_once(UiAction::Back);
    }
}

fn room_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    row: &BrowserRow,
    joinable: bool,
    action: &mut UiAction,
) {
    theme.card_frame().show(ui, |ui| {
        // Pinned local row reads as the preselected default; connecting still
        // takes one explicit click.
        let name_color = if row.is_local {
            theme.accent
        } else {
            theme.body
        };
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(row.room.display_name.as_str())
                    .size(18.0)
                    .strong()
                    .color(name_color.egui()),
            );
            if row.room.ranked {
                ui.label(
                    egui::RichText::new("RANKED")
                        .size(12.0)
                        .strong()
                        .color(theme.accent.egui()),
                );
            }
        });
        let bots = match row.room.bot_count {
            0 => String::new(),
            n => format!(" (+{n} bots)"),
        };
        body_label(
            ui,
            theme,
            format!(
                "{}/{} players{} - {}:{}",
                row.room.player_count,
                row.room.max_players,
                bots,
                row.room.host,
                row.play_port()
            ),
            14.0,
        );
        if let Some(problem) = &row.problem {
            ui.colored_label(theme.danger.egui(), problem.as_str());
        }
        let full = row.room.is_full();
        let can_connect = row.endpoint.is_some() && joinable && !full;
        let caption = if full { "Full" } else { "Connect" };
        if ui
            .add_enabled(can_connect, egui::Button::new(caption))
            .clicked()
            && let Some(endpoint) = &row.endpoint
        {
            action.set_once(if row.room.ranked {
                UiAction::ConnectRanked(endpoint.clone(), row.room.id.clone())
            } else {
                UiAction::ConnectRoom(endpoint.clone())
            });
        }
    });
}

/// Window width (points) from which the leaderboard sits beside the centered
/// 404-wide menu without overlapping it; narrower windows stack it below.
const MIN_WIDTH_FOR_SIDE_PANEL: f32 = 1040.0;

/// The ranked leaderboard: a side panel next to the main menu, or stacked
/// below it in narrow windows.
fn leaderboard_panel(
    ui: &mut egui::Ui,
    theme: &Theme,
    standing: &Standing,
    rating: Option<&str>,
    action: &mut UiAction,
) {
    ui.set_width(260.0);
    heading(ui, theme, "LEADERBOARD", 26.0);
    body_label(
        ui,
        theme,
        rating.unwrap_or("Play a ranked server to get a rating."),
        14.0,
    );
    if let Some(error) = &standing.error {
        ui.colored_label(theme.danger.egui(), error.as_str());
    } else if standing.loading() {
        body_label(ui, theme, "Loading...", 14.0);
    }
    if ui
        .add_enabled(!standing.loading(), egui::Button::new("Refresh"))
        .clicked()
    {
        action.set_once(UiAction::RefreshBoard);
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for row in &standing.board {
                let bot = if row.kind == "bot" { " (bot)" } else { "" };
                body_label(
                    ui,
                    theme,
                    format!(
                        "#{:<3} {:>5.0}  {}{bot}",
                        row.rank, row.rating, row.display_name
                    ),
                    15.0,
                );
            }
        });
}

/// The servers this client runs itself: the hosted one and the tutorial
/// (grouped to stay under Bevy's system parameter limit).
#[derive(SystemParam)]
pub struct Hosting<'w> {
    host: ResMut<'w, HostState>,
    tutorial: ResMut<'w, TutorialState>,
}

/// The ranked-play resources the menu reads and starts joins with (grouped to
/// stay under Bevy's system parameter limit).
#[derive(SystemParam)]
pub struct RankedUi<'w> {
    join: ResMut<'w, RankedJoin>,
    standing: ResMut<'w, Standing>,
    accounts: Res<'w, Accounts>,
}

/// What the player customizes: theme, effects, performance overlay,
/// telemetry and rider look (grouped to stay under Bevy's system parameter
/// limit).
#[derive(SystemParam)]
pub struct Appearance<'w> {
    theme: ResMut<'w, Theme>,
    fx: ResMut<'w, FxSettings>,
    overlay: ResMut<'w, OverlayLevel>,
    telemetry: ResMut<'w, TelemetryChoice>,
    export: Option<Res<'w, TelemetryExport>>,
    look: ResMut<'w, Look>,
}

// Bevy injects each resource as its own parameter; the count is structural.
pub fn menu_ui(
    mut contexts: EguiContexts,
    mut commands: Commands,
    mut menu: ResMut<MenuState>,
    mut session: ResMut<Session>,
    mut bindings: ResMut<TurnBindings>,
    mut player_name: ResMut<PlayerName>,
    mut auto: Option<ResMut<AutoConnect>>,
    mut rebind: ResMut<RebindState>,
    appearance: Appearance,
    mut browser: ResMut<BrowserState>,
    ranked_ui: RankedUi,
    config: Res<ManagerConfig>,
    servers: Res<LocalServers>,
    hosting: Hosting,
    time: Res<Time<Real>>,
) {
    if !menu.open {
        return;
    }
    let Hosting {
        mut host,
        mut tutorial,
    } = hosting;
    let Appearance {
        mut theme,
        mut fx,
        mut overlay,
        mut telemetry,
        export,
        mut look,
    } = appearance;
    let telemetry_row = TelemetryRow {
        on: telemetry.0,
        off_note: export
            .as_deref()
            .and_then(TelemetryExport::off_reason)
            .map(OffReason::note),
    };
    let RankedUi {
        join: mut ranked,
        mut standing,
        accounts,
    } = ranked_ui;
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    // Snapshot what the panel reads; mutations apply after `show` returns.
    let screen = menu.screen;
    let phase = session.phase();
    let status = session.status.clone();
    let now = time.elapsed_secs_f64();
    let mut action = UiAction::None;
    let joinable = phase == ConnectionPhase::Offline && !ranked.busy();
    let host_panel = host.view().panel();
    let rating = standing.me.as_ref().map(|me| me.summary());
    // Detected local servers are pinned above the manager's rooms.
    let rows = if screen == MenuScreen::Rooms {
        browser::merge_rows(browser::local_rows(&servers), &browser.rows)
    } else {
        Vec::new()
    };
    // Edited on a copy so the resource is only marked changed (and saved)
    // when the text really differs.
    let mut name_edit = player_name.0.clone();
    // Fullscreen dim backdrop, then a borderless panel centered on screen.
    let viewport = ctx.viewport_rect();
    let side_panel = viewport.width() >= MIN_WIDTH_FOR_SIDE_PANEL;
    egui::Area::new("menu_dim".into())
        .order(egui::Order::Background)
        .fixed_pos(viewport.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.painter().rect_filled(viewport, 0.0, theme.dim());
        });
    egui::Area::new("menu_panel".into())
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            theme.panel_frame().show(ui, |ui| {
                ui.set_min_width(404.0);
                theme::panel_spacing(ui);
                ui.vertical_centered(|ui| match screen {
                    MenuScreen::Main => {
                        main_screen(
                            ui,
                            &theme,
                            phase,
                            &status,
                            &mut name_edit,
                            &host_panel,
                            tutorial.error(),
                            &mut action,
                        );
                        if !side_panel {
                            // Too narrow for a panel beside the menu: stack it below.
                            ui.separator();
                            leaderboard_panel(
                                ui,
                                &theme,
                                &standing,
                                rating.as_deref(),
                                &mut action,
                            );
                        }
                    }
                    MenuScreen::Settings => settings_screen(
                        ui,
                        &theme,
                        fx.enabled,
                        *overlay,
                        telemetry_row,
                        &bindings,
                        &rebind,
                        &mut action,
                    ),
                    MenuScreen::Look => look_screen(ui, &theme, *look, now, &mut action),
                    MenuScreen::Rooms => rooms_screen(
                        ui,
                        &theme,
                        &browser,
                        &rows,
                        &config,
                        joinable,
                        now,
                        &mut action,
                    ),
                });
            });
        });
    // The leaderboard sits beside the main screen only.
    if screen == MenuScreen::Main && side_panel {
        egui::Area::new("menu_leaderboard".into())
            .anchor(egui::Align2::RIGHT_CENTER, [-24.0, 0.0])
            .show(ctx, |ui| {
                theme.panel_frame().show(ui, |ui| {
                    theme::panel_spacing(ui);
                    leaderboard_panel(ui, &theme, &standing, rating.as_deref(), &mut action);
                });
            });
    }
    if name_edit != player_name.0 {
        player_name.0 = name_edit;
    }
    // Whatever the player does by hand takes over from TRON_AUTOCONNECT.
    if !action.is_none()
        && let Some(auto) = auto.as_mut()
    {
        auto.disarm();
    }
    let join_name = sanitize_name(&player_name.0);
    match action {
        UiAction::None => {}
        UiAction::CancelConnect => {
            menu.block_this_frame = true;
            session.disconnect(IDLE_STATUS);
        }
        UiAction::Disconnect => {
            menu.block_this_frame = true;
            session.disconnect("Disconnected from server.");
        }
        UiAction::Quit => session.request_quit(now),
        UiAction::GotoSettings => menu.screen = MenuScreen::Settings,
        UiAction::GotoRooms => {
            menu.screen = MenuScreen::Rooms;
            browser.request_refresh(&config);
        }
        UiAction::RefreshBoard => standing.refresh(&config, &accounts),
        UiAction::Refresh => browser.request_refresh(&config),
        UiAction::ConnectRoom(endpoint) => {
            if session.phase() == ConnectionPhase::Offline {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                session.connect(endpoint, &join_name, now, &mut commands);
            }
        }
        UiAction::Host(HostAction::Start) => host.start(),
        UiAction::Host(HostAction::Stop) => host.stop(&mut session),
        UiAction::JoinMine(port) => {
            if session.phase() == ConnectionPhase::Offline {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                host.joined_own();
                let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
                session.connect(addr, &join_name, now, &mut commands);
            }
        }
        UiAction::Tutorial => {
            if session.phase() == ConnectionPhase::Offline {
                menu.block_this_frame = true;
                tutorial.start();
                if tutorial.error().is_none() {
                    session.status = "Starting the tutorial...".into();
                }
            }
        }
        UiAction::ConnectRanked(endpoint, room_id) => {
            if joinable {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                session.status = "Signing in to the ranked server...".into();
                ranked.start(endpoint, room_id, join_name, &config, &accounts, now);
            }
        }
        UiAction::PlayRanked => {
            if joinable {
                menu.block_this_frame = true;
                // After a refusal (full, bad ticket), ask for a different room.
                let exclude = if session.join_rejected() {
                    ranked.last_placed.iter().cloned().collect()
                } else {
                    Vec::new()
                };
                session.status = "Finding a ranked server...".into();
                ranked.start_play(exclude, join_name, &config, &accounts, now);
            }
        }
        UiAction::Back => menu.screen = MenuScreen::Main,
        UiAction::GotoLook => menu.screen = MenuScreen::Look,
        UiAction::BackToSettings => menu.screen = MenuScreen::Settings,
        // Equality guards: a write marks `Look` changed, which sends and saves.
        UiAction::SetLookColor(color) => {
            look.set_if_neq(Look { color, ..*look });
        }
        UiAction::SetLookShape(shape) => {
            look.set_if_neq(Look { shape, ..*look });
        }
        UiAction::RandomizeLook => {
            look.set_if_neq(random_look());
        }
        UiAction::StartCapture(side, index) => {
            rebind.capturing = Some((side, index));
            rebind.error = None;
        }
        UiAction::RemoveKey(side, index) => {
            rebind.error = bindings.remove_key(side, index).err().map(str::to_owned);
        }
        UiAction::SetTheme(id) => {
            // Skip a re-click on the active theme: replacing the resource
            // would re-apply the style and rewrite the config for nothing.
            if theme.id != id {
                *theme = Theme::from_id(id);
            }
        }
        UiAction::SetEffects(enabled) => fx.enabled = enabled,
        // A re-click on the active level must not rewrite the config.
        UiAction::SetOverlay(level) => {
            overlay.set_if_neq(level);
        }
        UiAction::SetTelemetry(on) => {
            telemetry.set_if_neq(TelemetryChoice(on));
        }
        UiAction::ResetBindings => {
            bindings.reset();
            rebind.capturing = None;
            rebind.error = None;
        }
    }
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
    fn escape_from_a_sub_screen_returns_to_the_game_and_resets_the_screen() {
        let mut world = test_world();
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        world.resource_mut::<MenuState>().open = true;
        world.resource_mut::<MenuState>().screen = MenuScreen::Settings;
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(!world.resource::<MenuState>().open);
        assert_eq!(world.resource::<MenuState>().screen, MenuScreen::Main);
    }

    #[test]
    fn escape_from_the_look_screen_goes_back_to_settings() {
        let mut world = test_world();
        world.resource_mut::<MenuState>().open = true;
        world.resource_mut::<MenuState>().screen = MenuScreen::Look;
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        world.run_system_once(menu_controls).unwrap();
        assert!(world.resource::<MenuState>().open, "stays open");
        assert_eq!(world.resource::<MenuState>().screen, MenuScreen::Settings);
    }

    #[test]
    fn preview_rider_stays_in_bounds_facing_its_direction_of_travel() {
        let mut previous = preview_pose(0.0).0;
        for i in 1..400 {
            let t = i as f32 * 0.02;
            let (position, heading) = preview_pose(t);
            assert!((heading.length() - 1.0).abs() < 1e-4);
            assert!(position.x.abs() <= PREVIEW_RADIUS_X && position.y.abs() <= PREVIEW_RADIUS_Y);
            assert!((position - previous).dot(heading) > 0.0, "t = {t}");
            previous = position;
        }
    }

    #[test]
    fn egui_points_flip_the_y_axis() {
        let p = to_screen(egui::pos2(10.0, 20.0), Vec2::new(3.0, 4.0));
        assert_eq!(p, egui::pos2(13.0, 16.0));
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
        world.resource_mut::<RebindState>().capturing = Some((TurnSide::Left, 0));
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
}
