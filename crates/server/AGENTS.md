# `server/` — headless authoritative server

Root rules: `../../AGENTS.md`. Netcode contract: `docs/specs/netcode-design.md`. Matches: `docs/specs/match-rules.md`.

## Purpose

Run the real game: admit links, apply turns, step the sim, run the match,
seat bots, announce to the lobby. Lib + bin: logic stays in the lib so
`nettest` can run the real app.

## Boundaries

- Depends on `shared/`, `bots/`, `scene/` and `telemetry/`. Never on `lab/` or `client/`. The client runs `embedded` (a server on its own thread, local-play rules, no announce/ranked/web): keep it free of process-wide parts (`exit`, signals, env vars, logger, the `metrics` recorder and telemetry export, which only `main.rs` installs).
- The only place with secrets, manager HTTP, admission and ranked reporting.
- Game rules do not live here. If the lab would need the same logic (rider
  reset, spawn inputs, round flow, bot driving), it belongs in `shared/` or
  `bots/` and the server calls it.
- `rand` is allowed here, outside the predicted state (roster bot brain seeds). Tutorial riders take their seeds from the scene, never `rand`.

## Map

- `lib.rs` — `new_app` (paced headless app) and `add_game` (rules, player cap, `add_core`, bots) are the one way to build a server, used by `main.rs` and the hosted server; `add_core` wires Lightyear, the chain `handle_respawns → apply_turn_commands → simulate_players → count_scores → resolve_deaths`, and after it the `Director`: `game::advance_match` (a match) or `tutorial::advance_tutorial`. `main.rs` — telemetry (`telemetry::Telemetry::install` before `LogPlugin`, its log layer through `custom_layer`, `stats::add_publish`, shutdown on every exit path), logging, env, announcer, web, ranked, signals.
- `admission` (hello, capacity), `session` (heartbeat, leave, lease), `turns` (sequenced commands, acks; `TurnRules`, the room's minimum turn interval, stamped on every new rider by `stamp_turn_interval` so it replicates with it; the queue spaces turns by it, rejects `TooSoon` what the late window cannot space, and holds a due turn while the rider's `TurnCooldown` runs), `budget` (per-link abuse limits).
- `systems` (connect/disconnect, arena, respawn queue), `game` (runs `shared::MatchFlow` on every server: scores, placement, bots off while no human is here, replicated `MatchStatus`; respawns ask `game::may_spawn`, which follows the `Respawns` resource `add_core` sets from the director: `ByMatch` or `Never`).
- `tutorial` — the tutorial director: `load` (a `scene::step` file; every step's riders must be placeable), attempts (retire everyone and despawn the last attempt's scene riders, set the step's walls on the replicated `WallSegments`, seat the step's other riders dead (`bot::seat`), countdown, `apply_scene`: every rider where `scene::Scene::place` says with seed `scene::step::SEED`, the player in a new life, bots get their brain, `bot::DriveTick` back to 0; then `scene::step::Judge` fed with the tick's deaths by scene name (copied before `resolve_deaths`), result with everyone retired). Scripted riders: `script_input` before `bot_brain_input`, one-shot inputs as in the lab. Lab and server must play a step the same: `crates/scene/fixtures/riders.toml` is run by both. Walls change only while every rider is retired, followed by the countdown, so no tick (or client re-simulation) sees a wall change under a living rider, a constant replicated `MatchStatus`; status out through `embedded::HostHandle::tutorial`, never on the wire. Hosted only (`HostMode::Tutorial`, loopback, one player).
- `config` — the server config file (room, `[match]` and `[round]` rules incl. the optional `round.turn_interval_secs`, bots, optional `[fog]` replicated as `FogRules` on the status entity, and the optional unchecked `[physics]` (`shared::SimParams`), `[arena]` and `[net]` (`shared::NetParams`) tables; `ServerConfig::tuning` is the room's first `applied`); `config/official.toml` is embedded, `config/local.toml` (`just play`) and `dev-cloud.toml` (`just dev-cloud`) are the local configs.
- `tuning` — live tuning of a room: `MatchTuning` (physics, arena, turn interval, `MatchRulesDraft` in seconds, fog, net), `TuningSource::Cell(TuningCell)` (`Arc<Mutex<TuningState>>`: `pending`, `applied`, `notes`, roster fields reserved), the `Tuning` and `Pending` resources, `poll_tuning` and `apply_pending`, which `advance_match` calls at its end. A proposal applies in a break (`Starting`, `Intermission`, `MatchOver`) with at least `TUNING_HOLD_TICKS` (60) left, when every rider is retired: it writes `SimParams`, `NetParams`, `ArenaSize` (and rebuilds `WallSegments`), the fog, `TurnRules` and every rider's `TurnInterval`, resets `BotMemory`, and logs one `info!` with the changed keys. Match rules wait for `Starting` or `MatchOver`. Never in `Free` or in a round. Nothing is validated; guards only leave `notes`. `add_game` installs a cell and returns it (the hosted server will hand it to the client). The tutorial has no tuning.
- `bot/` — `add_drive` drives every `BotBrain` through `bots::drive` on `DriveTick` (any director; bots treat people and bots alike), with the room's `BotMemory` (`bots::atlas::Memory`, the followed room grid); `add_bots` adds the match's roster: seats the roster named by the config, respawns a dead bot as the same entity on a safe spot (`rand` seeds). `seat` is the bundle of every server-seated rider. Debug overlay. `bot/load.rs`: `BotThreads` (rayon pool for the looks, `BOT_THREADS`, default the cores up to 4; inserted by `main.rs` only, so the embedded host looks in order) and `BotValve` (a moving average of the looking ticks' whole bot time, snapshot and atlas included, with hysteresis and a hold; caps the bots' detail level at Tactical, then Reflex; logged with `info!` on change, exported as `server.bots.level_cap`). `bot_plan` (`stats`) times the whole `drive_with` call.
- `stats` — `ServerStats` (tick work p50/p99/max against `TICK_BUDGET_MS`, overruns, humans/bots/links/unadmitted, link RTT/jitter, per admitted link its loss and, while subscribed, bytes/s (`LinkFigures`), bot planning p99, the period's raw samples), computed once per second by `update_stats` on every server (tick timers in `FixedFirst`/`FixedLast`); `publish` writes it to the `metrics` facade (binary only).
- `figures` — the overlay's server figures: `FiguresSubscription` puts or removes `FiguresSubscriber` on the link (budget `Meter::FigureSubscriptions`), which also counts the link's payload bytes; right after each `update_stats`, every subscribed admitted link gets one `ServerFigures` built from `ServerStats` only. On every server, hosted ones included (`add_core`). `metric::*` and `label::*` hold every metric name and label key; the event counters are `metrics` macros at their hook (admission, turns `note`, `LinkBudget`, `count_scores`, `advance_match`, announce failures, certificate restart).
- `embedded` (`spawn` -> `HostHandle`, the server a client hosts), `look`, `chat` (chat and the kill feed, `broadcast_kills`, before `resolve_deaths` drains the log), `probe`, `web` (WebTransport, certificate rotation), `announce` (manager HTTP), `ranked` and `elimination` (results reporting).

## Rules

- A new `FixedUpdate` system states its order against `simulate_players` with a comment saying why.
- Every message a client can send freely gets a per-link budget in `budget.rs`.
- Metrics: names and label keys only from `stats::metric`/`stats::label`; label values are fixed vocabularies in code, never a player, an address or an unbounded client value (cap it, as `client_protocol` is). A figure the overlay will show goes into `ServerStats` first, and both sinks read it.
- Logging: `warn!` = denied/degraded, `info!` = lifecycle, `debug!` = per-tick noise. Install the log subscriber before reading config.
- Game settings (room, match rules, bots) come from the config file (`SERVER_CONFIG`, else the embedded official one), every key required unless documented optional (the `[physics]`, `[arena]` and `[net]` tables take any value); deployment settings and secrets (ports, advertised host, manager, `RANKED_*`) from env vars. Never put one in the other. Both are read at start; an invalid value stops the server (`main` exits with code 2; the lib only returns `Err`), it never silently runs other rules. Full list: `docs/guides/building.md`.

## Test

- `cargo nextest run -p tron-zero-server` for unit tests (state machines, respawn, budgets).
- `cargo nextest run -p tron-zero-nettest` for anything a client can observe: once, alone, at the end.
- Smoke: run the release server alone for 20 s and read its log (`SERVER_CONFIG=crates/server/config/local.toml` with a short `round.secs` in a copy exercises a full match).
