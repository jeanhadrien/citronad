//! Right-side egui panel for the bot debug overlay (`CITRONAD_BOT_DEBUG`).
//! 3D gizmos live in `citronad-client-render::debug`.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use shared::{BotDebug, Life};

use client_core::play::{
    CameraFocus, DebugBot, DebugOverlay, GameView, LocalPawn, MenuState, Rendered, RiderPlayers,
    debug_anchor, goal_label, mode_name, select_debug_bot, shown_name,
};
use client_core::ui::UiCamera;

/// How high above the plane a goal label's anchor is, in world units, and the
/// gap over it in points (clears the name tag).
const LABEL_LIFT: f32 = 24.0;
const LABEL_GAP: f32 = 22.0;

/// Every debug bot's goal above it, and the right-side egui panel for the
/// selected one. Hidden while the menu is
/// open (same rule as the HUD); shows "no debug data" when absent.
// Bevy injects each resource as its own parameter; the count is structural.
pub fn debug_panel_ui(
    mut contexts: EguiContexts,
    overlay: Res<DebugOverlay>,
    view: GameView,
    menu: Res<MenuState>,
    locals: Query<&Rendered, LocalPawn>,
    bots: Query<(Entity, &Rendered, &BotDebug, &Life), DebugBot>,
    camera: Res<CameraFocus>,
    world_camera: Query<(&Camera, &Transform), (With<Camera3d>, Without<UiCamera>)>,
    players: RiderPlayers,
) {
    if !overlay.enabled || menu.open || !view.live() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let goal_of = |dbg: &BotDebug| {
        let target = dbg.goal_target.and_then(|rider| players.profile(rider));
        goal_label(dbg.goal, dbg.phase, target.map(shown_name))
    };
    if let Ok((cam, cam_at)) = world_camera.single() {
        let cam_global = GlobalTransform::from(*cam_at);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            "bot_goal_labels".into(),
        ));
        for (_, rendered, dbg, life) in &bots {
            if !life.alive || !rendered.is_finite() {
                continue;
            }
            let head = rendered.head.extend(LABEL_LIFT);
            if let Ok(at) = cam.world_to_viewport(&cam_global, head) {
                painter.text(
                    egui::pos2(at.x, at.y - LABEL_GAP),
                    egui::Align2::CENTER_BOTTOM,
                    goal_of(dbg),
                    egui::FontId::monospace(11.0),
                    egui::Color32::YELLOW,
                );
            }
        }
    }
    let anchor = debug_anchor(&locals, *camera);
    let alive: Vec<(Entity, Vec2)> = bots
        .iter()
        .filter(|(.., life)| life.alive)
        .map(|(entity, pos, ..)| (entity, pos.head))
        .collect();
    let selected = select_debug_bot(anchor, &alive).and_then(|e| bots.get(e).ok());
    egui::Area::new("bot_debug_panel".into())
        .anchor(egui::Align2::RIGHT_TOP, [-20.0, 20.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(180))
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.set_min_width(220.0);
                    ui.set_max_width(220.0);
                    let Some((bot, _, dbg, _)) = selected else {
                        ui.label(egui::RichText::new("BOT DEBUG").size(14.0).strong());
                        ui.label("no debug data");
                        return;
                    };
                    let title = players.profile(bot).map_or("", |p| p.name.as_str());
                    ui.label(
                        egui::RichText::new(format!("BOT {title}"))
                            .size(14.0)
                            .strong(),
                    );
                    ui.label(goal_of(dbg));
                    ui.label(format!("mode {}", mode_name(dbg.mode)));
                    let winner = dbg.winner();
                    for (i, label) in ["H", "L", "R"].iter().enumerate() {
                        let text = format!("{label}: {:.3}", dbg.scores[i]);
                        if i == winner {
                            ui.label(
                                egui::RichText::new(text)
                                    .strong()
                                    .color(egui::Color32::GREEN),
                            );
                        } else {
                            ui.label(text);
                        }
                    }
                    ui.label(format!("threat {:.2}", dbg.threat));
                    ui.label(format!("room {} cells, {} open", dbg.area, dbg.open));
                    ui.label(format!(
                        "space {:.2} reach {:.2} clear {:.2}",
                        dbg.space, dbg.reach, dbg.clear
                    ));
                    ui.label(format!(
                        "horizon {} reaction {} noise {:.2}",
                        dbg.horizon, dbg.reaction, dbg.noise
                    ));
                    ui.label(format!(
                        "head-on {} converging {}",
                        dbg.head_on(),
                        dbg.converging()
                    ));
                });
        });
}
