//! Dispatch of menu [`UiAction`]s to session, host, settings, and look state.

use bevy::prelude::*;
use client_core::look::{Look, random_look};
use client_core::play::{HostCommand, MenuScreen, MenuState, StopLocalGame, UiSound};
use client_core::settings::{
    AimSettings, AudioSettings, CameraSettings, DisplaySettings, FPS_CAPS, KeyGroup, MonitorId,
    Monitors, OverlayLevel, PlayerName,
};
use client_core::theme::Theme;
use client_core::ui::InterfaceScale;
use client_lobby::telemetry::{PRIVACY_URL, TelemetryChoice};
use client_session::connection::{AutoConnect, IDLE_STATUS};
use game::practice::PRESETS as MODES;
use shared::protocol::sanitize_name;
use tracing::warn;

use super::host_configs::{HostConfigStore, PendingReplace};
use super::host_import::HostImport;
use super::replays;
use super::state::{Ctx, HostMode, MenuUiState, Scroll, SettingsTab, UiAction, can_host};
use crate::notice::{Alert, AlertButton, NoticeLevel, Notices};
use crate::overlay::tutorial::TutorialState;

/// Tag of the alert that asks before the hosted server stops.
pub(super) const STOP_ALERT: &str = "host-stop";
/// `STOP_ALERT`'s button that stops it.
pub(super) const STOP_CHOICE: usize = 0;

/// Tag of the alert that asks before unsaved host TOML is replaced.
pub(super) const DISCARD_ALERT: &str = "host-discard";
/// `DISCARD_ALERT`'s button that discards the changes.
pub(super) const DISCARD_CHOICE: usize = 0;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_action(
    action: UiAction,
    ctx: &mut Ctx,
    menu: &mut MenuState,
    ui: &mut MenuUiState,
    import: &mut HostImport,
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
    // Any control other than the list's own toggle closes the host list.
    if !matches!(action, UiAction::ToggleHostDropdown) {
        ui.host_dropdown = false;
    }

    let activity = ctx.activity();
    let (idle, local_ok) = (activity.idle(), activity.can_play_local());
    if ctx.name.is_blank() {
        *ctx.name = PlayerName::default();
    }
    let join_name = sanitize_name(&ctx.name.0);

    match action {
        UiAction::None => {}
        UiAction::SwitchScreen(target) => {
            menu.screen = target;
            if target == MenuScreen::History {
                replays::refresh(ui, ctx.replays.as_deref());
            } else if target == MenuScreen::Rooms {
                ctx.browser.request_refresh(&ctx.config);
            } else if matches!(target, MenuScreen::Leaderboard | MenuScreen::Player) {
                ctx.standing.refresh(&ctx.config, &ctx.accounts);
            }
        }
        UiAction::SwitchSettingsTab(tab) => {
            if ui.settings_tab != tab {
                ui.settings_tab = tab;
                ui.scroll[Scroll::SettingsBody as usize] = 0.0;
                ui.controls_jump = None;
            }
        }
        UiAction::JumpControlsSection(group) => {
            ui.controls_jump = Some(group);
            if ui.settings_tab != SettingsTab::Controls {
                ui.settings_tab = SettingsTab::Controls;
                ui.scroll[Scroll::SettingsBody as usize] = 0.0;
            } else {
                // Already on Controls: jump-scrolling needs no tree rebuild.
                return;
            }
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
        UiAction::SelectPracticeMode(idx) => ui.practice_mode = idx % MODES.len(),
        UiAction::RefreshRooms => ctx.browser.request_refresh(&ctx.config),
        UiAction::SelectRoom(id) => ui.selected_room = Some(id),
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
        UiAction::PlayReplay(index) => {
            if idle {
                menu.block_this_frame = true;
                replays::play(ui, ctx.replays.as_deref(), index, commands);
            }
        }
        UiAction::DownloadReplay(index) => {
            if let Some(entry) = ui.replays.get(index) {
                ctx.replay_downloads.request(
                    entry.match_id,
                    &join_name,
                    &ctx.config,
                    &ctx.accounts,
                );
            }
        }
        UiAction::AskDeleteReplay(index) => {
            replays::ask_delete(ui, ctx.notices.as_deref_mut(), index);
        }
        UiAction::SetHostMode(mode) => {
            if mode == HostMode::Online || can_host() {
                ui.host_mode = mode;
            }
        }
        UiAction::ToggleHostDropdown => {
            ui.host_dropdown = !ui.host_dropdown;
            ui.scroll[Scroll::HostList as usize] = 0.0;
        }
        UiAction::CloseHostDropdown => {}
        UiAction::SelectHostEntry(sel) => {
            request_replace(
                &mut ctx.host_store,
                ctx.notices.as_deref_mut(),
                PendingReplace::Select(sel),
            );
        }
        UiAction::LoadHostFile => import.request(),
        UiAction::HostStart => {
            let hz = ctx.rate.as_deref().map_or(shared::TICK_HZ, |r| r.hz());
            match ctx.host_store.room_for_start(hz) {
                Ok(room) => {
                    ctx.host_store.feedback = None;
                    ctx.host_cmd.write(HostCommand::Start { hz, room });
                }
                Err(err) => ctx.host_store.validation_error = Some(err),
            }
        }
        UiAction::AskHostStop => ask_host_stop(ctx.notices.as_deref_mut()),
        UiAction::JoinMine(port) => {
            if idle {
                menu.screen = MenuScreen::Main;
                menu.block_this_frame = true;
                ctx.host_cmd.write(HostCommand::JoinedOwn);
                let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
                ctx.session.connect(addr, &join_name, now, commands);
            }
        }
        UiAction::SaveHostCopy => {
            if let Err(err) = ctx.host_store.save_copy(ctx.host_dir.0.as_ref()) {
                ctx.host_store.feedback = Some(err);
            }
        }
        UiAction::DeleteHostSaved(slug) => {
            // The outcome, failure included, is in `host_store.feedback`.
            let _ = ctx.host_store.delete_saved(&slug, ctx.host_dir.0.as_ref());
        }
        UiAction::ToggleOnlinePrivate => ui.online.private = !ui.online.private,
        UiAction::ToggleShowPassword => ui.online.show_password = !ui.online.show_password,
        UiAction::SetLookColor(color) => {
            ctx.look.set_if_neq(Look { color });
            ui.hsv = None;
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
        UiAction::SetInvertY(invert) => {
            if ctx.aim.invert_y != invert {
                ctx.aim.invert_y = invert;
            }
        }
        UiAction::SetFullscreen(fullscreen) => {
            if ctx.display.fullscreen != fullscreen {
                ctx.display.fullscreen = fullscreen;
            }
        }
        UiAction::SetVsync(vsync) => {
            if ctx.display.vsync != vsync {
                ctx.display.vsync = vsync;
            }
        }
        UiAction::StepFpsCap(delta) => {
            let mut cap = ctx.display.fps_cap;
            step_option(&mut cap, &FPS_CAPS, delta, 0);
            if ctx.display.fps_cap != cap {
                ctx.display.fps_cap = cap;
            }
        }
        UiAction::StepMonitor(delta) => {
            let none = Monitors::default();
            let monitors = ctx.monitors.as_deref().unwrap_or(&none);
            let mut choice = monitor_choice(monitors, ctx.display.monitor.as_ref());
            step_option(&mut choice, &monitor_choices(monitors), delta, 0);
            let monitor = choice.map(|index| monitors.0[index].clone());
            if ctx.display.monitor != monitor {
                ctx.display.monitor = monitor;
            }
        }
        UiAction::SetCameraRotation(rotate) => {
            if ctx.camera.rotate != rotate {
                ctx.camera.rotate = rotate;
            }
        }
        UiAction::StepInterfaceScale(delta) => {
            step_option(&mut *ctx.interface, &InterfaceScale::ALL, delta, 2);
        }
        UiAction::StepOverlay(delta) => {
            step_option(&mut *ctx.overlay, &OverlayLevel::ALL, delta, 0);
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
                *ctx.camera = CameraSettings::default();
                *ctx.interface = InterfaceScale::default();
                *ctx.overlay = OverlayLevel::default();
            }
            SettingsTab::Controls => {
                *ctx.aim = AimSettings::default();
                ctx.rebind.capturing = None;
                ctx.rebind.error = None;
                ctx.bindings
                    .reset(&[KeyGroup::Riding, KeyGroup::OnFoot, KeyGroup::General]);
            }
            SettingsTab::Graphics => *ctx.display = DisplaySettings::default(),
            SettingsTab::Audio => *ctx.audio = AudioSettings::default(),
            SettingsTab::Telemetry => *ctx.telemetry = TelemetryChoice::default(),
        },
    }
    ui.dirty = true;
}

/// The monitor entry's values: the system's choice, then each monitor.
pub(super) fn monitor_choices(monitors: &Monitors) -> Vec<Option<usize>> {
    std::iter::once(None)
        .chain((0..monitors.0.len()).map(Some))
        .collect()
}

/// The value the saved monitor shows as: a missing one is the system's choice.
pub(super) fn monitor_choice(monitors: &Monitors, saved: Option<&MonitorId>) -> Option<usize> {
    saved.and_then(|saved| monitors.find(saved))
}

/// Replace the host editor's buffer, or ask first when that would discard
/// unsaved changes (the answer comes back as an `AlertResolved`).
pub(super) fn request_replace(
    store: &mut HostConfigStore,
    notices: Option<&mut Notices>,
    replace: PendingReplace,
) {
    if store.request(replace) {
        return;
    }
    let Some(notices) = notices else {
        // Nobody to ask: keep the edits.
        store.resolve_pending(false);
        return;
    };
    let mut buttons = vec![AlertButton::secondary("Cancel")];
    buttons.insert(DISCARD_CHOICE, AlertButton::danger("Discard"));
    notices.push_alert(Alert::choice(
        DISCARD_ALERT,
        NoticeLevel::Warning,
        "Discard unsaved changes?",
        "The room config has unsaved changes. They will be lost.",
        buttons,
    ));
}

/// Stopping the hosted server is always confirmed (the answer comes back as
/// an `AlertResolved`).
fn ask_host_stop(notices: Option<&mut Notices>) {
    let Some(notices) = notices else {
        return;
    };
    let mut buttons = vec![AlertButton::secondary("Cancel")];
    buttons.insert(STOP_CHOICE, AlertButton::danger("Stop server"));
    notices.push_alert(Alert::choice(
        STOP_ALERT,
        NoticeLevel::Warning,
        "Stop the server?",
        "Everyone connected to it will be disconnected.",
        buttons,
    ));
}

fn step_option<T: Copy + PartialEq>(current: &mut T, all: &[T], delta: i32, fallback: usize) {
    let idx = all.iter().position(|x| x == current).unwrap_or(fallback) as i32;
    let next = (idx + delta).clamp(0, all.len() as i32 - 1) as usize;
    *current = all[next];
}
