//! The Bots tab: the hosted match's bot roster
//! as text (the builtin `rosters/default.toml` or the config's file), edited as
//! a `toml::Value` tree or as raw text, and sent to the server with "Apply at
//! next break". The server parses it at a break, rebuilds every bot's brain and
//! seats or unseats bots for added or removed builds (`server::roster`); text
//! that does not parse stays a note there and the old roster keeps playing.
//!
//! The client never names a `bots` type: the roster crosses as TOML text
//! (`TuningState::roster`, `HostHandle::propose_roster`). The two views edit
//! one [`RosterDraft`]: a tree edit rewrites its values in the text (comments
//! and key order stay), a text edit re-parses into the tree, and text that
//! does not parse keeps its characters and shows the error. Save writes the
//! text into `rosters/default.toml`, the roster a hosted match seats.

use std::fs;

use bevy::prelude::*;
use bevy_egui::egui;
use client_host::host::{HostState, HostView};
use client_host::{RosterChange, roster_changes};
use toml::{Table, Value};
use toml_edit::DocumentMut;
use tracing::{info, warn};

use super::source;
use super::value::matches;
use super::{Entry, Workbench, WorldAction};

/// Name of the tab.
pub const BOTS_TAB: &str = "Bots";

/// The file the hosted match's roster comes from (the local-play config seats
/// the builtin roster), as the export names it.
const ROSTER_FILE: &str = "crates/bots/rosters/default.toml";
/// Rows of the raw text box.
const TEXT_ROWS: usize = 24;
/// A drag of one point changes a number by this share of its value.
const DRAG_SHARE: f64 = 0.01;
/// The least a drag changes a number by (a float at 0).
const DRAG_MIN: f64 = 0.001;
/// Prefixes of the server's notes that concern the roster.
const NOTE_PREFIXES: [&str; 2] = ["roster: ", "pending roster"];

const WARN: egui::Color32 = egui::Color32::from_rgb(255, 200, 80);
const NOTE: egui::Color32 = egui::Color32::from_rgb(140, 190, 255);
const ERROR: egui::Color32 = egui::Color32::from_rgb(255, 120, 120);

/// One step into a TOML value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key(String),
    Index(usize),
}

fn get<'a>(root: &'a Table, path: &[Step]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let Step::Key(key) = first else {
        return None;
    };
    let mut at = root.get(key)?;
    for step in rest {
        at = match (step, at) {
            (Step::Key(key), Value::Table(t)) => t.get(key)?,
            (Step::Index(i), Value::Array(a)) => a.get(*i)?,
            _ => return None,
        };
    }
    Some(at)
}

fn get_mut<'a>(root: &'a mut Table, path: &[Step]) -> Option<&'a mut Value> {
    let (first, rest) = path.split_first()?;
    let Step::Key(key) = first else {
        return None;
    };
    let mut at = root.get_mut(key)?;
    for step in rest {
        at = match (step, at) {
            (Step::Key(key), Value::Table(t)) => t.get_mut(key)?,
            (Step::Index(i), Value::Array(a)) => a.get_mut(*i)?,
            _ => return None,
        };
    }
    Some(at)
}

/// The scalars of `new` that differ from `old`, with their path.
fn leaf_changes(
    old: Option<&Value>,
    new: &Value,
    path: &mut Vec<Step>,
    out: &mut Vec<(Vec<Step>, Value)>,
) {
    match new {
        Value::Table(table) => {
            for (key, child) in table {
                path.push(Step::Key(key.clone()));
                leaf_changes(old.and_then(|o| o.get(key.as_str())), child, path, out);
                path.pop();
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                path.push(Step::Index(i));
                leaf_changes(old.and_then(|o| o.get(i)), child, path, out);
                path.pop();
            }
        }
        scalar if old != Some(scalar) => out.push((path.clone(), scalar.clone())),
        _ => {}
    }
}

/// Set the scalar at `path` of a TOML document, keeping its comments; false
/// when there is no such scalar.
fn set_in(root: &mut toml_edit::Item, path: &[Step], value: Value) -> bool {
    let mut at = root;
    for step in path {
        let next = match step {
            Step::Key(key) => at.get_mut(key.as_str()),
            Step::Index(i) => at.get_mut(*i),
        };
        let Some(next) = next else {
            return false;
        };
        at = next;
    }
    let new = match value {
        Value::Integer(v) => toml_edit::Value::from(v),
        Value::Float(v) => v.into(),
        Value::Boolean(v) => v.into(),
        Value::String(v) => v.into(),
        _ => return false,
    };
    let Some(old) = at.as_value_mut() else {
        return false;
    };
    let decor = old.decor().clone();
    *old = new;
    *old.decor_mut() = decor;
    true
}

/// What the Bots tab edits: the roster text, the roster the server started
/// with, and the parsed form of the text.
#[derive(Resource, Reflect, Clone, Default)]
pub struct RosterDraft {
    /// The text being edited; what "Apply at next break" sends.
    pub text: String,
    /// The roster the hosted server started with: what resets go back to and
    /// the export compares with.
    pub original: String,
    /// Filled from the server (once per hosted match).
    seeded: bool,
    /// Why `text` does not parse; `tree` is then the last text that did.
    pub error: Option<String>,
    #[reflect(ignore)]
    tree: Table,
}

impl RosterDraft {
    /// Start editing `text`, the roster a server plays.
    pub fn seed(&mut self, text: &str) {
        self.original = text.to_owned();
        self.set_text(text.to_owned());
        self.seeded = true;
    }

    /// The text changed: parse it. Text that does not parse is kept as typed.
    pub fn set_text(&mut self, text: String) {
        match text.parse::<Table>() {
            Ok(tree) => {
                self.tree = tree;
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        self.text = text;
    }

    /// The tree changed: write its changed values into the text, in place.
    /// Text that does not parse is written anew from the tree.
    pub fn set_tree(&mut self, tree: Table) {
        let old = Value::Table(self.tree.clone());
        let mut changed = Vec::new();
        leaf_changes(
            Some(&old),
            &Value::Table(tree.clone()),
            &mut Vec::new(),
            &mut changed,
        );
        let in_place = self.text.parse::<DocumentMut>().ok().and_then(|mut doc| {
            let all = changed
                .into_iter()
                .all(|(path, value)| set_in(doc.as_item_mut(), &path, value));
            all.then(|| doc.to_string())
        });
        let text = match in_place {
            Some(text) => Ok(text),
            None => toml::to_string(&tree).map_err(|e| e.to_string()),
        };
        match text {
            Ok(text) => {
                self.text = text;
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.tree = tree;
    }

    /// The value at `path` goes back to what the server started with. Does
    /// nothing if the original has no such value.
    pub fn reset_path(&mut self, path: &[Step]) {
        let Ok(original) = self.original.parse::<Table>() else {
            return;
        };
        let Some(from) = get(&original, path).cloned() else {
            return;
        };
        let mut tree = self.tree.clone();
        if let Some(target) = get_mut(&mut tree, path) {
            *target = from;
            self.set_tree(tree);
        }
    }

    /// The whole text goes back to what the server started with.
    pub fn reset_all(&mut self) {
        self.set_text(self.original.clone());
    }

    /// The keys of the text that differ from the original; empty while the
    /// text does not parse.
    pub fn changes(&self) -> Vec<RosterChange> {
        roster_changes(&self.original, &self.text).unwrap_or_default()
    }
}

/// The roster block of the export: the changed keys under their table paths.
fn roster_export(world: &World, _: &dyn Reflect) -> String {
    let Some(draft) = world.get_resource::<RosterDraft>() else {
        return String::new();
    };
    export_text(draft)
}

fn export_text(draft: &RosterDraft) -> String {
    let changes = draft.changes();
    if changes.is_empty() {
        return String::new();
    }
    let mut lines = vec![format!("# roster {ROSTER_FILE}:")];
    lines.extend(changes.iter().map(|c| format!("# {c}")));
    lines.join("\n")
}

/// Put the roster on the Bots tab, with its head (status, buttons, both
/// editors) and its export.
pub fn add_bots_tab(app: &mut App) {
    Workbench::expose_custom::<RosterDraft>(
        app,
        BOTS_TAB,
        ROSTER_FILE,
        &[],
        roster_export,
        roster_save,
    );
    Workbench::head_for(app, BOTS_TAB, bots_head);
    app.add_systems(Update, seed_roster_draft);
}

/// The text into the roster file; it becomes what resets go back to.
fn roster_save(world: &mut World, _: &Entry) -> Result<String, String> {
    let Some(draft) = world.get_resource::<RosterDraft>() else {
        return Ok(String::new());
    };
    if !draft.seeded || draft.text == draft.original {
        return Ok(String::new());
    }
    if let Some(error) = &draft.error {
        return Err(format!(
            "roster not saved: the text does not parse: {error}"
        ));
    }
    let text = draft.text.clone();
    let path = source::crates_dir().join("..").join(ROSTER_FILE);
    fs::write(&path, &text).map_err(|e| format!("roster not saved: {}: {e}", path.display()))?;
    world.resource_mut::<RosterDraft>().original = text;
    Ok(format!(
        "Saved the roster to {ROSTER_FILE} (the bots' rating ids change with it)"
    ))
}

/// Fill the draft from a freshly hosted server's roster, once, and forget it
/// when the server is gone.
fn seed_roster_draft(host: Res<HostState>, bench: Res<Workbench>, mut draft: ResMut<RosterDraft>) {
    if !matches!(host.view(), HostView::Running { .. }) {
        if draft.seeded {
            *draft = RosterDraft::default();
        }
        return;
    }
    // The snapshot clones the state: only look while the panel is open.
    if draft.seeded || !bench.open {
        return;
    }
    if let Some(state) = host.tuning()
        && !state.roster.is_empty()
    {
        draft.seed(&state.roster);
    }
}

/// Whether `value` (labelled `label`), a key or a text under it matches
/// `filter`.
fn shows(filter: &str, label: &str, value: &Value) -> bool {
    matches(filter, label)
        || match value {
            Value::Table(t) => t.iter().any(|(k, v)| shows(filter, k, v)),
            Value::Array(a) => a.iter().any(|v| shows(filter, "", v)),
            Value::String(s) => matches(filter, s),
            _ => false,
        }
}

/// The tree of a value, edited in place, filtered (a matching node shows all
/// under it). Returns whether anything changed; `resets` collects the paths
/// whose reset button was pressed.
fn draw_value(
    ui: &mut egui::Ui,
    filter: &str,
    label: &str,
    value: &mut Value,
    original: Option<&Value>,
    path: &mut Vec<Step>,
    resets: &mut Vec<Vec<Step>>,
) -> bool {
    let filter = if matches(filter, label) { "" } else { filter };
    let mut changed = false;
    match value {
        Value::Table(table) => {
            egui::CollapsingHeader::new(label)
                .id_salt(format!("{path:?}"))
                .default_open(path.len() < 2)
                .show(ui, |ui| {
                    for (key, child) in table.iter_mut() {
                        if !shows(filter, key, child) {
                            continue;
                        }
                        path.push(Step::Key(key.clone()));
                        let before = original.and_then(|o| o.get(key.as_str()));
                        changed |= draw_value(ui, filter, key, child, before, path, resets);
                        path.pop();
                    }
                });
        }
        Value::Array(items) if items.iter().all(Value::is_table) => {
            egui::CollapsingHeader::new(format!("[[{label}]] ({})", items.len()))
                .id_salt(format!("{path:?}"))
                .default_open(true)
                .show(ui, |ui| {
                    for (i, item) in items.iter_mut().enumerate() {
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .map_or_else(|| format!("#{}", i + 1), str::to_owned);
                        if !shows(filter, &name, item) {
                            continue;
                        }
                        path.push(Step::Index(i));
                        let before = original.and_then(|o| o.get(i));
                        changed |= draw_value(ui, filter, &name, item, before, path, resets);
                        path.pop();
                    }
                });
        }
        scalar => {
            let differs = original.is_some_and(|o| o != &*scalar);
            ui.horizontal(|ui| {
                let text = egui::RichText::new(label);
                ui.label(if differs { text.color(WARN) } else { text });
                changed |= edit_scalar(ui, scalar);
                if ui
                    .add_enabled(differs, egui::Button::new("reset").small())
                    .clicked()
                {
                    resets.push(path.clone());
                }
            });
        }
    }
    changed
}

fn edit_scalar(ui: &mut egui::Ui, value: &mut Value) -> bool {
    match value {
        Value::Integer(v) => {
            let speed = (*v as f64 * DRAG_SHARE).abs().max(1.0);
            ui.add(egui::DragValue::new(v).speed(speed)).changed()
        }
        Value::Float(v) => {
            let speed = (*v * DRAG_SHARE).abs().max(DRAG_MIN);
            ui.add(egui::DragValue::new(v).speed(speed)).changed()
        }
        Value::Boolean(v) => ui.checkbox(v, "").changed(),
        Value::String(v) => ui.text_edit_singleline(v).changed(),
        other => {
            ui.weak(format!("{other} (read-only)"));
            false
        }
    }
}

fn bots_head(ui: &mut egui::Ui, world: &World, filter: &str, asked: &mut Vec<WorldAction>) -> bool {
    let Some(host) = world.get_resource::<HostState>() else {
        return false;
    };
    let Some(state) = host.tuning() else {
        ui.label(
            "The roster is only editable when you host a server: host one from the menu to \
             tune its bots.",
        );
        return false;
    };
    if state.roster.is_empty() {
        ui.label("This hosted match seats no bots.");
        return false;
    }
    let Some(draft) = world.get_resource::<RosterDraft>() else {
        return false;
    };
    if !draft.seeded {
        ui.label("Reading the server's roster...");
        return false;
    }

    let (status, status_color) = match &state.pending_roster {
        Some(pending) if *pending == draft.text => {
            ("Pending: applied at the next break".to_owned(), WARN)
        }
        Some(_) => (
            "Another draft is waiting at the server; Apply replaces it".to_owned(),
            WARN,
        ),
        None if draft.text == state.roster => {
            ("Applied: the server plays this roster".to_owned(), NOTE)
        }
        None => ("Draft: not sent yet".to_owned(), WARN),
    };
    ui.horizontal(|ui| {
        ui.colored_label(status_color, status);
        if ui.button("Apply at next break").clicked() {
            asked.push(Box::new(|world: &mut World| {
                let text = world.resource::<RosterDraft>().text.clone();
                if world.resource::<HostState>().propose_roster(text) {
                    info!("Roster proposed: it lands at the next break");
                } else {
                    warn!("Roster not proposed: no hosted match");
                }
            }));
        }
        if ui.button("Reset all").clicked() {
            asked.push(Box::new(|world: &mut World| {
                world.resource_mut::<RosterDraft>().reset_all();
            }));
        }
    });
    for note in state
        .notes
        .iter()
        .filter(|n| NOTE_PREFIXES.iter().any(|p| n.starts_with(p)))
    {
        ui.colored_label(NOTE, note);
    }
    if let Some(error) = &draft.error {
        ui.colored_label(ERROR, format!("The text does not parse: {error}"));
    }
    ui.separator();

    egui::CollapsingHeader::new("Tree")
        .default_open(true)
        .show(ui, |ui| {
            let original = draft.original.parse::<Table>().unwrap_or_default();
            let mut tree = draft.tree.clone();
            let mut resets = Vec::new();
            let mut changed = false;
            for (key, child) in tree.iter_mut() {
                if !shows(filter, key, child) {
                    continue;
                }
                let mut path = vec![Step::Key(key.clone())];
                let before = original.get(key);
                changed |= draw_value(ui, filter, key, child, before, &mut path, &mut resets);
            }
            if changed {
                asked.push(Box::new(move |world: &mut World| {
                    world.resource_mut::<RosterDraft>().set_tree(tree);
                }));
            }
            if !resets.is_empty() {
                asked.push(Box::new(move |world: &mut World| {
                    let mut draft = world.resource_mut::<RosterDraft>();
                    for path in resets {
                        draft.reset_path(&path);
                    }
                }));
            }
        });
    egui::CollapsingHeader::new("Text")
        .default_open(false)
        .show(ui, |ui| {
            let mut text = draft.text.clone();
            let edit = egui::TextEdit::multiline(&mut text)
                .code_editor()
                .desired_rows(TEXT_ROWS)
                .desired_width(f32::INFINITY);
            if ui.add(edit).changed() {
                asked.push(Box::new(move |world: &mut World| {
                    world.resource_mut::<RosterDraft>().set_text(text);
                }));
            }
        });
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROSTER: &str = "[tuning.search]\nrace_horizon_secs = 3.5\nreply_range = 700.0\n\n\
        [[build]]\nname = \"Moth\"\n[build.knobs]\nnoise = 0.1\nthrottle = true\n\n\
        [[build]]\nname = \"Viper\"\n[build.knobs]\nnoise = 0.2\nthrottle = false\n";

    fn seeded() -> RosterDraft {
        let mut draft = RosterDraft::default();
        draft.seed(ROSTER);
        draft
    }

    #[test]
    fn an_unchanged_roster_exports_nothing() {
        assert_eq!(export_text(&seeded()), "");
        assert_eq!(export_text(&RosterDraft::default()), "");
    }

    #[test]
    fn a_changed_key_exports_under_its_table_path() {
        let mut draft = seeded();
        draft.set_text(
            ROSTER
                .replace("race_horizon_secs = 3.5", "race_horizon_secs = 4.5")
                .replace("noise = 0.2", "noise = 0.25"),
        );
        assert_eq!(
            export_text(&draft),
            "# roster crates/bots/rosters/default.toml:\n\
             # [tuning.search] race_horizon_secs 3.5 -> 4.5\n\
             # [[build]] name = \"Viper\": knobs.noise 0.2 -> 0.25"
        );
    }

    #[test]
    fn a_tree_edit_round_trips_through_the_text() {
        let mut draft = seeded();
        let mut tree = draft.tree.clone();
        let steps = [
            Step::Key("tuning".into()),
            Step::Key("search".into()),
            Step::Key("race_horizon_secs".into()),
        ];
        *get_mut(&mut tree, &steps).unwrap() = Value::Float(4.5);
        let build = [
            Step::Key("build".into()),
            Step::Index(1),
            Step::Key("knobs".into()),
            Step::Key("throttle".into()),
        ];
        *get_mut(&mut tree, &build).unwrap() = Value::Boolean(true);
        draft.set_tree(tree.clone());
        assert_eq!(draft.error, None);
        // The text parses back to the same tree.
        assert_eq!(draft.text.parse::<Table>().unwrap(), tree);
        let lines: Vec<String> = draft.changes().iter().map(ToString::to_string).collect();
        assert_eq!(
            lines,
            [
                "[tuning.search] race_horizon_secs 3.5 -> 4.5",
                "[[build]] name = \"Viper\": knobs.throttle false -> true",
            ]
        );
        // A reset goes back to the server's value, in the tree and the text.
        draft.reset_path(&steps);
        assert_eq!(get(&draft.tree, &steps), Some(&Value::Float(3.5)));
        assert_eq!(draft.changes().len(), 1);
        draft.reset_all();
        assert_eq!(draft.text, ROSTER);
        assert!(draft.changes().is_empty());
    }

    #[test]
    fn a_tree_edit_keeps_the_comments_and_the_key_order() {
        let text = format!("# why these numbers\n{ROSTER}");
        let mut draft = RosterDraft::default();
        draft.seed(&text);
        let mut tree = draft.tree.clone();
        let noise = [
            Step::Key("build".into()),
            Step::Index(0),
            Step::Key("knobs".into()),
            Step::Key("noise".into()),
        ];
        *get_mut(&mut tree, &noise).unwrap() = Value::Float(0.15);
        draft.set_tree(tree);
        assert_eq!(
            draft.text,
            text.replacen("noise = 0.1\n", "noise = 0.15\n", 1)
        );
    }

    #[test]
    fn text_that_does_not_parse_is_kept_with_its_error() {
        let mut draft = seeded();
        let tree = draft.tree.clone();
        draft.set_text("[tuning\nrace_horizon_secs = ".to_owned());
        assert!(draft.error.is_some());
        assert_eq!(draft.text, "[tuning\nrace_horizon_secs = ");
        assert_eq!(draft.tree, tree, "the tree is the last text that parsed");
        assert!(draft.changes().is_empty());
        draft.set_text(ROSTER.to_owned());
        assert_eq!(draft.error, None);
    }

    #[test]
    fn the_tab_is_registered_with_its_export() {
        let mut app = App::new();
        crate::add_workbench(&mut app);
        app.init_resource::<HostState>();
        let bench = app.world().resource::<Workbench>();
        assert!(bench.tabs.iter().any(|t| t.name == BOTS_TAB));
        app.world_mut().resource_mut::<RosterDraft>().seed(ROSTER);
        app.world_mut()
            .resource_mut::<RosterDraft>()
            .set_text(ROSTER.replace("race_horizon_secs = 3.5", "race_horizon_secs = 4.5"));
        let text = app.world().resource::<Workbench>().export(app.world());
        assert!(
            text.contains("# [tuning.search] race_horizon_secs 3.5 -> 4.5"),
            "{text}"
        );
    }
}
