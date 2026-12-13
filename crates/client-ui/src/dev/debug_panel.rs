//! Right-side egui panel for the bot debug overlay (`CITRONAD_BOT_DEBUG`).
//! 3D gizmos live in `citronad-client-render::debug`.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use shared::{BotDebug, Life, Profile};

use client_core::play::{
    CameraFocus, DebugBot, DebugOverlay, GameView, LocalPlayer, MenuState, Rendered, debug_anchor,
    mode_name, select_debug_bot,
};

/// Right-side egui panel for the selected debug bot. Hidden while the menu is
/// open (same rule as the HUD); shows "no debug data" when absent.
// Bevy injects each resource as its own parameter; the count is structural.
pub fn debug_panel_ui(
    mut contexts: EguiContexts,
    overlay: Res<DebugOverlay>,
    view: GameView,
    menu: Res<MenuState>,
    locals: Query<&Rendered, LocalPlayer>,
    bots: Query<(Entity, &Rendered, &BotDebug, &Profile, &Life), DebugBot>,
    camera: Res<CameraFocus>,
) {
    if !overlay.enabled || menu.open || !view.live() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let anchor = debug_anchor(&locals, *camera);
    let alive: Vec<(Entity, Vec2)> = bots
        .iter()
        .filter(|(_, _, _, _, life)| life.alive)
        .map(|(entity, pos, _, _, _)| (entity, pos.head))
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
                    let Some((_, _, dbg, profile, _)) = selected else {
                        ui.label(egui::RichText::new("BOT DEBUG").size(14.0).strong());
                        ui.label("no debug data");
                        return;
                    };
                    let title = profile.name.as_str();
                    ui.label(
                        egui::RichText::new(format!("BOT {title}"))
                            .size(14.0)
                            .strong(),
                    );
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
