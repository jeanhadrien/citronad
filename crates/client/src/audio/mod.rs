//! Client audio on `bevy_seedling` (Firewheel), desktop and browser. Spec:
//! `docs/to_handle/audio.md`. Only `main.rs` calls [`add_audio`]: tests, the lab
//! and `nettest` build their apps without it and stay silent.
//!
//! Audio reads the drawn world and messages in `Update`, after the draws,
//! never the sim and never in `FixedUpdate` (rollback re-runs it).

pub mod bank;
pub mod cue;
pub mod music;
pub mod play;
mod stream;
pub mod voice;

use bank::Bank;
use bevy::prelude::*;
use bevy_seedling::firewheel::cpal::cpal::{self, traits::HostTrait};
use bevy_seedling::prelude::*;
use music::Ducks;
use serde::{Deserialize, Serialize};

use crate::chat::ChatState;
use crate::render::RenderSet;
use crate::settings::RebindState;
use crate::tui::TuiSet;

/// Key that mutes and unmutes everything.
pub const MUTE_KEY: KeyCode = KeyCode::F8;
/// Default player volumes, 0 to 1 on the sliders.
const MASTER_VOLUME: f32 = 0.8;
const MUSIC_VOLUME: f32 = 0.6;
const EFFECTS_VOLUME: f32 = 0.8;
const ENGINES_VOLUME: f32 = 0.7;
const INTERFACE_VOLUME: f32 = 0.6;

/// Cues are written from this frame's drawn state, then played.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioSet {
    Cues,
    Play,
}

/// The mixer buses; each is the `VolumeNode` of its sampler pool (music: of
/// the stems' and of the stingers').
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bus {
    Music,
    Effects,
    Engines,
    Interface,
}

// The stems' pool is seedling's own `MusicPool` (unused by the empty template).
/// The stingers' pool: beside the stems, not through the music filter or the
/// stems' ducks, so a stinger stands out of the music it ducks.
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct StingerPool;
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectsPool;
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnginePool;
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct InterfacePool;

/// The low-pass between the music pool and the master (menu, glass, tension).
#[derive(NodeLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MusicFilter;

/// Other riders that can have a voice at once; the bank's `voices` is held to it.
pub(super) const OTHER_VOICES: usize = 6;
/// Voice budget per pool: 3 sampled stems (the bed is streamed, outside the
/// pool); 4 stingers (riser, GO and final round meet at a round start); world
/// one-shots; own engine, grind and squeal + 2 loops per other rider, twice
/// (as many fading out as heard) + the engines slider's preview + the
/// workbench's voice preview; menu and feed.
const MUSIC_VOICES: usize = 3;
const STINGER_VOICES: usize = 4;
const EFFECTS_VOICES: usize = 16;
const ENGINE_VOICES: usize = 3 + 2 * 2 * OTHER_VOICES + 1 + 3;
const INTERFACE_VOICES: usize = 4;
/// A low-pass cutoff that lets everything through.
pub(super) const OPEN_HZ: f32 = 20_000.0;
/// The master limiter.
const LIMITER_ATTACK_SECS: f32 = 0.003;
const LIMITER_RELEASE_SECS: f32 = 0.15;

/// The player's volumes and mute, saved with the preferences.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub master: f32,
    pub music: f32,
    pub effects: f32,
    pub engines: f32,
    pub interface: f32,
    pub muted: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master: MASTER_VOLUME,
            music: MUSIC_VOLUME,
            effects: EFFECTS_VOLUME,
            engines: ENGINES_VOLUME,
            interface: INTERFACE_VOLUME,
            muted: false,
        }
    }
}

/// One volume slider of the Audio screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fader {
    Master,
    Music,
    Effects,
    Engines,
    Interface,
}

impl Fader {
    pub const ALL: [Self; 5] = [
        Self::Master,
        Self::Music,
        Self::Effects,
        Self::Engines,
        Self::Interface,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Master => "Master volume",
            Self::Music => "Music",
            Self::Effects => "Effects",
            Self::Engines => "Engines",
            Self::Interface => "Interface",
        }
    }
}

impl AudioSettings {
    pub fn level(&self, fader: Fader) -> f32 {
        match fader {
            Fader::Master => self.master,
            Fader::Music => self.music,
            Fader::Effects => self.effects,
            Fader::Engines => self.engines,
            Fader::Interface => self.interface,
        }
    }

    pub fn set_level(&mut self, fader: Fader, level: f32) {
        match fader {
            Fader::Master => self.master = level,
            Fader::Music => self.music = level,
            Fader::Effects => self.effects = level,
            Fader::Engines => self.engines = level,
            Fader::Interface => self.interface = level,
        }
    }

    /// Every level in 0..=1; one that is not a number takes its default (the
    /// file is a trust boundary).
    pub fn clamped(mut self) -> Self {
        let default = Self::default();
        for fader in Fader::ALL {
            let level = self.level(fader);
            let level = if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                default.level(fader)
            };
            self.set_level(fader, level);
        }
        self
    }
}

/// The one entry point: the engine, the mixer graph, the bank, cues and player.
pub fn add_audio(app: &mut App) {
    // Before the device probe: the menu, the badge and the saved file work
    // without sound.
    app.init_resource::<AudioSettings>()
        .add_systems(Update, toggle_mute);
    // seedling's stream start fails with no device: leave seedling out rather
    // than run it with no stream. The browser always reports one.
    // shortcut: losing the last device mid-game fails seedling's stream restart
    // and Bevy's default error handler panics; handle seedling's restart error
    // (not a global `warn` handler, which would hide our own bugs) if players hit it.
    if cpal::default_host().default_output_device().is_none() {
        warn!("No audio output device: the game runs silent");
        return;
    }
    app.insert_resource(AudioGraphTemplate::Empty)
        .add_plugins(SeedlingPlugins)
        .configure_sets(
            Update,
            (AudioSet::Cues, AudioSet::Play)
                .chain()
                .after(RenderSet::Draw)
                .after(TuiSet::Draw),
        )
        .add_systems(Startup, spawn_graph)
        .add_systems(Update, bus_volumes.in_set(AudioSet::Play));
    bank::add_bank(app);
    stream::add_stream(app);
    cue::add_cues(app);
    play::add_play(app);
    voice::add_voices(app);
    music::add_music(app);
}

/// F8, except while a key binding is being captured or the chat box is open.
fn toggle_mute(
    keys: Res<ButtonInput<KeyCode>>,
    rebind: Res<RebindState>,
    chat: Res<ChatState>,
    mut audio: ResMut<AudioSettings>,
) {
    if keys.just_pressed(MUTE_KEY) && rebind.capturing.is_none() && !chat.captures_input() {
        audio.muted = !audio.muted;
    }
}

/// The sliders, the bank's trims and the ducks onto the buses; mute silences
/// the master. Compared before writing: a pool's node appears a frame after
/// it is spawned.
fn bus_volumes(
    audio: Res<AudioSettings>,
    bank: Res<Bank>,
    ducks: Res<Ducks>,
    mut buses: Query<(&Bus, &mut VolumeNode)>,
    mut main: Single<&mut VolumeNode, (With<MainBus>, Without<Bus>)>,
) {
    let perceptual = PerceptualVolume::new();
    let master = if audio.muted { 0.0 } else { audio.master };
    set_volume(&mut main, perceptual.perceptual_to_volume(master).linear());
    for (bus, mut node) in &mut buses {
        let (level, trim_db) = match bus {
            Bus::Music => (audio.music, bank.mix.music_db),
            Bus::Effects => (audio.effects, bank.mix.effects_db),
            Bus::Engines => (audio.engines, bank.mix.engines_db),
            Bus::Interface => (audio.interface, bank.mix.interface_db),
        };
        let duck_db = ducks.bus_db(*bus, &bank.mix.duck);
        let gain = perceptual.perceptual_to_volume(level).linear()
            * Volume::Decibels(trim_db + duck_db).linear();
        set_volume(&mut node, gain);
    }
}

pub(super) fn set_volume(node: &mut VolumeNode, linear: f32) {
    let volume = Volume::Linear(linear);
    if node.volume != volume {
        node.volume = volume;
    }
}

/// seedling's `Game` template, with our four pools as the buses.
fn spawn_graph(mut commands: Commands) {
    commands
        .spawn((MainBus, VolumeNode::default()))
        .chain_node(LimiterNode::new(LIMITER_ATTACK_SECS, LIMITER_RELEASE_SECS))
        .connect(AudioGraphOutput);
    // Unrouted nodes go to `MainBus`.
    commands.spawn((
        MusicFilter,
        FastLowpassNode::<2> {
            cutoff_hz: OPEN_HZ,
            ..default()
        },
    ));
    // Full from the start: the sampled stems must all get a voice in the frame
    // they are queued, to start on the same instant.
    commands
        .spawn((
            SamplerPool(MusicPool),
            Bus::Music,
            PoolSize(MUSIC_VOICES..=MUSIC_VOICES),
            sample_effects![VolumeNode::default()],
        ))
        .connect(MusicFilter);
    commands.spawn((
        SamplerPool(StingerPool),
        Bus::Music,
        PoolSize(1..=STINGER_VOICES),
    ));
    commands.spawn((
        SamplerPool(EffectsPool),
        Bus::Effects,
        PoolSize(1..=EFFECTS_VOICES),
        sample_effects![VolumeNode::default(), SpatialBasicNode::default()],
    ));
    commands.spawn((
        SamplerPool(EnginePool),
        Bus::Engines,
        PoolSize(1..=ENGINE_VOICES),
        sample_effects![
            VolumeNode::default(),
            SpatialBasicNode::default(),
            FastLowpassNode::<2>::default()
        ],
    ));
    commands.spawn((
        SamplerPool(InterfacePool),
        Bus::Interface,
        PoolSize(1..=INTERFACE_VOICES),
        sample_effects![VolumeNode::default()],
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::UiSound;
    use bank::{Bank, Sounds};
    use cue::{Cue, Sfx};
    use play::Playing;

    #[test]
    fn mute_silences_the_master_and_the_sliders_set_the_buses() {
        let mut app = App::new();
        app.init_resource::<AudioSettings>()
            .init_resource::<Bank>()
            .init_resource::<Ducks>()
            .add_systems(Update, bus_volumes);
        let main = app.world_mut().spawn((MainBus, VolumeNode::default())).id();
        let music = app
            .world_mut()
            .spawn((Bus::Music, VolumeNode::default()))
            .id();
        let linear = |app: &App, e| app.world().get::<VolumeNode>(e).unwrap().volume.linear();

        app.update();
        assert!(linear(&app, main) > 0.0);
        assert!(linear(&app, music) > 0.0);

        app.world_mut().resource_mut::<AudioSettings>().muted = true;
        app.world_mut().resource_mut::<AudioSettings>().music = 0.0;
        app.update();
        assert_eq!(linear(&app, main), 0.0);
        assert_eq!(linear(&app, music), 0.0);
    }

    #[test]
    fn levels_out_of_range_are_clamped_and_not_a_number_takes_the_default() {
        let wild = AudioSettings {
            master: 3.0,
            music: -1.0,
            effects: f32::NAN,
            ..default()
        };
        let fixed = wild.clamped();
        assert_eq!(fixed.master, 1.0);
        assert_eq!(fixed.music, 0.0);
        assert_eq!(fixed.effects, AudioSettings::default().effects);
    }

    #[test]
    fn menu_move_queues_the_blip_on_the_interface_bus() {
        let mut app = App::new();
        app.add_message::<UiSound>()
            .add_message::<Cue>()
            .init_resource::<Time<Real>>()
            .init_resource::<Time<Audio>>()
            .init_resource::<music::MusicClock>()
            .add_systems(Update, (cue::ui_cues, play::play_cues).chain());
        let mut bank = Bank::default();
        bank.event.ui_move.files = vec!["ui/blip.wav".into()];
        app.insert_resource(bank);
        let blip = Handle::<AudioSample>::default();
        let sounds = [("ui/blip.wav".to_owned(), blip.clone())];
        app.insert_resource(Sounds(sounds.into_iter().collect()));

        app.world_mut().write_message(UiSound::Move);
        app.update();

        let world = app.world_mut();
        let mut played = world.query_filtered::<(&Playing, &SamplePlayer), With<InterfacePool>>();
        let played: Vec<_> = played.iter(world).collect();
        assert_eq!(played.len(), 1);
        assert_eq!(played[0].0.0, Sfx::UiMove);
        assert_eq!(played[0].1.sample, blip);
    }
}
