//! SETTINGS screen: single split card with a left navigation rail (General,
//! Controls with collapsible section links, Graphics on desktop, Audio,
//! Client, Telemetry) and a scrollable right panel + Reset.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy_flair::prelude::ClassList;
use client_core::settings::{
    AimSettings, AudioSettings, CameraSettings, DisplaySettings, FPS_CAPS, Fader, KeyAction,
    KeyBindings, KeyGroup, MAX_KEYS_PER_ACTION, MAX_SENSITIVITY, MIN_SENSITIVITY, Monitors,
    OverlayLevel, RebindState, key_label,
};
use client_core::theme::{Theme, ThemeId};
use client_core::ui::InterfaceScale;
use client_lobby::telemetry::TelemetryChoice;
use client_session::connection::SessionParams;

use super::action_btn;
use super::actions::{monitor_choice, monitor_choices};
use super::fields::{TextField, TickField, spawn_text_field};
use super::state::{
    Ctx, MenuButtonAction, MenuSlider, MenuUiState, Scroll, SettingsTab, SliderTarget, UiAction,
};
use crate::icons::Icon;
use crate::notice::{Alert, AlertButton, AlertResolved, NoticeLevel, Notices};
use crate::shell::UiFonts;
use crate::tooltip::Tooltip;
use crate::widgets::{
    ControlState, UiButton, spawn_box, spawn_button, spawn_card_header, spawn_icon,
    spawn_icon_button, spawn_scroll_pane, spawn_slider_row, spawn_stepper_row, spawn_text_button,
    spawn_toggle_row,
};

/// Controls sections in display order: group, sidebar sub-link label, header
/// title, and optional muted hint.
const CONTROLS_SECTIONS: [(KeyGroup, &str, &str, Option<&str>); 3] = [
    (KeyGroup::Riding, "Riding", "RIDING", None),
    (
        KeyGroup::OnFoot,
        "On foot",
        "ON FOOT",
        Some("May share keys with Riding · Mouse buttons allowed"),
    ),
    (KeyGroup::General, "General", "GENERAL", None),
];

/// Tag of the confirmation alert before resetting a settings tab.
const RESET_ALERT: &str = "settings-reset";
/// `RESET_ALERT`'s button that performs the reset.
const RESET_CHOICE: usize = 0;

/// Scroll-spy threshold (UI px below the viewport top edge).
const SCROLL_SPY_MARGIN: f32 = 24.0;

/// Resources mutated when confirming a settings-tab reset.
#[derive(SystemParam)]
pub(super) struct ResetTargets<'w> {
    theme: Option<ResMut<'w, Theme>>,
    camera: Option<ResMut<'w, CameraSettings>>,
    interface: Option<ResMut<'w, InterfaceScale>>,
    overlay: Option<ResMut<'w, OverlayLevel>>,
    aim: Option<ResMut<'w, AimSettings>>,
    bindings: Option<ResMut<'w, KeyBindings>>,
    rebind: Option<ResMut<'w, RebindState>>,
    display: Option<ResMut<'w, DisplaySettings>>,
    audio: Option<ResMut<'w, AudioSettings>>,
    session: Option<ResMut<'w, SessionParams>>,
    telemetry: Option<ResMut<'w, TelemetryChoice>>,
}

/// Ask before resetting the active settings tab (SET-9).
pub(super) fn ask_reset(tab: SettingsTab, notices: Option<&mut Notices>) {
    let Some(notices) = notices else {
        return;
    };
    let name = tab_title(tab);
    let mut buttons = vec![AlertButton::secondary("Cancel")];
    buttons.insert(RESET_CHOICE, AlertButton::danger("Reset"));
    notices.push_alert(Alert::choice(
        RESET_ALERT,
        NoticeLevel::Warning,
        format!("Reset {name}?"),
        format!("Reset all {name} settings to their defaults?"),
        buttons,
    ));
}

/// Apply the pending settings-tab reset once the confirmation alert is accepted.
pub(super) fn resolve_reset(
    mut resolved: MessageReader<AlertResolved>,
    mut ui: ResMut<MenuUiState>,
    mut targets: ResetTargets,
) {
    for answer in resolved.read() {
        if answer.tag != Some(RESET_ALERT) || answer.choice != Some(RESET_CHOICE) {
            continue;
        }
        match ui.settings_tab {
            SettingsTab::General => {
                if let Some(theme) = targets.theme.as_deref_mut() {
                    *theme = Theme::default();
                }
                if let Some(camera) = targets.camera.as_deref_mut() {
                    *camera = CameraSettings::default();
                }
                if let Some(interface) = targets.interface.as_deref_mut() {
                    *interface = InterfaceScale::default();
                }
                if let Some(overlay) = targets.overlay.as_deref_mut() {
                    *overlay = OverlayLevel::default();
                }
            }
            SettingsTab::Controls => {
                if let Some(aim) = targets.aim.as_deref_mut() {
                    *aim = AimSettings::default();
                }
                if let Some(rebind) = targets.rebind.as_deref_mut() {
                    rebind.capturing = None;
                    rebind.error = None;
                }
                if let Some(bindings) = targets.bindings.as_deref_mut() {
                    bindings.reset(&[KeyGroup::Riding, KeyGroup::OnFoot, KeyGroup::General]);
                }
            }
            SettingsTab::Graphics => {
                if let Some(display) = targets.display.as_deref_mut() {
                    *display = DisplaySettings::default();
                }
            }
            SettingsTab::Audio => {
                if let Some(audio) = targets.audio.as_deref_mut() {
                    *audio = AudioSettings::default();
                }
            }
            SettingsTab::Client => {
                if let Some(session) = targets.session.as_deref_mut() {
                    let default = SessionParams::default();
                    for field in TickField::ALL {
                        *field.of_mut(session) = field.of(&default);
                    }
                }
            }
            SettingsTab::Telemetry => {
                if let Some(telemetry) = targets.telemetry.as_deref_mut() {
                    *telemetry = TelemetryChoice::default();
                }
            }
        }
        ui.dirty = true;
    }
}

/// Marker on each section header inside the Controls scroll pane.
#[derive(Component, Clone, Copy)]
pub(super) struct ControlsSection(pub KeyGroup);

/// Marker on each indented sub-link under Controls in the left sidebar.
#[derive(Component, Clone, Copy)]
pub(super) struct ControlsNavItem(pub KeyGroup);

pub(super) fn spawn_settings_tab(
    parent: &mut ChildSpawnerCommands,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    spawn_box(parent, "settings-container", |wrap| {
        spawn_box(wrap, "card card-accent-top settings-card", |card| {
            spawn_nav_rail(card, ui, fonts);

            spawn_box(card, "settings-pane", |pane| {
                spawn_pane_header(pane, ui.settings_tab, fonts);
                if ui.settings_tab == SettingsTab::Controls {
                    spawn_key_error(pane, ctx);
                }

                spawn_scroll_pane(
                    pane,
                    ui.scroll[Scroll::SettingsBody as usize],
                    Scroll::SettingsBody,
                    |body| match ui.settings_tab {
                        SettingsTab::General => spawn_general_tab(body, ctx, fonts),
                        SettingsTab::Controls => spawn_controls_tab(body, ui, ctx, fonts),
                        SettingsTab::Graphics => spawn_graphics_tab(body, ctx, fonts),
                        SettingsTab::Audio => spawn_audio_tab(body, ui, ctx),
                        SettingsTab::Client => spawn_client_tab(body, ui, ctx),
                        SettingsTab::Telemetry => spawn_telemetry_tab(body, ctx, fonts),
                    },
                );
            });
        });
    });
}

fn spawn_pane_header(parent: &mut ChildSpawnerCommands, tab: SettingsTab, fonts: &UiFonts) {
    spawn_box(parent, "card-header", |hdr| {
        spawn_box(hdr, "card-title", |title| {
            spawn_icon(title, tab_icon(tab), "icon-sm text-accent", fonts);
            title.spawn(Text::new(tab.label()));
        });
        spawn_button(
            hdr,
            Icon::RotateCcw,
            "RESET",
            "btn-ghost",
            (
                Tooltip(format!("Reset {} to defaults", tab_title(tab))),
                MenuButtonAction(UiAction::ResetSettingsTab),
                ControlState::Ready,
            ),
            fonts,
        );
    });
}

fn tab_title(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::General => "General",
        SettingsTab::Controls => "Controls",
        SettingsTab::Graphics => "Graphics",
        SettingsTab::Audio => "Audio",
        SettingsTab::Client => "Client",
        SettingsTab::Telemetry => "Telemetry",
    }
}

fn spawn_nav_rail(card: &mut ChildSpawnerCommands, ui: &MenuUiState, fonts: &UiFonts) {
    spawn_box(card, "settings-nav", |nav| {
        spawn_card_header(nav, Icon::Settings, "SETTINGS", "", fonts);
        spawn_box(nav, "settings-nav-list", |list| {
            for tab in SettingsTab::shown() {
                let active = ui.settings_tab == tab;
                spawn_text_button(
                    list,
                    tab.label(),
                    if active {
                        "settings-nav-item active"
                    } else {
                        "settings-nav-item"
                    },
                    MenuButtonAction(UiAction::SwitchSettingsTab(tab)),
                );
                if tab == SettingsTab::Controls && active {
                    spawn_controls_sub_nav(list);
                }
            }
        });
    });
}

fn spawn_controls_sub_nav(parent: &mut ChildSpawnerCommands) {
    spawn_box(parent, "settings-sub-nav", |sub| {
        for (idx, (group, label, _, _)) in CONTROLS_SECTIONS.iter().enumerate() {
            let cls = if idx == 0 {
                "settings-sub-item active"
            } else {
                "settings-sub-item"
            };
            sub.spawn((
                UiButton,
                Node::default(),
                ClassList::new(cls),
                ControlsNavItem(*group),
                MenuButtonAction(UiAction::JumpControlsSection(*group)),
            ))
            .with_children(|item| {
                item.spawn(Text::new(*label));
            });
        }
    });
}

fn tab_icon(tab: SettingsTab) -> Icon {
    match tab {
        SettingsTab::General => Icon::Sliders,
        SettingsTab::Controls => Icon::Keyboard,
        SettingsTab::Graphics => Icon::Eye,
        SettingsTab::Audio => Icon::VolumeOn,
        SettingsTab::Client => Icon::Server,
        SettingsTab::Telemetry => Icon::Radio,
    }
}

/// Align the requested Controls section header to the top of the settings body.
pub(super) fn jump_controls_section(
    mut ui: ResMut<MenuUiState>,
    sections: Query<(&ControlsSection, &ComputedNode, &UiGlobalTransform)>,
    mut areas: Query<(
        &Scroll,
        &ComputedNode,
        &UiGlobalTransform,
        &mut ScrollPosition,
    )>,
) {
    let Some(target) = ui.controls_jump else {
        return;
    };
    let Some((_, sec_node, sec_at)) = sections
        .iter()
        .find(|(sec, node, _)| sec.0 == target && node.size().y > 0.0)
    else {
        return;
    };
    for (area, area_node, area_at, mut pos) in &mut areas {
        if *area != Scroll::SettingsBody || area_node.size().y <= 0.0 {
            continue;
        }
        let scale = area_node.inverse_scale_factor();
        let area_top = area_at.translation.y - area_node.size().y * 0.5;
        let sec_top = sec_at.translation.y - sec_node.size().y * 0.5;
        let max = ((area_node.content_size().y - area_node.size().y) * scale).max(0.0);
        let next = (pos.y + (sec_top - area_top) * scale).clamp(0.0, max);
        if pos.y != next {
            pos.y = next;
        }
        ui.scroll[Scroll::SettingsBody as usize] = next;
    }
    ui.controls_jump = None;
}

/// Highlight the Controls sidebar sub-link matching the current scroll position
/// in place (no menu rebuild while scrolling).
pub(super) fn sync_controls_nav_highlight(
    areas: Query<(&Scroll, &ComputedNode, &UiGlobalTransform, &ScrollPosition)>,
    sections: Query<(&ControlsSection, &ComputedNode, &UiGlobalTransform)>,
    mut nav_items: Query<(&ControlsNavItem, &mut ClassList)>,
) {
    if nav_items.is_empty() {
        return;
    }
    let Some((_, area_node, area_at, pos)) = areas
        .iter()
        .find(|(area, node, ..)| **area == Scroll::SettingsBody && node.size().y > 0.0)
    else {
        return;
    };
    let scale = area_node.inverse_scale_factor();
    let area_top = area_at.translation.y - area_node.size().y * 0.5;
    let max = ((area_node.content_size().y - area_node.size().y) * scale).max(0.0);

    let mut offsets = [None; 3];
    for (sec, node, at) in &sections {
        if node.size().y <= 0.0 {
            return;
        }
        let sec_top = at.translation.y - node.size().y * 0.5;
        if let Some(idx) = CONTROLS_SECTIONS.iter().position(|(g, ..)| *g == sec.0) {
            offsets[idx] = Some((sec_top - area_top) * scale);
        }
    }
    let Some([riding, on_foot, general]) = offsets
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .and_then(|v| <[f32; 3]>::try_from(v).ok())
    else {
        return;
    };

    let active = active_controls_section(
        [
            (KeyGroup::Riding, riding),
            (KeyGroup::OnFoot, on_foot),
            (KeyGroup::General, general),
        ],
        pos.y,
        max,
    );

    for (item, mut classes) in &mut nav_items {
        let want = item.0 == active;
        if classes.contains("active") != want {
            if want {
                classes.add("active");
            } else {
                classes.remove("active");
            }
        }
    }
}

/// Which Controls section is active given each header's top offset relative to
/// the scroll viewport top (in UI units), current scroll position, and max
/// scroll range.
fn active_controls_section(
    offsets: [(KeyGroup, f32); 3],
    scroll_y: f32,
    max_scroll: f32,
) -> KeyGroup {
    if max_scroll > 1.0 && scroll_y >= max_scroll - 2.0 {
        return offsets[2].0;
    }
    offsets
        .into_iter()
        .rev()
        .find(|(_, top)| *top <= SCROLL_SPY_MARGIN)
        .map_or(offsets[0].0, |(group, _)| group)
}

fn spawn_general_tab(body: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    let next_theme = if ctx.theme.id == ThemeId::Grid82 {
        ThemeId::Arcade
    } else {
        ThemeId::Grid82
    };
    spawn_menu_toggle(
        body,
        "Theme",
        ctx.theme.id.label(),
        UiAction::SetTheme(next_theme),
    );
    spawn_menu_toggle(
        body,
        "Camera Rotation",
        if ctx.camera.rotate { "ON" } else { "OFF" },
        UiAction::SetCameraRotation(!ctx.camera.rotate),
    );
    spawn_stepper_row(
        body,
        "Interface Scale",
        &ctx.interface.label(),
        step_button(
            UiAction::StepInterfaceScale(-1),
            InterfaceScale::ALL.first() != Some(&*ctx.interface),
        ),
        step_button(
            UiAction::StepInterfaceScale(1),
            InterfaceScale::ALL.last() != Some(&*ctx.interface),
        ),
        fonts,
    );
    let overlay_label = ctx.bindings.first_label(KeyAction::Overlay).map_or_else(
        || "Perf Overlay".to_owned(),
        |key| format!("Perf Overlay ({key})"),
    );
    spawn_stepper_row(
        body,
        &overlay_label,
        ctx.overlay.label(),
        step_button(
            UiAction::StepOverlay(-1),
            OverlayLevel::ALL.first() != Some(&*ctx.overlay),
        ),
        step_button(
            UiAction::StepOverlay(1),
            OverlayLevel::ALL.last() != Some(&*ctx.overlay),
        ),
        fonts,
    );
}

/// One arrow of a stepper row, disabled at its end of the list.
fn step_button(action: UiAction, ready: bool) -> (MenuButtonAction, ControlState) {
    let state = if ready {
        ControlState::Ready
    } else {
        ControlState::Disabled(None)
    };
    (MenuButtonAction(action), state)
}

fn spawn_controls_tab(
    body: &mut ChildSpawnerCommands,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    for (idx, (group, _, title, hint)) in CONTROLS_SECTIONS.iter().enumerate() {
        spawn_section_header(body, *group, title, *hint, idx == 0);
        if *group == KeyGroup::OnFoot {
            spawn_aim_rows(body, ui, ctx);
        }
        spawn_key_rows(body, ctx, fonts, *group);
    }
}

fn spawn_section_header(
    parent: &mut ChildSpawnerCommands,
    group: KeyGroup,
    title: &str,
    hint: Option<&str>,
    first: bool,
) {
    let cls = if first {
        "section-header first"
    } else {
        "section-header"
    };
    parent
        .spawn((Node::default(), ClassList::new(cls), ControlsSection(group)))
        .with_children(|hdr| {
            hdr.spawn((Text::new(title), ClassList::new("section-title")));
            if let Some(hint) = hint {
                hdr.spawn((Text::new(hint), ClassList::new("muted hint")));
            }
        });
}

fn spawn_aim_rows(body: &mut ChildSpawnerCommands, ui: &MenuUiState, ctx: &Ctx) {
    let sensitivity = ctx.aim.sensitivity;
    spawn_slider_row(
        body,
        "Mouse Sensitivity",
        &format!("{sensitivity:.2}x"),
        (sensitivity - MIN_SENSITIVITY) / (MAX_SENSITIVITY - MIN_SENSITIVITY),
        ui.active_slider == Some(SliderTarget::Sensitivity),
        MenuSlider(SliderTarget::Sensitivity),
    );
    spawn_menu_toggle(
        body,
        "Invert Y",
        on_off(ctx.aim.invert_y),
        UiAction::SetInvertY(!ctx.aim.invert_y),
    );
}

fn spawn_graphics_tab(body: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    let display = &*ctx.display;
    spawn_menu_toggle(
        body,
        "Window Mode",
        if display.fullscreen {
            "BORDERLESS FULLSCREEN"
        } else {
            "WINDOWED"
        },
        UiAction::SetFullscreen(!display.fullscreen),
    );
    let none = Monitors::default();
    let monitors = ctx.monitors.as_deref().unwrap_or(&none);
    let choice = monitor_choice(monitors, display.monitor.as_ref());
    let label = match choice {
        Some(index) => format!("Monitor {}", index + 1),
        None => "Auto".to_owned(),
    };
    spawn_stepper(
        body,
        "Monitor",
        &label,
        &monitor_choices(monitors),
        &choice,
        UiAction::StepMonitor,
        fonts,
    );
    spawn_menu_toggle(
        body,
        "VSync",
        on_off(display.vsync),
        UiAction::SetVsync(!display.vsync),
    );
    let cap = display
        .fps_cap
        .map_or_else(|| "Off".to_owned(), |fps| format!("{fps} FPS"));
    spawn_stepper(
        body,
        "FPS Cap",
        &cap,
        &FPS_CAPS,
        &display.fps_cap,
        UiAction::StepFpsCap,
        fonts,
    );
}

fn on_off(on: bool) -> &'static str {
    if on { "ON" } else { "OFF" }
}

/// A stepper over a list of values, each arrow disabled at its end.
fn spawn_stepper<T: PartialEq>(
    body: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    all: &[T],
    current: &T,
    step: fn(i32) -> UiAction,
    fonts: &UiFonts,
) {
    spawn_stepper_row(
        body,
        label,
        value,
        step_button(step(-1), all.first() != Some(current)),
        step_button(step(1), all.last() != Some(current)),
        fonts,
    );
}

fn spawn_key_error(pane: &mut ChildSpawnerCommands, ctx: &Ctx) {
    if let Some(err) = &ctx.rebind.error {
        pane.spawn((Text::new(err.clone()), ClassList::new("banner-error")));
    }
}

/// One row per action of a group: its keys and the button that adds one.
fn spawn_key_rows(body: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts, group: KeyGroup) {
    for action in KeyAction::ALL.into_iter().filter(|a| a.group() == group) {
        spawn_box(body, "row-item", |r| {
            r.spawn(Text::new(action.label()));
            spawn_box(r, "brand-group", |chips| {
                let bound = ctx.bindings.keys(action);
                for (idx, b) in bound.iter().enumerate() {
                    spawn_capture_button(
                        chips,
                        Icon::Keyboard,
                        key_label(b),
                        (action, idx),
                        ctx,
                        fonts,
                    );
                    if bound.len() > 1 || action == KeyAction::Brake {
                        spawn_icon_button(
                            chips,
                            Icon::X,
                            "icon-sm",
                            "icon-btn danger",
                            "Remove this key",
                            MenuButtonAction(UiAction::RemoveKey(action, idx)),
                            fonts,
                        );
                    }
                }
                if bound.len() < MAX_KEYS_PER_ACTION {
                    spawn_capture_button(
                        chips,
                        Icon::Plus,
                        "ADD",
                        (action, bound.len()),
                        ctx,
                        fonts,
                    );
                }
            });
        });
    }
}

/// A button that asks for the key of one binding slot, and says so while it
/// waits for it.
fn spawn_capture_button(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    label: &str,
    (action, idx): (KeyAction, usize),
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let (class, state) = if ctx.rebind.capturing == Some((action, idx)) {
        let prompt = if action.group() == KeyGroup::OnFoot {
            "PRESS A KEY OR MOUSE BUTTON · ESC CANCELS"
        } else {
            "PRESS A KEY · ESC CANCELS"
        };
        ("btn waiting", ControlState::Busy(prompt.into()))
    } else {
        ("btn", ControlState::Ready)
    };
    action_btn(
        parent,
        icon,
        label,
        class,
        UiAction::StartCapture(action, idx),
        state,
        fonts,
    );
}

fn spawn_audio_tab(body: &mut ChildSpawnerCommands, ui: &MenuUiState, ctx: &Ctx) {
    spawn_menu_toggle(
        body,
        "Mute All",
        if ctx.audio.muted { "MUTED" } else { "ACTIVE" },
        UiAction::SetMute(!ctx.audio.muted),
    );
    for fader in Fader::ALL {
        let level = ctx.audio.level(fader);
        let pct = (level * 100.0).round() as u32;
        let target = SliderTarget::Fader(fader);
        spawn_slider_row(
            body,
            fader.label(),
            &format!("{pct}%"),
            level,
            ui.active_slider == Some(target),
            MenuSlider(target),
        );
    }
}

fn spawn_client_tab(body: &mut ChildSpawnerCommands, ui: &MenuUiState, ctx: &Ctx) {
    for field in TickField::ALL {
        spawn_box(body, "row-item", |row| {
            row.spawn(Text::new(field.label()));
            spawn_text_field(
                row,
                TextField::Ticks(field),
                "text-input ticks-input",
                false,
                (ctx, ui),
                &ctx.theme,
            );
        });
    }
}

fn spawn_telemetry_tab(body: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    let locked = ctx.telemetry_export.off_reason();
    let state = match locked {
        Some(reason) => reason.note(),
        None if ctx.telemetry.0 => "ON",
        None => "OFF",
    };
    // Why it is locked is its value.
    let (action, control) = if locked.is_none() {
        (
            UiAction::SetTelemetry(!ctx.telemetry.0),
            ControlState::Ready,
        )
    } else {
        (UiAction::None, ControlState::Disabled(None))
    };
    spawn_toggle_row(
        body,
        "Anonymous Telemetry",
        state,
        (MenuButtonAction(action), control),
    );
    action_btn(
        body,
        Icon::Globe,
        "WHAT IS SENT (PRIVACY.MD)",
        "btn",
        UiAction::OpenPrivacy,
        ControlState::Ready,
        fonts,
    );
}

fn spawn_menu_toggle(body: &mut ChildSpawnerCommands, label: &str, value: &str, action: UiAction) {
    spawn_toggle_row(body, label, value, MenuButtonAction(action));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_tabs_follow_set_7_and_set_8() {
        let shown: Vec<_> = SettingsTab::shown().collect();
        let expected: Vec<_> = if cfg!(target_family = "wasm") {
            vec![
                SettingsTab::General,
                SettingsTab::Controls,
                SettingsTab::Audio,
                SettingsTab::Client,
                SettingsTab::Telemetry,
            ]
        } else {
            vec![
                SettingsTab::General,
                SettingsTab::Controls,
                SettingsTab::Graphics,
                SettingsTab::Audio,
                SettingsTab::Client,
                SettingsTab::Telemetry,
            ]
        };
        assert_eq!(shown, expected);
    }

    #[test]
    fn scroll_spy_tracks_topmost_passed_section_and_bottom_clamp() {
        let at_top = [
            (KeyGroup::Riding, 0.0),
            (KeyGroup::OnFoot, 200.0),
            (KeyGroup::General, 600.0),
        ];
        assert_eq!(
            active_controls_section(at_top, 0.0, 400.0),
            KeyGroup::Riding
        );

        let mid = [
            (KeyGroup::Riding, -220.0),
            (KeyGroup::OnFoot, -20.0),
            (KeyGroup::General, 380.0),
        ];
        assert_eq!(active_controls_section(mid, 220.0, 400.0), KeyGroup::OnFoot);

        // At max scroll, General is active even if its header hasn't reached the top.
        let at_bottom = [
            (KeyGroup::Riding, -400.0),
            (KeyGroup::OnFoot, -200.0),
            (KeyGroup::General, 200.0),
        ];
        assert_eq!(
            active_controls_section(at_bottom, 400.0, 400.0),
            KeyGroup::General
        );

        // When content fits without scrolling, do not force the last section.
        assert_eq!(active_controls_section(at_top, 0.0, 0.0), KeyGroup::Riding);
    }

    #[test]
    fn client_reset_leaves_the_other_session_params_alone() {
        let mut edited = SessionParams {
            connect_timeout_secs: SessionParams::default().connect_timeout_secs + 1.0,
            ..default()
        };
        let kept = edited.clone();
        for field in TickField::ALL {
            *field.of_mut(&mut edited) += 1;
        }
        let mut app = App::new();
        app.add_message::<AlertResolved>()
            .insert_resource(MenuUiState {
                settings_tab: SettingsTab::Client,
                ..default()
            })
            .insert_resource(edited)
            .add_systems(Update, resolve_reset);
        app.world_mut().write_message(AlertResolved {
            tag: Some(RESET_ALERT),
            choice: Some(RESET_CHOICE),
        });
        app.update();
        let expected = SessionParams {
            connect_timeout_secs: kept.connect_timeout_secs,
            ..default()
        };
        assert_eq!(*app.world().resource::<SessionParams>(), expected);
    }

    #[test]
    fn controls_reset_runs_only_once_confirmed() {
        let mut app = App::new();
        app.add_message::<AlertResolved>()
            .insert_resource(MenuUiState {
                settings_tab: SettingsTab::Controls,
                ..default()
            })
            .insert_resource(AimSettings {
                sensitivity: 2.5,
                invert_y: true,
            })
            .init_resource::<KeyBindings>()
            .init_resource::<RebindState>()
            .add_systems(Update, resolve_reset);

        // Cancel and Escape leave settings untouched.
        for choice in [None, Some(RESET_CHOICE + 1)] {
            app.world_mut().write_message(AlertResolved {
                tag: Some(RESET_ALERT),
                choice,
            });
            app.update();
            assert!(app.world().resource::<AimSettings>().invert_y);
        }

        // Confirming resets AimSettings and bindings for Controls.
        app.world_mut().write_message(AlertResolved {
            tag: Some(RESET_ALERT),
            choice: Some(RESET_CHOICE),
        });
        app.update();
        assert_eq!(
            *app.world().resource::<AimSettings>(),
            AimSettings::default()
        );
    }
}
