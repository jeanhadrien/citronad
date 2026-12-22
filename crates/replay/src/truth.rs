//! The truth track: whoever runs the real sim records each match of its
//! world. The server online, the client for a local practice.

use bevy_ecs::prelude::*;
use shared::protocol::{KillLine, PROTOCOL_ID, ShotFired};
use shared::{DeathLog, MatchStatus, Profile, ReplayMatch, ShotLog};

use crate::bounds::{MatchBounds, MatchSignal};
use crate::capture::{Capture, Knowledge};
use crate::convert;
use crate::file::{Kind, Summary};
use crate::frame::{Event, NetEntry, Verdict};
use crate::writer::Writer;

/// What the runner brings at the start of a match.
#[derive(Clone, Copy, Debug)]
pub struct MatchStamp {
    /// Random: pairs the server's file with the clients'.
    pub match_id: u64,
    /// Seconds since the Unix epoch.
    pub date: u64,
}

struct Recording {
    writer: Writer,
    capture: Capture,
    stamp: MatchStamp,
    mode: String,
    winner: Option<String>,
}

/// Records the matches of one world. The runner calls [`Self::observe`] once
/// the tick's sim has run (deaths and shots still logged), [`Self::record`]
/// at the tick's end, and takes finished files.
#[derive(Resource)]
pub struct TruthRecorder {
    stamp: fn() -> MatchStamp,
    room: String,
    game_version: String,
    hz: f64,
    bounds: MatchBounds,
    recording: Option<Recording>,
    events: Vec<Event>,
    /// Turn verdicts waiting for the next recorded tick, by rider.
    turns: Vec<(Entity, u64, u32, Verdict)>,
    finished: Vec<Vec<u8>>,
}

impl TruthRecorder {
    /// `room` may be empty: the file then names the match's mode.
    pub fn new(stamp: fn() -> MatchStamp, room: String, game_version: String, hz: f64) -> Self {
        Self {
            stamp,
            room,
            game_version,
            hz,
            bounds: MatchBounds::default(),
            recording: None,
            events: Vec::new(),
            turns: Vec::new(),
            finished: Vec::new(),
        }
    }

    /// Note the tick's deaths and shots, before their log is drained.
    pub fn observe(&mut self, world: &mut World) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let deaths = world.get_resource::<DeathLog>().map_or(&[][..], |d| &d.0);
        let shots = world.get_resource::<ShotLog>().map_or(&[][..], |s| &s.0);
        if deaths.is_empty() && shots.is_empty() {
            return;
        }
        let (deaths, shots) = (deaths.to_vec(), shots.to_vec());
        recording.capture.index(world);
        // A pawn's player, its name and color.
        let named = |world: &World, pawn: Entity| {
            let pawn = world.get_entity(pawn).ok()?;
            let player = pawn
                .get::<shared::PawnOf>()
                .map(|of| of.0)
                .or_else(|| pawn.get::<shared::SoldierOf>().map(|of| of.0))?;
            let profile = world.get::<Profile>(player)?;
            Some((profile.name.clone(), profile.color.0))
        };
        for death in deaths {
            let Some(line) = KillLine::of(&death, |pawn| named(world, pawn)) else {
                continue;
            };
            self.events.push(convert::kill_event(
                &line,
                recording.capture.key_of(death.victim),
                death
                    .cause
                    .killer()
                    .and_then(|killer| recording.capture.key_of(killer)),
            ));
        }
        for shot in shots {
            let color = named(world, shot.shooter).map_or(0, |(_, color)| color);
            self.events.push(convert::shot_event(&ShotFired {
                origin: shot.origin.as_vec3(),
                end: shot.end.as_vec3(),
                color,
                hit: shot.hit.into(),
            }));
        }
    }

    /// A server decided a turn of `rider`; it joins the next recorded tick.
    pub fn note_turn(
        &mut self,
        rider: Entity,
        seq: u64,
        stamped: u32,
        verdict: shared::protocol::TurnOutcome,
    ) {
        if self.recording.is_some() {
            self.turns
                .push((rider, seq, stamped, convert::verdict(verdict)));
        }
    }

    /// Record the tick `tick`, starting and ending matches as the status says.
    pub fn record(&mut self, world: &mut World, tick: u32) {
        let mut statuses = world.query::<(Entity, &MatchStatus)>();
        let Some((entity, status)) = statuses.iter(world).next() else {
            self.finish();
            return;
        };
        let phase = convert::phase(status.phase);
        let (mode, winner) = (status.mode_name.clone(), status.winner.clone());
        match self.bounds.tick(phase, self.hz) {
            MatchSignal::Idle => {
                self.events.clear();
                return;
            }
            MatchSignal::End => {
                self.close();
                return;
            }
            MatchSignal::Record { new: true } => {
                let stamp = (self.stamp)();
                world.entity_mut(entity).insert(ReplayMatch(stamp.match_id));
                self.recording = Some(Recording {
                    writer: Writer::new(self.hz),
                    capture: Capture::default(),
                    stamp,
                    mode,
                    winner: None,
                });
                self.events.clear();
            }
            MatchSignal::Record { new: false } => {}
        }
        let Some(recording) = &mut self.recording else {
            return;
        };
        if phase == crate::Phase::MatchOver {
            recording.winner = winner;
        }
        let frame = recording.capture.frame(world, |_, _| Knowledge::Full);
        let turns = self
            .turns
            .drain(..)
            .filter_map(|(rider, seq, stamped, verdict)| {
                Some(NetEntry::ServerTurn {
                    player: recording.capture.key_of(rider)?,
                    seq,
                    stamped,
                    verdict,
                })
            })
            .collect();
        let at = (f64::from(recording.writer.len()) * 1e6 / self.hz) as u64;
        recording
            .writer
            .push(tick, at, frame, std::mem::take(&mut self.events), turns);
    }

    /// End the open match now (the runner stops).
    pub fn finish(&mut self) {
        if self.bounds.close() == MatchSignal::End {
            self.close();
        }
    }

    fn close(&mut self) {
        // A verdict of the last tick belongs to this match or to none.
        self.turns.clear();
        let Some(recording) = self.recording.take() else {
            return;
        };
        if !self.bounds.played() {
            return;
        }
        let room = if self.room.is_empty() {
            recording.mode
        } else {
            self.room.clone()
        };
        self.finished.push(recording.writer.finish(Summary {
            match_id: recording.stamp.match_id,
            kind: Kind::Truth,
            date: recording.stamp.date,
            tick_hz: self.hz,
            room,
            winner: recording.winner,
            complete: self.bounds.complete(),
            game_version: self.game_version.clone(),
            build: PROTOCOL_ID,
            ..Summary::default()
        }));
    }

    /// The files of the matches that ended since the last call.
    pub fn take_finished(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.finished)
    }
}
