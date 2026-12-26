//! SETTINGS tab: General, Controls, Audio, and Telemetry sub-tabs + Reset.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::settings::OverlayLevel;
use client_core::settings::{Fader, KeyAction, MAX_KEYS_PER_ACTION, key_label};
use client_core::theme::ThemeId;
use client_core::ui::InterfaceScale;

use super::action_btn;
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
                    for tab in SettingsTab::ALL {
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
        "Particle Effects",
        if ctx.fx.enabled { "ON" } else { "OFF" },
        UiAction::SetEffects(!ctx.fx.enabled),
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
    spawn_stepper_row(
        card,
        "Perf Overlay (F3)",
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
    if let Some(err) = &ctx.rebind.error {
        card.spawn((Text::new(err.clone()), ClassList::new("banner-error")));
    }
    for side in KeyAction::ALL {
        let label = match side {
            KeyAction::Left => "Turn Left",
            KeyAction::Right => "Turn Right",
            KeyAction::Brake => "Brake",
        };
        spawn_box(card, "row-item", |r| {
            r.spawn(Text::new(label));
            spawn_box(r, "brand-group", |chips| {
                let bound = ctx.bindings.keys(side);
                for (idx, b) in bound.iter().enumerate() {
                    spawn_capture_button(
                        chips,
                        Icon::Keyboard,
                        key_label(b),
                        (side, idx),
                        ctx,
                        fonts,
                    );
                    if bound.len() > 1 || side == KeyAction::Brake {
                        spawn_icon_button(
                            chips,
                            Icon::X,
                            "icon-sm",
                            "icon-btn danger",
                            "Remove this key",
                            MenuButtonAction(UiAction::RemoveKey(side, idx)),
                            fonts,
                        );
                    }
                }
                if bound.len() < MAX_KEYS_PER_ACTION {
                    spawn_capture_button(chips, Icon::Plus, "ADD", (side, bound.len()), ctx, fonts);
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
    (side, idx): (KeyAction, usize),
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let (class, state) = if ctx.rebind.capturing == Some((side, idx)) {
        (
            "btn waiting",
            ControlState::Busy("PRESS A KEY · ESC CANCELS".into()),
        )
    } else {
        ("btn", ControlState::Ready)
    };
    action_btn(
        parent,
        icon,
        label,
        class,
        UiAction::StartCapture(side, idx),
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
