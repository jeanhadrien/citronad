//! Replays of this server's matches: the truth recorder around each tick, and
//! a pluggable sink for finished files — either the background HTTP uploader to
//! `server-manager` (standalone servers) or a local callback (embedded host).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::{Duration, SystemTime};

use bevy::prelude::*;
use citronad_replay::{MatchStamp, TruthRecorder};
use game::GameSet;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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
/// Recent match secrets kept for proving ownership of `match_id` to the manager.
const SECRET_RING_CAP: usize = 16;
/// Backoff delays before retrying a failed upload.
const UPLOAD_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];

fn secrets() -> &'static Mutex<VecDeque<(u64, [u8; 32])>> {
    static SECRETS: OnceLock<Mutex<VecDeque<(u64, [u8; 32])>>> = OnceLock::new();
    SECRETS.get_or_init(|| Mutex::new(VecDeque::with_capacity(SECRET_RING_CAP)))
}

/// First 8 bytes of `SHA-256(secret)` as big-endian `u64` (its `{:016x}` hex
/// matches the raw prefix hex checked by `server-manager`).
fn match_id_of(secret: &[u8; 32]) -> u64 {
    let digest = Sha256::digest(secret);
    let mut prefix = [0u8; 8];
    prefix.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(prefix)
}

fn secret_hex(secret: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in secret {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn take_secret(match_id: u64) -> Option<[u8; 32]> {
    let guard = secrets().lock().unwrap_or_else(PoisonError::into_inner);
    guard
        .iter()
        .rev()
        .find(|(id, _)| *id == match_id)
        .map(|(_, secret)| *secret)
}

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
/// `match_id` commits to a random 32-byte secret revealed only when uploading
/// to `server-manager`, preventing clients from squatting on the id.
fn stamp() -> MatchStamp {
    let secret: [u8; 32] = rand::random();
    let match_id = match_id_of(&secret);
    {
        let mut ring = secrets().lock().unwrap_or_else(PoisonError::into_inner);
        if ring.len() >= SECRET_RING_CAP {
            ring.pop_front();
        }
        ring.push_back((match_id, secret));
    }
    MatchStamp {
        match_id,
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
    secret: String,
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
    #[serde(default)]
    upload_headers: BTreeMap<String, String>,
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
                upload_with_retries(&api_agent, &upload_agent, &manager_url, &announce, &file);
            }
        })
        .ok();

    ReplaySink(Arc::new(move |file| {
        if tx.try_send(file).is_err() {
            warn!("Replay: upload queue full; dropping finished match replay");
        }
    }))
}

fn upload_with_retries(
    api: &ureq::Agent,
    uploader: &ureq::Agent,
    manager_url: &str,
    announce: &AnnounceHandle,
    file: &[u8],
) {
    for attempt in 0..=UPLOAD_RETRY_DELAYS.len() {
        match upload_one(api, uploader, manager_url, announce, file) {
            Ok(()) => return,
            Err(err) => {
                if let Some(&delay) = UPLOAD_RETRY_DELAYS.get(attempt) {
                    warn!(
                        error = %err,
                        attempt = attempt + 1,
                        delay_secs = delay.as_secs(),
                        "Replay: upload failed; retrying"
                    );
                    std::thread::sleep(delay);
                } else {
                    warn!(error = %err, bytes = file.len(), "Replay: upload to manager failed");
                }
            }
        }
    }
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
    let Some(secret) = take_secret(summary.match_id) else {
        return Err("missing match upload secret".into());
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
            secret: secret_hex(&secret),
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

    let mut put = uploader.put(&start.upload_url);
    if start.upload_headers.is_empty() {
        put = put.header("Content-Type", "application/octet-stream");
    } else {
        for (name, value) in &start.upload_headers {
            put = put.header(name.as_str(), value.as_str());
        }
    }
    put.send(file)
        .map_err(|e| format!("put replay bytes: {e}"))?;

    let complete_url = format!("{base}/api/rooms/{}/replays/{match_id}/complete", reg.id);
    api.post(&complete_url)
        .header("Authorization", &auth)
        .send_json(serde_json::json!({}))
        .map_err(|e| format!("complete upload: {e}"))?;

    info!(match_id = %match_id, bytes = file.len(), "Replay: uploaded to manager");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_id_commitment_matches_sha256_prefix() {
        let secret = [0u8; 32];
        // SHA-256 of 32 zero bytes starts with 66687aadf862bd77.
        assert_eq!(format!("{:016x}", match_id_of(&secret)), "66687aadf862bd77");
        assert_eq!(secret_hex(&secret), "0".repeat(64));
    }
}
