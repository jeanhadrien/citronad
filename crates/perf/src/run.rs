//! Running the targets: each program as a child process with its inputs,
//! its output (BMF, log, capture) in the run directory.
//!
//! | target | processes | BMF from |
//! |---|---|---|
//! | `lab` | `citronad-lab match` | the lab |
//! | `server` | the server binary in bench mode + the simulated humans | the server |
//! | `client-net` | the same session | the humans |
//! | `client-frame` | the same session, one human being the real client | the client |

use std::io::Write;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::bench::Bench;
use crate::cargo::Build;
use crate::workload::{Inputs, absolute};

/// The processes of one benchmark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Lab,
    Server,
    ClientNet,
    ClientFrame,
}

impl Target {
    pub const ALL: [Self; 4] = [Self::Lab, Self::Server, Self::ClientNet, Self::ClientFrame];

    pub fn name(self) -> &'static str {
        match self {
            Self::Lab => "lab",
            Self::Server => "server",
            Self::ClientNet => "client-net",
            Self::ClientFrame => "client-frame",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|t| t.name() == text)
            .ok_or_else(|| {
                format!("unknown target {text:?} (lab, server, client-net, client-frame)")
            })
    }
}

/// What is recorded besides the program's own numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instrument {
    /// The bots' per-kernel timers (`bots/timing`, about 8-10% overhead):
    /// lab only, their own benchmark names.
    Timing,
    /// A Tracy capture of each instrumented program (feature `tracy`).
    Tracy,
    /// A samply CPU profile (profiling build: release plus debug info).
    Samply,
}

impl Instrument {
    pub fn name(self) -> &'static str {
        match self {
            Self::Timing => "timing",
            Self::Tracy => "tracy",
            Self::Samply => "samply",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "metrics" => {
                Err("metrics are always recorded; --with adds timing, tracy or samply".into())
            }
            "timing" => Ok(Self::Timing),
            "tracy" => Ok(Self::Tracy),
            "samply" => Ok(Self::Samply),
            _ => Err(format!(
                "unknown instrument {text:?} (timing, tracy, samply)"
            )),
        }
    }
}

/// Env vars a child must not inherit: a run never exports telemetry, never
/// announces, and reads only the settings given here.
const CLEARED_ENV: [&str; 17] = [
    // Set by `cargo run` on perf; Bevy would read the client's assets there.
    "CARGO_MANIFEST_DIR",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
    "MANAGER_URL",
    "RANKED_KEY",
    "RANKED_IDENTITY",
    "ADVERTISED_HOST",
    "ALLOW_LOOPBACK_ANNOUNCE",
    "SERVER_CONFIG",
    "CITRONAD_AUTOCONNECT",
    "CITRONAD_SIM_LATENCY_MS",
    "CITRONAD_SIM_JITTER_MS",
    "CITRONAD_SIM_LOSS_PCT",
    "CITRONAD_TICK_HZ",
    "LAB_SERVER_PATH",
    "CITRONAD_BOT_DEBUG",
];

/// Seconds a run waits for its humans or a capture after the measured program.
const GRACE_SECS: u64 = 30;
/// Extra seconds per round over its length (countdown, breaks), and per run.
const ROUND_SLACK_SECS: u64 = 15;
const RUN_SLACK_SECS: u64 = 120;
/// A server run with no round time limit stops after this long.
const UNLIMITED_RUN_SECS: u64 = 3600;

/// Where the programs are and how they were built.
#[derive(Clone, Debug, Default)]
pub struct Programs {
    pub lab: Option<PathBuf>,
    pub server: Option<PathBuf>,
    pub humans: Option<PathBuf>,
    pub client: Option<PathBuf>,
    /// The build commands, for the manifest.
    pub builds: Vec<String>,
}

/// The builds `targets` need under `instruments`.
pub fn builds(targets: &[Target], instruments: &[Instrument]) -> Vec<(&'static str, Build)> {
    let traced = instruments.contains(&Instrument::Tracy);
    let sampled = instruments.contains(&Instrument::Samply);
    let instrumented = |mut build: Build| {
        if traced {
            build.features.push("tracy".into());
        }
        if sampled {
            build.profile = "profiling";
        }
        build
    };
    let mut out = Vec::new();
    if targets.contains(&Target::Lab) {
        let mut lab = instrumented(Build::release("citronad-lab", "citronad-lab"));
        if instruments.contains(&Instrument::Timing) {
            lab.features.push("timing".into());
        }
        out.push(("lab", lab));
    }
    let session = targets
        .iter()
        .any(|t| matches!(t, Target::Server | Target::ClientNet | Target::ClientFrame));
    if session {
        let server = Build::release("citronad-server", "citronad-server");
        // The server is instrumented when it is what is measured.
        let server = if targets.contains(&Target::Server) {
            instrumented(server)
        } else {
            server
        };
        out.push(("server", server));
        out.push(("humans", Build::release("citronad-nettest", "humans")));
    }
    if targets.contains(&Target::ClientFrame) {
        out.push((
            "client",
            instrumented(Build::release("citronad-client", "citronad-client")),
        ));
    }
    out
}

/// Everything a target run needs.
pub struct Ctx<'a> {
    pub dir: &'a Path,
    pub bench: &'a Bench,
    pub inputs: &'a Inputs,
    pub programs: &'a Programs,
    pub instruments: &'a [Instrument],
    pub targets: &'a [Target],
}

/// One repeat of the session's numbers.
#[derive(Debug, Default)]
pub struct Repeat {
    pub server: Option<Value>,
    pub humans: Option<Value>,
    pub client: Option<Value>,
}

/// Print a line of progress to stderr (this tool's own output).
pub fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "perf: {text}");
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn arg(path: &Path) -> String {
    absolute(path).to_string_lossy().into_owned()
}

/// A child with the cleared env, stdin closed and its output in `log`.
pub(crate) fn command(program: &Path, log: &Path) -> Result<Command, String> {
    let file = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = file
        .try_clone()
        .map_err(|e| format!("{}: {e}", log.display()))?;
    let mut cmd = Command::new(program);
    for var in CLEARED_ENV {
        cmd.env_remove(var);
    }
    cmd.env("CITRONAD_TELEMETRY", "off")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(err);
    Ok(cmd)
}

/// `cmd` run under samply when asked: the profile goes to `capture`, and
/// samply starts in the program's folder (it finds the `.pdb` from there).
fn sampled(cmd: Command, capture: &Path, log: &Path) -> Result<Command, String> {
    let program = PathBuf::from(cmd.get_program());
    let mut wrapped = command(Path::new("samply"), log)?;
    wrapped
        .args(["record", "--save-only", "--no-open", "-o"])
        .arg(arg(capture))
        .arg("--")
        .arg(&program)
        .args(cmd.get_args());
    for (key, value) in cmd.get_envs() {
        match value {
            Some(value) => wrapped.env(key, value),
            None => wrapped.env_remove(key),
        };
    }
    if let Some(dir) = program.parent() {
        wrapped.current_dir(dir);
    }
    Ok(wrapped)
}

/// A Tracy capture into `out`, waiting for the program to appear.
fn start_capture(out: &Path, log: &Path) -> Result<Child, String> {
    let tool = std::env::var_os("TRACY_CAPTURE")
        .map_or_else(|| PathBuf::from("tracy-capture"), PathBuf::from);
    let mut cmd = command(&tool, log)?;
    cmd.args(["-a", "127.0.0.1", "-f", "-o"]).arg(arg(out));
    cmd.spawn().map_err(|e| {
        format!(
            "{}: {e} (set TRACY_CAPTURE to tracy-capture's path)",
            tool.display()
        )
    })
}

/// Wait for `child` up to `limit`; kill it after that. Once `client` has
/// exited, `child` gets only `GRACE_SECS` more: it would wait for a player
/// that left (a closed window) until `limit`.
fn wait(
    child: &mut Child,
    limit: Duration,
    what: &str,
    mut client: Option<&mut Child>,
) -> Result<ExitStatus, String> {
    let started = Instant::now();
    let mut deadline = limit;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("{what}: {e}"))? {
            return Ok(status);
        }
        if let Some(c) = client.as_mut()
            && c.try_wait().map_err(|e| format!("client: {e}"))?.is_some()
        {
            deadline = deadline.min(started.elapsed() + Duration::from_secs(GRACE_SECS));
            client = None;
        }
        if started.elapsed() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if deadline < limit {
                format!("{what}: still running {GRACE_SECS} s after the client exited, killed")
            } else {
                format!("{what}: still running after {} s, killed", limit.as_secs())
            });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A UDP port free on loopback right now.
fn free_port() -> Result<u16, String> {
    let socket = UdpSocket::bind(("127.0.0.1", 0)).map_err(|e| format!("a free port: {e}"))?;
    socket
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("a free port: {e}"))
}

/// Run `cmd` with the instrument wrappers of `ctx`; `name` names the capture.
pub(crate) fn run_measured(
    ctx: &Ctx<'_>,
    mut cmd: Command,
    dir: &Path,
    name: &str,
    log: &Path,
) -> Result<Child, String> {
    if ctx.instruments.contains(&Instrument::Samply) {
        cmd = sampled(cmd, &dir.join(format!("{name}.json.gz")), log)?;
    }
    if ctx.instruments.contains(&Instrument::Tracy) {
        cmd.env("TRACY_NO_EXIT", "1");
    }
    cmd.spawn().map_err(|e| format!("{name}: {e}"))
}

/// What to do about a failed samply recording, if the log says.
fn hint(ctx: &Ctx<'_>, log: &Path) -> &'static str {
    let elevation = ctx.instruments.contains(&Instrument::Samply)
        && std::fs::read_to_string(log).is_ok_and(|text| text.contains("Administrator"));
    if elevation {
        " (samply needs elevation on Windows: accept the UAC prompt, or run from an elevated shell)"
    } else {
        ""
    }
}

/// One repeat of the lab target.
pub fn lab(ctx: &Ctx<'_>, n: u32) -> Result<(Value, Value), String> {
    let exe = ctx.programs.lab.as_ref().ok_or("lab: not built")?;
    let dir = ctx.dir.join("lab");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (bmf, json, log) = (
        dir.join(format!("{n}.bmf")),
        dir.join(format!("{n}.json")),
        dir.join(format!("{n}.log")),
    );
    let mut cmd = command(exe, &log)?;
    cmd.arg("match").arg(arg(&ctx.inputs.config));
    if let Some(humans) = &ctx.inputs.humans {
        cmd.arg("--humans").arg(arg(humans));
    }
    cmd.args(["--idle", &ctx.inputs.idle.to_string()])
        .args(["--matches", &ctx.bench.matches.to_string()])
        .args(["--seed", &ctx.bench.seed.to_string()])
        .args(["--threads", &ctx.bench.lab.threads.to_string()])
        .arg("--bmf")
        .arg(arg(&bmf))
        .arg("--json")
        .arg(arg(&json));
    let capture = ctx
        .instruments
        .contains(&Instrument::Tracy)
        .then(|| {
            start_capture(
                &dir.join(format!("{n}.tracy")),
                &dir.join(format!("{n}.tracy.log")),
            )
        })
        .transpose()?;
    let mut child = run_measured(ctx, cmd, &dir, &n.to_string(), &log)?;
    let status = wait(
        &mut child,
        Duration::from_secs(UNLIMITED_RUN_SECS),
        "lab",
        None,
    )?;
    if let Some(mut capture) = capture {
        let _ = wait(
            &mut capture,
            Duration::from_secs(GRACE_SECS),
            "tracy-capture",
            None,
        );
    }
    if !status.success() {
        return Err(format!(
            "lab failed ({status}), see {}{}",
            log.display(),
            hint(ctx, &log)
        ));
    }
    Ok((read_json(&bmf)?, read_json(&json)?))
}

/// The longest a server run may take.
fn server_limit(ctx: &Ctx<'_>) -> Duration {
    if let Some(secs) = ctx.bench.server.timeout_secs {
        return Duration::from_secs(secs);
    }
    let inputs = ctx.inputs;
    if inputs.round_secs == 0 {
        return Duration::from_secs(UNLIMITED_RUN_SECS);
    }
    let per_match = inputs.rounds.max(1) * (inputs.round_secs + ROUND_SLACK_SECS);
    Duration::from_secs(u64::from(ctx.bench.matches) * per_match + RUN_SLACK_SECS)
}

/// One repeat of the session: the server in bench mode, the simulated
/// humans, and with `frame` the real client as one of them.
pub fn session(ctx: &Ctx<'_>, n: u32, frame: bool) -> Result<Repeat, String> {
    let server_exe = ctx.programs.server.as_ref().ok_or("server: not built")?;
    let humans_exe = ctx.programs.humans.as_ref().ok_or("humans: not built")?;
    let humans = ctx.bench.humans.count;
    if humans == 0 {
        return Err(
            "the server needs at least one human (humans.count), or its bots stay off".into(),
        );
    }
    let dir = ctx.dir.join("server");
    let net_dir = ctx.dir.join("client-net");
    for d in [&dir, &net_dir] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let port = free_port()?;
    let server_bmf = dir.join(format!("{n}.bmf"));
    let server_log = dir.join(format!("{n}.log"));
    let _ = std::fs::remove_file(&server_bmf);
    let mut server = command(server_exe, &server_log)?;
    server
        .env("SERVER_CONFIG", arg(&ctx.inputs.config))
        .env("PORT", port.to_string())
        .env("WEB_PORT", "0")
        .env("BOT_VALVE", "off")
        .env("BOT_THREADS", ctx.bench.server.bot_threads.to_string())
        .env("BENCH_MATCHES", ctx.bench.matches.to_string())
        .env("BENCH_BMF", arg(&server_bmf));
    // The profiler goes on the server when it is a target, else on the
    // client (one Tracy client per capture port).
    let server_measured = ctx.targets.contains(&Target::Server);
    let traced = ctx.instruments.contains(&Instrument::Tracy);
    let capture_dir = if server_measured {
        dir.clone()
    } else {
        ctx.dir.join("client-frame")
    };
    std::fs::create_dir_all(&capture_dir).map_err(|e| format!("{}: {e}", capture_dir.display()))?;
    let capture = (traced && (server_measured || frame))
        .then(|| {
            start_capture(
                &capture_dir.join(format!("{n}.tracy")),
                &capture_dir.join(format!("{n}.tracy.log")),
            )
        })
        .transpose()?;
    let limit = server_limit(ctx);
    let mut server = if server_measured {
        run_measured(ctx, server, &dir, &n.to_string(), &server_log)?
    } else {
        server.spawn().map_err(|e| format!("server: {e}"))?
    };

    // The humans stop when the server's BMF appears (it writes it, then exits).
    let headless = if frame { humans - 1 } else { humans };
    let humans_bmf = net_dir.join(format!("{n}.bmf"));
    let humans_log = net_dir.join(format!("{n}.log"));
    let mut people = None;
    if headless > 0 {
        let mut cmd = command(humans_exe, &humans_log)?;
        cmd.args(["--port", &port.to_string()])
            .args(["--count", &headless.to_string()])
            .args(["--rtt-ms", &ctx.bench.humans.rtt_ms.to_string()])
            .args(["--secs", &(limit.as_secs() + GRACE_SECS).to_string()])
            .arg("--stop-when")
            .arg(arg(&server_bmf))
            .arg("--bmf")
            .arg(arg(&humans_bmf));
        // Their bot brains are built for this rate.
        if let Some(hz) = ctx.inputs.tick_hz {
            cmd.args(["--tick-hz", &hz.to_string()]);
        }
        if let Some(roster) = &ctx.inputs.humans {
            cmd.arg("--roster").arg(arg(roster));
        }
        people = Some(cmd.spawn().map_err(|e| format!("humans: {e}"))?);
    }
    let mut client = None;
    let frame_dir = ctx.dir.join("client-frame");
    let client_bmf = frame_dir.join(format!("{n}.bmf"));
    if frame {
        let mut cmd = crate::frame::command(ctx, port, n, &frame_dir, &client_bmf, &server_bmf)?;
        let log = frame_dir.join(format!("{n}.log"));
        client = Some(if server_measured {
            cmd.spawn().map_err(|e| format!("client: {e}"))?
        } else {
            run_measured(ctx, cmd, &frame_dir, &n.to_string(), &log)?
        });
    }

    let status = wait(&mut server, limit, "server", client.as_mut());
    // Without the server's BMF the humans would ride on until `--secs`.
    let grace = Duration::from_secs(if status.is_ok() { GRACE_SECS } else { 0 });
    let mut problems = Vec::new();
    if let Some(mut people) = people {
        match wait(&mut people, grace, "humans", None) {
            Ok(s) if s.success() => {}
            Ok(s) => problems.push(format!("humans failed ({s}), see {}", humans_log.display())),
            Err(e) => problems.push(e),
        }
    }
    if let Some(mut client) = client
        && let Err(e) = wait(&mut client, Duration::from_secs(GRACE_SECS), "client", None)
    {
        problems.push(e);
    }
    if let Some(mut capture) = capture {
        let _ = wait(
            &mut capture,
            Duration::from_secs(GRACE_SECS),
            "tracy-capture",
            None,
        );
    }
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            return Err(format!(
                "server failed ({s}), see {}{}",
                server_log.display(),
                hint(ctx, &server_log)
            ));
        }
        Err(e) => return Err(format!("{e}, see {}", server_log.display())),
    }
    for problem in &problems {
        say(problem);
    }
    Ok(Repeat {
        server: Some(read_json(&server_bmf)?),
        humans: if headless > 0 {
            read_json(&humans_bmf).ok()
        } else {
            None
        },
        client: if frame {
            read_json(&client_bmf).ok()
        } else {
            None
        },
    })
}
