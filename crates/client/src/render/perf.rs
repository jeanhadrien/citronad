//! Performance overlay (F3): frame and network figures in the bottom-right
//! corner. Separate from the bot debug view (`debug.rs`).
//!
//! It computes nothing: every figure is read from [`FrameStats`],
//! [`NetStats`], [`GraphHistory`] and [`RemoteServerStats`] (`crate::stats`).
//! From `net` up it also shows the short session id
//! (`telemetry::session_id`), which a player quotes in a bug report.
//! The level is a player preference, saved with the others and set in
//! Settings. At [`OverlayLevel::Full`] the client subscribes to the server's
//! figures (`stats::sync_figures_subscription`).

use std::collections::VecDeque;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use serde::{Deserialize, Serialize};

use crate::chat::ChatState;
use crate::settings::RebindState;
use crate::stats::{
    FRAME_PERCENTILE, FrameStats, GRAPH_SAMPLES, GraphHistory, HITCH_MS, NetStats,
    ROLLBACK_WINDOW_SECS, RemoteServerStats,
};
use crate::theme::{Rgb, Theme};

/// Key that cycles the overlay level.
pub const OVERLAY_KEY: KeyCode = KeyCode::F3;
/// Overlay text size (points).
const TEXT_SIZE: f32 = 9.0;
/// Distance from the screen corner (points).
const CORNER_MARGIN: f32 = 8.0;
/// Overlay text opacity, like the HUD.
const OVERLAY_ALPHA: f32 = 0.6;
/// Size of one graph (points).
const GRAPH_WIDTH: f32 = 170.0;
const GRAPH_HEIGHT: f32 = 36.0;
/// Lowest top of the frame-time graph (ms): one 60 Hz frame, so a smooth
/// run sits low instead of filling the box.
const FRAME_GRAPH_FLOOR_MS: f32 = 1000.0 / 60.0;
/// Lowest top of the ping graph (ms).
const PING_GRAPH_FLOOR_MS: f32 = 50.0;
/// Opacity of the graph backdrop (out of 255).
const GRAPH_FILL_ALPHA: u8 = 48;

/// The F3 overlay's and the figures' numbers, as a resource so the workbench
/// can edit them. `graph_fill_alpha` is out of 255 (larger values count as
/// 255); the history lengths stay consts (`stats::GRAPH_SAMPLES`).
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct PerfParams {
    #[reflect(@6.0..=32.0)]
    pub text_size: f32,
    #[reflect(@0.0..=100.0)]
    pub corner_margin: f32,
    #[reflect(@0.0..=1.0)]
    pub overlay_alpha: f32,
    #[reflect(@50.0..=600.0)]
    pub graph_width: f32,
    #[reflect(@10.0..=200.0)]
    pub graph_height: f32,
    #[reflect(@1.0..=100.0)]
    pub frame_graph_floor_ms: f32,
    #[reflect(@1.0..=300.0)]
    pub ping_graph_floor_ms: f32,
    #[reflect(@0.0..=255.0)]
    pub graph_fill_alpha: u32,
    #[reflect(@10.0..=500.0)]
    pub hitch_ms: f64,
    #[reflect(@0.5..=1.0)]
    pub frame_percentile: f64,
    #[reflect(@0.5..=30.0)]
    pub rollback_window_secs: f64,
}

impl Default for PerfParams {
    fn default() -> Self {
        PerfParams {
            text_size: TEXT_SIZE,
            corner_margin: CORNER_MARGIN,
            overlay_alpha: OVERLAY_ALPHA,
            graph_width: GRAPH_WIDTH,
            graph_height: GRAPH_HEIGHT,
            frame_graph_floor_ms: FRAME_GRAPH_FLOOR_MS,
            ping_graph_floor_ms: PING_GRAPH_FLOOR_MS,
            graph_fill_alpha: u32::from(GRAPH_FILL_ALPHA),
            hitch_ms: HITCH_MS,
            frame_percentile: FRAME_PERCENTILE,
            rollback_window_secs: ROLLBACK_WINDOW_SECS,
        }
    }
}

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
    /// `Net`, plus the server's figures and a frame-time and ping graph.
    Full,
}

impl OverlayLevel {
    pub const ALL: [Self; 4] = [Self::Off, Self::Fps, Self::Net, Self::Full];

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
            Self::Full => "Full",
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

/// The overlay's lines for `level`; empty when off. `session` is the short
/// session id. Pure so tests skip egui.
pub fn overlay_lines(
    level: OverlayLevel,
    frame: &FrameStats,
    net: &NetStats,
    server: &RemoteServerStats,
    session: &str,
) -> Vec<String> {
    let fps = format!("{:.0} fps", frame.fps);
    match level {
        OverlayLevel::Off => Vec::new(),
        OverlayLevel::Fps => vec![fps],
        OverlayLevel::Full => {
            let mut lines = overlay_lines(OverlayLevel::Net, frame, net, server, session);
            lines.extend(server_lines(net, server));
            lines
        }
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
            lines.push(format!("session {session}"));
            lines
        }
    }
}

/// The server's lines of the `Full` level: its figures, or why there are none.
fn server_lines(net: &NetStats, server: &RemoteServerStats) -> Vec<String> {
    if !net.connected {
        return vec!["server: no data (offline)".to_owned()];
    }
    let Some(figures) = server.latest else {
        return vec!["server: no data yet".to_owned()];
    };
    vec![
        format!(
            "server tick p50 {:.2} ms  p99 {:.2} ms  overruns {}",
            figures.tick_p50_ms(),
            figures.tick_p99_ms(),
            figures.overruns
        ),
        format!(
            "server riders {} + {} bots  loss {:.1}%",
            figures.humans,
            figures.bots,
            figures.loss() * 100.0
        ),
        format!(
            "server link in {:.1} kB/s  out {:.1} kB/s",
            f64::from(figures.bytes_in_per_sec) / 1000.0,
            f64::from(figures.bytes_out_per_sec) / 1000.0
        ),
    ]
}

fn egui_color(c: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(c.0, c.1, c.2)
}

/// A line graph of `values` (oldest first) in a fixed box, scaled to their
/// maximum but never below `floor`, with its caption above.
fn graph(
    ui: &mut egui::Ui,
    caption: &str,
    values: &VecDeque<f32>,
    floor: f32,
    theme: &Theme,
    params: &PerfParams,
) {
    let max = values.iter().copied().fold(0.0_f32, f32::max);
    ui.label(
        egui::RichText::new(format!("{caption}  max {max:.1} ms"))
            .size(params.text_size)
            .family(egui::FontFamily::Monospace)
            .color(egui_color(theme.body).gamma_multiply(params.overlay_alpha)),
    );
    let size = egui::vec2(params.graph_width, params.graph_height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        0.0,
        egui::Color32::from_rgba_unmultiplied(
            theme.track.0,
            theme.track.1,
            theme.track.2,
            params.graph_fill_alpha.min(255) as u8,
        ),
    );
    if values.len() < 2 {
        return;
    }
    let top = max.max(floor);
    let step = rect.width() / (GRAPH_SAMPLES - 1) as f32;
    // Newest at the right edge, so a short history grows from the right.
    let start = rect.right() - step * (values.len() - 1) as f32;
    let points: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, &value)| {
            let y = rect.bottom() - rect.height() * (value / top).clamp(0.0, 1.0);
            egui::pos2(start + step * i as f32, y)
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(
            1.0,
            egui_color(theme.accent).gamma_multiply(params.overlay_alpha),
        ),
    ));
}

pub fn perf_overlay_ui(
    mut contexts: EguiContexts,
    level: Res<OverlayLevel>,
    frame: Res<FrameStats>,
    net: Res<NetStats>,
    server: Res<RemoteServerStats>,
    history: Res<GraphHistory>,
    theme: Res<Theme>,
    params: Res<PerfParams>,
) {
    let lines = overlay_lines(*level, &frame, &net, &server, telemetry::session_id());
    if lines.is_empty() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    // Above the menu backdrop, so the counter stays readable in menus.
    egui::Area::new("perf_overlay".into())
        .anchor(
            egui::Align2::RIGHT_BOTTOM,
            [-params.corner_margin, -params.corner_margin],
        )
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            if *level == OverlayLevel::Full {
                let floor = params.frame_graph_floor_ms;
                graph(ui, "frame", &history.frame_ms, floor, &theme, &params);
                let floor = params.ping_graph_floor_ms;
                graph(ui, "ping", &history.ping_ms, floor, &theme, &params);
            }
            for line in lines {
                ui.label(
                    egui::RichText::new(line)
                        .size(params.text_size)
                        .family(egui::FontFamily::Monospace)
                        .color(egui_color(theme.body).gamma_multiply(params.overlay_alpha)),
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
            vec![
                OverlayLevel::Fps,
                OverlayLevel::Net,
                OverlayLevel::Full,
                OverlayLevel::Off
            ]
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
        world.resource_mut::<RebindState>().capturing = Some((crate::settings::KeyAction::Left, 0));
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

    const SESSION: &str = "1a2b3c4d";

    #[test]
    fn each_level_shows_its_figures() {
        let frame = FrameStats {
            fps: 143.6,
            frame_ms: 7.0,
            frame_p99_ms: 12.34,
            hitches: 2,
            ..Default::default()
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
        let server = RemoteServerStats::default();
        assert!(overlay_lines(OverlayLevel::Off, &frame, &net, &server, SESSION).is_empty());
        assert_eq!(
            overlay_lines(OverlayLevel::Fps, &frame, &net, &server, SESSION),
            vec!["144 fps"]
        );
        let lines = overlay_lines(OverlayLevel::Net, &frame, &net, &server, SESSION);
        assert_eq!(
            lines,
            vec![
                "144 fps",
                "frame 7.0 ms  p99 12.3 ms  hitches 2",
                "ping 21 ms  jitter 3 ms  loss 1.5%",
                "rollbacks 1.5/s  depth 4.0  total 40",
                "turns late 1/10  rejected 0",
                "session 1a2b3c4d",
            ]
        );
        net.connected = false;
        net.rollback_depth = None;
        let lines = overlay_lines(OverlayLevel::Net, &frame, &net, &server, SESSION);
        assert_eq!(lines[2], "offline");
        assert!(lines[3].contains("depth -"));
    }

    #[test]
    fn full_adds_the_server_figures_or_says_why_there_are_none() {
        let frame = FrameStats::default();
        let mut net = NetStats::default();
        let mut server = RemoteServerStats::default();
        let net_lines = overlay_lines(OverlayLevel::Net, &frame, &net, &server, SESSION);
        let full = overlay_lines(OverlayLevel::Full, &frame, &net, &server, SESSION);
        assert_eq!(
            full[..net_lines.len()],
            net_lines[..],
            "everything Net shows"
        );
        assert_eq!(full[net_lines.len()..], ["server: no data (offline)"]);
        net.connected = true;
        let full = overlay_lines(OverlayLevel::Full, &frame, &net, &server, SESSION);
        assert_eq!(full.last().unwrap(), "server: no data yet");
        server.latest = Some(shared::protocol::ServerFigures {
            tick_p50_us: 420,
            tick_p99_us: 1_250,
            overruns: 3,
            humans: 2,
            bots: 5,
            loss_bp: 150,
            bytes_in_per_sec: 1_800,
            bytes_out_per_sec: 14_000,
        });
        let full = overlay_lines(OverlayLevel::Full, &frame, &net, &server, SESSION);
        assert_eq!(
            full[full.len() - 3..],
            [
                "server tick p50 0.42 ms  p99 1.25 ms  overruns 3",
                "server riders 2 + 5 bots  loss 1.5%",
                "server link in 1.8 kB/s  out 14.0 kB/s",
            ]
        );
    }
}
