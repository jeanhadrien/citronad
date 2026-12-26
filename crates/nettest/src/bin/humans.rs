//! Simulated humans for benchmarks (`citronad_nettest::humans`): `humans
//! [--host H] --port P --count Z [--tick-hz HZ] [--roster R] [--rtt-ms MS]
//! [--fps N] [--stop-when FILE] [--bmf PATH]`. With a roster, human i is driven by its build i (cycling); without,
//! the humans idle. Runs until FILE exists, the server is gone, or --secs.

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use bevy::prelude::*;
use citronad_nettest::humans;
use clap::Parser;

#[derive(Parser)]
#[command(
    name = "humans",
    about = "Headless simulated humans for a running server"
)]
struct Cli {
    /// The server's address or name (IPv4)
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    /// UDP port of the server
    #[arg(long, default_value_t = 5000)]
    port: u16,
    /// Ticks per second of the server's session
    #[arg(long, value_name = "HZ", default_value_t = shared::TICK_HZ)]
    tick_hz: f64,
    /// Humans to connect
    #[arg(long, default_value_t = 1)]
    count: usize,
    /// Roster file whose builds drive the humans (default: they idle)
    #[arg(long, value_name = "PATH")]
    roster: Option<PathBuf>,
    /// Simulated round-trip time of each human's link
    #[arg(long, value_name = "MS", default_value_t = 0)]
    rtt_ms: u64,
    /// Frames per second of each client, spread over the frame (default: unpaced)
    #[arg(long, value_name = "FPS", value_parser = clap::value_parser!(u32).range(1..=1000))]
    fps: Option<u32>,
    /// Stop once this file exists
    #[arg(long, value_name = "FILE")]
    stop_when: Option<PathBuf>,
    /// Stop after this many seconds at most
    #[arg(long, default_value_t = 3600)]
    secs: u64,
    /// Write the measurements as Bencher Metric Format to PATH
    #[arg(long, value_name = "PATH")]
    bmf: Option<PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // The clients' own logs (connection lifecycle, warnings) to stderr.
    let _ = tracing_subscriber_init();
    let builds = match &cli.roster {
        Some(path) => match bots::roster::load(path) {
            Ok(builds) => builds,
            Err(e) => {
                error!("humans: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => Vec::new(),
    };
    let Some(server) = resolve(&cli.host, cli.port) else {
        error!("humans: no IPv4 address for {:?}", cli.host);
        return ExitCode::FAILURE;
    };
    if shared::TickRate::new(cli.tick_hz).is_none() {
        error!("humans: {} is not a tick rate", cli.tick_hz);
        return ExitCode::FAILURE;
    }
    let specs = humans::specs(cli.count, &builds, cli.rtt_ms);
    info!(count = specs.len(), %server, "Humans: connecting");
    let record = humans::run(
        &specs,
        server,
        cli.tick_hz,
        cli.fps.map(f64::from),
        cli.stop_when.as_deref(),
        Duration::from_secs(cli.secs),
    );
    info!(
        frames = record.frame_nanos.len(),
        rollbacks = record.rollbacks,
        "Humans: done"
    );
    if let Some(path) = &cli.bmf
        && let Err(e) = humans::write_bmf(&record, path)
    {
        error!("humans: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// The client's sockets are IPv4.
fn resolve(host: &str, port: u16) -> Option<SocketAddr> {
    (host, port)
        .to_socket_addrs()
        .ok()?
        .find(SocketAddr::is_ipv4)
}

/// A plain stderr subscriber at `info` (`RUST_LOG` overrides).
fn tracing_subscriber_init() -> Result<(), ()> {
    bevy::log::tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            bevy::log::tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| bevy::log::tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init()
        .map_err(|_| ())
}
