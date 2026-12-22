//! Replays of this server's matches: the truth recorder around each tick, and
//! the finished file sent to every admitted client, in small pieces at a rate
//! all links share, so turns and state updates keep their place.

use std::sync::Arc;
use std::time::SystemTime;

use bevy::prelude::*;
use citronad_replay::{MatchStamp, TruthRecorder};
use game::GameSet;
use lightyear::prelude::*;
use shared::Rider;
use shared::protocol::{
    REPLAY_PIECE_BYTES, REPLAY_WINDOW_BYTES, ReplayAck, ReplayChannel, ReplayPiece,
};

use crate::admission::AwaitingHello;
use crate::budget::{LinkBudget, Meter};
use crate::session::SessionLease;
use crate::turns::TurnQueue;

/// How fast files leave, for all clients together.
#[derive(Resource, Clone, Copy, Debug)]
pub struct ReplayParams {
    pub bytes_per_sec: f64,
}

/// A link that acknowledges nothing for this long loses its file: a client
/// that records nothing must not keep it in memory.
const ACK_TIMEOUT_SECS: f64 = 30.0;

/// One file on its way to one link.
struct Outgoing {
    match_id: u64,
    file: Arc<[u8]>,
    sent: usize,
    acked: usize,
    /// Seconds spent with bytes in flight and no new ack.
    silent_secs: f64,
}

impl Outgoing {
    fn new(match_id: u64, file: Arc<[u8]>) -> Self {
        Self {
            match_id,
            file,
            sent: 0,
            acked: 0,
            silent_secs: 0.0,
        }
    }

    fn done(&self) -> bool {
        self.acked >= self.file.len()
    }
}

/// On a link: the file being sent and the one after it. A link that cannot
/// keep up keeps only the newest match waiting, so its memory is bounded.
#[derive(Component, Default)]
pub struct ReplaySend {
    current: Option<Outgoing>,
    next: Option<Outgoing>,
}

/// The transfer and the recording systems; they idle until [`enable`].
pub(crate) fn add(app: &mut App) {
    app.add_systems(PreUpdate, collect_acks.after(MessageSystems::Receive));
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
        (queue_finished, send_pieces)
            .chain()
            .before(MessageSystems::Send)
            .run_if(resource_exists::<TruthRecorder>),
    );
}

/// Record this server's matches (`[replay]` of the config) as `room`.
pub(crate) fn enable(app: &mut App, room: &str, hz: f64, params: ReplayParams) {
    app.insert_resource(params);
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

fn queue_finished(
    mut recorder: ResMut<TruthRecorder>,
    mut links: Query<(Entity, Option<&mut ReplaySend>), (With<Connected>, Without<AwaitingHello>)>,
    mut commands: Commands,
) {
    for file in recorder.take_finished() {
        let Ok(summary) = citronad_replay::read_summary(file.as_slice()) else {
            warn!("Replay: the recorder made a file it cannot read");
            continue;
        };
        info!(
            bytes = file.len(),
            ticks = summary.ticks,
            "Replay: match recorded"
        );
        let file: Arc<[u8]> = file.into();
        for (link, send) in &mut links {
            let outgoing = Outgoing::new(summary.match_id, file.clone());
            match send {
                Some(mut send) if send.current.is_some() => send.next = Some(outgoing),
                _ => {
                    commands.entity(link).insert(ReplaySend {
                        current: Some(outgoing),
                        ..default()
                    });
                }
            }
        }
    }
}

fn collect_acks(
    time: Res<Time<Real>>,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<ReplayAck>,
            &mut LinkBudget,
            &mut SessionLease,
            Option<&mut ReplaySend>,
        ),
        (With<Connected>, Without<AwaitingHello>),
    >,
) {
    let now = time.elapsed_secs_f64();
    for (link, mut receiver, mut budget, mut lease, mut send) in &mut links {
        for ack in receiver.receive() {
            if lease.is_closing() {
                break;
            }
            if !budget.spend(Meter::ReplayAcks, 1, now) {
                warn!(?link, "Replay ack flood; closing the link");
                lease.close();
                break;
            }
            let Some(current) = send.as_mut().and_then(|send| send.current.as_mut()) else {
                continue;
            };
            if current.match_id == ack.match_id {
                let acked = current.acked;
                // Never past what was sent.
                current.acked = current.acked.max((ack.received as usize).min(current.sent));
                if current.acked > acked {
                    current.silent_secs = 0.0;
                }
            }
        }
    }
}

fn send_pieces(
    time: Res<Time<Real>>,
    params: Res<ReplayParams>,
    mut links: Query<
        (
            Entity,
            &mut ReplaySend,
            &mut MessageSender<ReplayPiece>,
            &SessionLease,
        ),
        With<Connected>,
    >,
    // Bytes the rate still allows, and whose turn it is.
    mut allowance: Local<f64>,
    mut turn: Local<usize>,
    mut commands: Commands,
) {
    let delta = time.delta_secs_f64();
    let mut sending = Vec::new();
    for (link, mut send, _, lease) in &mut links {
        if lease.is_closing() {
            continue;
        }
        if let Some(current) = &mut send.current
            && current.sent > current.acked
        {
            current.silent_secs += delta;
            if current.silent_secs > ACK_TIMEOUT_SECS {
                warn!(?link, "Replay: file not acknowledged; dropped");
                send.current = None;
            }
        }
        if send.current.as_ref().is_none_or(Outgoing::done) {
            send.current = send.next.take();
        }
        if send.current.is_some() {
            sending.push(link);
        } else {
            commands.entity(link).remove::<ReplaySend>();
        }
    }
    if sending.is_empty() {
        *allowance = 0.0;
        return;
    }
    // A stalled frame does not turn into a burst.
    *allowance = (*allowance + params.bytes_per_sec * delta).min(REPLAY_WINDOW_BYTES as f64);
    // One piece per link in turn, until the rate or every window is used up.
    let mut idle = 0;
    while idle < sending.len() {
        let link = sending[*turn % sending.len()];
        let Ok((_, mut send, mut sender, _)) = links.get_mut(link) else {
            break;
        };
        let Some(current) = &mut send.current else {
            break;
        };
        let end = (current.sent + REPLAY_PIECE_BYTES).min(current.file.len());
        let length = end - current.sent;
        if length == 0 || current.sent - current.acked >= REPLAY_WINDOW_BYTES {
            idle += 1;
        } else if *allowance < length as f64 {
            // This link goes first when the rate allows again.
            break;
        } else {
            sender.send::<ReplayChannel>(ReplayPiece {
                match_id: current.match_id,
                total: current.file.len() as u32,
                offset: current.sent as u32,
                bytes: current.file[current.sent..end].to_vec(),
            });
            *allowance -= length as f64;
            current.sent = end;
            idle = 0;
        }
        *turn = turn.wrapping_add(1);
    }
}
