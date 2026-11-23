//! Simulated humans for benchmarks (`tron_zero_nettest::humans`): `humans
//! --port P --count Z [--roster R] [--rtt-ms MS] [--stop-when FILE] [--bmf
//! PATH]`. With a roster, human i is driven by its build i (cycling); without,
//! the humans idle. Runs until FILE exists, the server is gone, or --secs.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use bevy::prelude::*;
use clap::Parser;
use tron_zero_nettest::humans;

#[derive(Parser)]
#[command(
    name = "humans",
    about = "Headless simulated humans for a running server"
)]
struct Cli {
    /// UDP port of the server on 127.0.0.1
    #[arg(long, default_value_t = 5000)]
    port: u16,
    /// Humans to connect
    #[arg(long, default_value_t = 1)]
    count: usize,
    /// Roster file whose builds drive the humans (default: they idle)
    #[arg(long, value_name = "PATH")]
    roster: Option<PathBuf>,
    /// Simulated round-trip time of each human's link
    #[arg(long, value_name = "MS", default_value_t = 0)]
    rtt_ms: u64,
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
    let specs = humans::specs(cli.count, &builds, cli.rtt_ms);
    info!(count = specs.len(), port = cli.port, "Humans: connecting");
    let record = humans::run(
        &specs,
        cli.port,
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
