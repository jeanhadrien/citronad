# Tron Zero (Rust) — Project Overview

Status: updated 2026-11-14.

**Tron Zero** is a multiplayer Lightcycle (Tron-style) arena game. Players ride
continuously-moving lightcycles on a 2D arena, leave
collidable trails behind them, boost by grinding close to *other* riders'
trails, and survive via a "rubber" buffer that drains when stuck facing an
obstacle and regenerates in open space. Death clears the trail; humans respawn
manually (Space). Enter opens the player chat.

## Tech stack

- **Engine/ECS:** Bevy 0.19 (`bevy_ecs`; full `bevy` on the client, `MinimalPlugins` on the server). Math via `glam::Vec2` (`f32` only in sim).
- **Networking:** Lightyear 0.28 — server-authoritative, tick-based, client prediction + rollback, state replication. One server entity carries two transports: **raw UDP** for the desktop client (default `0.0.0.0:5000`, env `PORT`; unauthenticated, unencrypted) and **WebTransport** for browsers (UDP `WEB_PORT`, default 5001; self-signed ECDSA cert pinned by the `certHash` the server announces). Lightyear netcode connect tokens for the UDP path are planned, not wired.
- **Client UI:** a terminal-style character grid (`ratatui` widgets rasterised by `soft_ratatui` with an embedded Terminus font, shown as one Bevy sprite, short `tachyonfx` effects on top; rider name tags are small floating grids; HUD, round bar, tutorial panel, scoreboard, death panel, chat and the menu). `bevy_egui` draws only the dev debug panel, the F3 overlay and the workbench (feature `workbench`, desktop only); server browser via `ehttp`. Plan: `plans/workbench.md` for the live-tuning panel. Rendering is Bevy 2D.
- **Lobby:** the server announces itself over HTTP to `server-manager/` (Bun + Express, in this repo): register, heartbeat, unregister, with a per-room bearer token.
- **Other:** `serde` + `postcard` (wire), `tracing` (never `println!` in `crates/` non-test code; a clippy lint enforces it), `rand` (bot spawns, the client's network simulator, its random first-launch rider look, the entropy of its local practice match (`Draws::Entropy(rand::random)`, spots and bot brains) and the telemetry instance id only, never in the sim), `metrics` facade + OpenTelemetry OTLP/HTTP (`crates/telemetry`).

## Workspace layout

Each area has its own `AGENTS.md` (purpose, boundaries, map, tests). **Read the
one for the area you are about to work in, and keep it current in the same change.**

- **`crates/shared/`** — rules of the game (sim at 120 Hz, spawn, match flow) and wire protocol. Also holds the gameplay-invariant and wire-model summaries.
- **`crates/bots/`** — the bot brain: one planner, difficulty = budget knobs, personality = weight vector, rosters.
- **`crates/scene/`** — scenes: walls and riders (poses, trails, scripts, bot builds) set up on the arena, read from TOML. The lab's scenarios wrap one; so does each tutorial step (`scene::step`, with the shared `Judge`, run by `game::tutorial` and `lab::tutorial`).
- **`crates/game/`** — the game as ECS systems for any runner (wasm-safe, no transport, `rand` or `metrics`): the tick's `GameSet`s, seats, humans, seeded draws, bot driving, the match director and the tutorial director (`game::tutorial`, status as the `TutorialStatus` resource).
- **`crates/server/`** — headless authoritative server: admission, turns, the match runner, bot seats, lobby announce.
- **`crates/telemetry/`** — leaf crate (knows no game crate): resource attributes, privacy scrub, OTLP export of metrics and WARN/ERROR logs: `otlp` (server, native, SDK threads) and `pull` (client, native and wasm, flushed by a Bevy system as OTLP/JSON). Installed only by a binary's `main`. Server: off unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set; client: see `PRIVACY.md`.
- **`crates/client/`** — desktop (UDP) and browser (wasm32, WebTransport) client: connection, input, render, UI.
- **`crates/lab/`** — headless deterministic runner: scenarios, goldens, bot tournaments, tune, ladder. How an agent "plays" the game.
- **`crates/nettest/`** — real server and clients over loopback UDP; the end-to-end netcode tests, and the simulated humans of the benchmarks (`humans`).
- **`crates/perf/`** — the benchmark and profiling driver (`perf`): builds the programs and runs them as child processes; links no game crate.
- **`server-manager/`** — lobby service (Bun/TypeScript): rooms, accounts, tickets, Elo.

Lib + bin pairs keep logic in the lib so `nettest` can run the real apps.

## Architecture rules (cross-cutting; area rules are in the area files)

Code style is enforced by `cargo fmt -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` (workspace lints in `Cargo.toml`, test exemptions in `clippy.toml`, CI on PRs to `main` in `.github/workflows/lint.yml`); run both before committing.

- **Dependency direction:** `shared` <- `bots` <- `scene` <- `game` <- (`server`, `client`), `lab` on `game`; `telemetry` is a leaf used by `server` and `client`, never by `shared`, `bots`, `scene` or `lab`, which only write to the `metrics` facade if anything; `perf` links no game crate (it runs them as processes); `client` knows `shared` and `game` (a local game runs it in the client's own world), and on desktop only `server::embedded` (the hosted server, `host.rs`; never in the wasm build). `shared/` knows nobody (no mention of a runner, even in comments). `server/` and `lab/` are two runners of the same game (the lab runs `game`'s systems: round flow, bot respawns, placements) and never know each other. The test for each piece: is it a rule of the game that holds whoever runs it (rider reset, spawn search, match flow)? Then it lives in `shared/` (or `bots/` for bot logic) and the runners call it. Does it describe how one runner drives or observes the game (env vars, replication, sessions, ranked reports; traces, metrics, seeds, TOML files)? Then it stays in that runner. Never mirror one runner's logic in the other: move it down.
- **Determinism:** the sim and the bots use no `rand`, no wall clock, no unsorted `HashMap` iteration. Randomness stays server-side outside the predicted state, or is seeded.
- **Constants:** gameplay and tuning numbers are named consts, never inlined at call sites. They are the defaults: the live match values (`SimParams`, `NetParams`, `ArenaSize`) are replicated on the Arena, and every reader of a room value takes it from there. A new gameplay or tuning number is editable from the start: a `SimParams`/`NetParams`/room-config field (physics, room), a `[tuning]` key (bots) or a params resource (client), exposed in the workbench; only structural values stay plain consts (`plans/workbench.md` § Decided 2).
- **Logging:** `tracing` only (never `println!` in `crates/` library code). `warn!` = denied/degraded, `info!` = lifecycle, `debug!` = per-tick noise.
- **Tests:** a test checks behaviour, never a constant's value. Expectations derive from the constants (`BASE_SPEED * TICK_SECS`, `GRIND_RANGE * 0.5`, `NetParams::DEFAULT.late_window_ticks * 2`), so a retune breaks only the tests whose behaviour it really changes; no test asserts that a default equals a literal (a contract with another program, such as the JS client's key bindings or env defaults, is behaviour).
- **Gameplay rules:** `docs/specs/core-gameplay-mechanics.md` is normative. A game-rule change is JH's decision, never a side effect of bot or tooling work.

## Dev loops (details in `docs/guides/dev.md`)

Tasks live in the root `justfile` (`just` lists them; Windows recipes run in `pwsh`, and a `.env` at the repo root feeds every recipe through `set dotenv-load`, in any shell). Add a recipe there rather than a new script in `scripts/`; keep a script only when a task needs real logic (`scripts/with-otel.*`), or put the logic in a workspace binary the recipe calls (`crates/perf`).

- `just lint` — `cargo fmt --all -- --check` and clippy `--locked`, the CI gate (`.github/workflows/lint.yml`).
- `just test-sim` (`cargo nextest run -p tron-zero-shared`) — sim core (unit, property, rollback); fast.
- `just test-lab` (`cargo nextest run -p tron-zero-lab`) — mechanics + golden traces; bless intended changes with `just bless` (`LAB_BLESS=1`).
- `just test-net` (`cargo nextest run -p tron-zero-nettest`) — netcode over real UDP (about 1-2 min; serialized by `.config/nextest.toml`).
- `just play [release]` — server + bots + auto-joining client with simulated 20 ms RTT (`TRON_SIM_*`, `TRON_AUTOCONNECT`); server and client export telemetry to the local SigNoz when it is reachable (`scripts/with-otel.*`).
- `just perf <bench> [--only T] [--set k=v] [--with timing]` (`crates/perf`) — a bench file's workload (`crates/perf/benches/`: x matches of a server config, a roster, z simulated humans) played by each target (`lab`, `server`, `client-net`, `client-frame`), release builds, the median of the repeats uploaded to Bencher (`BENCHER_API_KEY`); run directory `target/perf/<run>/` (`docs/guides/dev.md` § Benchmarks).
- `just profile <bench> --with samply|tracy [--only T]` — one run of the same workload under samply (profiling build) or Tracy (feature `tracy`), captures in the run directory, never uploaded (`docs/guides/dev.md` § Profiling).
- `bacon` (`bacon.toml`) — clippy watch loop by default; `bacon server` / `bacon client` restart on save.
- `just dev-cloud [config]` — local server (room from `crates/server/config/dev-cloud.toml` by default) announcing to the Cloud Run manager (`ALLOW_LOOPBACK_ANNOUNCE=1`, so it advertises 127.0.0.1 on a public list).
- `just lobby` (`cd server-manager && bun run dev`) — local lobby on `:3001`.

## Doc map

- `docs/specs/core-gameplay-mechanics.md` — gameplay rules, respect at all times.
- `docs/specs/match-rules.md` — matches of rounds (respawns, end conditions, start condition, scores); no game modes, only `[match]`/`[round]` rules in the server config. Implemented in `shared/src/match_rules.rs` and `crates/game/src/round.rs`.
- `docs/specs/matchmaking-elo.md` — continuous Elo, leaderboard and placement. Implemented in `server-manager/src/rating/`, `results.ts`, `placement.ts`; the server reports eliminations from `crates/server/src/ranked.rs`. Tuning constants live in `rating/config.ts`.
- `docs/specs/netcode-design.md` — implemented netcode contract and measurements.
- `NETWORK.md` — open netcode/ops backlog.
- `docs/guides/run.md` — which commands to start for each way of running the game (local, web, prod lobby, GCP, release); start here.
- `docs/guides/dev.md` — dev loop, env vars, lab, smoke checks. `docs/guides/building.md` — prod builds, ports and env. `docs/guides/release.md` — releases and hosting for friends.
- `server-manager/README.md` — lobby API and Cloud Run deployment.
- `docs/specs/audio.md` — generative audio proposal (not implemented; open questions).
- `docs/specs/fog.md` — fog of war (cone, proximity, Glow, Sparks, ghosts; client-side room option `[fog]`, off in the shipped configs). Visibility query in `shared/src/visibility.rs`, rendering in `crates/client/src/render/fog.rs`.
- `docs/specs/web.md` — browser client and WebTransport decisions; `web/README.md` — build, serve, deploy.
- `deploy/gce/` — game server VM (Container-Optimized OS) on GCP; image via `cloudbuild.server.yaml`.
- `crates/bots/rosters/default.toml` — the bots the server seats (one medium, four hard bots of different personalities, the artist Escher), embedded in the server, written by hand; its `[tuning]` holds the planner's global constants; `bots.roster` in a server config seats another file. `rosters/ladder.toml` — the five-rung difficulty ladder generated by `lab ladder crates/lab/tuning/duel.ladder.toml`.
- `crates/scene/rooms/practice.toml` — the practice room: only the game tables (`scene::room::TABLES`; five 90-second last-standing rounds, the default roster), embedded as `scene::room::PRACTICE` and re-exported as `game::practice::PRACTICE`; the client plays it against the roster's bots with no server (menu "Practice", desktop and browser; `game::practice::begin_practice`). Tuned apart from `official.toml`.
- `crates/scene/tutorials/basics.toml` — the shipped tutorial steps (times in seconds), embedded in the client through `game::tutorial::TUTORIAL`, played as a local game on desktop and in the browser; every step's `solution` (and its `must_fail` near misses) is checked by `cargo nextest run -p tron-zero-lab --test tutorial`.
- `crates/server/config/official.toml` — the official server config (room, match rules: five 90-second last-standing rounds, bots), embedded in the server; `SERVER_CONFIG=path` loads another one. Game settings live in config files, deployment settings and secrets in env vars.
- `EXPLORATION.md` (Armagetron ideas), `BOT-AI-EXPLORATION.md` (bot research) — not committed work.
- `TODO.md` — things to do later, per scope (bot ideas, audio, spectator mode).
- `plans/telemetry.md` — observability plan (OTLP from servers and clients). P1-P4 done: `crates/telemetry`, server figures in `server::stats`, the F3 overlay, client export (`client::telemetry`), `just play` exports to the local SigNoz (`docs/guides/dev.md` § Telemetry).
- `plans/perf.md` — benchmarks and profiling (Bencher history, Tracy spans, samply): implemented in `crates/perf` (status per phase in its Implementation notes; `client-frame` headless not done). Prep: `plans/perf-prep.md` (done: the game part of the server config in `scene::room`, seeded server matches).
- `plans/bot-performance.md` — bot CPU and scale plan (tick atlas, attention-based detail levels, replan on news, 32+ riders); nothing implemented. Background in `docs/explorations/bot-planning-*.md` (not committed work).
- `PRIVACY.md` — every field the client's telemetry sends and what it never sends, how to turn it off; linked from Settings and the web page. Keep it in step with `crates/client/src/telemetry.rs`.
- Terminal-style UI of every client screen (ratatui via soft_ratatui, tachyonfx effects): implemented, phases 0-6 (grid, HUD, in-game panels, menu, name tags, effects, kill feed). Its plan file `plans/menu.md` is no longer in the repo (never found in git history); `crates/client/AGENTS.md` (`tui/`) describes what exists.
- `plans/local-play.md` — the client plays the tutorial and a practice match with no server (`crates/game`, `client::local`, `client::play`): implemented; left: a hand check in the browser, the browser's bot cost with the full roster, the Later items (workbench tabs on a local game, local telemetry, fog in practice, the lab on `game`). Supersedes `plans/extract.md`.
- `plans/local-play-followups.md` — keeping the three runners (server, local play, lab) from drifting: one human-placement helper in `game`, a positive bot marker for replication, symmetry tests for begin/end and leaving a local game, and the lab moved onto `game`'s systems (decided; baselines first, then three steps; F1-F4 and F5 steps C1 and C2, matches and bot driving on `game`, done).
- `plans/workbench.md` — live tuning of game constants from the client (feature `workbench`, F10): client params (P1 done: grid and effects), match physics, room values, bots, tick rate. Normative for that work; phases and sub-plans inside.

# Agent (you)

## Armagetron

[Armagetron Advanced](https://github.com/ArmagetronAd/armagetronad) is design
inspiration for the genre (lightcycles, rubber, grinding), not a parent
codebase and not a source to port. It is GPL-2.0-or-later; this repository is
Apache-2.0. Take the ideas, never the source. Rules of this game live in
`docs/specs/core-gameplay-mechanics.md`.

## Project Development

You may build, run and test the project. Reach for the cheapest tool that
answers the question:

- cargo check — fast compilation check without producing binaries (syntax + type checking)
- cargo clippy — linting (catches errors + idiomatic issues)
- cargo fmt — formatting
- cargo nextest run — `-p tron-zero-shared` for the sim core (fast), `--workspace` for everything; `cargo test --doc` for doctests
- cargo run — headless binaries and tools only (server, harnesses). Run
  long-lived processes in the background and stop them when done. Don't launch
  the windowed client unless asked: you can't play it at game speed.

The user may have `bacon` running; a "Blocking waiting for file lock" message
means you are sharing `target/` with it.

### Test loop

Builds, not edits, dominate iteration time here. Keep the loop tight:

- Run the narrowest test that covers the change first
  (`cargo nextest run -p tron-zero-shared polyline`), and the broad suites once,
  at the end.
- Don't pipe long cargo commands into `grep`/`tail`: it hides progress and
  lock waits, and a command moved to the background shows an empty output
  until it ends. Run long builds in the background with their full output
  and read the summary when they finish.
- `tron-zero-nettest` takes about two minutes and binds real ports: run it
  once, alone, at the end, and never start a second copy while one runs
  (overlapping runs fail spuriously).
- Line endings are LF everywhere except `*.bat` (`.gitattributes`); edit
  with the Edit tool rather than ad-hoc rewrite scripts.
- Measure bots with `lab tournament <suite> --quick` on at most half the
  cores; full suites are for a rare final check. Chase big differences.
- Each git worktree keeps its own `target/` (no shared `CARGO_TARGET_DIR`,
  so parallel worktrees don't wait on one cargo lock). Compiled dependencies
  are shared through sccache (`rustc-wrapper` in the user's
  `~/.cargo/config.toml`, cache capped by the user env var
  `SCCACHE_CACHE_SIZE=100G`), so a new worktree's first build mostly reads
  them from the cache; only the workspace crates compile. `sccache
  --show-stats` shows the hit rate. Parallel agents: only one may run
  `tron-zero-nettest` at a time.
- `target/` grows with stale builds: `cargo sweep --time 8` (cargo-sweep)
  removes artifacts older than 8 days; `cargo clean` wipes everything.

## Generic Rust Development

Below are generic Rust gotchas that can help you. Don't get too caught up in those.

### Gotchas

- Moves are real. A non-Copy value passed anywhere leaves the old binding dead.
- No &mut coexisting with any other reference to the same data.
- String vs &str. String is owned and heap-allocated; &str is borrowed. You cannot return a &str pointing at something you just created.
- ? propagates errors. The type is Result<T, E>, not exceptions.
- No null, no inheritance. Use Option<T>, enums for sum types, traits for polymorphism, composition over inheritance.
- Shadowing is idiomatic. let x = x.trim(); is normal.
- Iterators are lazy. Nothing runs until they are consumed.
- Drop order. Locals drop in reverse declaration order. Struct fields drop in declaration order, not reverse.

### Performance

- Allocations usually dominate over instruction-level tweaks. Pre-allocate (with_capacity), reuse buffers, and avoid format!() in hot paths.
- Do not benchmark debug builds. --release is a different language.
- Vec beats linked lists. Cache locality wins.

### Maintainability

- Encode invariants in types so illegal states are unrepresentable. Prefer newtypes over raw primitives.
- pub sparingly. The default is private; use pub(crate) for internals.
- #[derive] deliberately. Debug almost always, Clone only when you mean it, Copy only for small plain data.
- Traits, not deep hierarchies. Keep them thin and composable (Read / Write).
- Rc<RefCell<_>> everywhere means the ownership model is wrong.
- Unsafe stays small. Isolate it and write the invariants in // SAFETY: comments.