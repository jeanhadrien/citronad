# `client/` — desktop and browser client

Root rules: `../../AGENTS.md`. Browser decisions: `docs/specs/web.md`; build and serve: `web/README.md`.

## Purpose

What a player sees and touches: connection, input, prediction of the own
rider, rendering, UI. Desktop (UDP) and browser (wasm32, WebTransport) from the
same code. Lib + bin: logic stays in the lib so `nettest` can run the real app.

## Boundaries

- Depends on `shared/` and `telemetry/` (feature `pull`). On desktop it also uses `server::embedded` (and nothing else of `server/`) for the hosted server; never `bots/` or `lab/`.
- The only place with rendering, `egui`, key bindings and persisted preferences.
- The client decides nothing about the game: it predicts its own rider with the
  shared sim and shows what the server replicates (match status, scores, bots).
- Target splits live in `platform.rs`, `host.rs` and `tutorial.rs` (the server is the only native-only dependency); other modules stay target-neutral.

## Map

- `connection` (lifecycle, readiness, autoconnect, quit), `input/` (keyboard queue: every press kept, one leaves per tick once the predicted `TurnCooldown` is over; `TurnOutbox` redundant delivery), `look` (rider color/shape, sent as `SetLook`).
- `menu`, `settings`, `browser`, `config` (UI, bindings, room list, preferences), `chat`, `account` (manager account, ranked tickets, rating), `local_scan`, `host` (the "Host a server" button: the server on its own thread, stopped at quit), `tutorial` (the "Tutorial" button: a tutorial server on loopback, joined at once, fed the shipped step file or `TRON_TUTORIAL`, never parsed here; shows the server's status and goal area, hides the round bar and death panel; never judges).
- `theme` — design tokens; new UI uses them.
- `render/` — arena, trails, riders, `shape`, `smooth` (render pose), `fx`, `fog` (fog of war: mask + fog camera, only while the server announces `FogRules`; see `docs/specs/fog.md`), `layers`, camera, HUD, `death`, `round` (round bar and banners), `scoreboard` (held Tab, end screen), bot `debug`, `perf` (the F3 performance overlay: `OverlayLevel` off/fps/net/full, saved in preferences, set in Settings; `full` adds the server figures and a frame-time and ping graph; from `net` up the short telemetry session id).
- `stats` — the client figures: `FrameStats` (fps, frame time, p99, hitches; from Bevy's `FrameTimeDiagnosticsPlugin`), `NetStats` (ping, jitter, loss, rollbacks, turn verdicts from `TurnAckState::tally`) and `GraphHistory` (last 240 frame times and pings), each filled once per frame by a system; `RemoteServerStats`, the server's `ServerFigures` as received while subscribed (`sync_figures_subscription`: subscribed exactly while the level is `Full` on a live session, wired by `add_server_figures` from the connection lifecycle). Plain resources, no egui: the overlay only reads them, and a telemetry publisher can read the same ones.
- `telemetry` — client export (`plans/telemetry.md` P4; every field sent: `PRIVACY.md`, keep it in step): `decide` (whether and where: `TRON_TELEMETRY`, `OTEL_EXPORTER_OTLP_ENDPOINT`, debug/release, local page; table in its docs), `start` (before `DefaultPlugins`, for the log layer) and `add_telemetry` (after them: panic hook, page-hide flush, systems in `Last`: toggle, scrub secrets = player name and lobby host, publish, flush), from `main.rs` only; `TelemetryChoice` (Settings toggle, saved), `TelemetryExport`; metric names in `metric::*` (prefix `client.`), label keys in `label::*`; event helpers `connect_ended`, `admitted_after`, `session_ended` called by `connection` (no-ops without a recorder: tests, nettest). `examples/export_smoke.rs` drives it headless against a collector.
- `sim` — latency simulator (`TRON_SIM_*`), the only `rand` user besides the first-launch look.

## Rules

- Fog on means the world is drawn by a second camera and the main camera (the one with egui) draws the fog and the walls on top (`render/fog.rs` header). Anything new that must show through fog draws with `Gizmos<FogGizmos>` (layers 0 and `FOG_LAYER`, so it shows with or without fog: walls, ghosts, bot debug); anything that must be hidden by it stays on the default layer.

- Own rider is `Predicted`; opponents and bots are step-interpolated. Do not add client-side guesses about other riders without a netcode decision (`NETWORK.md`).
- A one-shot player action is a message on a channel, never a `PlayerInput`.
- UI text states what the server said (for example the respawn refusal reason); it does not re-derive game state.
- A figure (frame, network) is computed once, in `stats`, into its resource; displays and exporters read the resource and compute nothing.
- Telemetry: a new metric gets its name in `telemetry::metric`, a fixed label vocabulary (never a player, an address or typed text) and a row in `PRIVACY.md`. Only `main.rs` installs the export.

## Test

- `cargo check -p tron-zero-client` and clippy are the fast loop. Unit tests cover UI state (overlays, panels), not pixels.
- Do not launch the windowed client unless asked: an agent cannot play at game speed. What a client observes is tested through `nettest`.
- The wasm build is checked with `web/build.ps1` / `web/build.sh`. Known gap: the wasm check fails under sccache on Windows (command line too long); say so rather than skip silently.
