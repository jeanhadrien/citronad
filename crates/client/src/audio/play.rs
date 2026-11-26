//! Cues to seedling one-shots: the bus's pool, priority, queue lifetime,
//! cooldown, variants in turn and pitch jitter.

use std::time::Duration;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy_seedling::prelude::*;
use bevy_seedling::sample::SampleQueueLifetime;

use super::bank::{Bank, Sounds};
use super::cue::{Cue, Sfx};
use super::{AudioSet, Bus, EffectsPool, EnginePool, InterfacePool};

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
    playing: Query<(Entity, &Playing)>,
    mut turns: Local<HashMap<Sfx, (f64, usize)>>,
    mut commands: Commands,
) {
    let now = time.elapsed_secs_f64();
    for cue in cues.read() {
        // shortcut: `at` is ignored, every one-shot plays centered; place it
        // (a `Transform` and the bank's `[spatial]`) with the first positional cue.
        let (sfx, pitch) = match *cue {
            Cue::Play { sfx, pitch, .. } => (sfx, pitch),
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
        match sfx.bus() {
            Bus::Music => one.insert(MusicPool),
            Bus::Effects => one.insert(EffectsPool),
            Bus::Engines => one.insert(EnginePool),
            Bus::Interface => one.insert(InterfacePool),
        };
    }
}
