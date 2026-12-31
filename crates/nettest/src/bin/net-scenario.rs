#![allow(clippy::expect_used, clippy::print_stdout)]

use std::error::Error;
use std::fs;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use citronad_client_core::replays::ReplayStore;
use citronad_nettest::analysis::{Delivery, Fate, deliveries, server_turns};
use citronad_nettest::{Impairment, LEFT, Net};
use citronad_replay::{Cause, Contact, Event, Kind, NetEntry, Phase, Replay};
use citronad_server::replay::ReplaySink;
use clap::{Parser, Subcommand};
use shared::MatchPhase;

const WAIT: Duration = Duration::from_secs(30);
const RIDERS: [&str; 2] = ["A", "B"];

#[derive(Parser)]
#[command(about = "Run a headless UDP netcode scenario and save its three replays")]
struct Cli {
    #[command(subcommand)]
    scenario: Scenario,
}

#[derive(Subcommand)]
enum Scenario {
    /// Sweep one left turn per round as A grinds B's trail and overtakes B.
    Cutoff {
        /// A tick or inclusive START..END relative to unfreeze (0..600, up to 32 rounds).
        #[arg(long, default_value = "236..247", value_parser = turn_ticks)]
        turn_ticks: RangeInclusive<u32>,
        /// Round-trip latency in milliseconds (0..500).
        #[arg(long, default_value_t = 80, value_parser = clap::value_parser!(u64).range(0..=500))]
        rtt_ms: u64,
        /// Per-direction jitter in milliseconds (at most half the RTT).
        #[arg(long, default_value_t = 0)]
        jitter_ms: u64,
        /// Per-direction packet loss probability (0 to less than 1).
        #[arg(long, default_value_t = 0.0, value_parser = loss)]
        loss: f32,
    },
}

fn turn_ticks(raw: &str) -> Result<RangeInclusive<u32>, String> {
    let (first, last) = raw.split_once("..").unwrap_or((raw, raw));
    let parse = |s: &str| {
        s.parse::<u32>()
            .map_err(|_| "expected a tick or START..END")
    };
    let (first, last) = (parse(first)?, parse(last)?);
    if first > last || last > 600 {
        return Err("expected 0 <= START <= END <= 600".into());
    }
    if last - first >= 32 {
        return Err("request at most 32 turn rounds per run".into());
    }
    Ok(first..=last)
}

fn loss(raw: &str) -> Result<f32, String> {
    raw.parse::<f32>()
        .ok()
        .filter(|value| (0.0..1.0).contains(value))
        .ok_or_else(|| "expected a loss probability in [0, 1)".into())
}

type ResultOf<T> = Result<T, Box<dyn Error>>;

fn main() -> ResultOf<()> {
    let Scenario::Cutoff {
        turn_ticks,
        rtt_ms,
        jitter_ms,
        loss,
    } = Cli::parse().scenario;
    if jitter_ms > rtt_ms / 2 {
        return Err("--jitter-ms must not exceed half of --rtt-ms".into());
    }
    cutoff(turn_ticks, Impairment::new(rtt_ms, jitter_ms, loss))
}

fn cutoff(turn_ticks: RangeInclusive<u32>, impairment: Impairment) -> ResultOf<()> {
    let scratch = tempfile::Builder::new()
        .prefix("citronad-cutoff-work-")
        .tempdir()?;
    let work = scratch.path();
    fs::write(
        work.join("cutoff.luau"),
        include_str!("../../scenarios/cutoff.luau"),
    )?;
    let room = work.join("room.toml");
    let rounds = turn_ticks.clone().count() + 1;
    // Allow time for rubber to run out after the turn and keep even a two-round recording.
    let min_secs: f64 = if rounds == 2 { 6.0 } else { 4.0 };
    let secs = min_secs.max(f64::from(*turn_ticks.end()) / shared::TICK_HZ + 1.5);
    // The seeded first-match team deal makes the first admitted client the chaser.
    fs::write(
        &room,
        format!(
            "mode = \"cutoff.luau\"\n[server]\nname = \"Cutoff\"\nmax_players = 2\n\
             [session]\nseed = 42\n[match]\nrounds = {rounds}\n[round]\nsecs = {secs}\n",
        ),
    )?;
    println!("cutoff: {impairment}; ticks relative to round unfreeze");
    let mut net = Net::in_room_file_over(&room, impairment);
    let truth = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&truth);
    net.server
        .app
        .insert_resource(ReplaySink(Arc::new(move |bytes| {
            *sink.lock().expect("replay sink lock") = Some(bytes);
        })));
    let stores = RIDERS.map(|name| ReplayStore::new(work.join(name)));
    for (name, store) in RIDERS.into_iter().zip(&stores) {
        let i = net.add_client_with(name, |client| {
            client.app.insert_resource(store.clone());
        });
        if !net.run_until(WAIT, |net| net.clients[i].player_id().is_some()) {
            return Err(format!("client {name} did not join").into());
        }
    }

    let start = unfreeze(&mut net, 1)?;
    let [a, b] = RIDERS.map(|name| net.server.player_id_named(name));
    let (a_id, b_id) = (a.ok_or("missing rider A")?, b.ok_or("missing rider B")?);
    let (_, a_link) = net.server.rider(&a_id).ok_or("missing A link")?;
    let end = start + (secs * shared::TICK_HZ).round() as u32;
    let overtake = baseline(&mut net, start, end, &a_id, &b_id)?;
    println!("baseline: A overtook B at +{overtake}");

    let mut starts = vec![(start, None)];
    for (round, request) in (2..).zip(turn_ticks) {
        let start = unfreeze(&mut net, round)?;
        let target = start + request;
        if net.clients[0].tick() > target {
            return Err(format!("round {round}: missed requested press tick {target}").into());
        }
        net.clients[0].schedule(target, LEFT);
        starts.push((start, Some(request)));
    }

    if !net.run_until(WAIT, |_| {
        truth.lock().expect("replay sink lock").is_some()
            && stores
                .iter()
                .all(|store| store.list().iter().any(|e| e.client.is_some()))
    }) {
        return Err("timed out waiting for the server and both client recordings".into());
    }

    let truth = Replay::open(
        truth
            .lock()
            .expect("replay sink lock")
            .take()
            .ok_or("no truth replay")?,
    )?;
    let match_id = truth.summary().match_id;
    let [a_store, b_store] = stores;
    let a = client_replay(a_store, match_id, "A")?;
    let b = client_replay(b_store, match_id, "B")?;
    let runs = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .ok_or("missing workspace root")?
        .join("target")
        .join("net-scenarios");
    fs::create_dir_all(&runs)?;
    let output = tempfile::Builder::new()
        .prefix("citronad-cutoff-")
        .tempdir_in(runs)?;
    for (name, replay) in [("server", &truth), ("A", &a), ("B", &b)] {
        let summary = replay.summary();
        if !summary.complete
            || !RIDERS
                .iter()
                .all(|name| summary.riders.iter().any(|r| r.name == *name))
        {
            return Err(format!("{name}: incomplete replay or missing riders").into());
        }
        fs::write(output.path().join(format!("{name}.ctrp")), replay.bytes())?;
    }
    println!(
        "replays (match {match_id:016x}): {}",
        output.keep().display()
    );
    let log = deliveries(&net.server, Some(a_link));
    report(&truth, &a, &starts, &log, &server_turns(&net.server, &a_id))
}

fn unfreeze(net: &mut Net, round: u32) -> ResultOf<u32> {
    let mut start = None;
    if net.run_until(WAIT, |net| {
        let a = &mut net.clients[0];
        start = a
            .match_status()
            .filter(|s| s.round == round && s.phase == MatchPhase::Countdown)
            .and_then(|s| s.unfreeze_tick);
        start.is_some() && a.rider_alive()
    }) {
        return start.ok_or_else(|| "no unfreeze tick".into());
    }
    Err(format!("A did not see round {round} countdown with a live rider").into())
}

fn baseline(net: &mut Net, start: u32, end: u32, a: &str, b: &str) -> ResultOf<u32> {
    let trace = |net: &Net, tick| {
        let states = &net.server.trace().0;
        let a = states.get(&(a.to_owned(), tick))?;
        let b = states.get(&(b.to_owned(), tick))?;
        Some((a.alive && b.alive, a.position.x >= b.position.x))
    };
    net.run_server_ticks(start.saturating_sub(net.server.tick()));
    if trace(net, start) != Some((true, false)) {
        return Err("baseline did not start with live A behind B".into());
    }
    net.run_until(WAIT, |net| {
        let tick = net.server.tick();
        tick >= end || trace(net, tick) == Some((true, true))
    });
    (start..=net.server.tick().min(end))
        .find(|&tick| trace(net, tick) == Some((true, true)))
        .map(|tick| tick - start)
        .ok_or_else(|| "baseline: A never overtook B".into())
}

fn client_replay(store: ReplayStore, match_id: u64, name: &str) -> ResultOf<Replay> {
    store.flush();
    let path = store
        .list()
        .into_iter()
        .find(|e| e.match_id == match_id)
        .and_then(|e| e.client)
        .ok_or_else(|| format!("{name}: no client recording for match {match_id:016x}"))?;
    let replay = ReplayStore::open(&path)?;
    let mut cursor = replay.cursor();
    let owns_rider = (0..replay.len()).any(|index| {
        cursor.seek(&replay, index);
        cursor
            .frame()
            .players
            .values()
            .any(|p| p.info.name == name && p.rider.as_ref().is_some_and(|r| r.input.is_some()))
    });
    if replay.summary().kind != Kind::Client || !owns_rider {
        return Err(format!("{name}: wrong replay perspective").into());
    }
    Ok(replay)
}

fn report(
    truth: &Replay,
    client: &Replay,
    starts: &[(u32, Option<u32>)],
    log: &[Delivery],
    executed: &[(u32, shared::PlayerInput)],
) -> ResultOf<()> {
    let mut deaths = vec![Vec::new(); starts.len()];
    let mut stage_ok = false;
    let mut cursor = truth.cursor();
    for index in 0..truth.len() {
        cursor.seek(truth, index);
        let frame = cursor.frame();
        let Some(status) = frame.status.as_ref() else {
            continue;
        };
        let Some(round) = status
            .round
            .checked_sub(1)
            .map(|i| i as usize)
            .filter(|&i| i < starts.len())
        else {
            continue;
        };
        if round == 0 && status.phase == Phase::Playing && !stage_ok {
            let [a, b] = RIDERS.map(|name| {
                frame
                    .players
                    .iter()
                    .find(|(_, p)| p.info.name == name)
                    .and_then(|(&key, p)| p.rider.as_ref().map(|rider| (key, rider)))
            });
            stage_ok = matches!((a, b), (Some((_, a)), Some((b_key, b)))
                if a.alive && b.alive && a.x < b.x && a.heading == 0 && b.heading == 0
                    && a.grinding.contains(&Some(Contact::Trail(b_key))) && b.grinding == [None; 2]);
        }
        for event in cursor.events() {
            if let Event::Kill { name, cause, .. } = event {
                let cause = match cause {
                    Cause::Trail { killer, .. } => format!("{killer}'s trail"),
                    Cause::Wall => "wall".into(),
                    Cause::OwnTrail => "own trail".into(),
                    other => format!("{other:?}"),
                };
                let offset = i64::from(cursor.tick()) - i64::from(starts[round].0);
                deaths[round].push(format!("{name} hit {cause} at {offset:+}"));
            }
        }
    }
    if !stage_ok {
        return Err(
            "baseline replay did not show A grinding B's trail with B straight and unboosted"
                .into(),
        );
    }

    // The outbox records the predicted tick when first stamped, before any
    // later timeline resync can relabel the client's in-memory trace.
    let mut sent = vec![None; starts.len()];
    let mut cursor = client.cursor();
    for index in 0..client.len() {
        cursor.seek(client, index);
        let Some(slot) = cursor
            .frame()
            .status
            .as_ref()
            .and_then(|s| s.round.checked_sub(1))
            .and_then(|i| sent.get_mut(i as usize))
        else {
            continue;
        };
        for entry in cursor.net() {
            if let NetEntry::TurnSent { seq, tick, left } = *entry
                && (!left || slot.replace((seq, tick)).is_some())
            {
                return Err("unexpected extra or non-left command in A's recording".into());
            }
        }
    }

    for (i, (&(start, request), deaths)) in starts.iter().zip(deaths).enumerate() {
        let relative = |tick| format!("{:+}", i64::from(tick) - i64::from(start));
        let outcome = if deaths.is_empty() {
            "both survived".into()
        } else {
            deaths.join("; ")
        };
        if let Some(request) = request {
            let predicted = sent[i].map_or_else(|| "no command".into(), |(_, tick)| relative(tick));
            let actual = match log
                .iter()
                .find(|delivery| sent[i].is_some_and(|(seq, _)| delivery.seq == seq))
                .map(|d| d.fate)
            {
                Some(Fate::Applied { tick }) if executed.iter().any(|(t, _)| *t == tick) => {
                    relative(tick)
                }
                Some(Fate::Applied { tick }) => {
                    format!("accepted at {} but not simulated", relative(tick))
                }
                Some(Fate::Rejected(reason)) => format!("rejected ({reason:?})"),
                Some(Fate::Waiting) => "received, no verdict".into(),
                None => "not received".into(),
            };
            println!(
                "round {}: requested +{request}; predicted {predicted}; server {actual}; {outcome}",
                i + 1
            );
        } else {
            println!("round 1: baseline (no turn); {outcome}");
        }
    }
    Ok(())
}
