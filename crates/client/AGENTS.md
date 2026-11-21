# `client/` — desktop and browser client

Root rules: `../../AGENTS.md`. Browser decisions: `docs/specs/web.md`; build and serve: `web/README.md`.

## Purpose

What a player sees and touches: connection, input, prediction of the own
rider, rendering, UI. Desktop (UDP) and browser (wasm32, WebTransport) from the
same code. Lib + bin: logic stays in the lib so `nettest` can run the real app.

## Boundaries

- Depends on `shared/` and `telemetry/` (feature `pull`). On desktop it also uses `server::embedded` (and nothing else of `server/`) for the hosted server; never `bots/` or `lab/`.
- The only place with rendering, the terminal UI (`tui/`), `egui` (debug panel, F3 overlay, the workbench), key bindings and persisted preferences.
- The client decides nothing about the game: it predicts its own rider with the
  shared sim and shows what the server replicates (match status, scores, bots).
- Target splits live in `platform.rs`, `host.rs` and `tutorial.rs` (the server is the only native-only dependency); other modules stay target-neutral.

## Map

- `connection` (lifecycle, readiness, autoconnect, quit), `input/` (keyboard queue: every press kept, one leaves per tick once the predicted `TurnCooldown` is over; `TurnOutbox` redundant delivery), `look` (rider color/shape, sent as `SetLook`).
- `settings`, `browser`, `config` (bindings, room list, preferences), `chat` (player lines and the kill feed as system lines in the warn colour, rider names in their color; the scoreboard names too), `account` (manager account, ranked tickets, rating), `local_scan`, `host` (the "Host a server" button: the server on its own thread, stopped at quit), `tutorial` (the "Tutorial" button: a tutorial server on loopback, joined at once, fed the shipped step file or `TRON_TUTORIAL`, never parsed here; shows the server's status and goal area, hides the round bar and death panel; never judges).
- `theme` — design tokens; new UI uses them.
- `tui/` — the terminal-style UI (`plans/menu.md`): `grid` (cell size and grid from the window, pixel to cell, cell rect to camera space), `panel` (a small floating grid with its own image, rasterised by the same `Raster`; the rider name tags in `render/player` are sprites showing one), `raster` (changed cells to RGBA with per-cell alpha, embedded Terminus font in `assets/fonts/`), `widgets` (gauge, text stack, panel, `draw_screen`: the menu list with selection, scroll and hit-boxes), `focus` (rows, the shared selection, key and pointer handling; knows nothing of what a row does), `fx` (`tachyonfx` effects (`wasm` feature: its rng reads the clock) on the frame after the draws, keyed by `Slot`; a draw system starts one with `Effects::start` when its thing appears: screen change, death panel, red rubber, banner, new chat line; all dropped when `FxSettings.enabled` is off), `Tui` (the frame buffer, `TuiSet` stages Begin, Draw, Fx, Raster, the overlay and egui cameras). Everything screen-space is drawn here: HUD gauges and ping badge (`render/hud`), round bar and banners (`render/round`), tutorial panel (`tutorial`), scoreboard (`render/scoreboard`), death panel (`render/death`), chat (`chat`: wrapped to 50 cells, stepped fade) and the menu. Their draw systems are ordered in `main.rs` via their `add_*`: chat, round bar, then HUD gauges, status badge and tutorial panel, scoreboard, death, then the menu (it wipes the frame and dims it).
- `menu` — one system (`menu_frame`) per frame: build the open screen as rows from game state (`build`, one function per `MenuScreen`; each row has a `Cmd` saying what it stands for), feed keys, mouse and touch to `Focus`, resolve the `Act` into a `UiAction`, apply it, rebuild, draw. `menu_controls` (PreUpdate) owns Escape only. Rows are one line each; a screen has pinned head and foot lines and scrolls its rows. The Look preview is Bevy gizmos (`LookGizmos`, overlay layer) drawn over the empty window (`Focus::hole`) the Look screen leaves in the grid. A new screen is a `MenuScreen` variant plus a `build` arm and a resolve arm if it has new row kinds.
- `render/` — arena, trails, riders, `shape`, `smooth` (render pose), `fx`, `fog` (fog of war: mask + fog camera, only while the server announces `FogRules`; see `docs/specs/fog.md`), `layers`, camera, HUD (`RUB`/`SPD` gauges, ping), `death`, `round` (round bar and banners), `scoreboard` (held Tab, end screen), bot `debug`, `perf` (the F3 performance overlay, egui on the camera above the grid: `OverlayLevel` off/fps/net/full, saved in preferences, set in Settings; `full` adds the server figures and a frame-time and ping graph; from `net` up the short telemetry session id).
- `stats` — the client figures: `FrameStats` (fps, frame time, p99, hitches; from Bevy's `FrameTimeDiagnosticsPlugin`), `NetStats` (ping, jitter, loss, rollbacks, turn verdicts from `TurnAckState::tally`) and `GraphHistory` (last 240 frame times and pings), each filled once per frame by a system; `RemoteServerStats`, the server's `ServerFigures` as received while subscribed (`sync_figures_subscription`: subscribed exactly while the level is `Full` on a live session, wired by `add_server_figures` from the connection lifecycle). Plain resources, no egui: the overlay only reads them, and a telemetry publisher can read the same ones.
- `telemetry` — client export (`plans/telemetry.md` P4; every field sent: `PRIVACY.md`, keep it in step): `decide` (whether and where: `TRON_TELEMETRY`, `OTEL_EXPORTER_OTLP_ENDPOINT`, debug/release, local page; table in its docs), `start` (before `DefaultPlugins`, for the log layer) and `add_telemetry` (after them: panic hook, page-hide flush, systems in `Last`: toggle, scrub secrets = player name and lobby host, publish, flush), from `main.rs` only; `TelemetryChoice` (Settings toggle, saved), `TelemetryExport`; metric names in `metric::*` (prefix `client.`), label keys in `label::*`; event helpers `connect_ended`, `admitted_after`, `session_ended` called by `connection` (no-ops without a recorder: tests, nettest). `examples/export_smoke.rs` drives it headless against a collector.
- Params resources (`plans/workbench.md` Category A): a module's tuning numbers as an ordinary `Resource + Reflect + Default` whose `Default` is built from the named consts, inited by the module itself with or without the feature, read like any resource: `GridParams` (`tui/grid`: `MIN_COLS`/`MIN_ROWS`, read by `Grid::fit(win, native, min)` every frame) and `FxParams` (`tui/fx`: the effect durations and glitch/sweep numbers; `Effects` keeps a copy refreshed when it changes, new effects use it). New literals are named consts first; a new group adds a struct plus one `expose` line in `workbench::add_workbench`.
- `workbench/` — feature `workbench` (desktop only, never wasm; `compile_error!` on wasm): F10 egui panel over the params resources. `Workbench::expose::<T>(app, file, fields)` (or `expose_in` with a tab name; `Field::new(name, CONST).range(lo, hi)`, the range is a hint, never a clamp) registers the type and lists it under a tab; `value` (pure reflection: read/write `f32 f64 u16 u32 usize bool` and nested structs by path, export lines), `panel` (the egui window, draws read-only and collects `Action`s applied after). Export is `file: CONST old -> new` lines to the clipboard and an `info!`. `add_workbench` is the only call from `main.rs`. Never draws into the terminal grid.
- `sim` — latency simulator (`TRON_SIM_*`), the only `rand` user besides the first-launch look.

## Rules

- Camera order: fog mask -2, fog scene -1, main 0, terminal UI overlay 1 (layer `tui::OVERLAY_LAYER`), egui 2 (the primary egui context is on its own camera). The two UI cameras are `UiCamera`: every query for the world camera needs `Without<UiCamera>`.
- New UI draws into the terminal grid (`tui::Tui`, a draw system `in_set(TuiSet::Draw)` calling a pure `draw_*` on a `Buffer`), never egui (which only draws the dev debug panel, the F3 overlay and the workbench).
- Menu input: the selection moves on hover only when the cursor moved. The key that ends a rebind capture belongs to the capture (`Memory::capturing`). Do not use `Modifier::REVERSED` for a selection: invert with explicit colours. Draw systems that paint the same cells must be ordered. Cell background sets alpha: `Reset` transparent, `Color::Black` (`tui::raster::BACKING`) translucent box for in-game text, `Rgb` opaque.
- Fog on means the world is drawn by a second camera and the main camera draws the fog and the walls on top (`render/fog.rs` header). Anything new that must show through fog draws with `Gizmos<FogGizmos>` (layers 0 and `FOG_LAYER`, so it shows with or without fog: walls, ghosts, bot debug); anything that must be hidden by it stays on the default layer.

- Own rider is `Predicted`; opponents and bots are step-interpolated. Do not add client-side guesses about other riders without a netcode decision (`NETWORK.md`).
- A one-shot player action is a message on a channel, never a `PlayerInput`.
- UI text states what the server said (for example the respawn refusal reason); it does not re-derive game state.
- A figure (frame, network) is computed once, in `stats`, into its resource; displays and exporters read the resource and compute nothing.
- Telemetry: a new metric gets its name in `telemetry::metric`, a fixed label vocabulary (never a player, an address or typed text) and a row in `PRIVACY.md`. Only `main.rs` installs the export.

## Test

- `cargo check -p tron-zero-client` and clippy are the fast loop. Unit tests cover UI state (overlays, panels), not pixels.
- Do not launch the windowed client unless asked: an agent cannot play at game speed. What a client observes is tested through `nettest`.
- The wasm build is checked with `web/build.ps1` / `web/build.sh`. Known gap: the wasm check fails under sccache on Windows (command line too long); say so rather than skip silently.
