# `server/` — headless authoritative server

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative). Measurements and open work: `NETWORK.md`. Matches: `docs/specs/gameplay/match.md`, `zones.md`. Env and ports: `docs/guides/building.md`.

## Purpose

Run the real game online: admit links, apply turns, step the sim, run the
match, seat bots, announce to the lobby, report ranked results.

## Boundaries

- Depends on `shared/`, `bots/`, `scene/`, `game/` and `telemetry/`. Never on `lab/` or `client/`.
- Game rules do not live here. Logic another runner would need goes to
  `shared/`, `bots/` or `game/`, and the server calls it.
- The only place with secrets, manager HTTP, admission and ranked reporting.
- `embedded` is the server a desktop client hosts on its own thread: keep it
  free of process-wide parts (`exit`, signals, env vars, logger, `metrics`
  recorder, telemetry export). Only `main.rs` installs those.
- `rand` is allowed outside the predicted state, and only through `game::Draws`
  for the draws a seeded match replays. `LifeGeneration` stays `rand`.

## Map

- `lib.rs` — `new_app` (its runner wakes once per fixed tick, `run_per_tick`) and `add_game`, the one way to build a server (`main.rs` and `embedded`); `add_core` places each system in a `game::GameSet`.
- `main.rs` — telemetry, logging, env, announcer, web, ranked, signals.
- `admission`, `session`, `turns` (sequenced commands, acks; timing from the Arena's `NetParams`), `budget` (per-link abuse limits).
- `replicate` — observers adding the network to what `game` spawns (keyed on `Seated` players and their riders, never on the absence of `Human`; the status entity and zones) and the per-link visibility filters of a rider's components (`Drive` owner only; `Grinding`/`Braking`/`SpeedMult` everyone but the owner). A soldier is predicted by its owner, interpolated for the rest.
- `shots` — a soldier's `FireShot` into the sim's `ShotOrders` (none during a countdown), and the sim's `ShotLog` out as `ShotFired`.
- `systems` — connect/disconnect, arena, the respawn queue. `game` — match counters only.
- `replay` — records each match (`citronad-replay`) and hands the file to a `ReplaySink`: the manager uploader (`main.rs`) or the host's own store (`embedded`). `[replay]` in the config.
- `config` — the server config file: game tables through `scene::room::GameConfig`, the server's own tables (`[server]`, `[session]`, `[net]`, `[fog]`) from the rest. `config/official.toml` is embedded; `local.toml` (`just play`) and `dev-cloud.toml` (`just dev-cloud`) are local.
- `tuning` — live tuning of a room (physics, arena, net, rules, fog), applied at a break. `roster` — roster swap at a break, `roster_changes`.
- `bot/` — what the server adds to `game::bot`: cost recording, `BotThreads` (`BOT_THREADS`), `BOT_VALVE`, `CITRONAD_BOT_DEBUG`, `fill` (only the bots the humans need, `[server] min_riders`).
- `seed` — seeded server matches (`[session] seed`), the `seed::replay` test.
- `stats` (`ServerStats`, once per second, anomaly ring & `WARN` logs), `figures` (`LinkTraffic` on every admitted link, overlay figures for `FiguresSubscriber`), `debug_http` (`DEBUG_PORT`, localhost `/debug/stats`), `bench` (`BENCH_MATCHES`, `BENCH_BMF`, `BENCH_HUMANS`, `BENCH_SECS`; `crates/perf`) with `cpu` (process CPU).
- `embedded` (`HostHandle`; `HostMode::Preset` hosts a shipped room's game tables), `look`, `chat` (chat and kill feed), `probe`, `web` (WebTransport, cert rotation), `announce` (manager HTTP), `ranked`, `elimination`.

## Rules

- A new `FixedUpdate` system joins a `game::GameSet` and a comment says why that set.
- Every message a client can send freely gets a per-link budget in `budget.rs`.
- **One Lightyear server entity** for both transports: `Replicate::to_clients`,
  the prediction/interpolation targets and native input resolve through a
  single started `Server`. WebTransport sessions join it as `LinkOf` children;
  `web.rs` opens its own listener so a failure never takes UDP down.
- **Message receivers:** Lightyear clears them in `Last`, even on frames with
  no fixed tick. Drain after `MessageSystems::Receive` in `PreUpdate` into a
  queue that `FixedUpdate` reads.
- **Visibility:** Lightyear computes a link's Predicted/Interpolated/Controlled
  bits only once it has a `ReplicationSender`; admission refreshes
  `ClientVisibility`, or a late-admitted link sees another rider as its own.
  Replicon still authorizes every connected link (Lightyear's `AuthMethod::None`),
  so unadmitted links receive empty per-tick mutate heartbeats (no world state);
  clients must wait for replicon `ClientState::Disconnected` before re-dialling.
- **A human's two entities:** the player and its rider both carry
  `ControlledBy` (the link's seat, its disconnect lifetime); only the rider is
  predicted and takes input. Despawning the player despawns its rider.
- **Native turns:** Lightyear repeats a human's last native input when none
  arrived; the server overwrites every human's turn each tick (turns come only
  from `TurnCommand`s). The brake keeps the repeat.
- Native inputs beyond Lightyear's 64-tick lookahead (a private const) are
  dropped; `max_lead_ticks` above it only gets a workbench hint.
- Metrics: names and label keys only from `stats::metric`/`stats::label`. Label
  values are fixed vocabularies, never a player, an address or an unbounded
  client value. A figure the overlay shows goes into `ServerStats` first, and
  both sinks read it.
- Install the log subscriber before reading config.
- Game settings come from the config file (`SERVER_CONFIG`, else the embedded
  official one), deployment settings and secrets from env vars. Every key is
  required unless documented optional. An invalid value stops the server
  (`main` exits with code 2; the lib only returns `Err`); it never runs other rules.
- Live tuning applies only in a `Break` with every rider retired, followed by
  a countdown long enough to replicate it. Nothing is validated; guards only
  leave notes.

## Test

- `cargo nextest run -p citronad-server` for unit tests (state machines, respawn, budgets, seeded replay).
- Anything a client can observe: `cargo nextest run -p citronad-nettest`, once, alone, at the end.
- Smoke: run the release server alone for 20 s and read its log; a copy of
  `config/local.toml` with a short `round.secs` exercises a full match.
