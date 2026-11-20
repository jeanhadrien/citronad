# `client/` — desktop and browser client

Root rules: `../../AGENTS.md`. Browser decisions: `docs/specs/web.md`; build and serve: `web/README.md`.

## Purpose

What a player sees and touches: connection, input, prediction of the own
rider, rendering, UI. Desktop (UDP) and browser (wasm32, WebTransport) from the
same code. Lib + bin: logic stays in the lib so `nettest` can run the real app.

## Boundaries

- Depends on `shared/`. On desktop it also uses `server::embedded` (and nothing else of `server/`) for the hosted server; never `bots/` or `lab/`.
- The only place with rendering, the terminal UI (`tui/`), `egui`, key bindings and persisted preferences.
- The client decides nothing about the game: it predicts its own rider with the
  shared sim and shows what the server replicates (match status, scores, bots).
- Target splits live in `platform.rs`, `host.rs` and `tutorial.rs` (the server is the only native-only dependency); other modules stay target-neutral.

## Map

- `connection` (lifecycle, readiness, autoconnect, quit), `input/` (keyboard queue, `TurnOutbox` redundant delivery), `look` (rider color/shape, sent as `SetLook`).
- `menu`, `settings`, `browser`, `config` (UI, bindings, room list, preferences), `chat`, `account` (manager account, ranked tickets, rating), `local_scan`, `host` (the "Host a server" button: the server on its own thread, stopped at quit), `tutorial` (the "Tutorial" button: a tutorial server on loopback, joined at once, fed the shipped step file or `TRON_TUTORIAL`, never parsed here; shows the server's status and goal area, hides the round bar and death panel; never judges).
- `theme` — design tokens; new UI uses them.
- `tui/` — the terminal-style UI (`plans/menu.md`): `grid` (cell size and grid from the window), `raster` (changed cells to RGBA with per-cell alpha, embedded Terminus font in `assets/fonts/`), `widgets` (gauge, text stack, panel), `Tui` (the frame buffer, `TuiSet` stages, the overlay and egui cameras). Drawn so far: HUD gauges and ping badge (`render/hud`), round bar and banners (`render/round`), tutorial panel (`tutorial`), scoreboard (`render/scoreboard`), death panel (`render/death`), chat (`chat`: wrapped to 50 cells, stepped fade). Their draw systems are ordered in `main.rs` via their `add_*`: chat, then round bar, scoreboard, death. The menu is still egui until its phase.
- `render/` — arena, trails, riders, `shape`, `smooth` (render pose), `fx`, `fog` (fog of war: mask + fog camera, only while the server announces `FogRules`; see `docs/specs/fog.md`), `layers`, camera, HUD (`RUB`/`SPD` gauges, ping), `death`, `round` (round bar and banners), `scoreboard` (held Tab, end screen), bot `debug`.
- `sim` — latency simulator (`TRON_SIM_*`), the only `rand` user besides the first-launch look.

## Rules

- Camera order: fog mask -2, fog scene -1, main 0, terminal UI overlay 1 (layer `tui::OVERLAY_LAYER`), egui 2 (the primary egui context is on its own camera). The two UI cameras are `UiCamera`: every query for the world camera needs `Without<UiCamera>`.
- New UI draws into the terminal grid (`tui::Tui`, a draw system `in_set(TuiSet::Draw)` calling a pure `draw_*` on a `Buffer`), never egui. Draw systems that paint the same cells must be ordered. Cell background sets alpha: `Reset` transparent, `Color::Black` (`tui::raster::BACKING`) translucent box for in-game text, `Rgb` opaque.
- Fog on means the world is drawn by a second camera and the main camera draws the fog and the walls on top (`render/fog.rs` header). Anything new that must show through fog draws with `Gizmos<FogGizmos>` (layers 0 and `FOG_LAYER`, so it shows with or without fog: walls, ghosts, bot debug); anything that must be hidden by it stays on the default layer.

- Own rider is `Predicted`; opponents and bots are step-interpolated. Do not add client-side guesses about other riders without a netcode decision (`NETWORK.md`).
- A one-shot player action is a message on a channel, never a `PlayerInput`.
- UI text states what the server said (for example the respawn refusal reason); it does not re-derive game state.

## Test

- `cargo check -p tron-zero-client` and clippy are the fast loop. Unit tests cover UI state (overlays, panels), not pixels.
- Do not launch the windowed client unless asked: an agent cannot play at game speed. What a client observes is tested through `nettest`.
- The wasm build is checked with `web/build.ps1` / `web/build.sh`. Known gap: the wasm check fails under sccache on Windows (command line too long); say so rather than skip silently.
