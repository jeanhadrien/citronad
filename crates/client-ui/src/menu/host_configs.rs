//! Built-in host presets and locally saved user room TOML configs
//! (`<config_dir>/citronad/rooms/*.toml` on desktop; empty on wasm32), plus
//! the HOST tab's editor buffer: what it was loaded from (its baseline), so it
//! knows when it holds unsaved changes.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use game::RoomOverrides;
use script::ModePreset;

/// Directory where user-saved host room TOML configs live (desktop only).
#[derive(Resource, Clone, Debug, Default)]
pub struct HostRoomsDir(pub Option<PathBuf>);

/// One user-saved room config on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRoomConfig {
    pub name: String,
    pub slug: String,
    pub toml: String,
}

/// Where the HOST tab's editor buffer came from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum HostSelection {
    /// Local-play default rules (`None` sent to `HostCommand::Start`).
    #[default]
    Default,
    /// Shipped mode: its index in [`presets`] (the list shows `1..`).
    Preset(usize),
    /// User-saved local TOML config by slug.
    Saved(String),
    /// Text that is in no saved file: an imported file, or a saved file that
    /// was deleted while selected.
    Unsaved,
}

/// A replacement of the editor buffer, held while the player confirms that
/// unsaved changes may be discarded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingReplace {
    Select(HostSelection),
    Import { name: String, text: String },
}

/// State of the HOST tab: available presets, locally saved configs, and the
/// TOML editor buffer with its file name.
#[derive(Resource, Clone, Debug)]
pub struct HostConfigStore {
    pub saved: Vec<SavedRoomConfig>,
    pub selected: HostSelection,
    pub editor_text: String,
    /// The text of the selection as loaded or last saved.
    pub baseline: String,
    /// File name (without `.toml`) the buffer is saved under.
    pub save_name: String,
    pub validation_error: Option<String>,
    pub feedback: Option<String>,
    /// Waits for the player's answer to the discard confirmation.
    pub pending: Option<PendingReplace>,
}

impl Default for HostConfigStore {
    fn default() -> Self {
        let mut store = Self {
            saved: Vec::new(),
            selected: HostSelection::Default,
            editor_text: String::new(),
            baseline: String::new(),
            save_name: String::new(),
            validation_error: None,
            feedback: None,
            pending: None,
        };
        store.select(HostSelection::Default);
        store
    }
}

/// File name shown for the default rules.
const DEFAULT_NAME: &str = "default";

/// The shipped modes a room or a practice can play, in menu order.
pub(super) fn presets() -> impl Iterator<Item = &'static ModePreset> {
    script::MODES.iter().filter(|mode| mode.hostable)
}

/// The editor's text for a shipped mode.
fn preset_template(mode: &ModePreset) -> String {
    format!(
        "mode = \"{}\"\n\n# Override [match], [round], [physics], [arena] or [bots] below.\n",
        mode.id
    )
}

/// Check a room text for a hosted server at `hz` ticks per second without
/// starting it, as the server loads it. A table that is not the game's is
/// refused: a hosted room would ignore it. No folder, so no file is read.
fn validate_room_toml(text: &str, hz: f64) -> Result<(), String> {
    let (room, rest) = RoomOverrides::parse(text, Path::new(""))?;
    if let Some(key) = rest.keys().next() {
        return Err(format!(
            "unknown key {key}: a room only has mode, [match], [round], [physics], [arena] and [bots]"
        ));
    }
    if script::builtin_mode(&room.mode).is_some_and(|mode| !mode.hostable) {
        return Err(format!("{} cannot be hosted; play it from PLAY", room.mode));
    }
    script::load_room(&room)?.setup.validate(hz)?;
    Ok(())
}

/// Starter TOML shown when `Default` is selected: the game tables of the
/// local-play config (`crates/server/config/local.toml`), so the player can
/// tweak values and save a local copy. Keep the two in step.
pub fn default_template() -> &'static str {
    "# Hosted room: override values on top of the selected mode.\n\
     # Edit the values, then Save.\n\
     \n\
     mode = \"practice\"\n\
     \n\
     [round]\n\
     turn_interval_secs = 0.05\n"
}

impl HostConfigStore {
    /// Load all `*.toml` files from `dir` on desktop.
    pub fn load_from_dir(&mut self, dir: Option<&PathBuf>) {
        self.saved.clear();
        #[cfg(not(target_family = "wasm"))]
        if let Some(dir) = dir
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Ok(toml) = std::fs::read_to_string(&path) {
                    self.saved.push(SavedRoomConfig {
                        name: stem.replace('-', " "),
                        slug: stem.to_owned(),
                        toml,
                    });
                }
            }
            self.saved.sort_by(|a, b| a.slug.cmp(&b.slug));
        }
        #[cfg(target_family = "wasm")]
        let _ = dir;
    }

    /// File name of a built-in selection: the name it shows while unmodified.
    fn builtin_name(&self) -> Option<&'static str> {
        match self.selected {
            HostSelection::Default => Some(DEFAULT_NAME),
            HostSelection::Preset(idx) => presets().nth(idx).map(|p| p.id),
            _ => None,
        }
    }

    /// Whether the buffer holds text that no saved file or preset has as is.
    pub fn is_dirty(&self) -> bool {
        self.selected == HostSelection::Unsaved || self.editor_text != self.baseline
    }

    /// Whether `Save` would write something: desktop only, valid TOML, a file
    /// name, and either unsaved text or a saved file renamed to a new copy.
    pub fn can_save(&self) -> bool {
        if cfg!(target_family = "wasm") || self.validation_error.is_some() {
            return false;
        }
        let slug = sanitize_slug(&self.save_name);
        !slug.is_empty()
            && (self.is_dirty() || matches!(&self.selected, HostSelection::Saved(s) if *s != slug))
    }

    /// Replace the buffer with `replace` now, or hold it in `pending` (and
    /// return `false`) when that would discard unsaved changes.
    pub fn request(&mut self, replace: PendingReplace) -> bool {
        if self.is_dirty() {
            self.pending = Some(replace);
            return false;
        }
        self.apply(replace);
        true
    }

    /// The player answered the discard confirmation.
    pub fn resolve_pending(&mut self, discard: bool) {
        if let Some(replace) = self.pending.take()
            && discard
        {
            self.apply(replace);
        }
    }

    fn apply(&mut self, replace: PendingReplace) {
        match replace {
            PendingReplace::Select(sel) => self.select(sel),
            PendingReplace::Import { name, text } => self.import(&name, text),
        }
    }

    /// Select a preset or saved config and load its text into the editor.
    pub fn select(&mut self, next: HostSelection) {
        let (text, name) = match &next {
            HostSelection::Default => (default_template().to_owned(), DEFAULT_NAME.to_owned()),
            HostSelection::Preset(idx) => match presets().nth(*idx) {
                Some(p) => (preset_template(p), p.id.to_owned()),
                None => return,
            },
            HostSelection::Saved(slug) => match self.saved.iter().find(|s| s.slug == *slug) {
                Some(cfg) => (cfg.toml.clone(), cfg.slug.clone()),
                None => return,
            },
            HostSelection::Unsaved => return,
        };
        self.selected = next;
        self.feedback = None;
        self.baseline.clone_from(&text);
        self.editor_text = text;
        self.save_name = name;
        self.revalidate();
    }

    /// Load an imported file's text as an unsaved buffer named after `file_name`.
    pub fn import(&mut self, file_name: &str, text: String) {
        let stem = file_name.strip_suffix(".toml").unwrap_or(file_name);
        self.selected = HostSelection::Unsaved;
        self.baseline.clone_from(&text);
        self.editor_text = text;
        self.save_name = sanitize_slug(stem);
        self.revalidate();
        self.feedback = Some(format!("Loaded {file_name} (not saved yet)."));
    }

    /// The player edited the TOML: keep the text, revalidate it, and name an
    /// edited built-in `<id>-custom` (back to `<id>` once it matches again).
    pub fn set_editor_text(&mut self, text: String) {
        self.editor_text = text;
        self.feedback = None;
        self.revalidate();
        if let Some(base) = self.builtin_name() {
            let custom = format!("{base}-custom");
            if self.is_dirty() && self.save_name == base {
                self.save_name = custom;
            } else if !self.is_dirty() && self.save_name == custom {
                self.save_name = base.to_owned();
            }
        }
    }

    /// Validate `editor_text` as a hosted room at the default tick rate.
    pub fn revalidate(&mut self) -> bool {
        self.revalidate_at(shared::TICK_HZ)
    }

    fn revalidate_at(&mut self, hz: f64) -> bool {
        match validate_room_toml(&self.editor_text, hz) {
            Ok(()) => {
                self.validation_error = None;
                true
            }
            Err(err) => {
                self.validation_error = Some(err);
                false
            }
        }
    }

    /// The room TOML to pass to `HostCommand::Start` at `hz`: `None` for an
    /// unmodified `Default`, otherwise `Some(editor_text)` once it validates.
    pub fn room_for_start(&mut self, hz: f64) -> Result<Option<String>, String> {
        if self.selected == HostSelection::Default && self.editor_text == default_template() {
            return Ok(None);
        }
        if !self.revalidate_at(hz) {
            return Err(self
                .validation_error
                .clone()
                .unwrap_or_else(|| "Invalid TOML".into()));
        }
        Ok(Some(self.editor_text.clone()))
    }

    /// Display label of the active selection.
    pub fn active_label(&self) -> String {
        match &self.selected {
            HostSelection::Default => "Default (local rules)".into(),
            HostSelection::Preset(idx) => presets()
                .nth(*idx)
                .map_or_else(|| "Preset".into(), |p| p.label.to_owned()),
            HostSelection::Saved(slug) => self
                .saved
                .iter()
                .find(|s| s.slug == *slug)
                .map_or_else(|| slug.clone(), |s| s.name.clone()),
            HostSelection::Unsaved => "Unsaved".into(),
        }
    }

    /// Save `editor_text` as `<dir>/<slug>.toml` on desktop. The selected
    /// saved file is updated in place; any other existing file is never
    /// overwritten.
    pub fn save_copy(&mut self, dir: Option<&PathBuf>) -> Result<String, String> {
        if !self.revalidate() {
            return Err(self
                .validation_error
                .clone()
                .unwrap_or_else(|| "Fix TOML errors before saving.".into()));
        }
        let slug = sanitize_slug(&self.save_name);
        if slug.is_empty() {
            return Err("Enter a file name first.".into());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(dir) = dir else {
                return Err("No config directory available.".into());
            };
            let path = dir.join(format!("{slug}.toml"));
            let updating = self.selected == HostSelection::Saved(slug.clone());
            if path.exists() && !updating {
                return Err(format!(
                    "{slug}.toml already exists: pick another name, or select it to update it."
                ));
            }
            std::fs::create_dir_all(dir).map_err(|e| format!("create dir: {e}"))?;
            std::fs::write(&path, &self.editor_text).map_err(|e| format!("write: {e}"))?;
            self.load_from_dir(Some(dir));
            self.selected = HostSelection::Saved(slug.clone());
            self.baseline.clone_from(&self.editor_text);
            self.save_name = slug.clone();
            self.feedback = Some(if updating {
                format!("Updated {slug}.toml")
            } else {
                format!("Saved {slug}.toml")
            });
            Ok(slug)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = dir;
            Err("Saving local server configs is desktop-only.".into())
        }
    }

    /// Delete a saved local config by slug on desktop. The list is reloaded
    /// either way; `feedback` says whether the file went. Deleting the
    /// selected file keeps its text in the editor, unsaved.
    pub fn delete_saved(&mut self, slug: &str, dir: Option<&PathBuf>) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(dir) = dir else {
                return Err("No config directory available.".into());
            };
            let path = dir.join(format!("{slug}.toml"));
            let removed =
                std::fs::remove_file(path).map_err(|e| format!("delete {slug}.toml: {e}"));
            self.load_from_dir(Some(dir));
            if removed.is_ok() && self.selected == HostSelection::Saved(slug.to_owned()) {
                self.selected = HostSelection::Unsaved;
            }
            self.feedback = Some(match &removed {
                Ok(()) => format!("Deleted {slug}.toml"),
                Err(err) => err.clone(),
            });
            removed
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (slug, dir);
            Err("Saved configs are desktop-only.".into())
        }
    }
}

/// Turn a user-entered name into a safe lowercase filename stem.
pub fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_sanitizes_spaces_and_symbols() {
        assert_eq!(sanitize_slug("  My Fortress!! 2  "), "my-fortress-2");
        assert_eq!(sanitize_slug("---"), "");
    }

    #[test]
    fn the_default_template_is_a_valid_hosted_room() {
        assert_eq!(
            validate_room_toml(default_template(), shared::TICK_HZ),
            Ok(())
        );
        let mut store = HostConfigStore::default();
        assert!(store.revalidate());
        // Unmodified, it starts the local-play config itself.
        assert_eq!(store.room_for_start(shared::TICK_HZ), Ok(None));
    }

    #[test]
    fn a_room_check_refuses_what_a_hosted_server_could_not_run() {
        let hz = shared::TICK_HZ;
        for mode in presets() {
            assert_eq!(
                validate_room_toml(&preset_template(mode), hz),
                Ok(()),
                "{}",
                mode.id
            );
        }
        for bad in [
            "",
            "mode = \"nope\"",
            // No folder to read a file from.
            "mode = \"mine.luau\"",
            "mode = \"practice\"\n[bots]\nroster = \"mine.toml\"",
            "mode = \"practice\"\n[match]\nrounds = 0",
            "mode = \"practice\"\n[match]\nlaps = 1",
            // A runner's table would be ignored by the hosted room.
            "mode = \"practice\"\n[fog]\nenabled = true",
        ] {
            assert!(validate_room_toml(bad, hz).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn a_mode_that_is_not_hostable_is_refused_as_a_room() {
        assert_eq!(
            validate_room_toml("mode = \"tutorial\"", shared::TICK_HZ),
            Err("tutorial cannot be hosted; play it from PLAY".to_owned())
        );
    }

    #[test]
    fn editing_a_builtin_marks_it_dirty_and_suggests_a_custom_name() {
        let mut store = HostConfigStore::default();
        store.select(HostSelection::Preset(1));
        let id = presets().nth(1).unwrap().id;
        assert!(!store.is_dirty());
        assert!(
            !store.can_save(),
            "an unmodified preset has nothing to save"
        );
        assert_eq!(store.save_name, id);

        let original = store.editor_text.clone();
        store.set_editor_text(format!("{original}\n# tweak\n"));
        assert!(store.is_dirty());
        assert_eq!(store.save_name, format!("{id}-custom"));
        assert_eq!(store.can_save(), cfg!(not(target_family = "wasm")));

        // Typed back to the preset's text: clean again, and named after it.
        store.set_editor_text(original);
        assert!(!store.is_dirty());
        assert_eq!(store.save_name, id);
    }

    #[test]
    fn invalid_toml_cannot_be_saved() {
        let mut store = HostConfigStore::default();
        store.set_editor_text("[match\nrounds = ".into());
        assert!(store.is_dirty());
        assert!(store.validation_error.is_some());
        assert!(!store.can_save());
    }

    #[test]
    fn switching_away_from_unsaved_changes_waits_for_a_discard() {
        let mut store = HostConfigStore::default();
        // Clean: a switch applies at once.
        assert!(store.request(PendingReplace::Select(HostSelection::Preset(1))));
        assert_eq!(store.selected, HostSelection::Preset(1));

        let edited = format!("{}\n# mine\n", store.editor_text);
        store.set_editor_text(edited.clone());
        assert!(!store.request(PendingReplace::Select(HostSelection::Preset(2))));
        assert_eq!(store.selected, HostSelection::Preset(1));
        assert_eq!(store.editor_text, edited);

        // Cancel keeps the edits; discard applies the switch.
        store.resolve_pending(false);
        assert!(store.pending.is_none());
        assert_eq!(store.editor_text, edited);
        assert!(!store.request(PendingReplace::Select(HostSelection::Preset(2))));
        store.resolve_pending(true);
        assert_eq!(store.selected, HostSelection::Preset(2));
        assert!(!store.is_dirty());
    }

    #[test]
    fn an_import_is_an_unsaved_buffer_named_after_its_file() {
        let mut store = HostConfigStore::default();
        let text = preset_template(presets().nth(2).unwrap());
        assert!(store.request(PendingReplace::Import {
            name: "My Arena.toml".into(),
            text: text.clone(),
        }));
        assert_eq!(store.selected, HostSelection::Unsaved);
        assert_eq!(store.editor_text, text);
        assert_eq!(store.save_name, "my-arena");
        assert!(store.is_dirty());
        // A second import over it asks first.
        assert!(!store.request(PendingReplace::Import {
            name: "other.toml".into(),
            text: String::new(),
        }));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn save_load_rename_and_delete_local_toml_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("citronad-host-configs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = HostConfigStore::default();
        store.select(HostSelection::Preset(1));
        store.set_editor_text(format!("{}\n# mine\n", store.editor_text));
        store.save_name = "My Custom Arena".into();
        let slug = store.save_copy(Some(&dir)).expect("save copy");
        assert_eq!(slug, "my-custom-arena");
        assert!(store.saved.iter().any(|s| s.slug == "my-custom-arena"));
        assert!(!store.is_dirty(), "saved text is the new baseline");
        assert!(!store.can_save());

        // The selected file is updated in place.
        store.set_editor_text(format!("{}# more\n", store.editor_text));
        assert!(store.save_copy(Some(&dir)).is_ok());
        assert_eq!(
            store.feedback.as_deref(),
            Some("Updated my-custom-arena.toml")
        );

        // Renaming an unmodified saved file saves a new copy.
        store.save_name = "second".into();
        assert!(store.can_save());
        assert_eq!(store.save_copy(Some(&dir)).as_deref(), Ok("second"));
        assert_eq!(store.saved.len(), 2);

        // Another existing file is never overwritten.
        store.select(HostSelection::Preset(2));
        store.set_editor_text(format!("{}\n# other\n", store.editor_text));
        store.save_name = "my custom arena".into();
        assert!(
            store
                .save_copy(Some(&dir))
                .unwrap_err()
                .contains("already exists")
        );

        let mut reloaded = HostConfigStore::default();
        reloaded.load_from_dir(Some(&dir));
        assert_eq!(reloaded.saved.len(), 2);
        reloaded.select(HostSelection::Saved("second".into()));

        // Deleting the selected file keeps its text, unsaved.
        assert!(reloaded.delete_saved("second", Some(&dir)).is_ok());
        assert_eq!(reloaded.saved.len(), 1);
        assert_eq!(reloaded.selected, HostSelection::Unsaved);
        assert!(reloaded.is_dirty());
        // A file that is not there is not reported deleted.
        assert!(reloaded.delete_saved("second", Some(&dir)).is_err());
        assert!(!reloaded.feedback.unwrap().starts_with("Deleted"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
