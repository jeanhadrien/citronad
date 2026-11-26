//! Client audio on `bevy_seedling` (Firewheel), desktop and browser. Spec:
//! `docs/specs/audio.md`. Only `main.rs` calls [`add_audio`]: tests, the lab
//! and `nettest` build their apps without it and stay silent.
//!
//! Audio reads the drawn world and messages in `Update`, after the draws,
//! never the sim and never in `FixedUpdate` (rollback re-runs it).

pub mod bank;
pub mod cue;
pub mod play;

use bevy::prelude::*;
use bevy_seedling::firewheel::cpal::cpal::{self, traits::HostTrait};
use bevy_seedling::prelude::*;

use crate::render::RenderSet;
use crate::tui::TuiSet;

/// Cues are written from this frame's drawn state, then played.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioSet {
    Cues,
    Play,
}

/// The mixer buses; each is the `VolumeNode` of its sampler pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bus {
    Music,
    Effects,
    Engines,
    Interface,
}

// The music pool is seedling's own `MusicPool` (unused by the empty template).
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectsPool;
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnginePool;
#[derive(PoolLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct InterfacePool;

/// The low-pass between the music pool and the master (menu, glass, tension).
#[derive(NodeLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MusicFilter;

/// Voice budget per pool: 4 stems + 2 stingers; world one-shots; own engine,
/// grind and squeal + 2 loops for each of 6 other riders; menu and feed.
const MUSIC_VOICES: usize = 6;
const EFFECTS_VOICES: usize = 16;
const ENGINE_VOICES: usize = 3 + 2 * 6;
const INTERFACE_VOICES: usize = 4;
/// The music filter's resting cutoff: open.
const OPEN_HZ: f32 = 20_000.0;

/// The one entry point: the engine, the mixer graph, the bank, cues and player.
pub fn add_audio(app: &mut App) {
    // seedling's stream start fails with no device, and Bevy's default error
    // handler panics on it. The browser always reports one.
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
        .add_systems(Startup, spawn_graph);
    bank::add_bank(app);
    cue::add_cues(app);
    play::add_play(app);
}

/// seedling's `Game` template, with our four pools as the buses.
fn spawn_graph(mut commands: Commands) {
    commands
        .spawn((MainBus, VolumeNode::default()))
        .chain_node(LimiterNode::new(0.003, 0.15))
        .connect(AudioGraphOutput);
    // Unrouted nodes go to `MainBus`.
    commands.spawn((
        MusicFilter,
        FastLowpassNode::<2> {
            cutoff_hz: OPEN_HZ,
            ..default()
        },
    ));
    commands
        .spawn((
            SamplerPool(MusicPool),
            PoolSize(1..=MUSIC_VOICES),
            sample_effects![VolumeNode::default()],
        ))
        .connect(MusicFilter);
    commands.spawn((
        SamplerPool(EffectsPool),
        PoolSize(1..=EFFECTS_VOICES),
        sample_effects![VolumeNode::default(), SpatialBasicNode::default()],
    ));
    commands.spawn((
        SamplerPool(EnginePool),
        PoolSize(1..=ENGINE_VOICES),
        sample_effects![
            VolumeNode::default(),
            SpatialBasicNode::default(),
            FastLowpassNode::<2>::default()
        ],
    ));
    commands.spawn((
        SamplerPool(InterfacePool),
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
    fn menu_move_queues_the_blip_on_the_interface_bus() {
        let mut app = App::new();
        app.add_message::<UiSound>()
            .add_message::<Cue>()
            .init_resource::<Time<Real>>()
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
