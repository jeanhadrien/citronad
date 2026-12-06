//! The sound bank: `assets/audio/sounds.toml`, every level, distance, voice,
//! music state and event file. The shipped file is the tuning (content, like a
//! bot roster); the Rust defaults are neutral: 0 dB, pitch 1, no file = silence.

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoadFailedEvent, AssetLoader, LoadContext};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy_seedling::prelude::AudioSample;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use super::cue::Sfx;

/// The bank's asset path; the files it names are relative to its folder.
pub const BANK_PATH: &str = "audio/sounds.toml";
/// The shipped sound bank text, exported so the workbench and audio tests do
/// not embed it with a relative path.
pub const SHIPPED_BANK_TOML: &str = include_str!("../../client/assets/audio/sounds.toml");
pub(crate) const AUDIO_DIR: &str = "audio";

#[derive(Asset, Resource, Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Bank {
    pub mix: Mix,
    pub spatial: Spatial,
    pub engine: EngineLayer,
    pub grind: GrindLayer,
    pub squeal: SquealLayer,
    pub alarm: Alarm,
    pub tiers: Tiers,
    pub music: Music,
    pub event: Events,
}

/// Bus trims (dB) on top of the player's volumes, and the ducks.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Mix {
    pub music_db: f32,
    pub effects_db: f32,
    pub engines_db: f32,
    pub interface_db: f32,
    pub duck: Duck,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Duck {
    pub stinger_music_db: f32,
    pub stinger_engines_db: f32,
    pub kill_music_db: f32,
    pub death_others_db: f32,
    pub rubber_others_db: f32,
    pub menu_db: f32,
    /// The music under the HUD's amber rubber band, at empty rubber: a trim
    /// and a low-pass (0 = none).
    pub tension_music_db: f32,
    pub tension_cutoff_hz: f32,
    pub attack_ms: u32,
    pub release_ms: u32,
}

/// Distance, pan, doppler and voice selection of positional sounds (world units).
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Spatial {
    pub reference: f32,
    pub max: f32,
    pub rolloff: f32,
    pub pan_threshold: f32,
    pub far_cutoff_hz: f32,
    pub doppler_speed: f32,
    pub doppler_amount: f32,
    pub doppler_max_semitones: f32,
    pub hysteresis: f32,
    pub pick_hz: f32,
    pub voices: usize,
    pub voices_web: usize,
    pub fade_ms: u32,
    pub fog_fade_ms: u32,
}

/// The engine loop; `[a, b]` pairs are at the room's min and max speed.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct EngineLayer {
    pub file: String,
    pub loop_hz: f32,
    pub pitch_hz: [f32; 2],
    pub cutoff_hz: [f32; 2],
    pub gain_db: f32,
    /// Other riders' voices (engine and grind) relative to the own one.
    pub others_db: f32,
    pub color_cents: f32,
    /// Time constant of a voice's pitch following its target.
    pub glide_ms: u32,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct GrindLayer {
    pub file: String,
    pub gain_db: f32,
    pub wall_cutoff_hz: f32,
    pub trail_cutoff_hz: f32,
    pub threat_gain_db: f32,
    pub threat_pitch: f32,
    pub threat_cutoff_hz: f32,
    pub side: f32,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct SquealLayer {
    pub file: String,
    pub gain_db: f32,
    /// Rubber lost per second (a fraction of full) at which it is loudest.
    pub full_drain: f32,
    /// Time constant of the drain it follows.
    pub smooth_ms: u32,
}

/// Beeps per second: at the HUD's red band, at empty.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Alarm {
    pub rate_hz: [f32; 2],
}

/// Speed multipliers that whoosh when crossed upward.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Tiers {
    pub marks: Vec<f32>,
    pub hysteresis: f32,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Music {
    /// 0: no beat grid, every change lands at once.
    pub bpm: f32,
    pub beats_per_bar: u32,
    /// The riser's length: it starts when the break clock shows this (rounded
    /// up), and the music is in its countdown state from then.
    pub riser_secs: f32,
    /// Seconds left in a round from which it plays the heat state (0 = never).
    pub heat_secs: f32,
    /// Semitones of the kill chime, one per kill in a round.
    pub kill_scale: Vec<i32>,
    /// The break clock's last seconds that tick ("3-2-1"), and climb this
    /// many semitones per second.
    pub countdown_secs: u16,
    pub countdown_semitones: i32,
    /// A round's last seconds that tick.
    pub last_secs: u16,
    pub stems: Stems,
    pub state: States,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Stems {
    pub bed: String,
    pub pulse: String,
    pub drums: String,
    pub peak: String,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct States {
    pub menu: Layers,
    pub spectator: Layers,
    pub duel: Layers,
    pub heat: Layers,
    pub round: Layers,
    pub countdown: Layers,
    pub intermission: Layers,
    pub over: Layers,
    pub waiting: Layers,
    pub tutorial: Layers,
}

/// Stem gains (0..1), the music filter (0 = open) and trim of one music
/// state, when a change to it lands and how long it fades.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Layers {
    pub bed: f32,
    pub pulse: f32,
    pub drums: f32,
    pub peak: f32,
    pub cutoff_hz: f32,
    pub gain_db: f32,
    pub change: Change,
    pub fade_ms: u32,
}

/// When a music change lands.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    #[default]
    Now,
    Beat,
    Bar,
}

/// One sound moment: its files (played in turn) and how they play.
#[derive(Reflect, Serialize, Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Event {
    pub files: Vec<String>,
    pub gain_db: f32,
    pub pitch: f32,
    /// Random pitch spread per play, as a fraction of `pitch`.
    pub jitter: f32,
    pub priority: i32,
    pub cooldown_ms: u32,
    /// How long a play may wait for a free voice before it is dropped.
    pub queue_ms: u32,
}

impl Default for Event {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            gain_db: 0.0,
            pitch: 1.0,
            jitter: 0.0,
            priority: 0,
            cooldown_ms: 0,
            queue_ms: 100,
        }
    }
}

/// One `[event.<name>]` per [`Sfx`], same snake_case name.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Events {
    pub own_death: Event,
    pub death: Event,
    pub own_rezz: Event,
    pub rezz: Event,
    pub tier: Event,
    pub turn: Event,
    pub alarm: Event,
    pub countdown: Event,
    pub last_seconds: Event,
    pub feed: Event,
    pub refused: Event,
    pub spectate: Event,
    pub ui_move: Event,
    pub ui_confirm: Event,
    pub ui_back: Event,
    pub ui_toggle: Event,
    pub ui_error: Event,
    pub menu_open: Event,
    pub menu_close: Event,
    pub chat: Event,
    pub join: Event,
    pub leave: Event,
    pub connect: Event,
    pub lost: Event,
    pub tutorial_tick: Event,
    pub tutorial_pass: Event,
    pub tutorial_fail: Event,
    pub tutorial_done: Event,
    pub riser: Event,
    pub go: Event,
    pub round_win: Event,
    pub round_lose: Event,
    pub round_draw: Event,
    pub final_round: Event,
    pub duel: Event,
    pub match_win: Event,
    pub match_over: Event,
    pub kill: Event,
    pub engine_preview: Event,
}

impl Events {
    pub fn get(&self, sfx: Sfx) -> &Event {
        match sfx {
            Sfx::OwnDeath => &self.own_death,
            Sfx::Death => &self.death,
            Sfx::OwnRezz => &self.own_rezz,
            Sfx::Rezz => &self.rezz,
            Sfx::Tier => &self.tier,
            Sfx::Turn => &self.turn,
            Sfx::Alarm => &self.alarm,
            Sfx::Countdown => &self.countdown,
            Sfx::LastSeconds => &self.last_seconds,
            Sfx::Feed => &self.feed,
            Sfx::Refused => &self.refused,
            Sfx::Spectate => &self.spectate,
            Sfx::UiMove => &self.ui_move,
            Sfx::UiConfirm => &self.ui_confirm,
            Sfx::UiBack => &self.ui_back,
            Sfx::UiToggle => &self.ui_toggle,
            Sfx::UiError => &self.ui_error,
            Sfx::MenuOpen => &self.menu_open,
            Sfx::MenuClose => &self.menu_close,
            Sfx::Chat => &self.chat,
            Sfx::Join => &self.join,
            Sfx::Leave => &self.leave,
            Sfx::Connect => &self.connect,
            Sfx::Lost => &self.lost,
            Sfx::TutorialTick => &self.tutorial_tick,
            Sfx::TutorialPass => &self.tutorial_pass,
            Sfx::TutorialFail => &self.tutorial_fail,
            Sfx::TutorialDone => &self.tutorial_done,
            Sfx::Riser => &self.riser,
            Sfx::Go => &self.go,
            Sfx::RoundWin => &self.round_win,
            Sfx::RoundLose => &self.round_lose,
            Sfx::RoundDraw => &self.round_draw,
            Sfx::FinalRound => &self.final_round,
            Sfx::Duel => &self.duel,
            Sfx::MatchWin => &self.match_win,
            Sfx::MatchOver => &self.match_over,
            Sfx::Kill => &self.kill,
            Sfx::EnginePreview => &self.engine_preview,
        }
    }
}

impl Bank {
    /// Every sound file the bank loads whole, relative to `assets/audio/`.
    /// The bed is not one: it is streamed (`stream.rs`).
    pub fn files(&self) -> impl Iterator<Item = &str> {
        let stems = &self.music.stems;
        [
            &self.engine.file,
            &self.grind.file,
            &self.squeal.file,
            &stems.pulse,
            &stems.drums,
            &stems.peak,
        ]
        .into_iter()
        .chain(Sfx::ALL.iter().flat_map(|&sfx| &self.event.get(sfx).files))
        .map(String::as_str)
        .filter(|f| !f.is_empty())
    }
}

/// The loaded samples, by the file name the bank uses.
#[derive(Resource, Default)]
pub struct Sounds(pub HashMap<String, Handle<AudioSample>>);

/// Keeps the bank asset loaded (and watched, with the file watcher). Its
/// asset is the last good load of the file.
#[derive(Resource)]
pub struct BankHandle(pub Handle<Bank>);

#[derive(TypePath, Default)]
struct BankLoader;

impl AssetLoader for BankLoader {
    type Asset = Bank;
    type Settings = ();
    type Error = BevyError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<Bank, BevyError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(toml::from_str(std::str::from_utf8(&bytes)?)?)
    }

    fn extensions(&self) -> &[&str] {
        &["toml"]
    }
}

pub(crate) fn add_bank(app: &mut App) {
    app.init_asset::<Bank>()
        .init_asset_loader::<BankLoader>()
        .init_resource::<Bank>()
        .init_resource::<Sounds>()
        .add_systems(Startup, load_bank)
        .add_systems(PreUpdate, take_bank);
}

fn load_bank(mut commands: Commands, server: Res<AssetServer>) {
    commands.insert_resource(BankHandle(server.load(BANK_PATH)));
}

/// A (re)loaded bank becomes the live one and loads the files it names; a
/// broken file keeps the last good bank.
fn take_bank(
    mut events: MessageReader<AssetEvent<Bank>>,
    mut failed: MessageReader<AssetLoadFailedEvent<Bank>>,
    banks: Res<Assets<Bank>>,
    handle: Res<BankHandle>,
    server: Res<AssetServer>,
    mut bank: ResMut<Bank>,
    mut sounds: ResMut<Sounds>,
) {
    for ev in failed.read() {
        warn!(path = %ev.path, "Sound bank not loaded, keeping the last good one: {}", ev.error);
    }
    for ev in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id }) = ev else {
            continue;
        };
        if *id != handle.0.id() {
            continue;
        }
        let Some(loaded) = banks.get(*id) else {
            continue;
        };
        *bank = loaded.clone();
        sounds.0 = bank
            .files()
            .map(|f| (f.to_owned(), server.load(format!("{AUDIO_DIR}/{f}"))))
            .collect();
        info!(files = sounds.0.len(), "Sound bank loaded");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = SHIPPED_BANK_TOML;

    #[test]
    fn shipped_bank_parses_and_its_files_exist() {
        let bank: Bank = toml::from_str(SHIPPED).expect("sounds.toml parses");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../client/assets/audio");
        let missing: Vec<&str> = bank
            .files()
            .chain([bank.music.stems.bed.as_str()])
            .filter(|f| !dir.join(f).is_file())
            .collect();
        assert!(missing.is_empty(), "missing sound files: {missing:?}");
    }

    #[test]
    fn every_sfx_has_its_event_table() {
        let table = toml::Table::try_from(Events::default()).unwrap();
        let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
        let mut names: Vec<&str> = Sfx::ALL.iter().map(|s| s.name()).collect();
        keys.sort_unstable();
        names.sort_unstable();
        assert_eq!(keys, names);
    }

    #[test]
    fn unknown_key_is_an_error_naming_it() {
        let err = toml::from_str::<Bank>("[event.ui_move]\ngain = -3.0\n").unwrap_err();
        assert!(err.to_string().contains("gain"), "{err}");
    }

    #[test]
    fn a_broken_reload_keeps_the_last_good_bank() {
        use bevy::asset::LoadState;
        let dir = std::env::temp_dir().join(format!("citronad-bank-{}", std::process::id()));
        let file = dir.join(BANK_PATH);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[mix]\nmusic_db = -3.0\n").unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: dir.display().to_string(),
                watch_for_changes_override: Some(false),
                ..default()
            },
        ));
        add_bank(&mut app);
        let settle = |app: &mut App, done: &dyn Fn(&World) -> bool| {
            for _ in 0..1000 {
                app.update();
                if done(app.world()) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("the bank never settled");
        };
        settle(&mut app, &|w| w.resource::<Bank>().mix.music_db == -3.0);

        std::fs::write(&file, "[mix]\nmusic_db = \"loud\"\n").unwrap();
        app.world().resource::<AssetServer>().reload(BANK_PATH);
        settle(&mut app, &|w| {
            let handle = &w.resource::<BankHandle>().0;
            matches!(
                w.resource::<AssetServer>().load_state(handle),
                LoadState::Failed(_)
            )
        });
        app.update();
        assert_eq!(app.world().resource::<Bank>().mix.music_db, -3.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_keys_take_the_neutral_defaults() {
        let bank: Bank = toml::from_str("[event.ui_move]\ngain_db = -3.0\n").unwrap();
        assert_eq!(bank.event.ui_move.gain_db, -3.0);
        assert_eq!(bank.event.ui_move.pitch, Event::default().pitch);
        assert!(bank.event.death.files.is_empty());
        assert!(bank.files().next().is_none());
    }
}
