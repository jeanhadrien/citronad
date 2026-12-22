//! A practice match's replay: this client runs the real sim, so it records
//! the truth track, with the server's recorder.

use bevy::prelude::*;
use citronad_replay::{MatchStamp, TruthRecorder};
use client_core::platform::unix_secs;
use client_core::replays::ReplayStore;
use lightyear::prelude::LocalTimeline;

/// With the practice (and only where replays are saved).
pub(super) fn begin(world: &mut World, hz: f64) {
    if world.contains_resource::<ReplayStore>() {
        world.insert_resource(TruthRecorder::new(
            stamp,
            String::new(),
            env!("CARGO_PKG_VERSION").to_owned(),
            hz,
        ));
    }
}

/// End the open match and save what was recorded.
pub(super) fn end(world: &mut World) {
    if let Some(mut recorder) = world.remove_resource::<TruthRecorder>() {
        recorder.finish();
        save_all(&mut recorder, world.get_resource::<ReplayStore>());
    }
}

fn save_all(recorder: &mut TruthRecorder, store: Option<&ReplayStore>) {
    for file in recorder.take_finished() {
        if let Some(store) = store {
            store.save(file);
        }
    }
}

fn stamp() -> MatchStamp {
    MatchStamp {
        match_id: rand::random(),
        date: unix_secs(),
    }
}

pub(super) fn observe(world: &mut World) {
    world.resource_scope(|world, mut recorder: Mut<TruthRecorder>| recorder.observe(world));
}

pub(super) fn record(world: &mut World) {
    let tick = world
        .get_resource::<LocalTimeline>()
        .map_or(0, |timeline| timeline.tick().0);
    world.resource_scope(|world, mut recorder: Mut<TruthRecorder>| recorder.record(world, tick));
}

pub(super) fn save(mut recorder: ResMut<TruthRecorder>, store: Res<ReplayStore>) {
    save_all(&mut recorder, Some(&store));
}
