# Citronad

**Citronad** is a multiplayer lightcycle arena game. Riders move
continuously on a 2D arena and leave collidable trails behind them. They boost
by grinding close to trails and survive on a "rubber" buffer that drains while
they face an obstacle and regenerates in open space. Death clears the trail;
humans respawn manually (Space). Rules: `docs/specs/gameplay/mechanics.md`.

## Tech stack

- **Engine:** Bevy 0.20 (the client picks its features by hand and renders the world in 3D with `bevy_pbr`, Z up, sim plane = XY at z = 0; `MinimalPlugins` on the server), `glam` math.
- **Networking:** Lightyear 0.31. Server-authoritative, tick-based, client
  prediction and rollback, state replication. One server, two transports: raw
  UDP for the desktop client (`PORT`, default 5000; unauthenticated,
  unencrypted) and WebTransport for browsers (`WEB_PORT`, default 5001;
  self-signed cert pinned by the `certHash` the server announces).
- **Audio:** `bevy_seedling` (client only; the server and the lab are silent).
- **Client UI:** native `bevy_ui` styled with `bevy_flair` (`.css` stylesheets
  in `crates/client/assets/ui/`, monospace + Lucide icon fonts). `bevy_egui`
  only for dev tools (debug panel, F3 overlay, workbench).
- **Lobby:** `server-manager/` (Bun + Express): servers register and
  heartbeat over HTTP with a per-room bearer token.
- **Other:** `serde` + `postcard` (wire), `tracing` (logs), `metrics` facade
  exported over OTLP by `crates/telemetry`.

## Workspace

Each area has its own `AGENTS.md` (purpose, boundaries, map, tests). Read the
one for the area you work in.

- `crates/shared/` — rules of the game: the sim (120 Hz), spawn, match flow, wire protocol.
- `crates/replay/` — replay files: format, writer, reader, truth recorder, playback into a world and the side-by-side reading of the two tracks.
- `crates/bots/` — the bot brain: one goal steers one planner; difficulty = budget, personality = weights; team rooms are coached.
- `crates/scene/` — scenes, tutorial steps and a room's game tables, read from TOML.
- `crates/game/` — the game as ECS systems for any runner (wasm-safe, no transport).
- `crates/server/` — headless authoritative server: admission, turns, match, bots, lobby announce.
- `crates/client-core/` — shared client foundation: `platform`, `theme`, `settings`, `play`, `look`, `replays` (the replay folder), `ui` (minimal Bevy, desktop + wasm32).
- `crates/client-audio/` — client audio (`bevy_seedling`, sound bank, cues, voices, music director, streamed bed).
- `crates/client-render/` — pure 3D world rendering, smoothing, camera (follow and first-person), soldiers and their tracers, netcode ghosts, fog, look preview and bot-debug gizmos (no `bevy_egui`, no `bevy_ui`).
- `crates/client-session/` — headless client runtime (connection, network, input/outbox, sim, look sync, local game, headless chat, replay recording, stats; desktop + wasm32, no GPU/audio/UI). Used by `client` and `nettest`.
- `crates/client-host/` — desktop-only embedded server hosting (`host`) and match-draft tuning (`draft`); the sole client crate depending on `citronad-server`.
- `crates/client-lobby/` — LAN server scan (`local_scan`), room browser (`browser`), manager accounts & ranked queue (`account`), truth replay download (`replays`), and OTLP client telemetry (`telemetry`); desktop + wasm32.
- `crates/client-ui/` — `bevy_ui` + `bevy_flair` foundation (`shell`, `icons`, `widgets`, `notice`), Arena Command menus (`menu/`), in-game overlays (`overlay/`: `hud`, `round`, `scoreboard`, `death`, `chat`, `nametags`, `sight`, `tutorial`), and egui dev overlays (`dev/`: `perf`, `debug_panel`, `netdebug`); desktop + wasm32 (no 3D rendering, no audio, no server).
- `crates/client-workbench/` — desktop-only optional F10 live-tuning panel (Client, Match, Session, Bots, Audio tabs) and source/TOML savers.
- `crates/client/` — thin desktop (UDP) and browser (wasm32, WebTransport) assembly shell (`main.rs`, `config.rs`, desktop `bench.rs` and `priority.rs`, `assets/`, `examples/export_smoke.rs`).
- `crates/lab/` — headless deterministic runner: scenarios, goldens, bot measurement. How an agent "plays" the game.
- `crates/nettest/` — real server and clients over loopback UDP: the end-to-end netcode tests.
- `crates/telemetry/` — OTLP export and privacy scrub. A leaf crate.
- `crates/perf/` — benchmark, profiling and server capacity driver; runs the programs as child processes.
- `server-manager/` — lobby service: rooms, accounts, tickets, Elo.

## Architecture rules

- **Dependency direction:** `shared` <- `bots` <- `scene` <- `game` <-
  (`server`, `client`, `lab`). `server` and `lab` never know each other.
  `client` uses `server::embedded` on desktop only (the hosted server).
  `replay` depends on `shared` only; `server` and the client crates use it.
  `telemetry` knows no game crate and only binaries install it. `perf` links
  no game crate.
- **Where logic lives:** a rule of the game that holds whoever runs it lives
  down (`shared`, `bots` or `game`) and the runners call it. How one runner
  drives or observes the game (env vars, replication, sessions, traces,
  metrics, TOML files) stays in that runner. Never mirror one runner's logic in
  another: move it down. Lib + bin pairs keep logic in the lib, so `nettest`
  can run the real apps.
- **Determinism:** the sim and the bots use no `rand`, no wall clock and no
  unsorted `HashMap` iteration. Randomness stays outside the predicted state,
  or is seeded.
- **Constants:** gameplay and tuning numbers are named consts: they are the
  defaults. The live values (`SimParams`, `NetParams`, `ArenaSize`) are on the
  replicated Arena; read them there. A new gameplay or tuning number is
  editable from the start (a params field, a `[tuning]` key or a client params
  resource, exposed in the workbench); only structural values stay plain consts.
- **Config vs env:** game settings live in config files, deployment settings
  and secrets in env vars.
- **Logging:** `tracing` only (clippy denies `println!`). `warn!` =
  denied/degraded, `info!` = lifecycle, `debug!` = per-tick noise.
- **Tests:** a test checks behaviour, never a constant's value. Expectations
  derive from the constants (`BASE_SPEED * TICK_SECS`), so a retune breaks only
  the tests whose behaviour it changes. A contract with another program (JS key
  bindings, env defaults) is behaviour.
- **Gameplay rules:** `docs/specs/gameplay/` is normative. A
  rule change is JH's decision, never a side effect of bot or tooling work.
- **Armagetron Advanced** is design inspiration, not a source. It is GPL;
  this repo is Apache-2.0. Take the ideas, never the code.

## Dev loop

Tasks live in the root `justfile` (`just` lists them; a `.env` at the root
feeds every recipe). Add a recipe rather than a script. Details:
`docs/guides/dev.md`.

- `just lint` (fmt check + clippy) is the CI gate: run it before committing.
- Run the narrowest test first (`cargo nextest run -p citronad-shared polyline`),
  the broad suites once at the end. nextest skips doctests: `cargo test --doc`.
- Goldens: `just test-lab`; bless an intended change with `just bless`.
- `just test-net` takes about two minutes and binds real ports: once, alone, at
  the end (`crates/nettest/AGENTS.md`).
- Measure bots with `lab tournament <suite> --quick` on at most half the cores.
- Don't launch the windowed client unless asked: you can't play at game speed.
  Observe the game through the lab and `nettest`.
- Run long builds in the background with their full output; don't pipe cargo
  into `grep`/`tail`.
- "Blocking waiting for file lock": another cargo (often `bacon`) shares
  `target/`. Each worktree has its own `target/`. Create worktrees with
  `just worktree <path> <branch>` (Windows): it seeds `target/` from this
  checkout by hardlinks, so the first build takes seconds, not minutes
  (`docs/guides/dev.md` § Worktrees).
- Line endings are LF except `*.bat`. Edit with the Edit tool, not rewrite scripts.

## Docs

- Specs (`docs/specs/`, all normative): `gameplay/mechanics.md`,
  `gameplay/brake.md`, `gameplay/match.md`, `gameplay/zones.md`,
  `gameplay/soldier.md` (on foot, the raygun), `menu.md`,
  `netcode.md`.
- Specs still to be rewritten (`docs/to_handle/`): `matchmaking-elo.md`,
  `fog.md`, `web.md`, `audio.md`.
- Guides (`docs/guides/`): `run.md` (which commands for which setup; start
  here), `dev.md`, `building.md`, `release.md`. Also `server-manager/README.md`,
  `web/README.md`, `deploy/gce/`, `deploy/telemetry/` (the OTLP relay to
  Grafana Cloud behind `telemetry.citron.ad`).
- Backlogs: `NETWORK.md` (netcode and ops), `TODO.md`.
- `PRIVACY.md` — every field the client's telemetry sends; keep it in step with
  `crates/client-lobby/src/telemetry.rs`.
- Shipped data: `crates/server/config/official.toml` (official server config),
  `crates/scene/rooms/practice.toml` (local practice room),
  `crates/scene/tutorials/basics.toml` (the tutorial), `crates/bots/rosters/`
  (`default.toml` by hand, `ladder.toml` generated),
  `crates/client/assets/models/lightcycle.glb` (generated by `just export-model`
  from `assets/lightcycle_volume.blend`).
- Research, not decided: `EXPLORATION.md`, `BOT-AI-EXPLORATION.md`.
