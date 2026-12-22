//! Cues to seedling one-shots: the bus's pool, priority, queue lifetime,
//! cooldown, variants in turn, pitch jitter, and the next beat for the
//! stingers that wait for it.

use std::time::Duration;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy_seedling::firewheel::dsp::distance_attenuation::{
    DistanceAttenuation, DistanceModel, MUFFLE_CUTOFF_HZ_MAX,
};
use bevy_seedling::prelude::*;
use bevy_seedling::sample::SampleQueueLifetime;
use client_core::play::ReplayView;

use super::bank::{Bank, Change, Sounds, Spatial};
use super::cue::{Cue, Sfx};
use super::music::MusicClock;
use super::{AudioSet, Bus, EffectsPool, EnginePool, InterfacePool, StingerPool};

/// On a one-shot entity: which moment it plays, so `Cue::Stop` can cut it.
#[derive(Component, Debug)]
pub struct Playing(pub Sfx);

pub(super) fn add_play(app: &mut App) {
    app.add_systems(Update, play_cues.in_set(AudioSet::Play));
}

/// `turns`: per event, when it last played and its next variant.
pub(super) fn play_cues(
    mut cues: MessageReader<Cue>,
    bank: Res<Bank>,
    sounds: Res<Sounds>,
    time: Res<Time<Real>>,
    audio: Res<Time<Audio>>,
    clock: Res<MusicClock>,
    playing: Query<(Entity, &Playing)>,
    mut turns: Local<HashMap<Sfx, (f64, usize)>>,
    mut commands: Commands,
    replay: Option<Res<ReplayView>>,
) {
    // A scrubbed or paused replay keeps the menu's own sounds only.
    let hushed = ReplayView::hushed(replay.as_deref());
    let now = time.elapsed_secs_f64();
    for cue in cues.read() {
        let (sfx, at, pitch) = match *cue {
            Cue::Play { sfx, at, pitch } => (sfx, at, pitch),
            Cue::Stop(sfx) => {
                for (entity, p) in &playing {
                    if p.0 == sfx {
                        // seedling's `Sampler` remove hook stops the voice.
                        commands.entity(entity).despawn();
                    }
                }
                continue;
            }
        };
        if hushed && !sfx.is_menu() {
            continue;
        }
        let event = bank.event.get(sfx);
        if event.files.is_empty() {
            continue;
        }
        let (last, next) = turns.entry(sfx).or_insert((f64::NEG_INFINITY, 0));
        if now - *last < f64::from(event.cooldown_ms) / 1000.0 {
            continue;
        }
        let file = &event.files[*next % event.files.len()];
        *last = now;
        *next += 1;
        let Some(handle) = sounds.0.get(file) else {
            continue;
        };
        let speed = f64::from(pitch * event.pitch);
        let jitter = f64::from(event.jitter);
        let mut one = commands.spawn((
            SamplePlayer::new(handle.clone()).with_volume(Volume::Decibels(event.gain_db)),
            RandomPitch(speed * (1.0 - jitter)..speed * (1.0 + jitter)),
            SamplePriority(event.priority),
            SampleQueueLifetime(Duration::from_millis(u64::from(event.queue_ms))),
            Playing(sfx),
        ));
        let beat = clock.next(audio.now().0, Change::Beat);
        if sfx.on_beat() && beat > audio.now().0 {
            let settings = PlaybackSettings::default().with_playback(false);
            let mut events = AudioEvents::new(&audio);
            settings.play_at(None, InstantSeconds(beat), &mut events);
            one.insert((settings, events));
        }
        // Without a transform the pool's spatial node stays centered at full gain.
        if let Some(at) = at {
            one.insert((
                Transform::from_translation(at.extend(0.0)),
                sample_effects![spatial_node(&bank.spatial)],
            ));
        }
        match sfx.bus() {
            Bus::Music => one.insert(StingerPool),
            Bus::Effects => one.insert(EffectsPool),
            Bus::Engines => one.insert(EnginePool),
            Bus::Interface => one.insert(InterfacePool),
        };
    }
}

/// The bank's `[spatial]` as seedling's spatial node: pan from the screen x of
/// the offset to the listener, gain and muffle from the distance.
pub(super) fn spatial_node(spatial: &Spatial) -> SpatialBasicNode {
    SpatialBasicNode {
        panning_threshold: spatial.pan_threshold,
        distance_attenuation: DistanceAttenuation {
            distance_model: DistanceModel::Inverse,
            distance_gain_factor: spatial.rolloff,
            reference_distance: spatial.reference,
            max_distance: spatial.max,
            max_muffle_distance: spatial.max,
            // A bank without the key does not muffle, like its other neutral defaults.
            max_distance_muffle_cutoff_hz: if spatial.far_cutoff_hz > 0.0 {
                spatial.far_cutoff_hz
            } else {
                MUFFLE_CUTOFF_HZ_MAX
            },
            ..default()
        },
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy_seedling::prelude::EffectOf;

    #[test]
    fn a_round_result_waits_for_the_beat_and_go_does_not() {
        let mut world = World::new();
        world.init_resource::<Messages<Cue>>();
        world.init_resource::<Time<Real>>();
        world.init_resource::<Time<Audio>>();
        let music = crate::bank::Music {
            bpm: 120.0,
            beats_per_bar: 4,
            ..default()
        };
        // The audio clock is at 0, between two beats.
        world.insert_resource(MusicClock::new(0.1, &music));
        let mut bank = Bank::default();
        bank.event.go.files = vec!["hit.ogg".into()];
        bank.event.round_win.files = vec!["hit.ogg".into()];
        world.insert_resource(bank);
        let sounds = [("hit.ogg".to_owned(), Handle::<AudioSample>::default())];
        world.insert_resource(Sounds(sounds.into_iter().collect()));
        world.write_message(Cue::play(Sfx::Go));
        world.write_message(Cue::play(Sfx::RoundWin));
        world.run_system_once(play_cues).unwrap();

        let mut played = world.query::<(&Playing, &PlaybackSettings, Has<AudioEvents>)>();
        assert_eq!(played.iter(&world).count(), 2);
        for (playing, settings, scheduled) in played.iter(&world) {
            let held = playing.0 == Sfx::RoundWin;
            assert_eq!(!*settings.play, held, "{:?}", playing.0);
            assert_eq!(scheduled, held, "{:?}", playing.0);
        }
    }

    #[test]
    fn a_positional_cue_is_placed_with_the_banks_distances_and_a_centered_one_is_not() {
        let mut world = World::new();
        world.init_resource::<Messages<Cue>>();
        world.init_resource::<Time<Real>>();
        world.init_resource::<Time<Audio>>();
        world.init_resource::<MusicClock>();
        let mut bank: Bank = toml::from_str(crate::bank::SHIPPED_BANK_TOML).unwrap();
        bank.event.own_death.files = vec!["derez.wav".into()];
        bank.event.death.files = vec!["derez.wav".into()];
        let spatial = bank.spatial.clone();
        world.insert_resource(bank);
        let sounds = [("derez.wav".to_owned(), Handle::<AudioSample>::default())];
        world.insert_resource(Sounds(sounds.into_iter().collect()));
        let at = Vec2::new(300.0, -40.0);
        world.write_message(Cue::Play {
            sfx: Sfx::Death,
            at: Some(at),
            pitch: 1.0,
        });
        world.write_message(Cue::play(Sfx::OwnDeath));
        world.run_system_once(play_cues).unwrap();

        let mut played = world.query::<(&Playing, Option<&Transform>)>();
        for (playing, transform) in played.iter(&world) {
            match playing.0 {
                Sfx::Death => assert_eq!(transform.unwrap().translation, at.extend(0.0)),
                _ => assert!(transform.is_none(), "own sounds are centered"),
            }
        }
        let mut nodes = world.query_filtered::<&SpatialBasicNode, With<EffectOf>>();
        let node = nodes.single(&world).unwrap();
        let d = &node.distance_attenuation;
        assert_eq!(node.panning_threshold, spatial.pan_threshold);
        assert_eq!(d.reference_distance, spatial.reference);
        assert_eq!(d.max_distance, spatial.max);
        assert_eq!(d.distance_gain_factor, spatial.rolloff);
        assert_eq!(d.max_distance_muffle_cutoff_hz, spatial.far_cutoff_hz);
    }
}
