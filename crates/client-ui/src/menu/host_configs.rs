//! Built-in host presets and locally saved user room TOML configs
//! (`<config_dir>/citronad/rooms/*.toml` on desktop; empty on wasm32).

use std::path::PathBuf;

use bevy::prelude::*;
use game::practice::{PRESETS, validate_room_toml};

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

/// Which entry is selected in the HOST tab's left-hand list.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum HostSelection {
    /// Local-play default rules (`None` sent to `HostCommand::Start`).
    #[default]
    Default,
    /// Shipped preset index in `game::practice::PRESETS` (indices `1..`).
    Preset(usize),
    /// User-saved local TOML config by slug.
    Saved(String),
}

/// State of the HOST tab: available presets, locally saved configs, and the
/// inline multiline TOML editor + Save Copy buffer.
#[derive(Resource, Clone, Debug)]
pub struct HostConfigStore {
    pub saved: Vec<SavedRoomConfig>,
    pub selected: HostSelection,
    pub editor_text: String,
    pub editing_toml: bool,
    pub save_name: String,
    pub editing_save_name: bool,
    pub validation_error: Option<String>,
    pub feedback: Option<String>,
}

impl Default for HostConfigStore {
    fn default() -> Self {
        Self {
            saved: Vec::new(),
            selected: HostSelection::Default,
            editor_text: default_template().to_owned(),
            editing_toml: false,
            save_name: DEFAULT_SAVE_NAME.to_owned(),
            editing_save_name: false,
            validation_error: None,
            feedback: None,
        }
    }
}

/// Save name offered for a copy of the default rules.
const DEFAULT_SAVE_NAME: &str = "custom-default";

/// Starter TOML shown when `Default` is selected: the game tables of the
/// local-play config (`crates/server/config/local.toml`), so the player can
/// tweak values and save a local copy. Keep the two in step.
pub fn default_template() -> &'static str {
    "# Hosted room: the game tables of a room file, here the local-play rules.\n\
     # Edit the values, then Save Local Copy.\n\
     \n\
     [match]\n\
     rounds = 5\n\
     intermission_secs = 3\n\
     end_screen_secs = 8\n\
     \n\
     [round]\n\
     secs = 90\n\
     respawn = \"next_round\"\n\
     last_standing = true\n\
     end_without_humans_secs = 2\n\
     turn_interval_secs = 0.05\n\
     \n\
     [bots]\n\
     roster = \"builtin\"\n"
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

    /// Select a preset or saved config and populate the TOML editor with its text.
    pub fn select(&mut self, next: HostSelection) {
        self.selected = next.clone();
        self.editing_toml = false;
        self.editing_save_name = false;
        self.feedback = None;
        match next {
            HostSelection::Default => {
                self.editor_text = default_template().to_owned();
                self.save_name = DEFAULT_SAVE_NAME.to_owned();
            }
            HostSelection::Preset(idx) => {
                if let Some(p) = PRESETS.get(idx) {
                    self.editor_text = p.text.to_owned();
                    self.save_name = format!("{}-custom", p.id);
                }
            }
            HostSelection::Saved(slug) => {
                if let Some(cfg) = self.saved.iter().find(|s| s.slug == slug) {
                    self.editor_text = cfg.toml.clone();
                    self.save_name = cfg.slug.clone();
                }
            }
        }
        self.revalidate();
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
            HostSelection::Preset(idx) => PRESETS
                .get(*idx)
                .map_or_else(|| "Preset".into(), |p| p.label.to_owned()),
            HostSelection::Saved(slug) => self
                .saved
                .iter()
                .find(|s| s.slug == *slug)
                .map_or_else(|| slug.clone(), |s| s.name.clone()),
        }
    }

    /// Save `editor_text` as `<dir>/<slug>.toml` on desktop. Another saved
    /// config is never overwritten: only the selected one is updated in place.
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
    /// either way; `feedback` says whether the file went.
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
                self.select(HostSelection::Default);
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
    fn save_load_and_delete_local_toml_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("citronad-host-configs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = HostConfigStore::default();
        store.select(HostSelection::Preset(1));
        store.save_name = "My Custom Arena".into();
        let slug = store.save_copy(Some(&dir)).expect("save copy");
        assert_eq!(slug, "my-custom-arena");
        assert!(store.saved.iter().any(|s| s.slug == "my-custom-arena"));
        // The selected file is updated in place; another one is never overwritten.
        assert!(store.save_copy(Some(&dir)).is_ok());
        assert_eq!(
            store.feedback.as_deref(),
            Some("Updated my-custom-arena.toml")
        );
        store.select(HostSelection::Preset(2));
        store.save_name = "my custom arena".into();
        assert!(
            store
                .save_copy(Some(&dir))
                .unwrap_err()
                .contains("already exists")
        );

        let mut reloaded = HostConfigStore::default();
        reloaded.load_from_dir(Some(&dir));
        assert_eq!(reloaded.saved.len(), 1);
        assert_eq!(reloaded.saved[0].slug, "my-custom-arena");

        assert!(reloaded.delete_saved("my-custom-arena", Some(&dir)).is_ok());
        assert!(reloaded.saved.is_empty());
        // A file that is not there is not reported deleted.
        assert!(
            reloaded
                .delete_saved("my-custom-arena", Some(&dir))
                .is_err()
        );
        assert!(!reloaded.feedback.unwrap().starts_with("Deleted"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
