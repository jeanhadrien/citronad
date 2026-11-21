//! The Match tab (`plans/workbench.md`, P3): the hosted match's physics, arena,
//! turn timing, match rules and fog, as the [`MatchDraft`] resource. The head
//! shows where the draft stands against the hosted server, what its values
//! will do, and the "Apply at next break" button; the server applies the
//! proposal at a break (`server::tuning`). Without a hosted server the tab
//! shows the replicated room read only.

use bevy::prelude::*;
use bevy_egui::egui;

use super::{Field, Workbench, WorldAction};
use crate::draft::{self, DraftStatus, MatchDraft, RoomView};
use crate::host::{ApplyMatchDraft, HostState};

/// Name of the tab.
pub const MATCH_TAB: &str = "Match";

/// Colour of a hint.
const WARN: egui::Color32 = egui::Color32::from_rgb(255, 200, 80);
/// Colour of a note from the server.
const NOTE: egui::Color32 = egui::Color32::from_rgb(140, 190, 255);

/// Put the draft on the Match tab, with its head and its TOML export.
pub fn add_match_tab(app: &mut App) {
    let fields: Vec<Field> = draft::KEYS
        .iter()
        .map(|k| Field::new(k.path, k.konst).range(k.lo, k.hi))
        .collect();
    Workbench::expose_custom::<MatchDraft>(
        app,
        MATCH_TAB,
        "shared/src (the file of each key is in the export)",
        &fields,
        match_export,
    );
    Workbench::head_for(app, MATCH_TAB, match_head);
}

/// The draft's changes against the local room, as config tables.
fn match_export(world: &World) -> String {
    world
        .get_resource::<MatchDraft>()
        .map_or_else(String::new, |now| {
            draft::export_toml(now, &MatchDraft::default())
        })
}

fn match_head(ui: &mut egui::Ui, world: &World, asked: &mut Vec<WorldAction>) -> bool {
    let Some(host) = world.get_resource::<HostState>() else {
        return false;
    };
    let Some(state) = host.tuning() else {
        ui.label(
            "No hosted match: these are the values of the room you are in, as it replicates \
             them (read only). Host a server from the menu to tune a match.",
        );
        if let Some(view) = world.get_resource::<RoomView>() {
            egui::Grid::new("room_view").striped(true).show(ui, |ui| {
                for (key, value) in &view.lines {
                    ui.label(key);
                    ui.monospace(value);
                    ui.end_row();
                }
            });
        }
        return false;
    };
    let Some(now) = world.get_resource::<MatchDraft>() else {
        return false;
    };

    let status = draft::status(now, &state);
    ui.horizontal(|ui| {
        let text = egui::RichText::new(status.text());
        ui.label(if status == DraftStatus::Applied {
            text
        } else {
            text.color(WARN)
        });
        if ui.button("Apply at next break").clicked() {
            asked.push(Box::new(|world: &mut World| {
                world.write_message(ApplyMatchDraft);
            }));
        }
    });
    for note in &state.notes {
        ui.colored_label(NOTE, note);
    }
    for hint in draft::hints(now) {
        ui.colored_label(WARN, hint);
    }
    if let Some(estimate) = draft::bot_memory_estimate(&now.arena) {
        ui.weak(estimate);
    }
    ui.separator();
    true
}
