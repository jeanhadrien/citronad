# Citronad

Multiplayer lightcycle arena game (desktop UDP and browser WebTransport). Read the relevant area's `AGENTS.md` (`crates/*/AGENTS.md`, `server-manager/AGENTS.md`) before changing that area.

## Architecture rules

- **Dependency direction:** `shared` <- `bots` <- `scene` <- `game` <- (`server`, client crates, `lab`). `server` and `lab` never know each other. `client-host` (desktop-only) is the sole client crate depending on `server`. `replay` depends on `shared` only at runtime; `telemetry` knows no game crate and only binaries install it; `perf` links no game crate.
- **Where logic lives:** a rule that holds for every runner lives down (`shared`, `bots` or `game`). Runner-specific concerns (env vars, replication, sessions, traces, metrics, TOML I/O) stay in that runner. Never mirror logic across runners. Lib + bin pairs keep logic in the lib so `nettest` can run the real apps.
- **World frame:** 3D world with Z up, sim plane = XY at z = 0.
- **UI and audio split:** player UI uses `bevy_ui` + `bevy_flair`, never `bevy_egui` (dev tools only: debug panel, F3 overlay, netcode overlay, workbench). Audio is client-only; server and lab stay silent.
- **Transports:** desktop uses unauthenticated, unencrypted raw UDP (`PORT`, default 5000); browsers use WebTransport (`WEB_PORT`, default 5001) with a self-signed cert pinned by the `certHash` the server announces.
- **Determinism:** the sim and bots use no `rand`, no wall clock and no unsorted `HashMap` iteration. Randomness stays outside predicted state or is seeded.
- **Constants:** read live room values (`SimParams`, `NetParams`, `ArenaSize`) from the replicated `Arena`, never `constants.rs`. New gameplay or tuning numbers must be editable from the start (a params field, `[tuning]` key, or client `*Params` resource exposed in the workbench); only structural values stay plain consts.
- **Config vs env:** game settings live in config files; deployment settings and secrets live in env vars.
- **Logging:** `tracing` only (`warn!` = denied/degraded, `info!` = lifecycle, `debug!` = per-tick noise).
- **Tests:** assert behaviour, never constant values; derive expectations from constants (`BASE_SPEED * TICK_SECS`) so retuning only breaks tests whose behaviour changed. External contracts (JS key bindings, env defaults) count as behaviour.
- **Normative specs:** `docs/specs/` is normative. A rule change is JH's decision, never a side effect of bot or tooling work.
- **Armagetron Advanced:** design inspiration only, never a code source (GPL vs this repo's Apache-2.0).

## Dev loop

Add a `justfile` recipe rather than a one-off script (`just` lists tasks; root `.env` feeds every recipe).

- `just lint` is the CI gate: run before committing.
- Run the narrowest test first; nextest skips doctests (`cargo test --doc`).
- `just test-net` takes ~2 minutes and binds real ports: run once, alone, at the end.
- Measure bots with `just lab tournament <suite> --quick` on at most half the cores.
- Don't launch the windowed client unless asked; observe the game through `crates/lab/` (headless runner) and `crates/nettest/`.
- Run long builds in the background with full output; don't pipe cargo into `grep`/`tail`.
- "Blocking waiting for file lock" usually means another cargo (often `bacon`) sharing `target/`. On Windows, create worktrees with `just worktree <path> <branch>` to hardlink-seed `target/` instead of rebuilding from scratch.
- Line endings are LF except `*.bat`.

## Docs & generated files

- `docs/specs/` — normative specs (gameplay, menu, netcode, replay); `docs/to_handle/` — unrewritten specs.
- `docs/guides/` — operational guides (`run.md`, `dev.md`, `building.md`, `release.md`); `deploy/telemetry/` documents the OTLP relay to Grafana Cloud behind `telemetry.citron.ad`.
- `PRIVACY.md` — client telemetry disclosure; keep in step with `crates/client-lobby/src/telemetry.rs`.
- `TODO.md` — open backlog.
- Generated files (do not edit by hand): `crates/bots/rosters/ladder.toml`, `crates/client/assets/models/lightcycle.glb` (`just export-model` from `assets/lightcycle_volume.blend`).
