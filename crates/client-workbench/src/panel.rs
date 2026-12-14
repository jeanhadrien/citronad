//! The egui panel: tabs, one section per exposed resource, a row per field.
//!
//! Drawing only reads the world. Edits, resets, A/B swaps, the export and the
//! save are collected as [`Action`]s and applied afterwards, so a resource is
//! touched mutably (and so marked changed) only when the user did something.

use bevy::prelude::*;
use bevy::reflect::{PartialReflect, ReflectRef};
use bevy_egui::egui::emath::Numeric;
use bevy_egui::{EguiContext, PrimaryEguiContext, egui};
use tracing::{info, warn};

use super::value::{self, Scalar};
use super::{Entry, Stash, Tab, Workbench, WorldAction};

/// Colour of a field that differs from its default.
const CHANGED: egui::Color32 = egui::Color32::from_rgb(255, 200, 80);
/// Colour of a Save that left something unwritten.
const FAILED: egui::Color32 = egui::Color32::from_rgb(255, 120, 120);
/// Window width at first open (points).
const WIDTH: f32 = 380.0;

/// What the user asked for this frame.
enum Action {
    Set {
        tab: usize,
        entry: usize,
        path: Vec<String>,
        value: Scalar,
    },
    Reset {
        tab: usize,
        entry: usize,
        path: Vec<String>,
    },
    ResetTab(usize),
    Save(usize),
    KeepA(usize),
    Swap(usize),
    DropA(usize),
    Export,
    /// A change a tab header asked for.
    World(WorldAction),
}

/// Where a row sits, so its actions name it.
struct At<'a> {
    tab: usize,
    entry: usize,
    default: &'a dyn PartialReflect,
    /// Lower case; empty shows every field.
    filter: &'a str,
}

pub fn workbench_ui(world: &mut World) {
    if !world.resource::<Workbench>().open {
        return;
    }
    let Some(ctx) = world
        .query_filtered::<&mut EguiContext, With<PrimaryEguiContext>>()
        .iter_mut(world)
        .next()
        .map(|mut c| c.get_mut().clone())
    else {
        return;
    };
    world.resource_scope(|world: &mut World, mut bench: Mut<Workbench>| {
        let mut actions = Vec::new();
        let mut open = true;
        let mut tab = bench.tab.min(bench.tabs.len().saturating_sub(1));
        let mut filter = bench.filter.clone();
        egui::Window::new("Workbench (F10)")
            .open(&mut open)
            .default_width(WIDTH)
            .show(&ctx, |ui| {
                ui.horizontal(|ui| {
                    for (i, t) in bench.tabs.iter().enumerate() {
                        ui.selectable_value(&mut tab, i, t.name);
                    }
                });
                let Some(shown) = bench.tabs.get(tab) else {
                    ui.label("nothing exposed");
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label("Filter");
                    ui.text_edit_singleline(&mut filter);
                });
                tab_buttons(ui, shown, tab, &mut actions);
                if !bench.saved.is_empty() {
                    let failed = bench.saved.contains("not saved");
                    let text = egui::RichText::new(&bench.saved);
                    ui.label(if failed { text.color(FAILED) } else { text });
                }
                let low = filter.to_lowercase();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut asked = Vec::new();
                    let editable = shown
                        .head
                        .is_none_or(|head| head(ui, world, &low, &mut asked));
                    actions.extend(asked.into_iter().map(Action::World));
                    if editable {
                        for (i, entry) in shown.entries.iter().enumerate() {
                            draw_entry(ui, world, entry, tab, i, &low, &mut actions);
                        }
                    }
                    if !bench.exported.is_empty() {
                        ui.separator();
                        ui.label("Export (copied):");
                        ui.monospace(&bench.exported);
                    }
                });
            });
        bench.tab = tab;
        bench.open = open;
        bench.filter = filter;
        for action in actions {
            apply(world, &mut bench, action, &ctx);
        }
    });
}

fn tab_buttons(ui: &mut egui::Ui, tab: &Tab, at: usize, actions: &mut Vec<Action>) {
    let fields = tab.entries.iter().any(|e| !e.fields.is_empty());
    ui.horizontal(|ui| {
        if fields && ui.button("Reset tab").clicked() {
            actions.push(Action::ResetTab(at));
        }
        if tab.entries.iter().any(|e| e.save.is_some())
            && ui
                .button("Save tab")
                .on_hover_text("Write the changed values into the files their defaults come from")
                .clicked()
        {
            actions.push(Action::Save(at));
        }
        if ui.button("Export changes").clicked() {
            actions.push(Action::Export);
        }
    });
    if !fields {
        return;
    }
    ui.horizontal(|ui| match &tab.stash {
        None => {
            if ui
                .button("Keep as A")
                .on_hover_text("Keep this tab's values aside; edit on to make B")
                .clicked()
            {
                actions.push(Action::KeepA(at));
            }
        }
        Some(_) => {
            let (live, other) = if tab.live_b { ("B", "A") } else { ("A", "B") };
            ui.label(format!("Playing {live}"));
            if ui.button(format!("Swap to {other}")).clicked() {
                actions.push(Action::Swap(at));
            }
            if ui
                .button(format!("Drop {other}"))
                .on_hover_text(format!("Keep {live} and forget {other}"))
                .clicked()
            {
                actions.push(Action::DropA(at));
            }
        }
    });
}

fn draw_entry(
    ui: &mut egui::Ui,
    world: &World,
    entry: &Entry,
    tab: usize,
    index: usize,
    filter: &str,
    actions: &mut Vec<Action>,
) {
    let Some(now) = entry.current(world) else {
        ui.label(format!("{}: not in the world", entry.title));
        return;
    };
    // The entry's own name matching shows all its fields.
    let filter = if value::matches(filter, entry.title) {
        ""
    } else {
        filter
    };
    let shown: Vec<_> = entry
        .fields
        .iter()
        .filter_map(|spec| {
            let path = value::path_of(spec.field);
            let value = value::resolve(now.as_partial_reflect(), &path)?;
            let label = format!("{} {}", spec.field, spec.konst);
            value::any_leaf_matches(filter, &label, &path, value).then_some((spec, path, value))
        })
        .collect();
    if shown.is_empty() {
        return;
    }
    let at = At {
        tab,
        entry: index,
        default: entry.default.as_partial_reflect(),
        filter,
    };
    egui::CollapsingHeader::new(format!("{} ({})", entry.title, entry.file))
        .default_open(true)
        .show(ui, |ui| {
            let mut group = "";
            for (spec, path, value) in shown {
                // A dotted field starts a new group when its first step changes.
                if path.len() > 1 && path[0] != group {
                    group = spec.field.split('.').next().unwrap_or("");
                    ui.separator();
                    ui.strong(group);
                }
                let label = if value::matches(filter, &format!("{} {}", spec.field, spec.konst)) {
                    ""
                } else {
                    filter
                };
                let at = At {
                    filter: label,
                    ..at
                };
                draw_value(ui, &at, &spec.konst, spec.range, path, value, actions);
            }
        });
}

fn draw_value(
    ui: &mut egui::Ui,
    at: &At,
    label: &str,
    range: Option<(f64, f64)>,
    path: Vec<String>,
    now: &dyn PartialReflect,
    actions: &mut Vec<Action>,
) {
    let name = path.last().cloned().unwrap_or_default();
    let name = name.as_str();
    if let ReflectRef::Struct(s) = now.reflect_ref() {
        egui::CollapsingHeader::new(format!("{name} ({label})"))
            .id_salt(path.join("."))
            .default_open(true)
            .show(ui, |ui| {
                for i in 0..s.field_len() {
                    let (Some(sub), Some(field)) = (s.name_at(i), s.field_at(i)) else {
                        continue;
                    };
                    let mut inner = path.clone();
                    inner.push(sub.to_owned());
                    if value::any_leaf_matches(at.filter, sub, &inner, field) {
                        draw_value(ui, at, sub, range, inner, field, actions);
                    }
                }
            });
        return;
    }
    let Some(scalar) = Scalar::read(now) else {
        ui.horizontal(|ui| {
            ui.label(format!("{name} ({label})"));
            ui.weak(format!("{now:?} (read-only)"));
        });
        return;
    };
    let default = value::resolve(at.default, &path).and_then(Scalar::read);
    let changed = default.is_some_and(|d| d.to_string() != scalar.to_string());
    ui.horizontal(|ui| {
        let text = egui::RichText::new(format!("{name} ({label})"));
        ui.label(if changed { text.color(CHANGED) } else { text });
        let mut edited = scalar;
        let touched = match &mut edited {
            Scalar::F32(v) => number(ui, v, range),
            Scalar::F64(v) => number(ui, v, range),
            Scalar::U16(v) => number(ui, v, range),
            Scalar::U32(v) => number(ui, v, range),
            Scalar::I32(v) => number(ui, v, range),
            Scalar::Usize(v) => number(ui, v, range),
            Scalar::Bool(v) => ui.checkbox(v, "").changed(),
        };
        if touched {
            actions.push(Action::Set {
                tab: at.tab,
                entry: at.entry,
                path: path.clone(),
                value: edited,
            });
        }
        if ui
            .add_enabled(changed, egui::Button::new("reset").small())
            .clicked()
        {
            actions.push(Action::Reset {
                tab: at.tab,
                entry: at.entry,
                path,
            });
        }
    });
}

/// A slider when there is a range hint (typed values still go past it), a
/// drag value otherwise.
fn number<N: Numeric>(ui: &mut egui::Ui, v: &mut N, range: Option<(f64, f64)>) -> bool {
    match range {
        Some((lo, hi)) => ui
            .add(
                egui::Slider::new(v, N::from_f64(lo)..=N::from_f64(hi))
                    .clamping(egui::SliderClamping::Never),
            )
            .changed(),
        None => ui.add(egui::DragValue::new(v)).changed(),
    }
}

fn apply(world: &mut World, bench: &mut Workbench, action: Action, ctx: &egui::Context) {
    match action {
        Action::Set {
            tab,
            entry,
            path,
            value,
        } => {
            let Some(entry) = bench.tabs.get(tab).and_then(|t| t.entries.get(entry)) else {
                return;
            };
            if let Some(target) = entry
                .current_mut(world)
                .and_then(|r| value::resolve_mut(r.as_partial_reflect_mut(), &path))
            {
                value.write(target);
            }
        }
        Action::Reset { tab, entry, path } => {
            if let Some(entry) = bench.tabs.get(tab).and_then(|t| t.entries.get(entry)) {
                let from = value::resolve(entry.default.as_partial_reflect(), &path);
                if let Some(from) = from {
                    put(world, entry, &path, from);
                }
            }
        }
        Action::ResetTab(tab) => {
            if let Some(tab) = bench.tabs.get(tab) {
                for entry in &tab.entries {
                    for spec in &entry.fields {
                        let path = value::path_of(spec.field);
                        if let Some(from) =
                            value::resolve(entry.default.as_partial_reflect(), &path)
                        {
                            put(world, entry, &path, from);
                        }
                    }
                }
            }
        }
        Action::Save(tab) => {
            let Some(tab) = bench.tabs.get_mut(tab) else {
                return;
            };
            let mut lines = Vec::new();
            for entry in &mut tab.entries {
                let Some(save) = entry.save else {
                    continue;
                };
                match save(world, entry) {
                    Ok(line) => {
                        if let Some(now) = entry.snapshot(world) {
                            entry.default = now;
                        }
                        lines.push(line);
                    }
                    Err(line) => {
                        warn!("workbench save: {line}");
                        lines.push(line);
                    }
                }
            }
            lines.retain(|l| !l.is_empty());
            for line in &lines {
                info!("workbench save: {line}");
            }
            bench.saved = if lines.is_empty() {
                "Nothing to save: every value is its file's".to_owned()
            } else {
                lines.join("\n")
            };
        }
        Action::KeepA(tab) => {
            if let Some(tab) = bench.tabs.get_mut(tab) {
                tab.stash = Some(stash(world, &tab.entries));
                tab.live_b = true;
            }
        }
        Action::Swap(tab) => {
            let Some(tab) = bench.tabs.get_mut(tab) else {
                return;
            };
            let Some(kept) = tab.stash.take() else {
                return;
            };
            let live = stash(world, &tab.entries);
            for (entry, path, from) in &kept {
                put(world, &tab.entries[*entry], path, from.as_ref());
            }
            tab.stash = Some(live);
            tab.live_b = !tab.live_b;
        }
        Action::DropA(tab) => {
            if let Some(tab) = bench.tabs.get_mut(tab) {
                tab.stash = None;
                tab.live_b = false;
            }
        }
        Action::World(change) => change(world),
        Action::Export => {
            let text = bench.export(world);
            if text.is_empty() {
                info!("workbench export: nothing differs from the defaults");
                bench.exported = "(no changes)".to_owned();
            } else {
                info!("workbench export:\n{text}");
                ctx.copy_text(text.clone());
                bench.exported = text;
            }
        }
    }
}

/// A copy of every exposed field of `entries`.
fn stash(world: &World, entries: &[Entry]) -> Stash {
    let mut out = Stash::new();
    for (i, entry) in entries.iter().enumerate() {
        let Some(now) = entry.current(world) else {
            continue;
        };
        for spec in &entry.fields {
            let path = value::path_of(spec.field);
            if let Some(value) = value::resolve(now.as_partial_reflect(), &path)
                && let Ok(dynamic) = value.to_dynamic()
            {
                out.push((i, path, dynamic));
            }
        }
    }
    out
}

/// Put `from` at `path` (and everything under it).
fn put(world: &mut World, entry: &Entry, path: &[String], from: &dyn PartialReflect) {
    // Only touch the resource when something differs: a no-op must not mark
    // it changed.
    let differs = entry
        .current(world)
        .and_then(|now| value::resolve(now.as_partial_reflect(), path))
        .is_some_and(|now| !now.reflect_partial_eq(from).unwrap_or(false));
    if !differs {
        return;
    }
    if let Some(target) = entry
        .current_mut(world)
        .and_then(|r| value::resolve_mut(r.as_partial_reflect_mut(), path))
    {
        target.apply(from);
    }
}
