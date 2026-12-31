//! The shipped modes, and loading a mode by id or from a file.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use game::api::{ModeOverrides, ModeSetup, is_inside};
use game::{RoomOverrides, RoomRoster};

use crate::ScriptMode;

#[derive(Clone, Copy, Debug)]
pub struct ModePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub source: &'static str,
    /// Shown in the HOST / Practice room list.
    pub hostable: bool,
}

/// All shipped official modes, the hostable ones in menu order.
pub const MODES: [ModePreset; 6] = [
    ModePreset {
        id: "tutorial",
        label: "Tutorial",
        source: crate::TUTORIAL,
        hostable: false,
    },
    ModePreset {
        id: "practice",
        label: "Practice",
        source: include_str!("../modes/practice.luau"),
        hostable: true,
    },
    ModePreset {
        id: "ffa",
        label: "Free for all",
        source: include_str!("../modes/ffa.luau"),
        hostable: true,
    },
    ModePreset {
        id: "rounds",
        label: "Rounds",
        source: include_str!("../modes/rounds.luau"),
        hostable: true,
    },
    ModePreset {
        id: "fortress",
        label: "Fortress",
        source: include_str!("../modes/fortress.luau"),
        hostable: true,
    },
    ModePreset {
        id: "sumo",
        label: "Sumo",
        source: include_str!("../modes/sumo.luau"),
        hostable: true,
    },
];

pub fn builtin_mode(id: &str) -> Option<&'static ModePreset> {
    MODES.iter().find(|mode| mode.id == id)
}

/// The file of the mode `spec` in `base_dir`. A spec may come from anyone, so
/// it stays inside that folder, and without one there is no file.
pub fn resolve_mode_path(spec: &str, base_dir: Option<&Path>) -> Result<PathBuf, String> {
    if !spec.ends_with(".luau") {
        return Err(format!(
            "mode: {spec:?} is neither a shipped mode nor a `.luau` file"
        ));
    }
    if !is_inside(spec) {
        return Err(format!(
            "mode: {spec:?} must be a path inside the mode's folder, written with `/`"
        ));
    }
    base_dir
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(spec))
        .ok_or_else(|| format!("mode: {spec:?} needs a folder on disk"))
}

/// Longest mode file read, in bytes: it may come from a stranger.
const MAX_SOURCE_BYTES: u64 = 1 << 20;

/// The text of the mode file at `path`, never reading past the cap.
fn read_source(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err(format!("larger than {MAX_SOURCE_BYTES} bytes"));
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// Load a shipped mode by id, else a `.luau` file inside `base_dir`. The error
/// may name files of the host: not for players of a server.
pub fn load_mode(spec: &str, base_dir: Option<&Path>) -> Result<(ModeSetup, ScriptMode), String> {
    if let Some(preset) = builtin_mode(spec) {
        return ScriptMode::load(preset.id, preset.source);
    }
    let path = resolve_mode_path(spec, base_dir)?;
    let source = read_source(&path).map_err(|e| format!("mode: {}: {e}", path.display()))?;
    // Not the path: the name reaches players.
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("script");
    ScriptMode::load(name, &source)
}

/// A room config's mode with the room's overrides applied, not validated yet.
#[derive(Debug)]
pub struct LoadedRoom {
    pub setup: ModeSetup,
    pub controller: ScriptMode,
    /// The builds of the room's roster, else of the mode's, and their text.
    pub roster: RoomRoster,
}

/// Load a room config as every runner plays it: its mode ([`load_mode`]), its
/// overrides on top and its roster. The error may name files of the host.
pub fn load_room(room: &RoomOverrides) -> Result<LoadedRoom, String> {
    let spec = room.mode.as_str();
    let (mut setup, controller) = load_mode(spec, room.base_dir())?;
    // A mode file's roster is beside it; a shipped mode has no folder.
    let mode_dir = match builtin_mode(spec) {
        Some(_) => None,
        None => resolve_mode_path(spec, room.base_dir())?
            .parent()
            .map(Path::to_path_buf),
    };
    let overrides = ModeOverrides::from_room(room)?;
    if setup.match_config.is_none() && overrides.has_match_overrides() {
        tracing::warn!(
            mode = spec,
            "[match] and [round] settings are ignored: the mode plays no match"
        );
    }
    let mode_roster = setup.bots.roster.clone();
    setup.apply_overrides(&overrides);
    let roster = room.roster(&mode_roster, mode_dir.as_deref())?;
    Ok(LoadedRoom {
        setup,
        controller,
        roster,
    })
}
