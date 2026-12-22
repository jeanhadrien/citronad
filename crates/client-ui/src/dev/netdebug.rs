//! The netcode drawer of the replay viewer (`F4`): one lane per timeline, the
//! problems, and the ghosts' labels in the world. An egui dev overlay, above
//! the viewer's timeline.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use citronad_replay::{
    Compare, Correction, GhostKind, LaneKind, Problem, ProblemKind, TurnRefusal, View,
};
use client_core::play::{GhostParams, MenuState, ReplayGhosts};
use client_core::ui::UiCamera;
use client_session::viewer::{NetDebug, Viewer};

/// The drawer hangs from the top: the followed rider sits in the lower half.
const TOP_MARGIN: f32 = 8.0;
const WIDTH: f32 = 660.0;
const LANE_HEIGHT: f32 = 16.0;
/// Width of a lane's name and of its figures, in points.
const NAME_WIDTH: f32 = 80.0;
const FIGURES_WIDTH: f32 = 170.0;
/// Ticks a lane spans on each side of the playhead.
const LANE_TICKS: f32 = 30.0;
const FONT: f32 = 12.0;
/// A ghost closer than this to the server's rider is labelled "0".
const SAME_PLACE: f32 = 0.05;

fn lane_name(kind: LaneKind) -> &'static str {
    match kind {
        LaneKind::Drawn => "drawn",
        LaneKind::Received => "received",
        LaneKind::Server => "server",
        LaneKind::Predicted => "predicted",
    }
}

fn color(params: &GhostParams, kind: GhostKind) -> egui::Color32 {
    let rgb = params.rgb(kind) * 255.0;
    egui::Color32::from_rgb(rgb.x as u8, rgb.y as u8, rgb.z as u8)
}

fn lane_color(params: &GhostParams, kind: LaneKind) -> egui::Color32 {
    match kind {
        LaneKind::Drawn => color(params, GhostKind::Drawn),
        LaneKind::Received => color(params, GhostKind::Received),
        LaneKind::Server => egui::Color32::WHITE,
        LaneKind::Predicted => color(params, GhostKind::Predicted),
    }
}

fn refusal(reason: TurnRefusal) -> &'static str {
    match reason {
        TurnRefusal::StaleLife => "it was for an earlier life",
        TurnRefusal::NotAlive => "the rider was dead",
        TurnRefusal::QueueFull => "the queue was full",
        TurnRefusal::TooFarAhead => "stamped too far ahead",
        TurnRefusal::TooLate => "arrived too late",
        TurnRefusal::NotEligible => "no rider to turn",
        TurnRefusal::TooSoon => "too soon after the previous turn",
    }
}

/// What happened, in numbers.
fn describe(problem: Problem, tick_ms: f64) -> String {
    let ms = |ticks: u32| f64::from(ticks) * tick_ms;
    match problem.kind {
        ProblemKind::Rollback { from, to, own } => {
            let depth = to.wrapping_add(1).wrapping_sub(from);
            let ran = if depth == 0 {
                format!("Correction at tick {to}, no tick simulated again.")
            } else {
                format!(
                    "Rollback of {depth} tick(s), {from}..{to} ({:.0} ms).",
                    ms(depth)
                )
            };
            let Some(Correction { before, after }) = own else {
                return format!("{ran} No own rider.");
            };
            let moved = (after.x - before.x).hypot(after.y - before.y);
            let life = match (before.alive, after.alive) {
                (true, false) => " The server says dead.",
                (false, true) => " The server says alive.",
                _ => "",
            };
            if moved < f64::from(SAME_PLACE) && life.is_empty() {
                return format!("{ran} Own rider did not move (something else differed).");
            }
            format!(
                "{ran} Own rider moved {moved:.2} units, \
                 ({:.1}, {:.1}) -> ({:.1}, {:.1}).{life}",
                before.x, before.y, after.x, after.y
            )
        }
        ProblemKind::LateTurn {
            seq,
            stamped,
            applied,
        } => {
            let late = applied.wrapping_sub(stamped);
            format!(
                "Late turn #{seq}: stamped for tick {stamped}, run on tick {applied} \
                 ({late} ticks, {:.0} ms late).",
                ms(late)
            )
        }
        ProblemKind::RejectedTurn {
            seq,
            stamped,
            reason,
        } => format!(
            "Rejected turn #{seq}, stamped for tick {stamped}: {}.",
            refusal(reason)
        ),
        ProblemKind::Resync { delta } => format!(
            "Timeline resync: the client renumbered its ticks by {delta:+} ({:.0} ms).",
            f64::from(delta) * tick_ms
        ),
    }
}

/// Where every problem of the replay is, over its whole length.
fn overview(ui: &mut egui::Ui, viewer: &Viewer, compare: &Compare, view: View) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(WIDTH, 8.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(40));
    let len = viewer.len().saturating_sub(1).max(1) as f32;
    let x = |index: u32| rect.left() + index as f32 / len * rect.width();
    for problem in compare.problems() {
        let color = match problem.kind {
            ProblemKind::Rollback { .. } => egui::Color32::from_rgb(255, 80, 60),
            ProblemKind::LateTurn { .. } | ProblemKind::RejectedTurn { .. } => {
                egui::Color32::from_rgb(255, 180, 40)
            }
            ProblemKind::Resync { .. } => egui::Color32::from_rgb(90, 160, 255),
        };
        if let Some(index) = compare.position_of(problem, view) {
            painter.vline(x(index), rect.y_range(), egui::Stroke::new(1.5, color));
        }
    }
    painter.vline(
        x(viewer.position()),
        rect.expand(2.0).y_range(),
        egui::Stroke::new(2.0, egui::Color32::WHITE),
    );
}

fn lanes(ui: &mut egui::Ui, viewer: &Viewer, debug: &NetDebug, params: &GhostParams) {
    let sample = debug.sample();
    let height = LANE_HEIGHT * LaneKind::ALL.len() as f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(WIDTH, height), egui::Sense::hover());
    let painter = ui.painter();
    let font = egui::FontId::monospace(FONT);
    let (left, right) = (rect.left() + NAME_WIDTH, rect.right() - FIGURES_WIDTH);
    let middle = (left + right) / 2.0;
    let per_tick = (right - left) / 2.0 / LANE_TICKS;
    let x = |ticks: f32| middle + ticks.clamp(-LANE_TICKS, LANE_TICKS) * per_tick;
    let row = |kind: LaneKind| rect.top() + LANE_HEIGHT * (kind as usize as f32 + 0.5);
    let tick_ms = 1000.0 / viewer.tick_hz();
    painter.vline(
        middle,
        rect.y_range(),
        egui::Stroke::new(1.0, egui::Color32::from_gray(90)),
    );
    // How far off the client's idea of the server's clock can be.
    if debug.view() == View::Moment
        && let Ok(compare) = debug.compare()
        && let Some((rtt, _)) = compare.link(debug.at(viewer))
    {
        let ticks = (f64::from(rtt) / 2.0 / tick_ms) as f32;
        let band = egui::Rect::from_x_y_ranges(
            x(-ticks)..=x(ticks),
            row(LaneKind::Server) - 6.0..=row(LaneKind::Server) + 6.0,
        );
        painter.rect_filled(band, 2.0, egui::Color32::from_white_alpha(40));
    }
    for kind in LaneKind::ALL {
        let y = row(kind);
        let lane = sample.lane(kind);
        let ink = lane_color(params, kind);
        painter.text(
            egui::pos2(rect.left(), y),
            egui::Align2::LEFT_CENTER,
            lane_name(kind),
            font.clone(),
            ink,
        );
        painter.hline(
            left..=right,
            y,
            egui::Stroke::new(1.0, egui::Color32::from_gray(60)),
        );
        let figures = match (lane.tick, lane.offset) {
            (Some(tick), Some(offset)) => {
                painter.circle_filled(egui::pos2(x(offset), y), 5.0, ink);
                format!(
                    "{tick}  {offset:+.0}  {:+.0} ms",
                    f64::from(offset) * tick_ms
                )
            }
            (Some(tick), None) => format!("{tick}"),
            (None, _) if kind == LaneKind::Server => "unknown".to_owned(),
            (None, _) => "nothing".to_owned(),
        };
        painter.text(
            egui::pos2(rect.right(), y),
            egui::Align2::RIGHT_CENTER,
            figures,
            font.clone(),
            egui::Color32::WHITE,
        );
    }
    // The rollbacks and resyncs near the playhead, on the predicted lane.
    let (View::Moment, Ok(compare), Some(server)) = (
        debug.view(),
        debug.compare(),
        sample.lane(LaneKind::Server).tick,
    ) else {
        return;
    };
    let from_playhead = |tick: u32| tick.wrapping_sub(server) as i32 as f32;
    let y = row(LaneKind::Predicted);
    let red = egui::Color32::from_rgb(255, 80, 60);
    for problem in compare.problems() {
        if from_playhead(problem.moment).abs() > LANE_TICKS / 2.0 {
            continue;
        }
        match problem.kind {
            ProblemKind::Rollback { from, to, .. } => {
                // A correction of no tick still gets a mark.
                let (a, b) = (x(from_playhead(from.min(to))), x(from_playhead(to)));
                let top = y - 6.0;
                painter.line_segment(
                    [egui::pos2(a, top), egui::pos2(b, top)],
                    egui::Stroke::new(2.0, red),
                );
                // The arrow points back to where the rollback started.
                for tip in [-4.0, 4.0] {
                    painter.line_segment(
                        [egui::pos2(a, top), egui::pos2(a + 6.0, top + tip)],
                        egui::Stroke::new(2.0, red),
                    );
                }
            }
            ProblemKind::LateTurn { applied, .. } => {
                painter.text(
                    egui::pos2(x(from_playhead(applied)), row(LaneKind::Server)),
                    egui::Align2::CENTER_CENTER,
                    "!",
                    egui::FontId::monospace(FONT + 4.0),
                    egui::Color32::from_rgb(255, 180, 40),
                );
            }
            ProblemKind::RejectedTurn { stamped, .. } => {
                painter.text(
                    egui::pos2(x(from_playhead(stamped)), row(LaneKind::Server)),
                    egui::Align2::CENTER_CENTER,
                    "x",
                    egui::FontId::monospace(FONT + 4.0),
                    red,
                );
            }
            ProblemKind::Resync { .. } => {
                painter.vline(
                    x(from_playhead(problem.tick)),
                    rect.y_range(),
                    egui::Stroke::new(2.0, egui::Color32::from_rgb(90, 160, 255)),
                );
            }
        }
    }
}

/// Each ghost's name in the world, with its distance to the server's rider in
/// "same tick".
fn labels(
    ctx: &egui::Context,
    ghosts: &ReplayGhosts,
    params: &GhostParams,
    (view, tick): (View, Option<u32>),
    camera: (&Camera, &Transform),
) {
    let (camera, at) = camera;
    let global = GlobalTransform::from(*at);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        "ghost_labels".into(),
    ));
    for shown in &ghosts.0 {
        let ghost = &shown.ghost;
        let head = ghost.head.extend(params.head_height);
        let Ok(screen) = camera.world_to_viewport(&global, head) else {
            continue;
        };
        // One side and height per kind, so that close ghosts stay readable.
        let (dx, dy, align) = match ghost.kind {
            GhostKind::Predicted => (10.0, -14.0, egui::Align2::LEFT_BOTTOM),
            GhostKind::Replaced => (-10.0, -30.0, egui::Align2::RIGHT_BOTTOM),
            GhostKind::Corrected => (10.0, -30.0, egui::Align2::LEFT_BOTTOM),
            GhostKind::Drawn => (10.0, 14.0, egui::Align2::LEFT_TOP),
            GhostKind::Received => (-10.0, 14.0, egui::Align2::RIGHT_TOP),
        };
        let name = match ghost.kind {
            GhostKind::Predicted => "predicted",
            GhostKind::Replaced => "before rollback",
            GhostKind::Corrected => "after rollback",
            GhostKind::Drawn => "drawn",
            GhostKind::Received => "received",
        };
        let text = match shown.server.filter(|_| view == View::Tick) {
            Some(server) => {
                let off = server.distance(ghost.head);
                let off = if off < SAME_PLACE { 0.0 } else { off };
                // A state of another tick (a lost packet) says so.
                match tick.map_or(0, |tick| ghost.tick.wrapping_sub(tick) as i32) {
                    old @ ..0 => format!("{name} {off:.1} (tick {old})"),
                    _ => format!("{name} {off:.1}"),
                }
            }
            None => name.to_owned(),
        };
        painter.text(
            egui::pos2(screen.x + dx, screen.y + dy),
            align,
            text,
            egui::FontId::monospace(FONT),
            color(params, ghost.kind),
        );
    }
}

pub fn netdebug_ui(
    mut contexts: EguiContexts,
    viewer: Option<Res<Viewer>>,
    debug: Option<Res<NetDebug>>,
    menu: Res<MenuState>,
    ghosts: Res<ReplayGhosts>,
    params: Res<GhostParams>,
    world_camera: Query<(&Camera, &Transform), (With<Camera3d>, Without<UiCamera>)>,
) {
    let (Some(viewer), Some(debug)) = (viewer, debug) else {
        return;
    };
    if !debug.open() || menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    if let Ok(camera) = world_camera.single() {
        let shown = (debug.view(), debug.sample().lane(LaneKind::Server).tick);
        labels(ctx, &ghosts, &params, shown, camera);
    }
    let tick_ms = 1000.0 / viewer.tick_hz();
    egui::Area::new("netdebug_drawer".into())
        .anchor(egui::Align2::CENTER_TOP, [0.0, TOP_MARGIN])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(235))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.style_mut().override_font_id = Some(egui::FontId::monospace(FONT));
                    ui.visuals_mut().override_text_color = Some(egui::Color32::WHITE);
                    let compare = match debug.compare() {
                        Ok(compare) => compare,
                        Err(why) => {
                            ui.label(why);
                            ui.label("[F4] close");
                            return;
                        }
                    };
                    let view = match debug.view() {
                        View::Moment => "SAME MOMENT",
                        View::Tick => "SAME TICK",
                    };
                    ui.label(format!(
                        "NETCODE  {view}   [V] view   [B] [N] previous/next problem   [F4] close"
                    ));
                    overview(ui, &viewer, compare, debug.view());
                    lanes(ui, &viewer, &debug, &params);
                    let note = match (debug.view(), compare.link(debug.at(&viewer))) {
                        _ if !compare.has_truth() => {
                            "No server track: the server's riders are unknown.".to_owned()
                        }
                        (View::Moment, Some((rtt, _))) => format!(
                            "Server time is the client's estimate: usually within a few ticks, \
                             at worst ±{} ms (round trip {rtt} ms).",
                            rtt / 2
                        ),
                        (View::Moment, None) => {
                            "Server time is the client's estimate, of unknown error.".to_owned()
                        }
                        (View::Tick, _) => "Offsets: when each side had this tick, against when \
                                            the server ran it."
                            .to_owned(),
                    };
                    ui.label(note);
                    let count = compare.problems().len();
                    let problem = debug.selected(&viewer).map_or_else(
                        || format!("{count} problems in this replay."),
                        |(index, problem)| {
                            format!("{}/{count}  {}", index + 1, describe(problem, tick_ms))
                        },
                    );
                    ui.label(problem);
                });
        });
}
