//! Dispatch of menu [`UiAction`]s to session, host, settings, and look state.

use bevy::prelude::*;
use client_core::look::{Look, random_look};
use client_core::play::{HostCommand, MenuScreen, MenuState, StopLocalGame, UiSound};
use client_core::settings::{
    AudioSettings, CameraSettings, FxSettings, OverlayLevel, PlayerName, TurnBindings,
};
use client_core::theme::Theme;
use client_core::ui::InterfaceScale;
use client_lobby::telemetry::{PRIVACY_URL, TelemetryChoice};
use client_session::connection::{AutoConnect, IDLE_STATUS};
use game::practice::PRESETS as MODES;
use shared::protocol::sanitize_name;
use tracing::warn;

use super::state::{Ctx, MenuUiState, SettingsTab, UiAction};
use crate::overlay::tutorial::TutorialState;

pub(super) fn apply_action(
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
        UiAction::SwitchSettingsTab(tab) => ui.settings_tab = tab,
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
                Err(err) => ctx.host_store.validation_error = Some(err),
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
            SettingsTab::Audio => *ctx.audio = AudioSettings::default(),
            SettingsTab::Telemetry => *ctx.telemetry = TelemetryChoice::default(),
        },
    }
    ui.dirty = true;
}

fn step_option<T: Copy + PartialEq>(current: &mut T, all: &[T], delta: i32, fallback: usize) {
    let idx = all.iter().position(|x| x == current).unwrap_or(fallback) as i32;
    let next = (idx + delta).clamp(0, all.len() as i32 - 1) as usize;
    *current = all[next];
}
