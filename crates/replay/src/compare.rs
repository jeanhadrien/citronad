//! The two tracks of a match side by side, for netcode debugging: what each
//! timeline (predicted, drawn, received, server) held at one real moment or for
//! one tick, and where they came apart. Pure reading: [`Compare::sample`].
//!
//! Ticks are the server's numbering, which the client shares: a tick labelled
//! `N` on either side is the same sim step. The server tick of a client record
//! is the client's own estimate (`NetEntry::Clock`), so "same moment" is as
//! good as that estimate (half the round trip at worst).

use std::collections::{BTreeMap, HashMap};

use glam::Vec2;
use shared::polyline::{arc_to_end, interpolate_trail, truncate_back};

use crate::file::Kind;
use crate::frame::*;
use crate::reader::{Cursor, Replay};

/// How far a head may sit from a trail and still count as on it.
const ON_TRAIL: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// One real instant: what each side showed or knew.
    Moment,
    /// Every timeline at the same tick.
    Tick,
}

/// Where the playhead is: on the truth track, or on the client's when the file
/// shown is the client's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    Server(u32),
    Record(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneKind {
    Drawn,
    Received,
    Server,
    Predicted,
}

impl LaneKind {
    /// Top to bottom.
    pub const ALL: [Self; 4] = [Self::Drawn, Self::Received, Self::Server, Self::Predicted];
}

/// What one timeline held. `None` fields: nothing yet, or no such track.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lane {
    pub tick: Option<u32>,
    /// Ticks to the server's: [`View::Moment`], this lane's tick minus the
    /// server's; [`View::Tick`], how long after the server ran the tick this
    /// side had it (negative: before).
    pub offset: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhostKind {
    Predicted,
    /// A prediction a rollback replaced.
    Replaced,
    Drawn,
    Received,
    /// What a rollback made of the tick whose [`Self::Replaced`] is shown
    /// ([`View::Moment`], where the prediction is of a later tick).
    Corrected,
}

/// A rider as one client timeline had it. Never a game entity.
#[derive(Clone, Debug, PartialEq)]
pub struct Ghost {
    pub kind: GhostKind,
    /// The truth track's key (the client's own without a truth track).
    pub player: PlayerKey,
    pub head: Vec2,
    /// Oldest first, ending at `head`.
    pub trail: Vec<Vec2>,
    pub tick: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    /// In [`LaneKind::ALL`] order.
    pub lanes: [Lane; 4],
    pub ghosts: Vec<Ghost>,
}

impl Sample {
    pub fn lane(&self, kind: LaneKind) -> Lane {
        self.lanes[kind as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProblemKind {
    /// The server corrected the client: ticks `from..=to` were simulated
    /// again (none when `from` is past `to`), and `own` is the own rider at
    /// `to` before and after.
    Rollback {
        from: u32,
        to: u32,
        own: Option<Correction>,
    },
    /// A turn stamped for one tick that the server ran on a later one.
    LateTurn {
        seq: u64,
        stamped: u32,
        applied: u32,
    },
    RejectedTurn {
        seq: u64,
        stamped: u32,
        reason: TurnRefusal,
    },
    /// The client renumbered its ticks.
    Resync { delta: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Problem {
    /// The client record where it is known.
    pub record: u32,
    /// The server tick then: the playhead of [`View::Moment`].
    pub moment: u32,
    /// The tick it is about: the playhead of [`View::Tick`].
    pub tick: u32,
    pub kind: ProblemKind,
}

/// One client record's clocks.
#[derive(Clone, Copy, Debug, Default)]
struct Record {
    tick: u32,
    server: Option<u32>,
    /// `server`, never going back: what a moment is looked up in.
    order: u32,
    /// Latest record whose clock matched `order`.
    clocked: Option<u32>,
    drawn: Option<(u32, f32)>,
    /// `drawn` as one number, never going back.
    drawn_order: f64,
    link: Option<(u16, u16)>,
}

/// The own rider as one simulation of a tick left it.
#[derive(Clone, Copy, Debug)]
struct Belief {
    /// The record from which it is known.
    record: u32,
    head: Vec2,
    alive: bool,
    /// Resyncs before it: two sim steps of one tick number differ in this.
    epoch: u32,
}

#[derive(Clone, Copy, Debug)]
struct Arrival {
    record: u32,
    tick: u32,
    head: Vec2,
    alive: bool,
}

/// The client track's players and turns, gathered on its one pass.
#[derive(Default)]
struct ClientTurns {
    ids: HashMap<String, PlayerKey>,
    /// Seq to the tick it was stamped for, as the outbox holds it now.
    sent: BTreeMap<u64, u32>,
    /// `(record, seq, verdict)`.
    heard: Vec<(u32, u64, Verdict)>,
}

impl ClientTurns {
    /// The outbox renumbers the commands not yet decided with the timeline.
    fn resync(&mut self, delta: i32) {
        for (seq, tick) in &mut self.sent {
            if !self.heard.iter().any(|&(_, heard, _)| heard >= *seq) {
                *tick = tick.wrapping_add_signed(delta);
            }
        }
    }
}

pub struct Compare {
    client: Replay,
    records: Vec<Record>,
    first_clock: Option<u32>,
    /// Truth index of each recorded server tick; empty without a truth track.
    truth: HashMap<u32, u32>,
    /// Client key to truth key.
    keys: BTreeMap<PlayerKey, PlayerKey>,
    own: Option<(PlayerKey, PlayerInfo)>,
    /// Per tick, oldest belief first.
    predicted: HashMap<u32, Vec<Belief>>,
    received: BTreeMap<PlayerKey, Vec<Arrival>>,
    problems: Vec<Problem>,
    at: Cursor,
    source: Cursor,
}

/// The trail through `corners` (without a head) as it is when its head is at
/// `head`: cut back when the head is on it, else extended to it.
fn trail_to(corners: &[[f64; 2]], head: Vec2) -> Vec<Vec2> {
    let mut trail: Vec<Vec2> = corners
        .iter()
        .map(|&[x, y]| Vec2::new(x as f32, y as f32))
        .collect();
    match arc_to_end(&trail, head, ON_TRAIL) {
        Some(ahead) => truncate_back(&mut trail, ahead),
        None => trail.push(head),
    }
    trail
}

fn spot(at: Spot) -> Vec2 {
    Vec2::new(at.x as f32, at.y as f32)
}

fn head_of(rider: &RiderState) -> Vec2 {
    Vec2::new(rider.x as f32, rider.y as f32)
}

/// Signed ticks `a - b` of two near ticks.
fn ticks(a: u32, b: u32) -> f32 {
    a.wrapping_sub(b) as i32 as f32
}

impl Compare {
    /// `truth` is the server's track of the same match, `None` when the file
    /// shown is `client` itself. Both are read through once.
    pub fn new(client: Replay, truth: Option<&Replay>) -> Result<Self, &'static str> {
        if client.summary().kind != Kind::Client {
            return Err("This file is not a client track.");
        }
        if truth.is_some_and(|t| t.summary().match_id != client.summary().match_id) {
            return Err("The client track is of another match.");
        }
        let mut compare = Self {
            records: Vec::with_capacity(client.len() as usize),
            first_clock: None,
            truth: HashMap::new(),
            keys: BTreeMap::new(),
            own: None,
            predicted: HashMap::new(),
            received: BTreeMap::new(),
            problems: Vec::new(),
            at: client.cursor(),
            source: client.cursor(),
            client,
        };
        let turns = compare.read_client();
        compare.read_truth(truth, turns);
        compare.problems.sort_by_key(|p| (p.record, p.tick));
        Ok(compare)
    }

    /// One pass over the client track: its clocks, what it believed and
    /// received, its corrections and its turns.
    fn read_client(&mut self) -> ClientTurns {
        let mut cursor = self.client.cursor();
        let mut last = Record::default();
        let mut turns = ClientTurns::default();
        let mut epoch = 0;
        for index in 0..self.client.len() {
            cursor.seek(&self.client, index);
            for (&key, player) in &cursor.frame().players {
                if !turns.ids.contains_key(&player.info.id) {
                    turns.ids.insert(player.info.id.clone(), key);
                }
                // The only rider whose drive a client knows is its own.
                if self.own.is_none() && player.rider.as_ref().is_some_and(|r| r.drive.is_some()) {
                    self.own = Some((key, player.info.clone()));
                }
            }
            let mut record = Record {
                tick: cursor.tick(),
                server: None,
                drawn: None,
                link: last.link,
                ..last
            };
            // The clocks first: the problems of this record are dated by them.
            for entry in cursor.net() {
                match *entry {
                    NetEntry::Clock {
                        server_tick,
                        interpolation_tick,
                        overstep,
                    } => {
                        record.server = Some(server_tick);
                        record.drawn = Some((interpolation_tick, overstep));
                        record.order = record.order.max(server_tick);
                        let time = f64::from(interpolation_tick) + f64::from(overstep);
                        record.drawn_order = record.drawn_order.max(time);
                    }
                    NetEntry::Link { rtt_ms, jitter_ms } => {
                        record.link = Some((rtt_ms, jitter_ms));
                    }
                    _ => {}
                }
            }
            if record.order != last.order {
                record.clocked = None;
            }
            if let Some(server) = record.server {
                self.first_clock.get_or_insert(record.order);
                if server == record.order {
                    record.clocked = Some(index);
                }
            }
            // In the order it happened: since the last record, before this one.
            for entry in cursor.net() {
                let problem = |tick, kind| Problem {
                    record: index,
                    moment: record.order,
                    tick,
                    kind,
                };
                match *entry {
                    NetEntry::Replayed {
                        tick, x, y, alive, ..
                    } => self.believe(tick, index, Vec2::new(x as f32, y as f32), alive, epoch),
                    NetEntry::Received {
                        tick,
                        player,
                        x,
                        y,
                        alive,
                        ..
                    } => self.received.entry(player).or_default().push(Arrival {
                        record: index,
                        tick,
                        head: Vec2::new(x as f32, y as f32),
                        alive,
                    }),
                    NetEntry::Rollback { from, to, own } => {
                        if let Some(own) = own {
                            self.believe(to, index, spot(own.after), own.after.alive, epoch);
                        }
                        let kind = ProblemKind::Rollback { from, to, own };
                        self.problems.push(problem(to, kind));
                    }
                    NetEntry::Resync { delta } => {
                        epoch += 1;
                        turns.resync(delta);
                        let kind = ProblemKind::Resync { delta };
                        self.problems.push(problem(record.tick, kind));
                    }
                    NetEntry::TurnSent { seq, tick, .. } => {
                        turns.sent.insert(seq, tick);
                    }
                    NetEntry::TurnVerdict { seq, verdict } => {
                        turns.heard.push((index, seq, verdict));
                    }
                    _ => {}
                }
            }
            let own = self
                .client_own()
                .and_then(|(key, _)| cursor.frame().players.get(&key)?.rider.as_ref());
            if let Some(rider) = own {
                self.believe(record.tick, index, head_of(rider), rider.alive, epoch);
            }
            self.records.push(record);
            last = record;
        }
        turns
    }

    fn believe(&mut self, tick: u32, record: u32, head: Vec2, alive: bool, epoch: u32) {
        self.predicted.entry(tick).or_default().push(Belief {
            record,
            head,
            alive,
            epoch,
        });
    }

    /// The first client record at or after server tick `server`.
    fn record_of(&self, server: u32) -> u32 {
        let at = self.records.partition_point(|r| r.order < server);
        at.min(self.records.len().saturating_sub(1)) as u32
    }

    /// The truth track's ticks and players, and the turn problems: from the
    /// server's complete list when it has one, else from the verdicts the
    /// client heard.
    fn read_truth(&mut self, truth: Option<&Replay>, turns: ClientTurns) {
        let mut server: HashMap<String, PlayerKey> = HashMap::new();
        let mut decided = Vec::new();
        if let Some(truth) = truth {
            let mut cursor = truth.cursor();
            for index in 0..truth.len() {
                cursor.seek(truth, index);
                self.truth.insert(cursor.tick(), index);
                for (&key, player) in &cursor.frame().players {
                    if !server.contains_key(&player.info.id) {
                        server.insert(player.info.id.clone(), key);
                    }
                }
                for entry in cursor.net() {
                    if let NetEntry::ServerTurn {
                        player,
                        seq,
                        stamped,
                        verdict,
                    } = *entry
                    {
                        decided.push((player, cursor.tick(), seq, stamped, verdict));
                    }
                }
            }
            self.keys = turns
                .ids
                .iter()
                .filter_map(|(id, &key)| Some((key, *server.get(id)?)))
                .collect();
        } else {
            self.keys = turns.ids.values().map(|&k| (k, k)).collect();
        }
        self.received = std::mem::take(&mut self.received)
            .into_iter()
            .filter_map(|(key, arrivals)| Some((*self.keys.get(&key)?, arrivals)))
            .collect();
        let own = self.own();
        // `(client record, seq, stamp, verdict)` of the own turns.
        let mut own_turns: Vec<_> = decided
            .into_iter()
            .filter(|&(player, ..)| Some(player) == own)
            .map(|(_, tick, seq, stamped, verdict)| (self.record_of(tick), seq, stamped, verdict))
            .collect();
        if own_turns.is_empty() {
            own_turns = turns
                .heard
                .iter()
                .filter_map(|&(record, seq, verdict)| {
                    Some((record, seq, *turns.sent.get(&seq)?, verdict))
                })
                .collect();
        }
        for (record, seq, stamped, verdict) in own_turns {
            let kind = match verdict {
                Verdict::Applied { server_tick } if ticks(server_tick, stamped) > 0.0 => {
                    ProblemKind::LateTurn {
                        seq,
                        stamped,
                        applied: server_tick,
                    }
                }
                Verdict::Applied { .. } => continue,
                Verdict::Rejected(reason) => ProblemKind::RejectedTurn {
                    seq,
                    stamped,
                    reason,
                },
            };
            let moment = self
                .records
                .get(record as usize)
                .map_or(stamped, |r| r.order);
            self.problems.push(Problem {
                record,
                moment,
                tick: stamped,
                kind,
            });
        }
    }

    /// In the order they happened.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// The server's key of the client's own player.
    pub fn own(&self) -> Option<PlayerKey> {
        self.keys.get(&self.client_own()?.0).copied()
    }

    /// The recorder's rider, with its key and identity in the client track.
    pub fn client_own(&self) -> Option<(PlayerKey, &PlayerInfo)> {
        self.own.as_ref().map(|(key, info)| (*key, info))
    }

    pub fn has_truth(&self) -> bool {
        !self.truth.is_empty()
    }

    /// The index to put the playhead on to see `problem`: on the truth
    /// track, or on the client's when that is the file shown. `None` when the
    /// truth track has no such tick.
    pub fn position_of(&self, problem: &Problem, view: View) -> Option<u32> {
        if self.has_truth() {
            let tick = match view {
                View::Moment => problem.moment,
                View::Tick => problem.tick,
            };
            return self.truth.get(&tick).copied();
        }
        match view {
            View::Moment => Some(problem.record),
            // The last record that was at that tick: a correction is noted on
            // the record after the tick it corrects.
            View::Tick => {
                let upto = self.records.len().min(problem.record as usize + 1);
                let at = self.records[..upto]
                    .iter()
                    .rposition(|r| r.tick == problem.tick);
                Some(at.map_or(problem.record, |index| index as u32))
            }
        }
    }

    /// Round trip and jitter the client measured around `at`, in ms.
    pub fn link(&self, at: At) -> Option<(u16, u16)> {
        self.records.get(self.moment(at)? as usize)?.link
    }

    /// The last picture the client had shown by this moment. Its clock can
    /// skip a server tick between consecutive samples even on a healthy link.
    pub fn client_record(&self, tick: u32) -> Option<u32> {
        let index = self.moment(At::Server(tick))?;
        let record = self.records.get(index as usize)?;
        // Don't bridge an interval where the client stopped recording clocks.
        record
            .clocked
            .filter(|&i| record.order == tick || i == index)
    }

    /// The record shown at `at`; `None` before the client track begins or
    /// after it ends.
    fn moment(&self, at: At) -> Option<u32> {
        match at {
            At::Record(index) => Some(index.min(self.records.len().saturating_sub(1) as u32)),
            At::Server(tick) => {
                let first = self.first_clock?;
                let last = self.records.last()?.order;
                if tick < first || tick > last {
                    return None;
                }
                let after = self.records.partition_point(|r| r.order <= tick);
                Some(after.saturating_sub(1) as u32)
            }
        }
    }

    /// What each timeline held at `at`. `hold` is how many records after a
    /// rollback [`View::Moment`] still shows what it replaced. The rollback
    /// that problem `focus` is shows its before and after whatever the
    /// playhead's clocks say.
    pub fn sample(&mut self, at: At, view: View, hold: u32, focus: Option<usize>) -> Sample {
        let focus = focus
            .and_then(|index| self.problems.get(index))
            .copied()
            .filter(|p| matches!(p.kind, ProblemKind::Rollback { .. }));
        match view {
            View::Moment => self.same_moment(at, hold, focus),
            View::Tick => self.same_tick(at, focus),
        }
    }

    /// The own rider before (and after) the rollback `problem`, if it moved
    /// it.
    fn corrected(&mut self, problem: Problem, with_after: bool) -> Vec<Ghost> {
        let ProblemKind::Rollback {
            to, own: Some(own), ..
        } = problem.kind
        else {
            return Vec::new();
        };
        if own.before == own.after {
            return Vec::new();
        }
        // The trail before comes from the last record that predicted `to`.
        let before = self
            .predicted
            .get(&to)
            .and_then(|beliefs| beliefs.iter().rfind(|b| b.record < problem.record))
            .map_or(problem.record.saturating_sub(1), |b| b.record);
        let mut shown = vec![(GhostKind::Replaced, own.before, before)];
        if with_after {
            shown.push((GhostKind::Corrected, own.after, problem.record));
        }
        let Some(player) = self.own() else {
            return Vec::new();
        };
        shown
            .into_iter()
            .filter(|(_, at, _)| at.alive)
            .filter_map(|(kind, at, record)| self.ghost(kind, player, spot(at), to, record))
            .collect()
    }

    /// The ghost of client player `player` at `head`, its trail taken from the
    /// frame of record `record`.
    fn ghost(
        &mut self,
        kind: GhostKind,
        player: PlayerKey,
        head: Vec2,
        tick: u32,
        record: u32,
    ) -> Option<Ghost> {
        self.source.seek(&self.client, record);
        let client_key = self
            .keys
            .iter()
            .find(|&(_, &truth)| truth == player)
            .map(|(&client, _)| client)?;
        let rider = self
            .source
            .frame()
            .players
            .get(&client_key)?
            .rider
            .as_ref()?;
        Some(Ghost {
            kind,
            player,
            head,
            trail: trail_to(&rider.trail, head),
            tick,
        })
    }

    /// The opponents as record `record` drew them.
    fn drawn(&mut self, record: u32, tick: u32) -> Vec<Ghost> {
        self.at.seek(&self.client, record);
        let riders: Vec<(PlayerKey, Vec2)> = self
            .at
            .frame()
            .players
            .iter()
            .filter(|&(&key, _)| Some(key) != self.client_own().map(|(own, _)| own))
            .filter_map(|(key, player)| {
                let rider = player.rider.as_ref().filter(|r| r.alive)?;
                Some((*self.keys.get(key)?, head_of(rider)))
            })
            .collect();
        riders
            .into_iter()
            .filter_map(|(key, head)| self.ghost(GhostKind::Drawn, key, head, tick, record))
            .collect()
    }

    /// The opponents as they were drawn when the client's interpolation time
    /// was `tick`, between the two records around it, and the first record at
    /// or past it. `None` outside what the client drew.
    fn drawn_at(&mut self, tick: u32) -> Option<(u32, Vec<Ghost>)> {
        let time = f64::from(tick);
        let after = self.records.partition_point(|r| r.drawn_order < time);
        let next = *self.records.get(after)?;
        let before = after
            .checked_sub(1)
            .and_then(|i| Some((i, *self.records.get(i)?)))
            .filter(|(_, r)| r.drawn.is_some());
        if before.is_none() && next.drawn_order > time {
            return None;
        }
        let mut ghosts = self.drawn(after as u32, tick);
        if let Some((index, record)) = before {
            let span = next.drawn_order - record.drawn_order;
            let t = ((time - record.drawn_order) / span).clamp(0.0, 1.0) as f32;
            for earlier in self.drawn(index as u32, tick) {
                let Some(ghost) = ghosts.iter_mut().find(|g| g.player == earlier.player) else {
                    continue;
                };
                // Back along the later trail, so corners are kept.
                let mut trail = interpolate_trail(&earlier.trail, &ghost.trail, t);
                if let Some(&head) = trail.last() {
                    ghost.head = head;
                    ghost.trail = std::mem::take(&mut trail);
                }
            }
        }
        Some((after as u32, ghosts))
    }

    /// The record to take the trail of an arrived state from: the confirmed
    /// trail is kept at the drawing time, so it has the corners up to the
    /// state's tick only once the client draws that far.
    fn drawn_record(&self, arrival: Arrival) -> u32 {
        let time = f64::from(arrival.tick);
        let at = self.records.partition_point(|r| r.drawn_order < time);
        if at < self.records.len() {
            (at as u32).max(arrival.record)
        } else {
            arrival.record
        }
    }

    /// Per opponent, the newest arrival `keep` accepts. It must hold for the
    /// oldest ones only: a player's arrivals grow in record and in tick.
    fn arrivals(&self, keep: impl Fn(&Arrival) -> bool) -> Vec<(PlayerKey, Arrival)> {
        let own = self.own();
        self.received
            .iter()
            .filter(|&(&key, _)| Some(key) != own)
            .filter_map(|(&key, arrivals)| {
                let newest = arrivals.partition_point(&keep).checked_sub(1)?;
                Some((key, *arrivals.get(newest)?))
            })
            .collect()
    }

    fn belief(&mut self, kind: GhostKind, belief: Belief, tick: u32) -> Option<Ghost> {
        let own = self.own()?;
        if !belief.alive {
            return None;
        }
        self.ghost(kind, own, belief.head, tick, belief.record)
    }

    fn same_moment(&mut self, at: At, hold: u32, focus: Option<Problem>) -> Sample {
        let mut sample = Sample::default();
        let server = match at {
            At::Server(tick) => Some(tick),
            At::Record(index) => self.records.get(index as usize).and_then(|r| r.server),
        };
        sample.lanes[LaneKind::Server as usize] = Lane {
            tick: server,
            offset: server.map(|_| 0.0),
        };
        let Some(index) = self.moment(at) else {
            if let Some(focus) = focus {
                sample.ghosts = self.corrected(focus, true);
            }
            return sample;
        };
        let record = self.records[index as usize];
        let offset = |tick: u32| server.map(|server| ticks(tick, server));
        sample.lanes[LaneKind::Predicted as usize] = Lane {
            tick: Some(record.tick),
            offset: offset(record.tick),
        };
        if let Some((tick, overstep)) = record.drawn {
            sample.lanes[LaneKind::Drawn as usize] = Lane {
                tick: Some(tick),
                offset: offset(tick).map(|o| o + overstep),
            };
        }
        let arrivals = self.arrivals(|a| a.record <= index);
        if let Some(newest) = arrivals.iter().map(|(_, a)| a.tick).max() {
            sample.lanes[LaneKind::Received as usize] = Lane {
                tick: Some(newest),
                offset: offset(newest),
            };
        }
        let newest_belief =
            |beliefs: &[Belief], limit: u32| beliefs.iter().rfind(|b| b.record <= limit).copied();
        if let Some(belief) = self
            .predicted
            .get(&record.tick)
            .and_then(|b| newest_belief(b, index))
        {
            sample
                .ghosts
                .extend(self.belief(GhostKind::Predicted, belief, record.tick));
        }
        // The rollback jumped to, else the newest one still held.
        let held = focus.or_else(|| {
            self.problems.iter().rev().copied().find(|p| {
                matches!(p.kind, ProblemKind::Rollback { .. })
                    && p.record <= index
                    && index - p.record <= hold
            })
        });
        if let Some(rollback) = held {
            sample.ghosts.extend(self.corrected(rollback, true));
        }
        if let Some((tick, _)) = record.drawn {
            sample.ghosts.extend(self.drawn(index, tick));
        }
        for (key, arrival) in arrivals {
            if arrival.alive {
                let source = self.drawn_record(arrival);
                sample.ghosts.extend(self.ghost(
                    GhostKind::Received,
                    key,
                    arrival.head,
                    arrival.tick,
                    source,
                ));
            }
        }
        sample
    }

    fn same_tick(&mut self, at: At, focus: Option<Problem>) -> Sample {
        let mut sample = Sample::default();
        let tick = match at {
            At::Server(tick) => tick,
            At::Record(index) => match self.records.get(index as usize) {
                Some(record) => record.tick,
                None => return sample,
            },
        };
        sample.lanes[LaneKind::Server as usize] = Lane {
            tick: Some(tick),
            offset: Some(0.0),
        };
        // How long after the server ran `tick` record `index` came.
        let late = |records: &[Record], index: u32| {
            let server = records.get(index as usize)?.server?;
            Some(ticks(server, tick))
        };
        // Only the last sim step numbered `tick`: a resync reuses numbers.
        let mut beliefs = self.predicted.get(&tick).cloned().unwrap_or_default();
        let epoch = beliefs.last().map_or(0, |b| b.epoch);
        beliefs.retain(|b| b.epoch == epoch);
        if let (Some(&first), Some(&last)) = (beliefs.first(), beliefs.last()) {
            sample.lanes[LaneKind::Predicted as usize] = Lane {
                tick: Some(tick),
                offset: late(&self.records, first.record),
            };
            sample
                .ghosts
                .extend(self.belief(GhostKind::Predicted, last, tick));
            // What a rollback replaced: the one jumped to, else the newest
            // that reached this tick, else the tick's first prediction.
            let rollback = focus
                .into_iter()
                .chain(self.problems.iter().rev().copied())
                .find(|p| {
                    p.tick == tick
                        && matches!(p.kind, ProblemKind::Rollback { own: Some(own), .. }
                            if own.before != own.after)
                });
            if let Some(rollback) = rollback {
                sample.ghosts.extend(self.corrected(rollback, false));
            } else if first.head != last.head {
                sample
                    .ghosts
                    .extend(self.belief(GhostKind::Replaced, first, tick));
            }
        }
        if let Some((index, ghosts)) = self.drawn_at(tick) {
            sample.lanes[LaneKind::Drawn as usize] = Lane {
                tick: Some(tick),
                offset: late(&self.records, index),
            };
            sample.ghosts.extend(ghosts);
        }
        // The state of `tick` itself, or the newest before it that arrived
        // (a lost packet).
        let arrivals = self.arrivals(|a| a.tick <= tick);
        let started = arrivals.iter().map(|(_, a)| *a).max_by_key(|a| a.tick);
        if let Some(newest) = started {
            sample.lanes[LaneKind::Received as usize] = Lane {
                tick: Some(newest.tick),
                offset: late(&self.records, newest.record),
            };
        }
        for (key, arrival) in arrivals {
            // A rider the track stopped hearing of is not shown for ever.
            if arrival.alive && ticks(tick, arrival.tick) <= shared::TICK_HZ as f32 {
                let source = self.drawn_record(arrival);
                sample.ghosts.extend(self.ghost(
                    GhostKind::Received,
                    key,
                    arrival.head,
                    arrival.tick,
                    source,
                ));
            }
        }
        sample
    }
}
