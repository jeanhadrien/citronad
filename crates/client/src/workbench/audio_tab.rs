//! The Audio tab: the live sound bank, a rider voice from sliders, the cue
//! log, the music state and the audio thread's load. The bank's numbers edit
//! live (`Res<Bank>` is read every frame); strings and lists show read only.

use bevy::diagnostic::DiagnosticsStore;
use bevy::prelude::*;
use bevy_egui::egui;
use bevy_seedling::diagnostics::AudioDiagnosticsPlugin;

use super::{Field, Workbench, WorldAction};
use crate::audio::bank::Bank;
use crate::audio::cue::{Cue, CueLog, Sfx};
use crate::audio::music::{MusicDirector, MusicState};
use crate::audio::voice::VoicePreview;

/// Name of the tab.
pub const AUDIO_TAB: &str = "Audio";

/// Cue log lines shown, newest first.
const LOG_SHOWN: usize = 12;

/// Put the voice preview and the bank on the Audio tab, with its head.
pub fn add_audio_tab(app: &mut App) {
    Workbench::expose_in::<VoicePreview>(
        app,
        AUDIO_TAB,
        "audio/voice.rs",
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
    // shortcut: Reset goes to the neutral `Bank::default()`, not to the file;
    // S11's Reload is the undo. Upgrade if resetting by habit hurts.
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
    );
    Workbench::head_for(app, AUDIO_TAB, audio_head);
}

/// The panel's export is for constants; the bank's is a file. S11 prints the
/// keys that differ from `sounds.toml` here, next to Save and Reload.
fn bank_export(_: &World) -> String {
    String::new()
}

fn audio_head(ui: &mut egui::Ui, world: &World, asked: &mut Vec<WorldAction>) -> bool {
    if !world.contains_resource::<CueLog>() {
        ui.label("Audio is off: no output device.");
        return false;
    }
    // S11: Save and Reload buttons go here.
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
