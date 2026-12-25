//! Simulated humans for benchmarks (`humans` binary, the `perf` tool's
//! `server` and `client-net` targets): headless clients that
//! join a running server over UDP (this machine or another), each with its own link
//! conditioner RTT, and either idle or let a bot brain press their keys.
//!
//! A bot human decides on its client's world (its predicted rider, the others
//! as this client sees them) through `bots::drive`, and plays its decision as
//! a physical key press through the real keyboard path, so the server gets
//! ordinary turn commands. When dead it presses the respawn key.
//!
//! What it measures, while the match status says a round is being played:
//! each client's whole frame (`app.update()`: receive, prediction, rollback
//! replays, send), the bot's decision left out; and the rollbacks and
//! replayed ticks of every client, as counts.
//!
//! And what shows the run really happened: the humans still playing at the
//! end, the slowest and fastest tick rate a client ran at, and the turns sent.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::ecs::system::RunSystemOnce;
use bevy::input::keyboard::KeyCode;
use bevy::prelude::*;
use bots::Brain;
use bots::atlas::Memory;
use bots::config::BotBuild;
use bots::drive::{Seat, drive};
use bots::plan::Action;
use bots::schedule::SchedulerConfig;
use bots::world::{OwnDriveOnly, WorldSnapshotBuilder};
use citronad_client_session::connection::ConnectionPhase;
use lightyear::prelude::*;
use serde_json::{Map, Value, json};
use shared::{Life, MatchPhase, Rider};

use crate::Impairment;
use crate::client::{LEFT, RIGHT, TestClient};

/// Pause between two rounds of client frames, as the tests step their apps.
const FRAME_WAIT: Duration = Duration::from_millis(1);
/// A client that is offline before it ever played dials again this often.
const REDIAL_SECS: f64 = 2.0;
/// A dead bot human presses the respawn key this often.
const RESPAWN_EVERY_SECS: f64 = 1.0;
/// The respawn key: the default brake key (`settings::TurnBindings`).
const RESPAWN: KeyCode = KeyCode::Space;

/// What a simulated human does.
#[derive(Clone, Debug)]
pub enum Behaviour {
    /// Never presses anything.
    Idle,
    /// A bot brain of this build presses the keys.
    Bot(Box<BotBuild>),
}

/// One simulated human.
#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub behaviour: Behaviour,
    pub rtt_ms: u64,
}

/// A bot brain at the keys of one client.
#[derive(Resource)]
struct Hands {
    brain: Brain,
    memory: Memory,
    scheduler: SchedulerConfig,
    last_tick: Option<u32>,
}

struct Human {
    client: TestClient,
    name: &'static str,
    bot: bool,
    played: bool,
    dialed: f64,
    respawned: f64,
    /// Where the tick rate is measured from: the time, the tick and the
    /// resyncs seen then; and the same at the newest frame.
    first: Option<(Instant, u32, usize)>,
    last: Option<(Instant, u32, usize)>,
}

impl Human {
    /// Ticks per second this client ran at while connected, its timeline
    /// resyncs left out.
    fn tick_hz(&self) -> Option<f64> {
        let ((from, first, seen), (to, last, _)) = (self.first?, self.last?);
        let secs = (to - from).as_secs_f64();
        let jumps: i64 = self.client.trace().resyncs[seen..]
            .iter()
            .map(|&d| i64::from(d))
            .sum();
        (secs >= 1.0).then(|| (i64::from(last) - i64::from(first) - jumps) as f64 / secs)
    }
}

/// The run's measurements.
#[derive(Default)]
pub struct Record {
    pub frame_nanos: Vec<u64>,
    pub rollbacks: u64,
    pub replayed_ticks: u64,
    pub clients: usize,
    /// Humans that joined and still play at the end.
    pub joined: usize,
    /// Slowest and fastest client tick rate.
    pub tick_hz: Option<(f64, f64)>,
    pub turns: u64,
}

/// Play `specs` against the server at `server`, ticking at `hz`, until `stop`
/// exists, every client has lost its server after playing, or `max` has passed.
pub fn run(
    specs: &[Spec],
    server: SocketAddr,
    hz: f64,
    stop: Option<&Path>,
    max: Duration,
) -> Record {
    let started = Instant::now();
    let mut humans: Vec<Human> = specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let mut client = TestClient::at_rate(hz, Impairment::new(spec.rtt_ms, 0, 0.0));
            if let Behaviour::Bot(build) = &spec.behaviour {
                client.app.insert_resource(Hands {
                    brain: Brain::new((**build).clone(), i as u64 + 1, i, hz),
                    memory: Memory::default(),
                    scheduler: SchedulerConfig::default(),
                    last_tick: None,
                });
            }
            let name: &'static str = Box::leak(spec.name.clone().into_boxed_str());
            client.connect_to(server, name);
            Human {
                client,
                name,
                bot: matches!(spec.behaviour, Behaviour::Bot(_)),
                played: false,
                dialed: 0.0,
                respawned: 0.0,
                first: None,
                last: None,
            }
        })
        .collect();
    let mut record = Record {
        clients: humans.len(),
        ..Record::default()
    };
    loop {
        let now = started.elapsed().as_secs_f64();
        if stop.is_some_and(Path::exists) || started.elapsed() >= max {
            break;
        }
        for human in &mut humans {
            let begun = Instant::now();
            human.client.update();
            let spent = begun.elapsed();
            let phase = human.client.phase();
            if phase == ConnectionPhase::Playing {
                human.played = true;
            } else if phase == ConnectionPhase::Offline && !human.played {
                if now - human.dialed >= REDIAL_SECS {
                    human.dialed = now;
                    human.client.connect_to(server, human.name);
                }
                continue;
            }
            let playing = human
                .client
                .match_status()
                .is_some_and(|status| status.phase == MatchPhase::Playing);
            if phase == ConnectionPhase::Playing {
                let sample = (
                    Instant::now(),
                    human.client.tick(),
                    human.client.trace().resyncs.len(),
                );
                if playing {
                    human.first.get_or_insert(sample);
                }
                human.last = Some(sample);
            }
            if playing && phase == ConnectionPhase::Playing {
                record
                    .frame_nanos
                    .push(u64::try_from(spent.as_nanos()).unwrap_or(u64::MAX));
            }
            if human.bot && phase == ConnectionPhase::Playing {
                play_bot(human, now);
            }
        }
        if humans
            .iter()
            .all(|h| h.played && h.client.phase() == ConnectionPhase::Offline)
        {
            break;
        }
        std::thread::sleep(FRAME_WAIT);
    }
    for human in &humans {
        record.rollbacks += u64::from(human.client.rollbacks());
        record.replayed_ticks += u64::from(human.client.trace().replayed_ticks);
        record.turns += human.client.turns_sent();
        record.joined += usize::from(human.client.is_playing());
        if let Some(hz) = human.tick_hz() {
            let (low, high) = record.tick_hz.unwrap_or((hz, hz));
            record.tick_hz = Some((low.min(hz), high.max(hz)));
        }
    }
    record
}

/// Let the bot decide once per new client tick, and press what it chose.
fn play_bot(human: &mut Human, now: f64) {
    if !human.client.rider_alive() {
        if now - human.respawned >= RESPAWN_EVERY_SECS {
            human.respawned = now;
            human.client.press(RESPAWN);
        }
        return;
    }
    // The server sends `Drive` to its owner only: the bot knows its own.
    let own = human
        .client
        .app
        .world_mut()
        .query_filtered::<Entity, (With<Rider>, With<Predicted>, With<Controlled>)>()
        .iter(human.client.app.world())
        .next();
    if let Some(own) = own {
        human.client.app.insert_resource(OwnDriveOnly(own));
    }
    let decided = human
        .client
        .app
        .world_mut()
        .run_system_once(decide)
        .ok()
        .flatten();
    match decided {
        Some(Action::Left) => human.client.press(LEFT),
        Some(Action::Right) => human.client.press(RIGHT),
        _ => {}
    }
}

fn decide(
    mut hands: ResMut<Hands>,
    builder: WorldSnapshotBuilder,
    timeline: Res<LocalTimeline>,
    me: Query<(Entity, &Life), (With<Rider>, With<Predicted>, With<Controlled>)>,
) -> Option<Action> {
    let tick = timeline.tick().0;
    if hands.last_tick == Some(tick) {
        return None;
    }
    hands.last_tick = Some(tick);
    let (entity, life) = me.iter().next()?;
    let Hands {
        brain,
        memory,
        scheduler,
        ..
    } = &mut *hands;
    let mut seats = [Seat {
        entity,
        alive: life.alive,
        brain,
    }];
    let actions = drive(
        &mut seats,
        memory,
        &builder,
        tick,
        scheduler,
        None,
        |mut look| look.act(),
    );
    actions.first().copied()
}

/// Nearest-rank quantile of an ascending slice.
fn quantile(sorted: &[u64], q: f64) -> f64 {
    let rank = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1] as f64
}

impl Record {
    /// Bencher Metric Format: `frame/*` (ns, every client's frames together),
    /// `rollbacks` and `replayed_ticks` (counts, all clients).
    pub fn bmf(&self) -> Value {
        let mut bmf = Map::new();
        if !self.frame_nanos.is_empty() {
            let mut sorted = self.frame_nanos.clone();
            sorted.sort_unstable();
            let mean = sorted.iter().map(|&n| n as f64).sum::<f64>() / sorted.len() as f64;
            for (stat, value) in [
                ("mean", mean),
                ("p99", quantile(&sorted, 0.99)),
                ("p999", quantile(&sorted, 0.999)),
                ("max", sorted[sorted.len() - 1] as f64),
            ] {
                bmf.insert(
                    format!("frame/{stat}"),
                    json!({ "latency": { "value": value } }),
                );
            }
        }
        bmf.insert(
            "rollbacks".into(),
            json!({ "count": { "value": self.rollbacks } }),
        );
        bmf.insert(
            "replayed_ticks".into(),
            json!({ "count": { "value": self.replayed_ticks } }),
        );
        let mut count = |name: &str, measure: &str, value: f64| {
            bmf.insert(name.into(), json!({ measure: { "value": value } }));
        };
        count("joined", "count", self.joined as f64);
        count("turns", "count", self.turns as f64);
        if let Some((low, high)) = self.tick_hz {
            count("tick_hz/min", "hertz", low);
            count("tick_hz/max", "hertz", high);
        }
        Value::Object(bmf)
    }
}

/// Specs for `count` humans named `Human 1..`: bot builds in order (cycling)
/// when `builds` is not empty, else idle.
pub fn specs(count: usize, builds: &[BotBuild], rtt_ms: u64) -> Vec<Spec> {
    (0..count)
        .map(|i| Spec {
            name: format!("Human {}", i + 1),
            behaviour: if builds.is_empty() {
                Behaviour::Idle
            } else {
                Behaviour::Bot(Box::new(builds[i % builds.len()].clone()))
            },
            rtt_ms,
        })
        .collect()
}

/// Where a run's BMF goes.
pub fn write_bmf(record: &Record, path: &PathBuf) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&record.bmf()).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}
