//! Replays on an online client. The client track: what this client believed,
//! recorded from joining a match to its end or to leaving (its own rider
//! predicted, the others where they are drawn), with the netcode entries that
//! tell how that came apart from the server's picture. And the server's truth
//! file, received and saved. Both only with a [`ReplayStore`]. Recording
//! reads the world and never writes what the sim or the network read.

use std::collections::{HashMap, VecDeque};

use bevy::platform::time::Instant;
use bevy::prelude::*;
use citronad_replay::{
    Capture, Correction, Kind, Knowledge, MAX_FILE_BYTES, MatchBounds, MatchSignal, NetEntry,
    Phase, PlayerKey, Spot, Summary, Writer,
};
use client_core::platform::unix_secs;
use client_core::play::{KillNotice, LocalRider, LocalSoldier, PlayMode, ShotSeen};
use client_core::replays::ReplayStore;
use lightyear::prelude::client::{Client, RemoteTimeline};
use lightyear::prelude::input::client::InputSystems;
use lightyear::prelude::*;
use lightyear_sync::timeline::sync::SyncTargetTimeline;
use shared::protocol::{PROTOCOL_ID, REPLAY_PIECE_BYTES, ReplayAck, ReplayChannel, ReplayPiece};
use shared::{
    ActionState, Drive, Life, MatchStatus, PlayerInput, Pose, ReplayMatch, Trail,
    interpolated_points,
};
use tracing::warn;

use crate::connection::{ConnectionPhase, Session};
use crate::input::{TurnAckState, TurnOutbox};

/// A rollback under way: the first tick it simulates again, and the own rider
/// before it.
struct Rolling {
    from: u32,
    own: Option<Spot>,
}

struct Recording {
    writer: Writer,
    capture: Capture,
    started: Instant,
    date: u64,
    hz: f64,
    match_id: Option<u64>,
    mode: String,
    winner: Option<String>,
}

#[derive(Resource, Default)]
struct ClientRecorder {
    bounds: MatchBounds,
    recording: Option<Recording>,
    /// Waiting for the next recorded tick.
    events: Vec<citronad_replay::Event>,
    net: Vec<NetEntry>,
    /// The own rider as predicted, while a rollback runs.
    before: Option<Rolling>,
    /// Newest server tick noted per player.
    received: HashMap<PlayerKey, Tick>,
    /// Turn commands below this seq are noted.
    turns_noted: u64,
    verdict: Option<(u64, shared::protocol::TurnOutcome)>,
}

/// Online recordings shorter than this are dropped. A server decides when
/// matches start and end; this stops it filling the replay list in moments.
const MIN_SAVED_SECS: f32 = 10.0;
/// Matches recorded here whose server file may still come.
const EXPECTED_FILES: usize = 4;

/// The server's file as it arrives.
#[derive(Resource, Default)]
struct ReplayDownload {
    /// The matches this client took part in and has no file of yet, oldest
    /// first: the only ones a file is taken for.
    expected: VecDeque<u64>,
    match_id: u64,
    total: usize,
    bytes: Vec<u8>,
}

impl ReplayDownload {
    /// This client recorded `match_id`.
    fn expect(&mut self, match_id: u64) {
        if !self.expected.contains(&match_id) {
            self.expected.push_back(match_id);
            if self.expected.len() > EXPECTED_FILES {
                self.expected.pop_front();
            }
        }
    }

    fn drop_partial(&mut self) {
        (self.match_id, self.total) = (0, 0);
        self.bytes = Vec::new();
    }

    /// Take one piece. It is untrusted: only an expected match, the size
    /// bounded, the pieces in order. Returns the bytes held, for the ack, and
    /// the whole file once complete.
    fn take(&mut self, piece: ReplayPiece) -> Option<(u32, Option<Vec<u8>>)> {
        let total = piece.total as usize;
        if !self.expected.contains(&piece.match_id) || total > MAX_FILE_BYTES {
            return None;
        }
        if piece.offset == 0 {
            self.drop_partial();
            (self.match_id, self.total) = (piece.match_id, total);
        }
        if self.match_id != piece.match_id
            || self.total != total
            || piece.offset as usize != self.bytes.len()
            || piece.bytes.len() > REPLAY_PIECE_BYTES
            || self.bytes.len() + piece.bytes.len() > total
        {
            warn!("Replay piece out of place; the file is dropped");
            self.drop_partial();
            return None;
        }
        self.bytes.extend_from_slice(&piece.bytes);
        let received = self.bytes.len() as u32;
        if self.bytes.len() < total {
            return Some((received, None));
        }
        // Once per match.
        self.expected.retain(|id| *id != piece.match_id);
        let file = std::mem::take(&mut self.bytes);
        self.drop_partial();
        Some((received, Some(file)))
    }
}

pub(crate) fn add_replay(app: &mut App) {
    app.init_resource::<ClientRecorder>();
    app.init_resource::<ReplayDownload>();
    let store = resource_exists::<ReplayStore>;
    app.add_observer(note_resync);
    // Around the rollback itself: one that simulates no tick again (the
    // server corrects the client's current tick) still counts.
    app.add_systems(
        PreUpdate,
        (
            before_rollback.in_set(RollbackSystems::RemoveDisable),
            after_rollback.in_set(RollbackSystems::EndRollback),
        )
            .run_if(store),
    );
    app.add_systems(
        PreUpdate,
        (receive_pieces, note_received)
            .after(MessageSystems::Receive)
            .before(RollbackSystems::Check)
            .run_if(store),
    );
    // The tick's inputs are still its own (before Lightyear puts the delayed
    // ones back).
    app.add_systems(
        FixedPostUpdate,
        record_tick
            .before(InputSystems::RestoreInputs)
            .run_if(store.and_then(in_state(PlayMode::Online))),
    );
    app.add_systems(
        PostUpdate,
        (note_events, note_turns, close_when_gone)
            .chain()
            .before(MessageSystems::Send)
            .run_if(store),
    );
    app.add_systems(Last, save_at_exit.run_if(store));
}

impl ClientRecorder {
    /// End the open recording and save it, if a round was played.
    fn close(&mut self, store: &ReplayStore) {
        self.bounds.close();
        self.events.clear();
        self.net.clear();
        self.before = None;
        self.received.clear();
        let Some(recording) = self.recording.take() else {
            return;
        };
        if !self.bounds.played()
            || recording.writer.is_empty()
            || recording.started.elapsed().as_secs_f32() < MIN_SAVED_SECS
        {
            return;
        }
        store.save(recording.writer.finish(Summary {
            match_id: recording.match_id.unwrap_or_else(rand::random),
            kind: Kind::Client,
            date: recording.date,
            tick_hz: recording.hz,
            room: recording.mode,
            winner: recording.winner,
            complete: self.bounds.complete(),
            game_version: env!("CARGO_PKG_VERSION").to_owned(),
            build: PROTOCOL_ID,
            ..Summary::default()
        }));
    }
}

/// Whether this client runs or predicts `pawn`.
fn knowledge(world: &World, pawn: Entity) -> Knowledge {
    let pawn = world.entity(pawn);
    if pawn.contains::<LocalRider>() || pawn.contains::<LocalSoldier>() {
        Knowledge::Full
    } else {
        Knowledge::Seen
    }
}

/// The own rider where it stands now.
fn own_spot(world: &mut World) -> Option<Spot> {
    let mut mine = world.query_filtered::<(&Pose, &Life), With<LocalRider>>();
    let (pose, life) = mine.iter(world).next()?;
    Some(Spot {
        x: pose.position.x,
        y: pose.position.y,
        alive: life.alive,
    })
}

/// Before the state is reset to the server's.
fn before_rollback(world: &mut World) {
    if !world.contains_resource::<Rollback>()
        || world.resource::<ClientRecorder>().recording.is_none()
    {
        return;
    }
    let Some(start) = world
        .get_resource::<PredictionManager>()
        .and_then(PredictionManager::get_rollback_start_tick)
    else {
        return;
    };
    let own = own_spot(world);
    world.resource_mut::<ClientRecorder>().before = Some(Rolling {
        from: start.0.wrapping_add(1),
        own,
    });
}

/// The ticks are simulated again: note the correction.
fn after_rollback(world: &mut World) {
    let Some(before) = world.resource_mut::<ClientRecorder>().before.take() else {
        return;
    };
    let to = world.resource::<LocalTimeline>().tick().0;
    let own = before
        .own
        .zip(own_spot(world))
        .map(|(before, after)| Correction { before, after });
    world
        .resource_mut::<ClientRecorder>()
        .net
        .push(NetEntry::Rollback {
            from: before.from,
            to,
            own,
        });
}

/// The own rider as the running tick left it.
fn replayed(world: &mut World, tick: u32) -> Option<NetEntry> {
    let mut mine = world.query_filtered::<(
        &Pose,
        &Life,
        Option<&Drive>,
        &ActionState<PlayerInput>,
    ), With<LocalRider>>();
    let (pose, life, drive, input) = mine.iter(world).next()?;
    Some(citronad_replay::replayed_entry(
        tick, pose, life, drive, &input.0,
    ))
}

fn record_tick(world: &mut World) {
    let phase = world.resource::<Session>().phase();
    let tick = world.resource::<LocalTimeline>().tick().0;
    let rolling = world.contains_resource::<Rollback>();
    world.resource_scope(|world, mut recorder: Mut<ClientRecorder>| {
        let recorder = &mut *recorder;
        if rolling {
            if recorder.recording.is_some() {
                recorder.net.extend(replayed(world, tick));
            }
            return;
        }
        // A session that lost its rider for a moment keeps recording.
        let open = recorder.recording.is_some();
        if !(phase == ConnectionPhase::Playing || open && phase == ConnectionPhase::Synchronizing) {
            return;
        }
        let mut statuses = world.query::<(&MatchStatus, Option<&ReplayMatch>)>();
        let Some((status, id)) = statuses.iter(world).next() else {
            return;
        };
        let (mode, winner) = (status.mode_name.clone(), status.winner.clone());
        let (status, id) = (status.phase, id.map(|id| id.0));
        let phase = citronad_replay::phase(status);
        let hz = world
            .get_resource::<shared::TickRate>()
            .map_or(shared::TICK_HZ, |rate| rate.hz());
        let mut signal = recorder.bounds.tick(phase, hz);
        // Another match under way without this client seeing the last end.
        let other = recorder
            .recording
            .as_ref()
            .is_some_and(|r| r.match_id.is_some() && id.is_some() && r.match_id != id);
        if other && matches!(signal, MatchSignal::Record { .. }) && phase != Phase::MatchOver {
            signal = MatchSignal::End;
        }
        let store = world.resource::<ReplayStore>().clone();
        match signal {
            MatchSignal::Idle => {
                recorder.events.clear();
                recorder.net.clear();
                return;
            }
            MatchSignal::End => {
                recorder.close(&store);
                return;
            }
            MatchSignal::Record { new: true } => {
                recorder.recording = Some(Recording {
                    writer: Writer::new(hz),
                    capture: Capture::default(),
                    started: Instant::now(),
                    date: unix_secs(),
                    hz,
                    match_id: None,
                    mode,
                    winner: None,
                });
            }
            MatchSignal::Record { new: false } => {}
        }
        let Some(recording) = &mut recorder.recording else {
            return;
        };
        recording.match_id = recording.match_id.or(id);
        if recording.started.elapsed().as_secs_f32() >= MIN_SAVED_SECS
            && let Some(id) = recording.match_id
        {
            world.resource_mut::<ReplayDownload>().expect(id);
        }
        if phase == Phase::MatchOver {
            recording.winner = winner;
        }
        let mut frame = recording.capture.frame(world, knowledge);
        recorder.net.extend(clock(world));
        recorder.net.extend(link_quality(world));
        draw_others(world, &recording.capture, &mut frame);
        let at = recording.started.elapsed().as_micros() as u64;
        recording.writer.push(
            tick,
            at,
            frame,
            std::mem::take(&mut recorder.events),
            std::mem::take(&mut recorder.net),
        );
    });
}

/// Both clocks as this client estimates them now.
fn clock(world: &mut World) -> Option<NetEntry> {
    let mut remote = world.query_filtered::<&RemoteTimeline, With<Client>>();
    // Not `tick()`: the estimate is `now` plus an offset.
    let server_tick = remote.iter(world).next()?.current_estimate().tick().0;
    let drawn = world.get_resource::<InterpolationTimeline>()?;
    Some(NetEntry::Clock {
        server_tick,
        interpolation_tick: drawn.tick().0,
        overstep: drawn.overstep().to_f32(),
    })
}

fn link_quality(world: &mut World) -> Option<NetEntry> {
    let mut links = world.query_filtered::<&Link, With<Client>>();
    let stats = &links.iter(world).next()?.stats;
    let millis = |d: std::time::Duration| d.as_millis().min(u128::from(u16::MAX)) as u16;
    Some(NetEntry::Link {
        rtt_ms: millis(stats.rtt),
        jitter_ms: millis(stats.jitter),
    })
}

/// Move the riders this client only watches to where it draws them: between
/// the two server states around the interpolation time.
fn draw_others(world: &mut World, capture: &Capture, frame: &mut citronad_replay::Frame) {
    let Some(timeline) = world.get_resource::<InterpolationTimeline>() else {
        return;
    };
    let (now, overstep) = (timeline.tick(), timeline.overstep().to_f32());
    let mut others = world.query_filtered::<(
        Entity,
        &ConfirmedHistory<Pose>,
        &ConfirmedHistory<Trail>,
    ), Without<LocalRider>>();
    for (entity, heads, trails) in others.iter(world) {
        let Some(rider) = capture
            .key_of(entity)
            .and_then(|key| frame.players.get_mut(&key))
            .and_then(|player| player.rider.as_mut())
        else {
            continue;
        };
        // The renderer's own rule; the trail stays as confirmed.
        if let Some(head) = interpolated_points(heads, trails, now, overstep, f32::MAX)
            .and_then(|points| points.last().copied())
        {
            (rider.x, rider.y) = (f64::from(head.x), f64::from(head.y));
        }
    }
}

/// The server states that arrived since the last frame.
fn note_received(
    recorder: ResMut<ClientRecorder>,
    riders: Query<(
        Entity,
        &ConfirmedHistory<Pose>,
        Option<&ConfirmedHistory<Life>>,
    )>,
) {
    let recorder = recorder.into_inner();
    let Some(recording) = &recorder.recording else {
        return;
    };
    for (entity, poses, lives) in &riders {
        let Some(player) = recording.capture.key_of(entity) else {
            continue;
        };
        let seen = recorder.received.get(&player).copied();
        let from = (0..poses.len())
            .rev()
            .take_while(|&i| {
                poses
                    .get_nth_tick(i)
                    .is_some_and(|tick| seen.is_none_or(|seen| tick > seen))
            })
            .last();
        let Some(from) = from else {
            continue;
        };
        // The first look at a rider takes its newest state only.
        let from = if seen.is_none() {
            poses.len() - 1
        } else {
            from
        };
        for i in from..poses.len() {
            let Some((tick, pose)) = poses.get_nth_present(i) else {
                continue;
            };
            let alive = lives
                .and_then(|lives| lives.get_present(tick))
                .is_none_or(|life| life.alive);
            recorder
                .net
                .push(citronad_replay::received_entry(tick.0, player, pose, alive));
            recorder.received.insert(player, tick);
        }
    }
}

fn note_resync(event: On<LocalTimelineShift>, mut recorder: ResMut<ClientRecorder>) {
    if recorder.recording.is_some() {
        recorder.net.push(NetEntry::Resync { delta: event.delta });
    }
}

/// The kill lines and shots the server announced.
fn note_events(
    mut recorder: ResMut<ClientRecorder>,
    mut kills: MessageReader<KillNotice>,
    mut shots: MessageReader<ShotSeen>,
    players: Query<(&shared::PlayerId, &shared::Profile)>,
) {
    let recorder = &mut *recorder;
    let Some(recording) = &recorder.recording else {
        kills.clear();
        shots.clear();
        return;
    };
    // The feed names players; display names are unique in a room.
    let key = |name: &str| {
        players
            .iter()
            .find(|(_, profile)| profile.name == name)
            .and_then(|(id, _)| recording.capture.key_of_id(&id.0))
    };
    for KillNotice(line) in kills.read() {
        recorder.events.push(citronad_replay::kill_event(
            line,
            key(&line.victim),
            line.cause.killer().and_then(key),
        ));
    }
    for ShotSeen(shot) in shots.read() {
        recorder.events.push(citronad_replay::shot_event(shot));
    }
}

/// The turns sent and the verdicts heard since the last frame.
fn note_turns(
    mut recorder: ResMut<ClientRecorder>,
    outbox: Res<TurnOutbox>,
    acks: Res<TurnAckState>,
) {
    let open = recorder.recording.is_some();
    for command in outbox.since(recorder.turns_noted) {
        recorder.turns_noted = command.seq + 1;
        if open {
            recorder.net.push(NetEntry::TurnSent {
                seq: command.seq,
                tick: command.tick,
                left: command.direction == shared::protocol::TurnDirection::Left,
            });
        }
    }
    let verdict = acks.last_seq.zip(acks.last_outcome);
    if verdict != recorder.verdict {
        recorder.verdict = verdict;
        if open && let Some((seq, outcome)) = verdict {
            recorder.net.push(NetEntry::TurnVerdict {
                seq,
                verdict: citronad_replay::verdict(outcome),
            });
        }
    }
}

/// Leaving, or losing the server, ends the recording where it is.
fn close_when_gone(
    session: Res<Session>,
    store: Res<ReplayStore>,
    mut recorder: ResMut<ClientRecorder>,
    mut download: ResMut<ReplayDownload>,
) {
    if matches!(
        session.phase(),
        ConnectionPhase::Playing | ConnectionPhase::Synchronizing
    ) {
        return;
    }
    recorder.close(&store);
    // The next connection counts its turns from zero.
    recorder.turns_noted = 0;
    recorder.verdict = None;
    // A file cut off here is gone; one of an earlier match is not taken later.
    download.drop_partial();
    download.expected.clear();
}

fn save_at_exit(
    mut exits: MessageReader<AppExit>,
    store: Res<ReplayStore>,
    mut recorder: ResMut<ClientRecorder>,
) {
    if exits.read().count() > 0 {
        recorder.close(&store);
        store.flush();
    }
}

/// Assemble the server's file; [`ReplayStore::save_received`] checks it whole
/// before saving.
fn receive_pieces(
    store: Res<ReplayStore>,
    mut download: ResMut<ReplayDownload>,
    mut links: Query<
        (
            &mut MessageReceiver<ReplayPiece>,
            &mut MessageSender<ReplayAck>,
        ),
        (With<Client>, With<Connected>),
    >,
) {
    for (mut receiver, mut sender) in &mut links {
        let mut ack = None;
        for piece in receiver.receive() {
            let match_id = piece.match_id;
            let Some((received, file)) = download.take(piece) else {
                continue;
            };
            ack = Some(ReplayAck { match_id, received });
            if let Some(file) = file {
                store.save_received(file, match_id);
            }
        }
        if let Some(ack) = ack {
            sender.send::<ReplayChannel>(ack);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citronad_replay::Frame;

    fn file(match_id: u64, kind: Kind, date: u64) -> Vec<u8> {
        let mut writer = Writer::new(60.0);
        writer.push(0, 0, Frame::default(), Vec::new(), Vec::new());
        writer.finish(Summary {
            match_id,
            date,
            kind,
            tick_hz: 60.0,
            ..Summary::default()
        })
    }

    fn pieces(match_id: u64, file: &[u8]) -> impl Iterator<Item = ReplayPiece> {
        file.chunks(REPLAY_PIECE_BYTES)
            .enumerate()
            .map(move |(i, bytes)| ReplayPiece {
                match_id,
                total: file.len() as u32,
                offset: (i * REPLAY_PIECE_BYTES) as u32,
                bytes: bytes.to_vec(),
            })
    }

    fn send(download: &mut ReplayDownload, store: &ReplayStore, id: u64, bytes: &[u8]) {
        for piece in pieces(id, bytes) {
            if let Some((_, Some(done))) = download.take(piece) {
                store.save_received(done, id);
            }
        }
    }

    #[test]
    fn a_server_cannot_crowd_out_the_players_replays() {
        let dir = std::env::temp_dir().join(format!("citronad-flood-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ReplayStore::new(dir.clone());
        for id in 0..20 {
            store.save(file(id, Kind::Client, 1_000 + id));
        }
        store.flush();
        let mut download = ReplayDownload::default();
        download.expect(19);

        // Files of matches never played here, dated far in the future.
        for id in 1_000..1_050 {
            send(&mut download, &store, id, &file(id, Kind::Truth, u64::MAX));
        }
        // The one expected match: taken once.
        for date in [5, 6] {
            send(&mut download, &store, 19, &file(19, Kind::Truth, date));
        }
        store.flush();

        let list = store.list();
        assert_eq!(list.len(), 20);
        assert!(list.iter().all(|entry| entry.client.is_some()));
        assert_eq!(list.iter().filter(|e| e.truth.is_some()).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
