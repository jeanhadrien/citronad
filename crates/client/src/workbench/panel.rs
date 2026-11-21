//! The egui panel: tabs, one section per exposed resource, a row per field.
//!
//! Drawing only reads the world. Edits, resets and the export are collected
//! as [`Action`]s and applied afterwards, so a resource is touched mutably
//! (and so marked changed) only when the user did something.

use bevy::prelude::*;
use bevy::reflect::{PartialReflect, ReflectRef};
use bevy_egui::egui::emath::Numeric;
use bevy_egui::{EguiContext, PrimaryEguiContext, egui};

use super::value::{self, Scalar};
use super::{Entry, Workbench, WorldAction};

/// Colour of a field that differs from its default.
const CHANGED: egui::Color32 = egui::Color32::from_rgb(255, 200, 80);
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
    Export,
    /// A change a tab header asked for.
    World(WorldAction),
}

/// Where a row sits, so its actions name it.
struct At<'a> {
    tab: usize,
    entry: usize,
    default: &'a dyn PartialReflect,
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
                    if ui.button("Reset tab").clicked() {
                        actions.push(Action::ResetTab(tab));
                    }
                    if ui.button("Export changes").clicked() {
                        actions.push(Action::Export);
                    }
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut asked = Vec::new();
                    let editable = shown.head.is_none_or(|head| head(ui, world, &mut asked));
                    actions.extend(asked.into_iter().map(Action::World));
                    if editable {
                        for (i, entry) in shown.entries.iter().enumerate() {
                            draw_entry(ui, world, entry, tab, i, &mut actions);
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
        for action in actions {
            apply(world, &mut bench, action, &ctx);
        }
    });
}

fn draw_entry(
    ui: &mut egui::Ui,
    world: &World,
    entry: &Entry,
    tab: usize,
    index: usize,
    actions: &mut Vec<Action>,
) {
    let Some(now) = entry.current(world) else {
        ui.label(format!("{}: not in the world", entry.title));
        return;
    };
    let at = At {
        tab,
        entry: index,
        default: entry.default.as_partial_reflect(),
    };
    egui::CollapsingHeader::new(format!("{} ({})", entry.title, entry.file))
        .default_open(true)
        .show(ui, |ui| {
            let mut group = "";
            for spec in &entry.fields {
                let path = value::path_of(spec.field);
                // A dotted field starts a new group when its first step changes.
                if path.len() > 1 && path[0] != group {
                    group = spec.field.split('.').next().unwrap_or("");
                    ui.separator();
                    ui.strong(group);
                }
                if let Some(value) = value::resolve(now.as_partial_reflect(), &path) {
                    draw_value(ui, &at, spec.konst, spec.range, path, value, actions);
                }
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
                    draw_value(ui, at, sub, range, inner, field, actions);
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
                reset(world, entry, &path);
            }
        }
        Action::ResetTab(tab) => {
            if let Some(tab) = bench.tabs.get(tab) {
                for entry in &tab.entries {
                    for spec in &entry.fields {
                        reset(world, entry, &value::path_of(spec.field));
                    }
                }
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

/// Put the field at `path` (and everything under it) back to its default.
fn reset(world: &mut World, entry: &Entry, path: &[String]) {
    let Some(from) = value::resolve(entry.default.as_partial_reflect(), path) else {
        return;
    };
    // Only touch the resource when something differs: a no-op reset must not
    // mark it changed.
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
