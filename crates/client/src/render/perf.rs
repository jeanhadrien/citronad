//! Performance overlay (F3): frame and network figures in the bottom-right
//! corner. Separate from the bot debug view (`debug.rs`).
//!
//! It computes nothing: every figure is read from [`FrameStats`] and
//! [`NetStats`] (`crate::stats`). The level is a player preference, saved
//! with the others and set in Settings.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use serde::{Deserialize, Serialize};

use crate::chat::ChatState;
use crate::settings::RebindState;
use crate::stats::{FrameStats, NetStats};
use crate::theme::Theme;

/// Key that cycles the overlay level.
pub const OVERLAY_KEY: KeyCode = KeyCode::F3;
/// Overlay text size (points).
const TEXT_SIZE: f32 = 12.0;
/// Distance from the screen corner (points).
const CORNER_MARGIN: f32 = 16.0;
/// Overlay text opacity, like the HUD.
const OVERLAY_ALPHA: f32 = 0.8;

/// How much the overlay shows. Ordered from least to most; F3 walks
/// [`Self::ALL`] in order. A richer level goes at the end of `ALL`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayLevel {
    #[default]
    Off,
    /// One number: frames per second.
    Fps,
    /// Frame and network figures.
    Net,
}

impl OverlayLevel {
    pub const ALL: [Self; 3] = [Self::Off, Self::Fps, Self::Net];

    /// The next level, wrapping back to `Off`.
    pub fn next(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|&level| level == self)
            .unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fps => "FPS",
            Self::Net => "Network",
        }
    }
}

/// F3 cycles the level, except while a key binding is being captured (the
/// capture owns the next press) or the chat box is open.
pub fn cycle_overlay(
    keys: Res<ButtonInput<KeyCode>>,
    rebind: Res<RebindState>,
    chat: Res<ChatState>,
    mut level: ResMut<OverlayLevel>,
) {
    if keys.just_pressed(OVERLAY_KEY) && rebind.capturing.is_none() && !chat.captures_input() {
        *level = level.next();
    }
}

/// The overlay's lines for `level`; empty when off. Pure so tests skip egui.
pub fn overlay_lines(level: OverlayLevel, frame: &FrameStats, net: &NetStats) -> Vec<String> {
    let fps = format!("{:.0} fps", frame.fps);
    match level {
        OverlayLevel::Off => Vec::new(),
        OverlayLevel::Fps => vec![fps],
        OverlayLevel::Net => {
            let mut lines = vec![
                fps,
                format!(
                    "frame {:.1} ms  p99 {:.1} ms  hitches {}",
                    frame.frame_ms, frame.frame_p99_ms, frame.hitches
                ),
            ];
            if net.connected {
                lines.push(format!(
                    "ping {} ms  jitter {} ms  loss {:.1}%",
                    net.rtt.as_millis(),
                    net.jitter.as_millis(),
                    net.loss * 100.0
                ));
            } else {
                lines.push("offline".to_owned());
            }
            let depth = net
                .rollback_depth
                .map_or_else(|| "-".to_owned(), |depth| format!("{depth:.1}"));
            lines.push(format!(
                "rollbacks {:.1}/s  depth {depth}  total {}",
                net.rollbacks_per_sec, net.rollbacks
            ));
            lines.push(format!(
                "turns late {}/{}  rejected {}",
                net.turns.late(),
                net.turns.total(),
                net.turns.rejected_late + net.turns.rejected_other
            ));
            lines
        }
    }
}

pub fn perf_overlay_ui(
    mut contexts: EguiContexts,
    level: Res<OverlayLevel>,
    frame: Res<FrameStats>,
    net: Res<NetStats>,
    theme: Res<Theme>,
) {
    let lines = overlay_lines(*level, &frame, &net);
    if lines.is_empty() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    // Above the menu backdrop, so the counter stays readable in menus.
    egui::Area::new("perf_overlay".into())
        .anchor(egui::Align2::RIGHT_BOTTOM, [-CORNER_MARGIN, -CORNER_MARGIN])
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            for line in lines {
                ui.label(
                    egui::RichText::new(line)
                        .size(TEXT_SIZE)
                        .family(egui::FontFamily::Monospace)
                        .color(theme.body.egui().gamma_multiply(OVERLAY_ALPHA)),
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use std::time::Duration;

    #[test]
    fn f3_walks_every_level_and_wraps() {
        let mut level = OverlayLevel::default();
        assert_eq!(level, OverlayLevel::Off);
        let mut seen = Vec::new();
        for _ in 0..OverlayLevel::ALL.len() {
            level = level.next();
            seen.push(level);
        }
        assert_eq!(
            seen,
            vec![OverlayLevel::Fps, OverlayLevel::Net, OverlayLevel::Off]
        );
    }

    fn key_world() -> World {
        let mut world = World::new();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<RebindState>();
        world.init_resource::<ChatState>();
        world.init_resource::<OverlayLevel>();
        world
    }

    fn press_f3(world: &mut World) {
        let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
        keys.release(OVERLAY_KEY);
        keys.clear();
        keys.press(OVERLAY_KEY);
        world.run_system_once(cycle_overlay).unwrap();
    }

    #[test]
    fn f3_cycles_unless_a_binding_or_chat_takes_the_key() {
        let mut world = key_world();
        press_f3(&mut world);
        assert_eq!(*world.resource::<OverlayLevel>(), OverlayLevel::Fps);
        world.resource_mut::<RebindState>().capturing = Some((crate::settings::TurnSide::Left, 0));
        press_f3(&mut world);
        assert_eq!(*world.resource::<OverlayLevel>(), OverlayLevel::Fps);
        world.resource_mut::<RebindState>().capturing = None;
        world.resource_mut::<ChatState>().typing = true;
        press_f3(&mut world);
        assert_eq!(*world.resource::<OverlayLevel>(), OverlayLevel::Fps);
        world.resource_mut::<ChatState>().typing = false;
        press_f3(&mut world);
        assert_eq!(*world.resource::<OverlayLevel>(), OverlayLevel::Net);
        // Next frames with the key held, not pressed again: no change.
        world.resource_mut::<ButtonInput<KeyCode>>().clear();
        world.run_system_once(cycle_overlay).unwrap();
        world.run_system_once(cycle_overlay).unwrap();
        assert_eq!(*world.resource::<OverlayLevel>(), OverlayLevel::Net);
    }

    #[test]
    fn each_level_shows_its_figures() {
        let frame = FrameStats {
            fps: 143.6,
            frame_ms: 7.0,
            frame_p99_ms: 12.34,
            hitches: 2,
        };
        let mut net = NetStats {
            connected: true,
            rtt: Duration::from_millis(21),
            jitter: Duration::from_millis(3),
            loss: 0.015,
            rollbacks: 40,
            rollbacks_per_sec: 1.5,
            rollback_depth: Some(4.0),
            ..Default::default()
        };
        net.turns.on_time = 9;
        net.turns.applied_late = 1;
        assert!(overlay_lines(OverlayLevel::Off, &frame, &net).is_empty());
        assert_eq!(
            overlay_lines(OverlayLevel::Fps, &frame, &net),
            vec!["144 fps"]
        );
        let lines = overlay_lines(OverlayLevel::Net, &frame, &net);
        assert_eq!(
            lines,
            vec![
                "144 fps",
                "frame 7.0 ms  p99 12.3 ms  hitches 2",
                "ping 21 ms  jitter 3 ms  loss 1.5%",
                "rollbacks 1.5/s  depth 4.0  total 40",
                "turns late 1/10  rejected 0",
            ]
        );
        net.connected = false;
        net.rollback_depth = None;
        let lines = overlay_lines(OverlayLevel::Net, &frame, &net);
        assert_eq!(lines[2], "offline");
        assert!(lines[3].contains("depth -"));
    }
}
