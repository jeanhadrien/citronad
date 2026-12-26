//! `perf capacity`: the CPU of full rooms, and how many a machine holds. Every
//! combination of a sweep file (`plan`) runs `rooms` server processes on the
//! server machine (`serve`) and one `humans` process per room on the players'
//! machine (this side); `report` judges them. On one machine the server half
//! runs on a thread of this process, over the same protocol.

mod plan;
mod report;
mod serve;

use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::cargo::{self, Build};
use crate::run::{command, say};
use crate::workload::{absolute, slashes};
use plan::{Combo, Files, Plan};
use report::{Outcome, Status};
use serve::{Agent, Measured, Ready, Start, receive, send};

/// Room 0's UDP port; room i takes the two ports from `port + 2i`.
const ROOM_PORT: u16 = 5600;
/// What the players' processes get to leave and write their figures.
const PLAYERS_EXIT: Duration = Duration::from_secs(60);
/// Longest silence of the server's side: longer than it waits for its rooms.
const REPLY_SLACK_SECS: u64 = 180;

#[derive(Subcommand)]
pub enum Capacity {
    /// Run a sweep and write its table (the players' half; with the repo)
    Run(RunArgs),
    /// Wait on the server machine for a sweep's rooms (no repo, no toolchain)
    Serve(ServeArgs),
}

#[derive(Args)]
pub struct RunArgs {
    /// Sweep file: a name in crates/perf/capacity, or a path to a .toml
    #[arg(default_value = "default")]
    plan: String,
    /// `host:port` of a `perf capacity serve` on the server machine (default:
    /// everything on this machine)
    #[arg(long, value_name = "HOST:PORT")]
    server: Option<String>,
    /// Room 0's UDP port, when everything is on this machine
    #[arg(long, default_value_t = ROOM_PORT)]
    port: u16,
}

#[derive(Args)]
pub struct ServeArgs {
    /// The control address (TCP) the players' machine connects to
    #[arg(long, default_value = "0.0.0.0:7100")]
    listen: String,
    /// The `citronad-server` binary, built from the players' commit
    #[arg(long, value_name = "PATH")]
    server_bin: PathBuf,
    /// Room 0's UDP port; room i takes the two ports from `port + 2i`
    #[arg(long, default_value_t = ROOM_PORT)]
    port: u16,
    /// Where the rooms' files and logs go
    #[arg(long, default_value = "capacity-rooms")]
    dir: PathBuf,
}

pub fn execute(root: &Path, verb: Capacity, stamp: &str) -> Result<(), String> {
    match verb {
        Capacity::Run(args) => run(root, &args, stamp),
        Capacity::Serve(args) => {
            if !args.server_bin.is_file() {
                return Err(format!("{}: no such file", args.server_bin.display()));
            }
            let listener =
                TcpListener::bind(&args.listen).map_err(|e| format!("{}: {e}", args.listen))?;
            say(&format!("capacity: waiting on {}", args.listen));
            Agent {
                server: absolute(&args.server_bin),
                port: args.port,
                dir: args.dir,
            }
            .run(&listener);
            Ok(())
        }
    }
}

fn build(root: &Path, package: &'static str, bin: &'static str) -> Result<PathBuf, String> {
    let build = Build::release(package, bin);
    say(&format!("building: {}", build.command()));
    cargo::build(root, &build)
}

/// The server half on a thread of this process, on loopback.
fn local_agent(root: &Path, port: u16, dir: &Path) -> Result<String, String> {
    let agent = Agent {
        server: build(root, "citronad-server", "citronad-server")?,
        port,
        dir: dir.join("rooms"),
    };
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    std::thread::spawn(move || agent.run(&listener));
    Ok(address.to_string())
}

fn run(root: &Path, args: &RunArgs, stamp: &str) -> Result<(), String> {
    let plan = Plan::load(root, &args.plan)?;
    let combos = plan.combos();
    // Read every combination's files before the first is measured.
    let files = combos
        .iter()
        .map(|c| plan::files(root, &plan, c))
        .collect::<Result<Vec<_>, _>>()?;
    let dir = root.join("target/perf").join(format!("{stamp}-capacity"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let humans = build(root, "citronad-nettest", "humans")?;
    let control = match &args.server {
        Some(address) => address.clone(),
        None => local_agent(root, args.port, &dir)?,
    };
    let address = control
        .to_socket_addrs()
        .map_err(|e| format!("{control}: {e}"))?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| format!("{control}: no IPv4 address"))?;
    let host = match address.ip() {
        ip if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        ip => ip,
    };

    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut cores = 0;
    for (n, (combo, files)) in combos.into_iter().zip(files).enumerate() {
        say(&format!("capacity {}: {combo}", n + 1));
        let combo_dir = dir.join((n + 1).to_string());
        std::fs::create_dir_all(&combo_dir).map_err(|e| format!("{}: {e}", combo_dir.display()))?;
        let players = Players {
            exe: &humans,
            dir: &combo_dir,
            plan: &plan,
            combo: &combo,
            files: &files,
            host,
        };
        let stream = TcpStream::connect(address).map_err(|e| format!("{control}: {e}"))?;
        let outcome = match players.measure(stream, &mut cores) {
            Ok((measured, people)) => report::judge(
                combo.clone(),
                files.humans.is_none(),
                plan.fps,
                &measured.rooms,
                &people,
            ),
            Err(e) => Outcome {
                combo: combo.clone(),
                status: Status::Failed,
                problems: vec![e],
                rooms: Vec::new(),
            },
        };
        for problem in &outcome.problems {
            say(&format!("  failed: {problem}"));
        }
        outcomes.push(outcome);
        // Written as the sweep goes: a long one can be read or cut short.
        write(&dir, &plan, &outcomes, cores)?;
    }
    say(&format!("\n{}", report::table(&outcomes, cores, plan.fps)));
    say(&format!("written to {}", slashes(&dir)));
    match outcomes
        .iter()
        .filter(|o| o.status == Status::Failed)
        .count()
    {
        0 => Ok(()),
        failed => Err(format!("{failed} combination(s) failed")),
    }
}

fn write(dir: &Path, plan: &Plan, outcomes: &[Outcome], cores: usize) -> Result<(), String> {
    let results = json!({
        "server_cores": cores,
        "secs": plan.secs,
        "rtt_ms": plan.rtt_ms,
        "fps": plan.fps,
        "behaviour": plan.behaviour,
        "bot_valve": plan.bot_valve,
        "bot_threads": plan.bot_threads,
        "combinations": outcomes,
    });
    let text = serde_json::to_string_pretty(&results).map_err(|e| e.to_string())?;
    for (name, text) in [
        ("results.json", text),
        ("table.md", report::table(outcomes, cores, plan.fps)),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// The players' processes, killed when dropped.
struct Running(Vec<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Players<'a> {
    exe: &'a Path,
    dir: &'a Path,
    plan: &'a Plan,
    combo: &'a Combo,
    files: &'a Files,
    host: IpAddr,
}

impl Players<'_> {
    /// Have the rooms started, fill them, and collect both sides' figures.
    fn measure(
        &self,
        mut stream: TcpStream,
        cores: &mut usize,
    ) -> Result<(Measured, Vec<Option<Value>>), String> {
        let plan = self.plan;
        let limit = Duration::from_secs(plan.secs * 4 + REPLY_SLACK_SECS);
        stream
            .set_read_timeout(Some(limit))
            .map_err(|e| e.to_string())?;
        let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
        send(
            &mut stream,
            &Start {
                rooms: self.combo.rooms,
                humans: self.combo.humans,
                secs: plan.secs,
                seed: plan.seed,
                bot_valve: plan.bot_valve,
                bot_threads: plan.bot_threads,
                config: self.files.config.clone(),
                roster: self.files.roster.clone(),
            },
        )?;
        let ready: Ready = receive(&mut reader)?;
        *cores = ready.cores;
        if let Some(error) = ready.error {
            return Err(error);
        }

        let stop = self.dir.join("stop");
        let _ = std::fs::remove_file(&stop);
        let roster = self.dir.join("humans.toml");
        if let Some(text) = &self.files.humans {
            std::fs::write(&roster, text).map_err(|e| format!("{}: {e}", roster.display()))?;
        }
        let mut running = Running(Vec::new());
        let mut outputs = Vec::new();
        for (room, port) in ready.ports.iter().enumerate() {
            let bmf = self.dir.join(format!("humans{room}.bmf"));
            let log = self.dir.join(format!("humans{room}.log"));
            let _ = std::fs::remove_file(&bmf);
            let mut cmd = command(self.exe, &log)?;
            cmd.args(["--host", &self.host.to_string()])
                .args(["--port", &port.to_string()])
                .args(["--count", &self.combo.humans.to_string()])
                .args(["--tick-hz", &self.combo.tick_hz.to_string()])
                .args(["--rtt-ms", &plan.rtt_ms.to_string()])
                .args(["--fps", &plan.fps.to_string()])
                .args(["--secs", &limit.as_secs().to_string()])
                .arg("--stop-when")
                .arg(absolute(&stop))
                .arg("--bmf")
                .arg(absolute(&bmf));
            if self.files.humans.is_some() {
                cmd.arg("--roster").arg(absolute(&roster));
            }
            running
                .0
                .push(cmd.spawn().map_err(|e| format!("humans: {e}"))?);
            outputs.push(bmf);
        }

        let measured: Measured = receive(&mut reader)?;
        // The rooms still play: the humans write what they saw of them.
        std::fs::write(&stop, "").map_err(|e| format!("{}: {e}", stop.display()))?;
        let stopped = Instant::now();
        while stopped.elapsed() < PLAYERS_EXIT
            && running
                .0
                .iter_mut()
                .any(|c| matches!(c.try_wait(), Ok(None)))
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(running);
        send(&mut stream, &json!("done"))?;
        // The rooms' ports are free once the server's side hangs up.
        let _ = receive::<Value>(&mut reader);
        let people = outputs
            .iter()
            .map(|path| {
                std::fs::read_to_string(path)
                    .ok()
                    .and_then(|text| serde_json::from_str(&text).ok())
            })
            .collect();
        Ok((measured, people))
    }
}
