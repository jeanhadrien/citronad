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
/// How long the "copied diagnostics" toast stays visible (seconds).
const COPY_TOAST_SECS: f64 = 2.0;
/// Number of points in each downsampled sparkline in [`diagnostic_bundle`].
const BUNDLE_SPARKLINE_POINTS: usize = 20;

/// One-shot trigger and toast timer for `Shift+F3` diagnostic bundle copy.
#[derive(Resource, Debug, Default)]
pub struct DiagnosticCopy {
    pub pending: bool,
    pub toast_until: Option<f64>,
}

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

/// F3 cycles the level, and Shift+F3 queues a diagnostic bundle copy, except
/// while a key binding is being captured (the capture owns the next press) or
/// the chat box is open.
pub fn cycle_overlay(
    keys: Res<ButtonInput<KeyCode>>,
    rebind: Res<RebindState>,
    chat: Res<ChatState>,
    mut level: ResMut<OverlayLevel>,
    mut copy: ResMut<DiagnosticCopy>,
) {
    if keys.just_pressed(OVERLAY_KEY) && rebind.capturing.is_none() && !chat.captures_input() {
        if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
            copy.pending = true;
        } else {
            *level = level.next();
        }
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
                    "ping {} ms  jitter {} ms  up loss {:.1}%",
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
                "rollbacks {:.1}/s  depth {depth}  resyncs {}  total {}",
                net.rollbacks_per_sec, net.resyncs, net.rollbacks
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
            "server tick p50 {:.2} ms  p99 {:.2} ms  bot {:.2} ms  gap {:.1} ms  overruns {}",
            figures.tick_p50_ms(),
            figures.tick_p99_ms(),
            figures.bot_p99_ms(),
            figures.loop_gap_max_ms(),
            figures.overruns
        ),
        format!(
            "server riders {} + {} bots  down loss {:.1}%",
            figures.humans,
            figures.bots,
            figures.loss() * 100.0
        ),
        format!(
            "server link in {:.1} kB/s  out {:.1} kB/s  ({} pkt/s, {} frag)",
            f64::from(figures.bytes_in_per_sec) / 1000.0,
            f64::from(figures.bytes_out_per_sec) / 1000.0,
            figures.packets_out_per_sec,
            figures.fragments_out_per_sec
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

#[derive(Serialize)]
struct SeriesSummary {
    min: f64,
    p50: f64,
    p95: f64,
    max: f64,
    samples: Vec<f64>,
}

fn round1(v: f32) -> f64 {
    (f64::from(v) * 10.0).round() / 10.0
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn summarize_series<'a>(values: impl Iterator<Item = &'a f32>) -> Option<SeriesSummary> {
    let raw: Vec<f32> = values.copied().collect();
    if raw.is_empty() {
        return None;
    }
    let mut sorted = raw.clone();
    sorted.sort_by(f32::total_cmp);
    let pick = |q: f32| {
        let rank = (q * sorted.len() as f32).ceil() as usize;
        round1(sorted[rank.clamp(1, sorted.len()) - 1])
    };
    let n = raw.len();
    let bucket_count = n.min(BUNDLE_SPARKLINE_POINTS);
    let samples = (0..bucket_count)
        .map(|i| {
            let start = i * n / bucket_count;
            let end = ((i + 1) * n / bucket_count).max(start + 1);
            let peak = raw[start..end]
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            round1(peak)
        })
        .collect();
    Some(SeriesSummary {
        min: round1(sorted[0]),
        p50: pick(0.5),
        p95: pick(0.95),
        max: round1(sorted[sorted.len() - 1]),
        samples,
    })
}

/// Format a compact JSON diagnostic bundle for `Shift+F3` clipboard copy.
pub fn diagnostic_bundle(
    session: &str,
    tick_hz: f64,
    frame: &FrameStats,
    net: &NetStats,
    server: &RemoteServerStats,
    history: &GraphHistory,
) -> String {
    let server_json = server.latest.map(|f| {
        serde_json::json!({
            "tick_p50_ms": round2(f.tick_p50_ms()),
            "tick_p99_ms": round2(f.tick_p99_ms()),
            "bot_p99_ms": round2(f.bot_p99_ms()),
            "loop_gap_max_ms": round1(f.loop_gap_max_ms()),
            "overruns": f.overruns,
            "humans": f.humans,
            "bots": f.bots,
            "down_loss_pct": round1(f.loss() * 100.0),
            "bytes_in_per_sec": f.bytes_in_per_sec,
            "bytes_out_per_sec": f.bytes_out_per_sec,
            "packets_out_per_sec": f.packets_out_per_sec,
            "fragments_out_per_sec": f.fragments_out_per_sec,
        })
    });
    let server_out_kbs: Vec<f32> = history
        .bytes_out_history
        .iter()
        .map(|&b| b / 1000.0)
        .collect();
    let frame_json = serde_json::json!({
        "fps": round1(frame.fps as f32),
        "ms": round1(frame.frame_ms as f32),
        "p99_ms": round1(frame.frame_p99_ms as f32),
        "hitches": frame.hitches,
    });
    let net_json = serde_json::json!({
        "connected": net.connected,
        "rtt_ms": net.rtt.as_millis(),
        "jitter_ms": net.jitter.as_millis(),
        "up_loss_pct": round1(net.loss * 100.0),
        "rollbacks": net.rollbacks,
        "rollbacks_per_sec": round1(net.rollbacks_per_sec),
        "rollback_depth": net.rollback_depth.map(round1),
        "resyncs": net.resyncs,
        "resyncs_per_sec": round1(net.resyncs_per_sec),
        "last_resync_delta": net.last_resync_delta,
        "turns": {
            "on_time": net.turns.on_time,
            "applied_late": net.turns.applied_late,
            "rejected_late": net.turns.rejected_late,
            "rejected_other": net.turns.rejected_other,
        },
        "local_trail_corners": net.local_trail_corners,
    });
    let s = |v: &serde_json::Value| serde_json::to_string(v).unwrap_or_else(|_| "null".to_owned());
    let opt_series = |ser: Option<SeriesSummary>| {
        ser.and_then(|v| serde_json::to_string(&v).ok())
            .unwrap_or_else(|| "null".to_owned())
    };
    let mut lines = vec![
        "{".to_owned(),
        format!(
            "  \"session\": {}, \"version\": {}, \"tick_hz\": {tick_hz},",
            s(&serde_json::json!(session)),
            s(&serde_json::json!(env!("CARGO_PKG_VERSION"))),
        ),
        format!("  \"frame\": {},", s(&frame_json)),
        format!("  \"net\": {},", s(&net_json)),
        format!(
            "  \"server\": {},",
            server_json.as_ref().map_or_else(|| "null".to_owned(), s)
        ),
    ];
    if net.connected && server.latest.is_none() {
        lines.push("  \"server_note\": \"open F3 Full to capture server figures\",".to_owned());
    }
    lines.push("  \"history\": {".to_owned());
    lines.push(format!(
        "    \"frame_ms\": {},",
        opt_series(summarize_series(history.frame_ms.iter()))
    ));
    lines.push(format!(
        "    \"ping_ms\": {},",
        opt_series(summarize_series(history.ping_ms.iter()))
    ));
    lines.push(format!(
        "    \"server_out_kbs\": {}",
        opt_series(summarize_series(server_out_kbs.iter()))
    ));
    lines.push("  }".to_owned());
    lines.push("}".to_owned());
    lines.join("\n")
}

pub fn perf_overlay_ui(
    mut contexts: EguiContexts,
    time: Res<Time<Real>>,
    level: Res<OverlayLevel>,
    frame: Res<FrameStats>,
    net: Res<NetStats>,
    server: Res<RemoteServerStats>,
    history: Res<GraphHistory>,
    theme: Res<Theme>,
    params: Res<PerfParams>,
    tick_rate: Option<Res<shared::TickRate>>,
    mut copy: ResMut<DiagnosticCopy>,
) {
    let now = time.elapsed_secs_f64();
    let lines = overlay_lines(*level, &frame, &net, &server, telemetry::session_id());

    if copy.pending
        && let Ok(ctx) = contexts.ctx_mut()
    {
        let hz = tick_rate.as_deref().map_or(shared::TICK_HZ, |r| r.hz());
        let dump = diagnostic_bundle(telemetry::session_id(), hz, &frame, &net, &server, &history);
        ctx.copy_text(dump);
        copy.pending = false;
        copy.toast_until = Some(now + COPY_TOAST_SECS);
    }

    let show_toast = match copy.toast_until {
        Some(until) if now < until => true,
        Some(_) => {
            copy.toast_until = None;
            false
        }
        None => false,
    };

    if lines.is_empty() && !show_toast {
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
            if show_toast {
                ui.label(
                    egui::RichText::new("copied diagnostics")
                        .size(params.text_size)
                        .family(egui::FontFamily::Monospace)
                        .color(egui_color(theme.accent)),
                );
            }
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
        world.init_resource::<DiagnosticCopy>();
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

    #[test]
    fn shift_f3_queues_diagnostic_copy_without_cycling_level() {
        let mut world = key_world();
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        press_f3(&mut world);
        assert_eq!(*world.resource::<OverlayLevel>(), OverlayLevel::Off);
        assert!(world.resource::<DiagnosticCopy>().pending);

        // Ignored while capturing a binding or typing in chat.
        world.resource_mut::<DiagnosticCopy>().pending = false;
        world.resource_mut::<ChatState>().typing = true;
        press_f3(&mut world);
        assert!(!world.resource::<DiagnosticCopy>().pending);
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
                "ping 21 ms  jitter 3 ms  up loss 1.5%",
                "rollbacks 1.5/s  depth 4.0  resyncs 0  total 40",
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
            bot_p99_us: 400,
            loop_gap_max_us: 1_200,
            packets_out_per_sec: 60,
            fragments_out_per_sec: 0,
        });
        let full = overlay_lines(OverlayLevel::Full, &frame, &net, &server, SESSION);
        assert_eq!(
            full[full.len() - 3..],
            [
                "server tick p50 0.42 ms  p99 1.25 ms  bot 0.40 ms  gap 1.2 ms  overruns 3",
                "server riders 2 + 5 bots  down loss 1.5%",
                "server link in 1.8 kB/s  out 14.0 kB/s  (60 pkt/s, 0 frag)",
            ]
        );
    }

    #[test]
    fn diagnostic_bundle_produces_valid_json_with_downsampled_history() {
        let frame = FrameStats {
            fps: 120.0,
            frame_ms: 8.3,
            ..Default::default()
        };
        let net = NetStats {
            connected: true,
            resyncs: 2,
            local_trail_corners: 14,
            ..Default::default()
        };
        let server = RemoteServerStats::default();
        let mut history = GraphHistory::default();
        for i in 0..GRAPH_SAMPLES {
            history.frame_ms.push_back(i as f32);
        }
        let raw = diagnostic_bundle(SESSION, 120.0, &frame, &net, &server, &history);
        assert!(raw.lines().count() <= 30, "expected compact bundle:\n{raw}");
        assert!(!raw.contains("8.300000"), "f32 widening leak:\n{raw}");
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["session"], SESSION);
        assert_eq!(parsed["tick_hz"], 120.0);
        assert_eq!(parsed["net"]["resyncs"], 2);
        assert_eq!(parsed["net"]["local_trail_corners"], 14);
        assert!(parsed["server_note"].as_str().unwrap().contains("F3 Full"));
        let samples = parsed["history"]["frame_ms"]["samples"].as_array().unwrap();
        assert_eq!(samples.len(), BUNDLE_SPARKLINE_POINTS);
    }
}
