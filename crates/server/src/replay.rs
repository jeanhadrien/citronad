//! Replays of this server's matches: the truth recorder around each tick, and
//! a pluggable sink for finished files — either the background HTTP uploader to
//! `server-manager` (standalone servers) or a local callback (embedded host).

use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use bevy::prelude::*;
use citronad_replay::{MatchStamp, TruthRecorder};
use game::GameSet;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};
use shared::Rider;

use crate::announce::AnnounceHandle;
use crate::turns::TurnQueue;

/// Timeout for the control-plane JSON calls (`POST /replays`, `POST /complete`).
const API_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout for uploading the replay bytes to object storage: as long as the
/// manager's signed URL lasts, for slow uplinks.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// Bounded backlog of finished replays waiting to upload so memory stays capped.
const UPLOAD_QUEUE_CAP: usize = 4;

/// Destination for finished truth replay files.
#[derive(Resource, Clone)]
pub struct ReplaySink(pub Arc<dyn Fn(Vec<u8>) + Send + Sync>);

impl std::fmt::Debug for ReplaySink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReplaySink(..)")
    }
}

/// The recording and sink-drain systems; they idle until [`enable`].
pub(crate) fn add(app: &mut App) {
    app.add_systems(
        FixedUpdate,
        (
            // Before the tick's death and shot logs are drained.
            observe
                .in_set(GameSet::Observe)
                .run_if(resource_exists::<TruthRecorder>),
            // The whole tick is what gets recorded.
            record
                .after(GameSet::Publish)
                .run_if(resource_exists::<TruthRecorder>),
        ),
    );
    app.add_systems(
        PostUpdate,
        drain_finished.run_if(resource_exists::<TruthRecorder>),
    );
}

/// Record this server's matches (`[replay]` of the config) as `room`.
pub(crate) fn enable(app: &mut App, room: &str, hz: f64) {
    app.insert_resource(TruthRecorder::new(
        stamp,
        room.to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
        hz,
    ));
}

/// A new match's id and date: neither touches the sim.
fn stamp() -> MatchStamp {
    MatchStamp {
        match_id: rand::random(),
        date: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs()),
    }
}

fn observe(world: &mut World) {
    world.resource_scope(|world, mut recorder: Mut<TruthRecorder>| recorder.observe(world));
}

fn record(world: &mut World) {
    let tick = world.resource::<LocalTimeline>().tick().0;
    note_turns(world);
    world.resource_scope(|world, mut recorder: Mut<TruthRecorder>| recorder.record(world, tick));
}

/// Hand the recorder every turn verdict since the last tick.
fn note_turns(world: &mut World) {
    let mut riders = world.query_filtered::<(Entity, &ControlledBy), With<Rider>>();
    let riders: Vec<(Entity, Entity)> = riders
        .iter(world)
        .map(|(rider, controlled)| (rider, controlled.owner))
        .collect();
    for (rider, link) in riders {
        let Some(mut queue) = world.get_mut::<TurnQueue>(link) else {
            continue;
        };
        let decided = queue.take_decided();
        let mut recorder = world.resource_mut::<TruthRecorder>();
        for (turn, stamped) in decided {
            recorder.note_turn(rider, turn.seq, stamped, turn.outcome);
        }
    }
}

fn drain_finished(mut recorder: ResMut<TruthRecorder>, sink: Option<Res<ReplaySink>>) {
    for file in recorder.take_finished() {
        let Ok(summary) = citronad_replay::read_summary(file.as_slice()) else {
            warn!("Replay: the recorder made a file it cannot read");
            continue;
        };
        info!(
            match_id = format!("{:016x}", summary.match_id),
            bytes = file.len(),
            ticks = summary.ticks,
            "Replay: match recorded"
        );
        if let Some(sink) = &sink {
            (sink.0)(file);
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadRequest<'a> {
    match_id: String,
    bytes: usize,
    ticks: u32,
    date: u64,
    room: &'a str,
    complete: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadResponse {
    upload_url: String,
}

/// Background HTTP uploader: posts finished truth replays to `server-manager`
/// using the announcer's live room bearer token, then PUTs the bytes to the
/// signed upload URL and marks the upload complete.
pub fn manager_uploader(manager_url: String, announce: Arc<AnnounceHandle>) -> ReplaySink {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(UPLOAD_QUEUE_CAP);
    std::thread::Builder::new()
        .name("replay-uploader".into())
        .spawn(move || {
            let api_agent = ureq::Agent::new_with_config(
                ureq::config::Config::builder()
                    .timeout_global(Some(API_TIMEOUT))
                    .build(),
            );
            let upload_agent = ureq::Agent::new_with_config(
                ureq::config::Config::builder()
                    .timeout_global(Some(UPLOAD_TIMEOUT))
                    .build(),
            );
            while let Ok(file) = rx.recv() {
                if let Err(err) =
                    upload_one(&api_agent, &upload_agent, &manager_url, &announce, &file)
                {
                    warn!(error = %err, bytes = file.len(), "Replay: upload to manager failed");
                }
            }
        })
        .ok();

    ReplaySink(Arc::new(move |file| {
        if tx.try_send(file).is_err() {
            warn!("Replay: upload queue full; dropping finished match replay");
        }
    }))
}

fn upload_one(
    api: &ureq::Agent,
    uploader: &ureq::Agent,
    manager_url: &str,
    announce: &AnnounceHandle,
    file: &[u8],
) -> Result<(), String> {
    let summary = citronad_replay::read_summary(file).map_err(|e| format!("bad replay: {e}"))?;
    let Some(reg) = announce.registration() else {
        debug!("Replay: room not registered with manager; skipping upload");
        return Ok(());
    };
    let match_id = format!("{:016x}", summary.match_id);
    let auth = format!("Bearer {}", reg.token);
    let base = manager_url.trim_end_matches('/');

    let start_url = format!("{base}/api/rooms/{}/replays", reg.id);
    let mut start_res = api
        .post(&start_url)
        .header("Authorization", &auth)
        .send_json(UploadRequest {
            match_id: match_id.clone(),
            bytes: file.len(),
            ticks: summary.ticks,
            date: summary.date,
            room: &summary.room,
            complete: summary.complete,
        })
        .map_err(|e| format!("start upload: {e}"))?;
    let start: UploadResponse = start_res
        .body_mut()
        .read_json()
        .map_err(|e| format!("decode upload url: {e}"))?;

    uploader
        .put(&start.upload_url)
        .header("Content-Type", "application/octet-stream")
        .send(file)
        .map_err(|e| format!("put replay bytes: {e}"))?;

    let complete_url = format!("{base}/api/rooms/{}/replays/{match_id}/complete", reg.id);
    api.post(&complete_url)
        .header("Authorization", &auth)
        .send_json(serde_json::json!({}))
        .map_err(|e| format!("complete upload: {e}"))?;

    info!(match_id = %match_id, bytes = file.len(), "Replay: uploaded to manager");
    Ok(())
}
