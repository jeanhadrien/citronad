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
    /// Ticks `from..=to` were simulated again; `correction` is how far the own
    /// rider's position at `to` moved.
    Rollback { from: u32, to: u32, correction: f32 },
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
}

#[derive(Clone, Copy, Debug)]
struct Arrival {
    record: u32,
    tick: u32,
    head: Vec2,
    alive: bool,
}

pub struct Compare {
    client: Replay,
    records: Vec<Record>,
    /// Truth index of each recorded server tick; empty without a truth track.
    truth: HashMap<u32, u32>,
    /// Client key to truth key.
    keys: BTreeMap<PlayerKey, PlayerKey>,
    own: Option<PlayerKey>,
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

fn head_of(rider: &RiderState) -> Vec2 {
    Vec2::new(rider.x as f32, rider.y as f32)
}

/// Signed ticks `a - b` of two near ticks.
fn ticks(a: u32, b: u32) -> f32 {
    a.wrapping_sub(b) as i32 as f32
}

/// The players of `replay` by their `PlayerId` label.
fn players_of(replay: &Replay) -> HashMap<String, PlayerKey> {
    let mut found = HashMap::new();
    let mut cursor = replay.cursor();
    for index in 0..replay.len() {
        cursor.seek(replay, index);
        for (&key, player) in &cursor.frame().players {
            if !found.contains_key(&player.info.id) {
                found.insert(player.info.id.clone(), key);
            }
        }
    }
    found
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
        let client_players = players_of(&compare.client);
        match truth {
            Some(truth) => {
                let server = players_of(truth);
                compare.keys = client_players
                    .iter()
                    .filter_map(|(id, &key)| Some((key, *server.get(id)?)))
                    .collect();
            }
            None => compare.keys = client_players.values().map(|&k| (k, k)).collect(),
        }
        compare.read_client();
        compare.read_truth(truth);
        compare.problems.sort_by_key(|p| (p.record, p.tick));
        Ok(compare)
    }

    fn read_client(&mut self) {
        let mut cursor = self.client.cursor();
        let mut last = Record::default();
        for index in 0..self.client.len() {
            cursor.seek(&self.client, index);
            if self.own.is_none() {
                // The only rider whose drive a client knows is its own.
                self.own = cursor
                    .frame()
                    .players
                    .iter()
                    .find(|(_, p)| p.rider.as_ref().is_some_and(|r| r.drive.is_some()))
                    .map(|(&key, _)| key);
            }
            let mut record = Record {
                tick: cursor.tick(),
                server: None,
                drawn: None,
                link: last.link,
                ..last
            };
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
            // Replayed and received entries came between the last record and
            // this one: they go first.
            let mut rollbacks = Vec::new();
            for entry in cursor.net() {
                match *entry {
                    NetEntry::Replayed {
                        tick, x, y, alive, ..
                    } => self.believe(tick, index, Vec2::new(x as f32, y as f32), alive),
                    NetEntry::Received {
                        tick,
                        player,
                        x,
                        y,
                        alive,
                        ..
                    } => {
                        let Some(&key) = self.keys.get(&player) else {
                            continue;
                        };
                        self.received.entry(key).or_default().push(Arrival {
                            record: index,
                            tick,
                            head: Vec2::new(x as f32, y as f32),
                            alive,
                        });
                    }
                    NetEntry::Rollback { from, to } => rollbacks.push((from, to)),
                    NetEntry::Resync { delta } => self.problems.push(Problem {
                        record: index,
                        moment: record.server.unwrap_or(record.order),
                        tick: record.tick,
                        kind: ProblemKind::Resync { delta },
                    }),
                    _ => {}
                }
            }
            for (from, to) in rollbacks {
                self.problems.push(Problem {
                    record: index,
                    moment: record.server.unwrap_or(record.order),
                    tick: from,
                    kind: ProblemKind::Rollback {
                        from,
                        to,
                        correction: self.correction(to, index),
                    },
                });
            }
            let own = self
                .own
                .and_then(|key| cursor.frame().players.get(&key)?.rider.as_ref());
            if let Some(rider) = own {
                self.believe(record.tick, index, head_of(rider), rider.alive);
            }
            self.records.push(record);
            last = record;
        }
    }

    fn believe(&mut self, tick: u32, record: u32, head: Vec2, alive: bool) {
        self.predicted.entry(tick).or_default().push(Belief {
            record,
            head,
            alive,
        });
    }

    /// How far record `record` moved what was believed of `tick` before it.
    fn correction(&self, tick: u32, record: u32) -> f32 {
        let beliefs = self.predicted.get(&tick).map_or(&[][..], |b| b);
        let before = beliefs.iter().rfind(|b| b.record < record);
        let after = beliefs.iter().rfind(|b| b.record == record);
        before
            .zip(after)
            .map_or(0.0, |(a, b)| a.head.distance(b.head))
    }

    /// The first client record at or after server tick `server`.
    fn record_of(&self, server: u32) -> u32 {
        let at = self.records.partition_point(|r| r.order < server);
        at.min(self.records.len().saturating_sub(1)) as u32
    }

    /// The turn problems: from the server's complete list when the truth file
    /// has one, else from the verdicts the client heard.
    fn read_truth(&mut self, truth: Option<&Replay>) {
        // Own turns: seq to the tick they were stamped for.
        let mut sent = BTreeMap::new();
        let mut heard = Vec::new();
        let mut cursor = self.client.cursor();
        for index in 0..self.client.len() {
            cursor.seek(&self.client, index);
            for entry in cursor.net() {
                match *entry {
                    NetEntry::TurnSent { seq, tick, .. } => {
                        sent.insert(seq, tick);
                    }
                    NetEntry::TurnVerdict { seq, verdict } => heard.push((index, seq, verdict)),
                    _ => {}
                }
            }
        }
        let own = self.own.and_then(|own| self.keys.get(&own).copied());
        let mut decided = Vec::new();
        if let Some(truth) = truth {
            let mut cursor = truth.cursor();
            for index in 0..truth.len() {
                cursor.seek(truth, index);
                self.truth.insert(cursor.tick(), index);
                for entry in cursor.net() {
                    if let NetEntry::ServerTurn {
                        player,
                        seq,
                        verdict,
                    } = *entry
                        && Some(player) == own
                    {
                        decided.push((self.record_of(cursor.tick()), seq, verdict));
                    }
                }
            }
        }
        if decided.is_empty() {
            decided = heard;
        }
        for (record, seq, verdict) in decided {
            let Some(&stamped) = sent.get(&seq) else {
                continue;
            };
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
            let at = self.records.get(record as usize);
            self.problems.push(Problem {
                record,
                moment: at.map_or(stamped, |r| r.server.unwrap_or(r.order)),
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
        self.keys.get(&self.own?).copied()
    }

    pub fn has_truth(&self) -> bool {
        !self.truth.is_empty()
    }

    /// The index to put the playhead on to see server tick `tick`: on the
    /// truth track, or on the client's when that is the file shown.
    pub fn index_of(&self, tick: u32, view: View) -> Option<u32> {
        if self.has_truth() {
            return self.truth.get(&tick).copied();
        }
        match view {
            View::Moment => Some(self.record_of(tick)),
            View::Tick => self
                .predicted
                .get(&tick)
                .and_then(|beliefs| beliefs.first())
                .map(|belief| belief.record),
        }
    }

    /// Round trip and jitter the client measured around `at`, in ms.
    pub fn link(&self, at: At) -> Option<(u16, u16)> {
        self.records.get(self.moment(at)? as usize)?.link
    }

    /// The record shown at `at`; `None` before the client track begins or
    /// after it ends.
    fn moment(&self, at: At) -> Option<u32> {
        match at {
            At::Record(index) => Some(index.min(self.records.len().saturating_sub(1) as u32)),
            At::Server(tick) => {
                let known = |r: &&Record| r.server.is_some();
                let first = self.records.iter().find(known)?.order;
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
    /// rollback [`View::Moment`] still shows what it replaced.
    pub fn sample(&mut self, at: At, view: View, hold: u32) -> Sample {
        match view {
            View::Moment => self.same_moment(at, hold),
            View::Tick => self.same_tick(at),
        }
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
            .filter(|&(&key, _)| Some(key) != self.own)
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

    fn same_moment(&mut self, at: At, hold: u32) -> Sample {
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
        // The newest rollback still held: what it replaced, at its last tick.
        let held = self.problems.iter().rev().find_map(|p| match p.kind {
            ProblemKind::Rollback { to, .. } if p.record <= index && index - p.record <= hold => {
                Some((p.record, to))
            }
            _ => None,
        });
        if let Some((landed, to)) = held
            && let Some(beliefs) = self.predicted.get(&to)
        {
            let before = beliefs.iter().rfind(|b| b.record < landed).copied();
            let after = newest_belief(beliefs, index);
            if let (Some(before), Some(after)) = (before, after)
                && before.head != after.head
            {
                sample
                    .ghosts
                    .extend(self.belief(GhostKind::Replaced, before, to));
                sample
                    .ghosts
                    .extend(self.belief(GhostKind::Corrected, after, to));
            }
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

    fn same_tick(&mut self, at: At) -> Sample {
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
        let beliefs = self.predicted.get(&tick).cloned().unwrap_or_default();
        if let (Some(&first), Some(&last)) = (beliefs.first(), beliefs.last()) {
            sample.lanes[LaneKind::Predicted as usize] = Lane {
                tick: Some(tick),
                offset: late(&self.records, first.record),
            };
            sample
                .ghosts
                .extend(self.belief(GhostKind::Predicted, last, tick));
            if first.head != last.head {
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
