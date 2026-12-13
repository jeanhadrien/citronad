//! SETTINGS tab: General, Controls, Audio, and Telemetry sub-tabs + Reset.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use client_core::settings::{Fader, KeyAction, MAX_KEYS_PER_ACTION, key_label};
use client_core::theme::ThemeId;

use super::action_btn;
use super::state::{
    Ctx, MenuButtonAction, MenuSlider, MenuUiState, SettingsTab, SliderTarget, UiAction,
};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{
    spawn_box, spawn_card_header, spawn_icon_button, spawn_slider_row, spawn_stepper_row,
    spawn_text_button, spawn_toggle_row,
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
                            MenuButtonAction::enabled(UiAction::SwitchSettingsTab(tab)),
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
                    true,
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
        MenuButtonAction::enabled(UiAction::StepInterfaceScale(-1)),
        MenuButtonAction::enabled(UiAction::StepInterfaceScale(1)),
        fonts,
    );
    spawn_stepper_row(
        card,
        "Perf Overlay (F3)",
        ctx.overlay.label(),
        MenuButtonAction::enabled(UiAction::StepOverlay(-1)),
        MenuButtonAction::enabled(UiAction::StepOverlay(1)),
        fonts,
    );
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
                    let waiting = ctx.rebind.capturing == Some((side, idx));
                    let text = if waiting {
                        "PRESS KEY...".to_owned()
                    } else {
                        key_label(b).to_owned()
                    };
                    action_btn(
                        chips,
                        Icon::Keyboard,
                        &text,
                        if waiting { "btn btn-primary" } else { "btn" },
                        UiAction::StartCapture(side, idx),
                        true,
                        fonts,
                    );
                    if bound.len() > 1 || side == KeyAction::Brake {
                        spawn_icon_button(
                            chips,
                            Icon::X,
                            "icon-sm",
                            "icon-btn danger",
                            MenuButtonAction::enabled(UiAction::RemoveKey(side, idx)),
                            fonts,
                        );
                    }
                }
                if bound.len() < MAX_KEYS_PER_ACTION {
                    action_btn(
                        chips,
                        Icon::Plus,
                        "ADD",
                        "btn",
                        UiAction::StartCapture(side, bound.len()),
                        true,
                        fonts,
                    );
                }
            });
        });
    }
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
    spawn_menu_toggle(
        card,
        "Anonymous Telemetry",
        state,
        if locked.is_none() {
            UiAction::SetTelemetry(!ctx.telemetry.0)
        } else {
            UiAction::None
        },
    );
    action_btn(
        card,
        Icon::Globe,
        "WHAT IS SENT (PRIVACY.MD)",
        "btn",
        UiAction::OpenPrivacy,
        true,
        fonts,
    );
}

fn spawn_menu_toggle(card: &mut ChildSpawnerCommands, label: &str, value: &str, action: UiAction) {
    let enabled = !matches!(action, UiAction::None);
    spawn_toggle_row(
        card,
        label,
        value,
        enabled,
        MenuButtonAction::new(action, enabled),
    );
}
