//! SETTINGS tab: General, Controls, On foot, Graphics (desktop), Audio and
//! Telemetry sub-tabs + Reset.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::settings::{
    FPS_CAPS, Fader, KeyAction, KeyGroup, MAX_KEYS_PER_ACTION, MAX_SENSITIVITY, MIN_SENSITIVITY,
    Monitors, OverlayLevel, key_label,
};
use client_core::theme::ThemeId;
use client_core::ui::InterfaceScale;

use super::action_btn;
use super::actions::{monitor_choice, monitor_choices};
use super::state::{
    Ctx, MenuButtonAction, MenuSlider, MenuUiState, SettingsTab, SliderTarget, UiAction,
};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{
    ControlState, spawn_box, spawn_card_header, spawn_icon_button, spawn_slider_row,
    spawn_stepper_row, spawn_text_button, spawn_toggle_row,
};

pub(super) fn spawn_settings_tab(
    parent: &mut ChildSpawnerCommands,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    spawn_box(parent, "stage-container", |row| {
        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                spawn_card_header(card, Icon::Settings, "SETTINGS", "", fonts);
                spawn_box(card, "nav-tabs", |tabs| {
                    for tab in SettingsTab::shown() {
                        let active = ui.settings_tab == tab;
                        spawn_text_button(
                            tabs,
                            tab.label(),
                            if active { "nav-tab active" } else { "nav-tab" },
                            MenuButtonAction(UiAction::SwitchSettingsTab(tab)),
                        );
                    }
                });

                match ui.settings_tab {
                    SettingsTab::General => spawn_general_tab(card, ctx, fonts),
                    SettingsTab::Controls => spawn_controls_tab(card, ctx, fonts),
                    SettingsTab::OnFoot => spawn_on_foot_tab(card, ui, ctx, fonts),
                    SettingsTab::Graphics => spawn_graphics_tab(card, ctx, fonts),
                    SettingsTab::Audio => spawn_audio_tab(card, ui, ctx),
                    SettingsTab::Telemetry => spawn_telemetry_tab(card, ctx, fonts),
                }

                action_btn(
                    card,
                    Icon::RotateCcw,
                    "RESET TAB TO DEFAULTS",
                    "btn",
                    UiAction::ResetSettingsTab,
                    ControlState::Ready,
                    fonts,
                );
            });
        });
    });
}

fn spawn_general_tab(card: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    let next_theme = if ctx.theme.id == ThemeId::Grid82 {
        ThemeId::Arcade
    } else {
        ThemeId::Grid82
    };
    spawn_menu_toggle(
        card,
        "Theme",
        ctx.theme.id.label(),
        UiAction::SetTheme(next_theme),
    );
    spawn_menu_toggle(
        card,
        "Camera Rotation",
        if ctx.camera.rotate { "ON" } else { "OFF" },
        UiAction::SetCameraRotation(!ctx.camera.rotate),
    );
    spawn_stepper_row(
        card,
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
        card,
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

fn spawn_controls_tab(card: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    spawn_key_error(card, ctx);
    spawn_key_rows(card, ctx, fonts, KeyGroup::Riding);
    spawn_key_rows(card, ctx, fonts, KeyGroup::General);
}

fn spawn_on_foot_tab(
    card: &mut ChildSpawnerCommands,
    ui: &MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let sensitivity = ctx.aim.sensitivity;
    spawn_slider_row(
        card,
        "Mouse Sensitivity",
        &format!("{sensitivity:.2}x"),
        (sensitivity - MIN_SENSITIVITY) / (MAX_SENSITIVITY - MIN_SENSITIVITY),
        ui.active_slider == Some(SliderTarget::Sensitivity),
        MenuSlider(SliderTarget::Sensitivity),
    );
    spawn_menu_toggle(
        card,
        "Invert Y",
        on_off(ctx.aim.invert_y),
        UiAction::SetInvertY(!ctx.aim.invert_y),
    );
    spawn_key_error(card, ctx);
    spawn_key_rows(card, ctx, fonts, KeyGroup::OnFoot);
}

fn spawn_graphics_tab(card: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    let display = &*ctx.display;
    spawn_menu_toggle(
        card,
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
        card,
        "Monitor",
        &label,
        &monitor_choices(monitors),
        &choice,
        UiAction::StepMonitor,
        fonts,
    );
    spawn_menu_toggle(
        card,
        "VSync",
        on_off(display.vsync),
        UiAction::SetVsync(!display.vsync),
    );
    let cap = display
        .fps_cap
        .map_or_else(|| "Off".to_owned(), |fps| format!("{fps} FPS"));
    spawn_stepper(
        card,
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
    card: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    all: &[T],
    current: &T,
    step: fn(i32) -> UiAction,
    fonts: &UiFonts,
) {
    spawn_stepper_row(
        card,
        label,
        value,
        step_button(step(-1), all.first() != Some(current)),
        step_button(step(1), all.last() != Some(current)),
        fonts,
    );
}

fn spawn_key_error(card: &mut ChildSpawnerCommands, ctx: &Ctx) {
    if let Some(err) = &ctx.rebind.error {
        card.spawn((Text::new(err.clone()), ClassList::new("banner-error")));
    }
}

/// One row per action of a group: its keys and the button that adds one.
fn spawn_key_rows(card: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts, group: KeyGroup) {
    for action in KeyAction::ALL.into_iter().filter(|a| a.group() == group) {
        spawn_box(card, "row-item", |r| {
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

fn spawn_audio_tab(card: &mut ChildSpawnerCommands, ui: &MenuUiState, ctx: &Ctx) {
    spawn_menu_toggle(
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
            ui.active_slider == Some(target),
            MenuSlider(target),
        );
    }
}

fn spawn_telemetry_tab(card: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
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
        card,
        "Anonymous Telemetry",
        state,
        (MenuButtonAction(action), control),
    );
    action_btn(
        card,
        Icon::Globe,
        "WHAT IS SENT (PRIVACY.MD)",
        "btn",
        UiAction::OpenPrivacy,
        ControlState::Ready,
        fonts,
    );
}

fn spawn_menu_toggle(card: &mut ChildSpawnerCommands, label: &str, value: &str, action: UiAction) {
    spawn_toggle_row(card, label, value, MenuButtonAction(action));
}
