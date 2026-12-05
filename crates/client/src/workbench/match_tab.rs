//! The Match tab: the hosted match's physics, arena,
//! turn timing, match rules and fog, as the [`MatchDraft`] resource. The head
//! shows where the draft stands against the hosted server, what its values
//! will do, and the "Apply at next break" button; the server applies the
//! proposal at a break (`server::tuning`). Without a hosted server the tab
//! shows the replicated room read only. Save writes the physics, arena and
//! net keys into their `shared` consts (every room's value) and the match,
//! round and fog keys into `local.toml` (each config sets its own).

use bevy::prelude::*;
use bevy_egui::egui;

use super::source::{self, LOCAL_CONFIG};
use super::{Entry, Field, Workbench, WorldAction};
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
        match_save,
    );
    Workbench::head_for(app, MATCH_TAB, match_head);
}

fn base(default: &dyn Reflect) -> MatchDraft {
    default
        .downcast_ref::<MatchDraft>()
        .cloned()
        .unwrap_or_default()
}

/// The draft's changes against the local room, as config tables.
fn match_export(world: &World, default: &dyn Reflect) -> String {
    world
        .get_resource::<MatchDraft>()
        .map_or_else(String::new, |now| draft::export_toml(now, &base(default)))
}

fn match_save(world: &mut World, entry: &Entry) -> Result<String, String> {
    let Some(now) = world.get_resource::<MatchDraft>() else {
        return Ok(String::new());
    };
    let edits = draft::save_edits(now, &base(entry.default.as_ref()));
    if edits == draft::SaveEdits::default() {
        return Ok(String::new());
    }
    let consts: Vec<_> = edits
        .consts
        .iter()
        .map(|(file, konst, value)| {
            (
                source::crates_dir().join(file),
                (*konst).to_owned(),
                value.clone(),
            )
        })
        .collect();
    let (done, mut notes) = source::write_consts(&consts);
    notes.extend(edits.skipped);
    let mut keys = 0;
    if !edits.keys.is_empty() {
        let parsed: Result<Vec<_>, String> = edits
            .keys
            .iter()
            .map(|(table, key, value)| {
                let value = value.as_deref().map(str::parse::<toml_edit::Value>);
                Ok((*table, *key, value.transpose().map_err(|e| e.to_string())?))
            })
            .collect();
        let wrote = parsed.and_then(|keys| {
            source::edit_toml(LOCAL_CONFIG, |doc| {
                for (table, key, value) in keys {
                    source::set_key(doc, table, key, value);
                }
            })
        });
        match wrote {
            Ok(()) => keys = edits.keys.len(),
            Err(e) => notes.push(e),
        }
    }
    let mut line = source::summary(done + keys, "shared consts and local.toml", &notes);
    if done > 0 {
        line.push_str(
            "\nConstants changed: update the numbers in docs/to_handle/core-gameplay-mechanics.md \
             and re-bless the lab goldens (just bless).",
        );
    }
    if notes.is_empty() {
        Ok(line)
    } else {
        Err(line)
    }
}

fn match_head(ui: &mut egui::Ui, world: &World, _: &str, asked: &mut Vec<WorldAction>) -> bool {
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
