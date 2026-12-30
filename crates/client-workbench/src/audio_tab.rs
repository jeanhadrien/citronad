//! The Audio tab: the live sound bank, a rider voice from sliders, the cue
//! log, the music state and the audio thread's load. The bank's numbers edit
//! live (`Res<Bank>` is read every frame); strings and lists show read only.
//! Save tab writes the values that differ from `sounds.toml` into it, keeping
//! the rest of the file as it is; Reload reads it again. Reset goes back to
//! the file as last loaded.

use std::fs;
use std::path::{Path, PathBuf};

use bevy::asset::LoadState;
use bevy::asset::io::file::FileAssetReader;
use bevy::diagnostic::DiagnosticsStore;
use bevy::prelude::*;
use bevy_egui::egui;
use toml_edit::{DocumentMut, Item, Value};
use tracing::info;

use super::{Entry, Field, Workbench, WorldAction};
use client_audio::AudioDiagnosticsPlugin;
use client_audio::bank::{BANK_PATH, Bank, BankHandle};
use client_audio::cue::{Cue, CueLog, Sfx};
use client_audio::music::{MusicDirector, MusicState};
use client_audio::voice::VoicePreview;

/// Name of the tab.
pub const AUDIO_TAB: &str = "Audio";

/// Cue log lines shown, newest first.
const LOG_SHOWN: usize = 12;

/// Put the voice preview and the bank on the Audio tab, with its head.
pub fn add_audio_tab(app: &mut App) {
    Workbench::expose_in::<VoicePreview>(
        app,
        AUDIO_TAB,
        "client-audio/src/voice.rs",
        &[
            Field::new("on", "on"),
            Field::new("speed", "speed").range(0.5, 2.5),
            Field::new("grind_left", "grind_left").range(0.0, 1.0),
            Field::new("grind_right", "grind_right").range(0.0, 1.0),
            Field::new("wall", "wall"),
            Field::new("threat", "threat"),
            Field::new("drain", "drain").range(0.0, 1.0),
        ],
    );
    Workbench::expose_custom::<Bank>(
        app,
        AUDIO_TAB,
        "assets/audio/sounds.toml",
        &[
            Field::new("mix", "[mix]"),
            Field::new("spatial", "[spatial]"),
            Field::new("engine", "[engine]"),
            Field::new("grind", "[grind]"),
            Field::new("squeal", "[squeal]"),
            Field::new("alarm", "[alarm]"),
            Field::new("tiers", "[tiers]"),
            Field::new("music", "[music]"),
            Field::new("event", "[event.*]"),
        ],
        bank_export,
        bank_save,
    );
    Workbench::head_for(app, AUDIO_TAB, audio_head);
    app.init_resource::<FileLine>()
        .add_systems(PreUpdate, follow_file.run_if(resource_exists::<BankHandle>));
}

/// The last Reload, for the head.
#[derive(Resource, Default)]
struct FileLine(String);

/// Each load of the file becomes what Reset goes back to.
fn follow_file(
    mut events: MessageReader<AssetEvent<Bank>>,
    banks: Res<Assets<Bank>>,
    handle: Res<BankHandle>,
    mut bench: ResMut<Workbench>,
) {
    let id = handle.0.id();
    for ev in events.read() {
        if (ev.is_added(id) || ev.is_modified(id))
            && let Some(file) = banks.get(id)
        {
            bench.set_default(file.clone());
        }
    }
}

/// The values the live bank changed from the file as last loaded: what Save
/// writes.
fn bank_export(world: &World, _: &dyn Reflect) -> String {
    let file = world
        .get_resource::<BankHandle>()
        .zip(world.get_resource::<Assets<Bank>>())
        .and_then(|(handle, banks)| banks.get(&handle.0));
    let (Some(file), Some(live)) = (file, world.get_resource::<Bank>()) else {
        return String::new();
    };
    let changes = match diff(file, live) {
        Ok(changes) => changes,
        Err(e) => return format!("# {BANK_PATH}: {e}"),
    };
    let lines: Vec<String> = changes
        .iter()
        .map(|c| format!("{} = {} # was {}", c.path.join("."), c.now, c.was))
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("# {BANK_PATH} (Save writes these):\n{}", lines.join("\n"))
}

/// One value the live bank changed from the file: its key path, both values.
struct Change {
    path: Vec<String>,
    was: String,
    now: Value,
}

/// Both banks as the game reads them, written out the same way, so a value
/// differs only when the game would hear a difference.
fn diff(file: &Bank, live: &Bank) -> Result<Vec<Change>, String> {
    let doc = |bank: &Bank| -> Result<DocumentMut, String> {
        let text = toml::to_string(bank).map_err(|e| e.to_string())?;
        text.parse()
            .map_err(|e: toml_edit::TomlError| e.to_string())
    };
    let mut changes = Vec::new();
    walk(
        doc(file)?.as_item(),
        doc(live)?.as_item(),
        &mut Vec::new(),
        &mut changes,
    );
    Ok(changes)
}

fn walk(file: &Item, live: &Item, path: &mut Vec<String>, changes: &mut Vec<Change>) {
    if let Some(table) = live.as_table_like() {
        for (key, item) in table.iter() {
            path.push(key.to_owned());
            walk(file.get(key).unwrap_or(&Item::None), item, path, changes);
            path.pop();
        }
    } else if let Some(now) = live.as_value() {
        let was = file.as_value().map(|v| v.to_string()).unwrap_or_default();
        if was != now.to_string() {
            let mut now = now.clone();
            now.decor_mut().clear();
            changes.push(Change {
                path: path.clone(),
                was: was.trim().to_owned(),
                now,
            });
        }
    }
}

/// `text` with the values `live` changed from it rewritten in place (a key
/// the file lacks goes at the end of its table); comments, order and spacing
/// stay as they were.
fn merge(text: &str, live: &Bank) -> Result<(String, Vec<Change>), String> {
    let file: Bank = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let changes = diff(&file, live)?;
    for change in &changes {
        let mut item = doc.as_item_mut();
        for key in &change.path {
            if item.is_none() {
                *item = toml_edit::table();
            }
            item = &mut item[key.as_str()];
        }
        match item.as_value_mut() {
            Some(old) => {
                let decor = old.decor().clone();
                *old = change.now.clone();
                *old.decor_mut() = decor;
            }
            None => *item = Item::Value(change.now.clone()),
        }
    }
    Ok((doc.to_string(), changes))
}

/// `sounds.toml` where the asset server reads it and its watcher sees it:
/// `BEVY_ASSET_ROOT`, else `CARGO_MANIFEST_DIR` (`cargo run`), else the exe's
/// folder, then `AssetPlugin`'s default `assets/` (kept by `main.rs`).
fn bank_file() -> Result<PathBuf, String> {
    let root = FileAssetReader::new(client_core::platform::asset_file_path())
        .root_path()
        .to_path_buf();
    let path = root.join(BANK_PATH);
    let real = |p: &Path| {
        p.canonicalize()
            .map_err(|e| format!("Cannot find {}: {e}", p.display()))
    };
    // A link must not take the write out of the assets folder.
    if !real(&path)?.starts_with(real(&root)?) {
        return Err(format!(
            "Not saved: {} is outside the assets folder {}",
            path.display(),
            root.display()
        ));
    }
    Ok(path)
}

/// The live bank's changes into the file; the file watcher then reloads it.
fn write_bank(live: &Bank) -> Result<String, String> {
    let path = bank_file()?;
    let shown = path.display();
    let text = fs::read_to_string(&path).map_err(|e| format!("Cannot read {shown}: {e}"))?;
    let (saved, changes) =
        merge(&text, live).map_err(|e| format!("Not saved: {shown} does not parse: {e}"))?;
    if changes.is_empty() {
        return Ok(String::new());
    }
    fs::write(&path, saved).map_err(|e| format!("Cannot write {shown}: {e}"))?;
    let keys: Vec<String> = changes.iter().map(|c| c.path.join(".")).collect();
    info!(file = %shown, "Sound bank saved: {}", keys.join(", "));
    Ok(format!("Saved {} values to {shown}", changes.len()))
}

fn bank_save(world: &mut World, _: &Entry) -> Result<String, String> {
    match world.get_resource::<Bank>() {
        Some(live) => write_bank(live).map_err(|e| format!("sound bank not saved: {e}")),
        None => Ok(String::new()),
    }
}

fn reload(world: &mut World) {
    world.resource::<AssetServer>().reload(BANK_PATH);
    world.resource_mut::<FileLine>().0 = format!("Reloaded {BANK_PATH}");
}

fn audio_head(ui: &mut egui::Ui, world: &World, _: &str, asked: &mut Vec<WorldAction>) -> bool {
    if !world.contains_resource::<CueLog>() {
        ui.label("Audio is off: no output device.");
        return false;
    }
    ui.horizontal(|ui| {
        if ui.button("Reload").clicked() {
            asked.push(Box::new(reload));
        }
        ui.label(&world.resource::<FileLine>().0);
    });
    if let Some(handle) = world.get_resource::<BankHandle>()
        && let LoadState::Failed(error) = world.resource::<AssetServer>().load_state(&handle.0)
    {
        ui.colored_label(
            egui::Color32::LIGHT_RED,
            format!("{BANK_PATH} does not load, the last good bank plays: {error}"),
        );
    }
    let load = world
        .get_resource::<DiagnosticsStore>()
        .and_then(|store| store.get(&AudioDiagnosticsPlugin::AUDIO_BLOCK))
        .and_then(|d| d.smoothed());
    match load {
        Some(load) => ui.label(format!("Audio thread: {load:.1}% of a block")),
        None => ui.label("Audio thread: no measure yet"),
    };

    ui.separator();
    ui.strong("Play");
    ui.horizontal_wrapped(|ui| {
        for sfx in Sfx::ALL {
            if ui.small_button(sfx.name()).clicked() {
                asked.push(Box::new(move |world: &mut World| {
                    world.write_message(Cue::play(sfx));
                }));
            }
        }
    });

    ui.separator();
    let director = world.resource::<MusicDirector>();
    ui.horizontal(|ui| {
        ui.strong("Music");
        ui.label(format!("{:?}", director.state));
        egui::ComboBox::from_id_salt("music_force")
            .selected_text(director.forced.map_or("auto".into(), |s| format!("{s:?}")))
            .show_ui(ui, |ui| {
                let mut pick = |ui: &mut egui::Ui, state: Option<MusicState>, text: String| {
                    if ui
                        .selectable_label(director.forced == state, text)
                        .clicked()
                    {
                        asked.push(Box::new(move |world: &mut World| {
                            world.resource_mut::<MusicDirector>().forced = state;
                        }));
                    }
                };
                pick(ui, None, "auto".into());
                for state in MusicState::ALL {
                    pick(ui, Some(state), format!("{state:?}"));
                }
            });
    });

    ui.separator();
    ui.strong("Cue log");
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    for (at, cue) in world.resource::<CueLog>().0.iter().rev().take(LOG_SHOWN) {
        ui.monospace(format!("-{:>5.1}s {}", now - at, cue_line(cue)));
    }
    ui.separator();
    true
}

fn cue_line(cue: &Cue) -> String {
    match cue {
        Cue::Play { sfx, at, pitch } => {
            let at = at.map_or(String::new(), |at| format!(" at {:.0},{:.0}", at.x, at.y));
            format!("{} x{pitch:.2}{at}", sfx.name())
        }
        Cue::Stop(sfx) => format!("stop {}", sfx.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use client_audio::bank::SHIPPED_BANK_TOML as SHIPPED;

    #[test]
    fn save_rewrites_only_the_edited_values_and_keeps_the_rest_of_the_file() {
        // A trailing comment on an edited value stays too.
        let text = SHIPPED.replace("pan_threshold = 0.6\n", "pan_threshold = 0.6 # JH\n");
        let mut live: Bank = toml::from_str(&text).unwrap();
        assert_eq!(merge(&text, &live).unwrap().0, text, "nothing edited");

        live.mix.music_db = -9.5;
        live.spatial.pan_threshold = 0.45;
        live.spatial.voices = 5;
        live.engine.pitch_hz = [50.0, 170.0];
        live.event.death.files.push("sfx/rezz.wav".into());
        let (saved, changes) = merge(&text, &live).unwrap();
        let mut paths: Vec<String> = changes.iter().map(|c| c.path.join(".")).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                "engine.pitch_hz",
                "event.death.files",
                "mix.music_db",
                "spatial.pan_threshold",
                "spatial.voices"
            ]
        );
        let edited: Vec<(&str, &str)> = text
            .lines()
            .zip(saved.lines())
            .filter(|(was, now)| was != now)
            .collect();
        assert_eq!(text.lines().count(), saved.lines().count());
        assert_eq!(
            edited.iter().map(|(_, now)| *now).collect::<Vec<_>>(),
            [
                "music_db = -9.5",
                "pan_threshold = 0.45 # JH",
                "voices = 5",
                "pitch_hz = [50.0, 170.0]",
                r#"files = ["sfx/derez.wav", "sfx/rezz.wav"]"#,
            ]
        );
        let back: Bank = toml::from_str(&saved).unwrap();
        assert!(
            diff(&back, &live).unwrap().is_empty(),
            "the saved file reads as the live bank"
        );
    }

    #[test]
    fn save_adds_an_edited_key_the_file_lacks_to_its_table() {
        let text = "# trims\n[mix]\nmusic_db = -6.0\n\n# ducks\n[mix.duck]\nmenu_db = -6.0\n";
        let mut live: Bank = toml::from_str(text).unwrap();
        assert_eq!(
            merge(text, &live).unwrap().0,
            text,
            "a missing key at its default stays out"
        );
        live.mix.effects_db = -2.0;
        let (saved, _) = merge(text, &live).unwrap();
        assert_eq!(
            saved,
            "# trims\n[mix]\nmusic_db = -6.0\neffects_db = -2.0\n\n# ducks\n[mix.duck]\nmenu_db = -6.0\n"
        );
    }
}
