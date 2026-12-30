# `server/` — headless authoritative server

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative). Matches: `docs/specs/gameplay/match.md`, `docs/specs/gameplay/zones.md`. Env and ports: `docs/guides/building.md`.

## Boundaries

- Never depends on `lab/` or `client/`.
- Game rules do not live here. Logic another runner would need goes to
  `shared/`, `bots/` or `game/`, and the server calls it.
- A mode (`mode = ...`) is untrusted code, sandboxed by `script/`, loaded at
  start; a failure to load refuses to start. It may play no match: anything
  here that needs `MatchState` must tolerate its absence.
- The only place with server secrets, admission and ranked reporting.
- `add_game` is the one way to build a server, for `main.rs` and `embedded`.
- `embedded` is the server a desktop client hosts on its own thread: keep it
  free of process-wide parts (`exit`, signals, env vars, logger, `metrics`
  recorder, telemetry export). Only `main.rs` installs those; `standalone`
  (default, disabled by `client-host`) gates `webtransport`, `telemetry` and `ctrlc`.
- `rand` is allowed outside the predicted state, and only through `game::Draws`
  for the draws a seeded match replays. `LifeGeneration` stays `rand`.

## Rules

- A new `FixedUpdate` system joins a `game::GameSet` and a comment says why that set.
- Every message a client can send freely gets a per-link budget in `budget.rs`.
- **Replication** of non-humans keys on the positive `Seated` marker, never on
  the absence of `Human`.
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
  dropped; `max_lead_ticks` above it only gets a workbench hint
  (`client-host/src/draft.rs`).
- Metrics: names and label keys only from `stats::metric`/`stats::label`. Label
  values are fixed vocabularies, never a player, an address or an unbounded
  client value. A figure the overlay shows goes into `ServerStats` first, and
  both sinks read it.
- Install the log subscriber before reading config.
- Game settings come from the config file (`SERVER_CONFIG`, else the embedded
  `config/official.toml`), deployment settings and secrets from env vars. The
  game's keys only override the mode (header of `config.rs`). An
  invalid value stops the server (`main` exits with code 2; the lib only
  returns `Err`); it never runs other rules.
- Live tuning applies only in a `Break` with every rider retired, followed by
  a countdown long enough to replicate it. Nothing is validated; guards only
  leave notes.

## Test

- `cargo nextest run -p citronad-server` for unit tests.
- Anything a client can observe: `cargo nextest run -p citronad-nettest`, once, alone, at the end.
- Smoke: run the release server alone for 20 s and read its log; a copy of
  `config/local.toml` with a short `round.secs` exercises a full match.
