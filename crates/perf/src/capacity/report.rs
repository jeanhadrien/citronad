//! What a combination cost, whether it happened at all, and the table.

use serde::Serialize;
use serde_json::Value;

use super::plan::Combo;
use super::serve::Room;

/// A client or a server within this share of its tick rate runs at it.
const RATE_TOLERANCE: f64 = 0.02;

/// A client within this share of its frame rate holds it.
const FPS_TOLERANCE: f64 = 0.05;

/// One room's figures.
#[derive(Debug, Serialize)]
pub struct Figures {
    pub cpu_cores: f64,
    pub busy_percent: f64,
    pub tick_mean_ms: f64,
    pub tick_p99_ms: f64,
    pub late_p99_ms: f64,
    pub late_max_ms: f64,
    pub dropped_ticks: f64,
    pub ticks_per_sec: f64,
    pub window_secs: f64,
}

#[derive(Debug, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Every tick on time.
    Ok,
    /// It happened, but the server did not keep up.
    Behind,
    /// It did not happen as asked: its figures mean nothing.
    Failed,
}

#[derive(Debug, Serialize)]
pub struct Outcome {
    #[serde(flatten)]
    pub combo: Combo,
    pub status: Status,
    pub problems: Vec<String>,
    /// Per room; empty when the combination failed.
    pub rooms: Vec<Figures>,
}

/// `name`'s value in a BMF file.
fn value(bmf: &Value, name: &str) -> Option<f64> {
    bmf.get(name)?.as_object()?.values().next()?["value"].as_f64()
}

/// The server's side of one room: its figures and what went wrong.
fn room(combo: &Combo, bmf: &Value) -> Result<Figures, Vec<String>> {
    let mut problems = Vec::new();
    for (name, wanted) in [("humans", combo.humans), ("bots", combo.bots)] {
        match value(bmf, name) {
            Some(seen) if seen == wanted as f64 => {}
            seen => problems.push(format!("{name}: {seen:?} in the room, not {wanted}")),
        }
    }
    let mut missing = Vec::new();
    let mut get = |name: &str| {
        value(bmf, name).unwrap_or_else(|| {
            missing.push(name.to_owned());
            0.0
        })
    };
    let figures = Figures {
        cpu_cores: get("cpu"),
        busy_percent: get("busy"),
        tick_mean_ms: get("tick/mean") / 1e6,
        tick_p99_ms: get("tick/p99") / 1e6,
        late_p99_ms: get("late/p99") / 1e6,
        late_max_ms: get("late/max") / 1e6,
        dropped_ticks: get("late/dropped"),
        ticks_per_sec: get("ticks/rate"),
        window_secs: get("window"),
    };
    if !missing.is_empty() {
        problems.push(format!("the server did not report {}", missing.join(", ")));
    }
    if problems.is_empty() {
        Ok(figures)
    } else {
        Err(problems)
    }
}

/// Whether a room's server missed its ticks.
fn behind(figures: &Figures, hz: f64) -> bool {
    figures.dropped_ticks > 0.0
        || figures.late_p99_ms > 1000.0 / hz
        || figures.ticks_per_sec < hz * (1.0 - RATE_TOLERANCE)
}

/// The players' side of one room: what went wrong. The clients follow the
/// server's clock, so on a server that is behind they may run slow.
fn players(combo: &Combo, idle: bool, fps: u32, server_behind: bool, bmf: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    // The frame rate follows the wall clock, whatever the server does.
    let slowest = value(bmf, "fps/min");
    if slowest.is_none_or(|low| low < f64::from(fps) * (1.0 - FPS_TOLERANCE)) {
        problems.push(format!(
            "players ran at {slowest:.1?} frames/s at the slowest, not {fps}"
        ));
    }
    let joined = value(bmf, "joined");
    if joined != Some(combo.humans as f64) {
        problems.push(format!(
            "players: {joined:?} of {} joined and stayed",
            combo.humans
        ));
    }
    let hz = f64::from(combo.tick_hz);
    match (value(bmf, "tick_hz/min"), value(bmf, "tick_hz/max")) {
        (Some(low), Some(high))
            if (server_behind || low >= hz * (1.0 - RATE_TOLERANCE))
                && high <= hz * (1.0 + RATE_TOLERANCE) => {}
        (low, high) => problems.push(format!(
            "players ticked at {low:.1?}..{high:.1?} Hz, not {hz}"
        )),
    }
    if !idle && value(bmf, "turns").is_none_or(|t| t == 0.0) {
        problems.push("players: the bot humans sent no turn".into());
    }
    problems
}

/// Judge a combination from each room's server figures and its players'.
pub fn judge(
    combo: Combo,
    idle: bool,
    fps: u32,
    rooms: &[Room],
    humans: &[Option<Value>],
) -> Outcome {
    let mut problems = Vec::new();
    let mut figures = Vec::new();
    let hz = f64::from(combo.tick_hz);
    let mut any_behind = false;
    if rooms.len() != combo.rooms {
        problems.push(format!("{} of {} rooms ran", rooms.len(), combo.rooms));
    }
    for (i, result) in rooms.iter().enumerate() {
        let mut own = Vec::new();
        let mut server_behind = false;
        match (&result.bmf, &result.error) {
            (Some(bmf), _) => match room(&combo, bmf) {
                Ok(f) => {
                    server_behind = behind(&f, hz);
                    any_behind |= server_behind;
                    figures.push(f);
                }
                Err(e) => own.extend(e),
            },
            (None, error) => own.push(error.clone().unwrap_or_else(|| "no figures".into())),
        }
        match humans.get(i).and_then(Option::as_ref) {
            Some(bmf) => own.extend(players(&combo, idle, fps, server_behind, bmf)),
            None => own.push("the players' process wrote nothing".into()),
        }
        problems.extend(own.into_iter().map(|p| format!("room {i}: {p}")));
    }
    let status = if !problems.is_empty() {
        figures.clear();
        Status::Failed
    } else if any_behind {
        Status::Behind
    } else {
        Status::Ok
    };
    Outcome {
        combo,
        status,
        problems,
        rooms: figures,
    }
}

/// The table a person reads: per room figures are the mean of the rooms
/// (lateness and tick p99: the worst one).
pub fn table(outcomes: &[Outcome], cores: usize, fps: u32) -> String {
    let mut out = format!(
        "Server machine: {cores} logical cores. Simulated players: {fps} frames/s, a packet each.\n\n\
         | mode | Hz | humans | bots | rooms | cores/room | cores total | tick mean ms | tick p99 ms | late p99 ms | late max ms | dropped | kept up |\n\
         |---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|---|\n"
    );
    for o in outcomes {
        let c = &o.combo;
        let head = format!(
            "| {} | {} | {} | {} | {} |",
            c.mode, c.tick_hz, c.humans, c.bots, c.rooms
        );
        if o.status == Status::Failed {
            out.push_str(&format!("{head} - | - | - | - | - | - | - | FAILED |\n"));
            continue;
        }
        let n = o.rooms.len() as f64;
        let sum = |f: fn(&Figures) -> f64| o.rooms.iter().map(f).sum::<f64>();
        let worst = |f: fn(&Figures) -> f64| o.rooms.iter().map(f).fold(0.0, f64::max);
        out.push_str(&format!(
            "{head} {:.3} | {:.3} | {:.3} | {:.3} | {:.2} | {:.2} | {:.0} | {} |\n",
            sum(|f| f.cpu_cores) / n,
            sum(|f| f.cpu_cores),
            sum(|f| f.tick_mean_ms) / n,
            worst(|f| f.tick_p99_ms),
            worst(|f| f.late_p99_ms),
            worst(|f| f.late_max_ms),
            sum(|f| f.dropped_ticks),
            if o.status == Status::Ok { "yes" } else { "NO" },
        ));
    }
    let failed: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| o.status == Status::Failed)
        .collect();
    if !failed.is_empty() {
        out.push_str("\nFailed:\n");
        for o in failed {
            out.push_str(&format!("\n- {}\n", o.combo));
            for p in &o.problems {
                out.push_str(&format!("  - {}\n", p.replace('\n', "\n    ")));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn combo() -> Combo {
        Combo {
            mode: "ffa".into(),
            tick_hz: 60,
            humans: 2,
            bots: 3,
            rooms: 1,
        }
    }

    fn bmf(entries: &[(&str, f64)]) -> Value {
        Value::Object(
            entries
                .iter()
                .map(|(name, v)| ((*name).to_owned(), json!({ "x": { "value": v } })))
                .collect(),
        )
    }

    fn server(humans: f64, bots: f64, late_p99_ms: f64) -> Room {
        Room {
            bmf: Some(bmf(&[
                ("humans", humans),
                ("bots", bots),
                ("cpu", 0.1),
                ("busy", 5.0),
                ("tick/mean", 1e5),
                ("tick/p99", 2e5),
                ("late/p99", late_p99_ms * 1e6),
                ("late/max", late_p99_ms * 1e6),
                ("late/dropped", 0.0),
                ("ticks/rate", 60.0),
                ("window", 30.0),
            ])),
            error: None,
        }
    }

    fn clients(joined: f64, hz: f64, turns: f64) -> Vec<Option<Value>> {
        vec![Some(bmf(&[
            ("joined", joined),
            ("fps/min", 60.0),
            ("tick_hz/min", hz),
            ("tick_hz/max", hz),
            ("turns", turns),
        ]))]
    }

    #[test]
    fn a_full_room_on_time_is_ok_and_a_late_one_is_behind() {
        let ok = judge(
            combo(),
            false,
            60,
            &[server(2.0, 3.0, 1.0)],
            &clients(2.0, 60.0, 9.0),
        );
        assert_eq!(ok.status, Status::Ok, "{:?}", ok.problems);
        let late = judge(
            combo(),
            false,
            60,
            &[server(2.0, 3.0, 40.0)],
            &clients(2.0, 60.0, 9.0),
        );
        assert_eq!(late.status, Status::Behind);
    }

    #[test]
    fn slow_clients_are_excused_only_by_a_server_that_is_behind() {
        let late = || server(2.0, 3.0, 40.0);
        let slow = judge(combo(), false, 60, &[late()], &clients(2.0, 56.4, 9.0));
        assert_eq!(slow.status, Status::Behind, "{:?}", slow.problems);
        assert_eq!(slow.rooms.len(), 1);
        for (what, room, players) in [
            ("on time", server(2.0, 3.0, 1.0), clients(2.0, 56.4, 9.0)),
            ("faster", late(), clients(2.0, 120.0, 9.0)),
            ("a client out", late(), clients(1.0, 56.4, 9.0)),
            (
                "wrong bots",
                server(2.0, 2.0, 40.0),
                clients(2.0, 56.4, 9.0),
            ),
        ] {
            let outcome = judge(combo(), false, 60, &[room], &players);
            assert_eq!(outcome.status, Status::Failed, "{what}");
        }
    }

    #[test]
    fn what_did_not_happen_as_asked_is_failed_without_figures() {
        let full = || server(2.0, 3.0, 1.0);
        let dead = Room {
            bmf: None,
            error: Some("exited".into()),
        };
        for (what, idle, room, players) in [
            (
                "a human short",
                false,
                server(1.0, 3.0, 1.0),
                clients(2.0, 60.0, 9.0),
            ),
            (
                "wrong bots",
                false,
                server(2.0, 2.0, 1.0),
                clients(2.0, 60.0, 9.0),
            ),
            ("a client out", false, full(), clients(1.0, 60.0, 9.0)),
            ("wrong rate", false, full(), clients(2.0, 120.0, 9.0)),
            ("no turns", false, full(), clients(2.0, 60.0, 0.0)),
            ("no players", false, full(), vec![None]),
            ("no server", false, dead, clients(2.0, 60.0, 9.0)),
        ] {
            let outcome = judge(combo(), idle, 60, &[room], &players);
            assert_eq!(outcome.status, Status::Failed, "{what}");
            assert!(outcome.rooms.is_empty(), "{what}");
        }
        let idle = judge(combo(), true, 60, &[full()], &clients(2.0, 60.0, 0.0));
        assert_eq!(idle.status, Status::Ok);
    }

    #[test]
    fn a_client_that_did_not_hold_its_frame_rate_fails() {
        let late = server(2.0, 3.0, 40.0);
        let outcome = judge(combo(), false, 144, &[late], &clients(2.0, 60.0, 9.0));
        assert_eq!(outcome.status, Status::Failed);
    }
}
