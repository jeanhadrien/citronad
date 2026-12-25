//! The server machine's half: `perf capacity serve` needs only this binary and
//! the server's. One TCP connection is one combination, three JSON lines:
//!
//! 1. the player's machine sends a [`Start`]; the rooms (one server process
//!    each) start and their ports come back ([`Ready`]);
//! 2. when every room has written its measurements (or failed), the
//!    [`Measured`] figures come back, the rooms still playing;
//! 3. any line, or the connection closing, ends the rooms.
//!
//! A connection can only start the server binary named on this side, with a
//! config and a roster it sends; open the port to the players' machine only.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use toml::Table;

use crate::bench::set_path;
use crate::run::{command, say};
use crate::workload::{absolute, slashes};

/// Rooms share the machine's players: room i listens on UDP `port + 2i`
/// (desktop) and `port + 2i + 1` (WebTransport), as the deployed VMs do.
const PORTS_PER_ROOM: usize = 2;
/// A room that has not measured its window after this long never will.
const WAIT_PER_MEASURED_SEC: u64 = 4;
const WAIT_SLACK_SECS: u64 = 90;
/// Lines of a failed room's log sent back.
const LOG_TAIL: usize = 15;

#[derive(Debug, Serialize, Deserialize)]
pub struct Start {
    pub rooms: usize,
    /// Humans a room waits for before it is measured.
    pub humans: usize,
    pub secs: u64,
    pub seed: u64,
    pub bot_valve: bool,
    pub bot_threads: Option<usize>,
    pub config: String,
    pub roster: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Ready {
    pub ports: Vec<u16>,
    /// Logical cores of this machine.
    pub cores: usize,
    pub error: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Room {
    /// The server's bench file, when its window was measured.
    pub bmf: Option<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Measured {
    pub rooms: Vec<Room>,
}

pub fn send<T: Serialize>(stream: &mut TcpStream, message: &T) -> Result<(), String> {
    let mut line = serde_json::to_string(message).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("control connection: {e}"))
}

pub fn receive<T: DeserializeOwned>(reader: &mut BufReader<TcpStream>) -> Result<T, String> {
    let mut line = String::new();
    let read = reader
        .read_line(&mut line)
        .map_err(|e| format!("control connection: {e}"))?;
    if read == 0 {
        return Err("control connection closed".into());
    }
    serde_json::from_str(&line).map_err(|e| format!("control connection: {e}"))
}

/// The rooms of one combination; killed when dropped.
struct Rooms {
    children: Vec<(Child, PathBuf, PathBuf)>,
}

impl Drop for Rooms {
    fn drop(&mut self) {
        for (child, ..) in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct Agent {
    pub server: PathBuf,
    /// Room 0's UDP port.
    pub port: u16,
    pub dir: PathBuf,
}

impl Agent {
    /// Serve combinations one at a time, for as long as the process lives.
    pub fn run(&self, listener: &TcpListener) {
        for (n, stream) in listener.incoming().enumerate() {
            let result = stream
                .map_err(|e| e.to_string())
                .and_then(|stream| self.combination(n + 1, stream));
            if let Err(e) = result {
                say(&format!("capacity: {e}"));
            }
        }
    }

    fn combination(&self, n: usize, mut stream: TcpStream) -> Result<(), String> {
        let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
        let start: Start = receive(&mut reader)?;
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        say(&format!(
            "capacity: {} room(s), {} humans each",
            start.rooms, start.humans
        ));
        let (mut rooms, ports) = match self.start(n, &start) {
            Ok(started) => started,
            Err(error) => {
                let ready = Ready {
                    ports: Vec::new(),
                    cores,
                    error: Some(error),
                };
                return send(&mut stream, &ready);
            }
        };
        send(
            &mut stream,
            &Ready {
                ports,
                cores,
                error: None,
            },
        )?;
        let limit = Duration::from_secs(start.secs * WAIT_PER_MEASURED_SEC + WAIT_SLACK_SECS);
        send(&mut stream, &wait(&mut rooms, limit))?;
        let _ = receive::<Value>(&mut reader);
        Ok(())
    }

    fn start(&self, n: usize, start: &Start) -> Result<(Rooms, Vec<u16>), String> {
        let dir = absolute(&self.dir.join(n.to_string()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let write = |path: &Path, text: &str| {
            std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
        };
        let roster = dir.join("roster.toml");
        write(&roster, &start.roster)?;
        let mut config: Table = toml::from_str(&start.config).map_err(|e| e.to_string())?;
        set_path(
            &mut config,
            "bots.roster",
            toml::Value::String(slashes(&roster)),
        )?;
        let mut rooms = Rooms {
            children: Vec::new(),
        };
        let mut ports = Vec::new();
        for room in 0..start.rooms {
            let port = u16::try_from(usize::from(self.port) + room * PORTS_PER_ROOM)
                .map_err(|_| "too many rooms for the ports above --port")?;
            // A port still taken would send the players to someone else's room.
            UdpSocket::bind(("0.0.0.0", port)).map_err(|e| format!("UDP port {port}: {e}"))?;
            let seed = i64::try_from(start.seed + room as u64).map_err(|e| e.to_string())?;
            set_path(&mut config, "session.seed", toml::Value::Integer(seed))?;
            let path = dir.join(format!("room{room}.toml"));
            write(&path, &toml::to_string(&config).map_err(|e| e.to_string())?)?;
            let bmf = dir.join(format!("room{room}.bmf"));
            let log = dir.join(format!("room{room}.log"));
            let _ = std::fs::remove_file(&bmf);
            let mut cmd = command(&self.server, &log)?;
            cmd.env("SERVER_CONFIG", &path)
                .env("PORT", port.to_string())
                .env("WEB_PORT", (port + 1).to_string())
                .env("BOT_VALVE", if start.bot_valve { "on" } else { "off" })
                .env("BENCH_MATCHES", "1")
                .env("BENCH_SECS", start.secs.to_string())
                .env("BENCH_HUMANS", start.humans.to_string())
                .env("BENCH_BMF", &bmf)
                .env_remove("BOT_THREADS")
                .env_remove("DEBUG_PORT")
                .env_remove("WEB_CERT")
                .env_remove("WEB_KEY");
            if let Some(threads) = start.bot_threads {
                cmd.env("BOT_THREADS", threads.to_string());
            }
            let child = cmd
                .spawn()
                .map_err(|e| format!("{}: {e}", self.server.display()))?;
            rooms.children.push((child, bmf, log));
            ports.push(port);
        }
        Ok((rooms, ports))
    }
}

/// Wait until every room has written its file, exited, or `limit` passed.
fn wait(rooms: &mut Rooms, limit: Duration) -> Measured {
    let started = Instant::now();
    let mut done: Vec<Option<Room>> = rooms.children.iter().map(|_| None).collect();
    loop {
        for ((child, bmf, log), slot) in rooms.children.iter_mut().zip(&mut done) {
            if slot.is_some() {
                continue;
            }
            // A file still being written does not parse: read it next time.
            let read = std::fs::read_to_string(bmf)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok());
            if let Some(bmf) = read {
                *slot = Some(Room {
                    bmf: Some(bmf),
                    error: None,
                });
                continue;
            }
            let failed = match child.try_wait() {
                Ok(Some(status)) => Some(format!("server exited ({status})")),
                Err(e) => Some(e.to_string()),
                Ok(None) => (started.elapsed() >= limit).then(|| {
                    format!(
                        "no full window after {} s: players missing, or no round played",
                        limit.as_secs()
                    )
                }),
            };
            if let Some(failed) = failed {
                *slot = Some(Room {
                    bmf: None,
                    error: Some(format!("{failed}\n{}", tail(log))),
                });
            }
        }
        if done.iter().all(Option::is_some) {
            return Measured {
                rooms: done.into_iter().flatten().collect(),
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The last lines of a log.
fn tail(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(LOG_TAIL)..].join("\n")
}
