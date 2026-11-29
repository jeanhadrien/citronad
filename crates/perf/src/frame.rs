//! The `client-frame` target: the real client as one of the humans,
//! windowed, vsync off, joining by itself and idling (then spectating). It
//! records every frame from launch, tagged by view (menu, connecting,
//! riding...), up to `secs` in all: a bench file sets `secs` to cover a whole
//! match. It writes its frame times (`CITRONAD_BENCH_BMF`) when the server's BMF
//! appears (`CITRONAD_BENCH_STOP`) or the session ends. The bench client never
//! opens the menu itself, so `menu` holds at most the frames before the
//! autoconnect closes it.
//!
//! `headless = true` (an offscreen render target of `resolution` instead of a
//! window) is not implemented: a bench file asking for it is refused.

use std::path::Path;
use std::process::Command;

use crate::run::{Ctx, arg};

/// The real client's command towards `127.0.0.1:port`.
pub fn command(
    ctx: &Ctx<'_>,
    port: u16,
    n: u32,
    dir: &Path,
    bmf: &Path,
    stop: &Path,
) -> Result<Command, String> {
    let exe = ctx.programs.client.as_ref().ok_or("client: not built")?;
    let settings = &ctx.bench.client_frame;
    if settings.headless {
        return Err(
            "client-frame: headless = true (offscreen rendering) is not implemented; set client-frame.headless=false"
                .into(),
        );
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(bmf);
    let log = dir.join(format!("{n}.log"));
    let mut cmd = crate::run::command(exe, &log)?;
    let [width, height] = settings.resolution;
    cmd.env("CITRONAD_AUTOCONNECT", format!("127.0.0.1:{port}"))
        .env("CITRONAD_BENCH_BMF", arg(bmf))
        .env("CITRONAD_BENCH_STOP", arg(stop))
        .env("CITRONAD_BENCH_SECS", settings.secs.to_string())
        .env("CITRONAD_BENCH_RESOLUTION", format!("{width}x{height}"))
        // The sounds: the built exe has no `assets/` beside it.
        .env("BEVY_ASSET_ROOT", arg(&crate::root().join("crates/client")));
    if ctx.bench.humans.rtt_ms > 0 {
        cmd.env(
            "CITRONAD_SIM_LATENCY_MS",
            ctx.bench.humans.rtt_ms.to_string(),
        );
    }
    Ok(cmd)
}
