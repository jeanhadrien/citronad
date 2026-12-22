//! Replays on an online client. The client track: what this client believed,
//! recorded from joining a match to its end or to leaving (its own rider
//! predicted, the others where they are drawn), with the netcode entries that
//! tell how that came apart from the server's picture. And the server's truth
//! file, received and saved. Both only with a [`ReplayStore`]. Recording
//! reads the world and never writes what the sim or the network read.

use std::collections::HashMap;

use bevy::platform::time::Instant;
use bevy::prelude::*;
use citronad_replay::{
    Capture, Kind, Knowledge, MAX_FILE_BYTES, MatchBounds, MatchSignal, NetEntry, Phase, PlayerKey,
    Summary, Writer,
};
use client_core::platform::unix_secs;
use client_core::play::{KillNotice, LocalRider, LocalSoldier, PlayMode, ShotSeen};
use client_core::replays::ReplayStore;
use lightyear::prelude::client::{Client, RemoteTimeline};
use lightyear::prelude::input::client::InputSystems;
use lightyear::prelude::*;
use lightyear_sync::timeline::sync::SyncTargetTimeline;
use shared::polyline::interpolate_trail;
use shared::protocol::{PROTOCOL_ID, REPLAY_PIECE_BYTES, ReplayAck, ReplayChannel, ReplayPiece};
use shared::{ActionState, Drive, Life, MatchStatus, PlayerInput, Pose, ReplayMatch, Trail};
use tracing::warn;

use crate::connection::{ConnectionPhase, Session};
use crate::input::{TurnAckState, TurnOutbox};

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
    /// First and last tick of the rollback being run.
    rollback: Option<(u32, u32)>,
    /// Newest server tick noted per player.
    received: HashMap<PlayerKey, Tick>,
    /// Turn commands below this seq are noted.
    turns_noted: u64,
    verdict: Option<(u64, shared::protocol::TurnOutcome)>,
}

/// The server's file as it arrives.
#[derive(Resource, Default)]
struct ReplayDownload {
    match_id: u64,
    total: usize,
    bytes: Vec<u8>,
}

pub(crate) fn add_replay(app: &mut App) {
    app.init_resource::<ClientRecorder>();
    app.init_resource::<ReplayDownload>();
    let store = resource_exists::<ReplayStore>;
    app.add_observer(note_resync);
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
        self.rollback = None;
        self.received.clear();
        let Some(recording) = self.recording.take() else {
            return;
        };
        if !self.bounds.played() || recording.writer.is_empty() {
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
                // Several rollbacks can run between two recorded ticks: a
                // tick that does not follow the last one starts another.
                if let Some((from, to)) = recorder.rollback
                    && tick != to.wrapping_add(1)
                {
                    recorder.net.push(NetEntry::Rollback { from, to });
                    recorder.rollback = None;
                }
                let from = recorder.rollback.map_or(tick, |(from, _)| from);
                recorder.rollback = Some((from, tick));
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
        if let Some((from, to)) = recorder.rollback.take() {
            recorder.net.push(NetEntry::Rollback { from, to });
        }
        let Some(recording) = &mut recorder.recording else {
            return;
        };
        recording.match_id = recording.match_id.or(id);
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
        let Some(before) = (0..heads.len())
            .take_while(|&i| heads.get_nth_tick(i).is_some_and(|t| t <= now))
            .last()
        else {
            continue;
        };
        let Some((from_tick, from)) = heads.get_nth_present(before) else {
            continue;
        };
        let mut at = from.position.as_vec2();
        if let Some((to_tick, to)) = heads.get_nth_present(before + 1)
            && to_tick - from_tick > 0
        {
            let t = ((now - from_tick) as f32 + overstep) / (to_tick - from_tick) as f32;
            let points = |tick, head| Some(trails.get_present(tick)?.points_f32(head, f32::MAX));
            // Around the corners, as `client-render`'s `smooth` draws it.
            let path = points(from_tick, from.position)
                .zip(points(to_tick, to.position))
                .map(|(start, end)| interpolate_trail(&start, &end, t.clamp(0.0, 1.0)));
            if let Some(&head) = path.as_ref().and_then(|path| path.last()) {
                at = head;
            }
        }
        (rider.x, rider.y) = (f64::from(at.x), f64::from(at.y));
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
    *download = ReplayDownload::default();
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

/// Assemble the server's file. It is untrusted: the size is bounded, the
/// pieces must come in order, and the whole file is checked before saving.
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
            let total = piece.total as usize;
            if piece.offset == 0 {
                *download = ReplayDownload {
                    match_id: piece.match_id,
                    total,
                    bytes: Vec::new(),
                };
            }
            if download.match_id != piece.match_id
                || download.total != total
                || piece.offset as usize != download.bytes.len()
                || piece.bytes.len() > REPLAY_PIECE_BYTES
                || download.bytes.len() + piece.bytes.len() > total
                || total > MAX_FILE_BYTES
            {
                warn!("Replay piece out of place; the file is dropped");
                *download = ReplayDownload::default();
                continue;
            }
            download.bytes.extend_from_slice(&piece.bytes);
            ack = Some(ReplayAck {
                match_id: piece.match_id,
                received: download.bytes.len() as u32,
            });
            if download.bytes.len() == total {
                let done = std::mem::take(&mut *download);
                store.save_received(done.bytes, done.match_id);
            }
        }
        if let Some(ack) = ack {
            sender.send::<ReplayChannel>(ack);
        }
    }
}
