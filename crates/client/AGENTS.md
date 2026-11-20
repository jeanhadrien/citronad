# `client/` — desktop and browser client

Root rules: `../../AGENTS.md`. Browser decisions: `docs/specs/web.md`; build and serve: `web/README.md`.

## Purpose

What a player sees and touches: connection, input, prediction of the own
rider, rendering, UI. Desktop (UDP) and browser (wasm32, WebTransport) from the
same code. Lib + bin: logic stays in the lib so `nettest` can run the real app.

## Boundaries

- Depends on `shared/`. On desktop it also uses `server::embedded` (and nothing else of `server/`) for the hosted server; never `bots/` or `lab/`.
- The only place with rendering, the terminal UI (`tui/`), `egui` (debug panel), key bindings and persisted preferences.
- The client decides nothing about the game: it predicts its own rider with the
  shared sim and shows what the server replicates (match status, scores, bots).
- Target splits live in `platform.rs`, `host.rs` and `tutorial.rs` (the server is the only native-only dependency); other modules stay target-neutral.

## Map

- `connection` (lifecycle, readiness, autoconnect, quit), `input/` (keyboard queue, `TurnOutbox` redundant delivery), `look` (rider color/shape, sent as `SetLook`).
- `settings`, `browser`, `config` (bindings, room list, preferences), `chat` (player lines and the kill feed as system lines in the warn colour), `account` (manager account, ranked tickets, rating), `local_scan`, `host` (the "Host a server" button: the server on its own thread, stopped at quit), `tutorial` (the "Tutorial" button: a tutorial server on loopback, joined at once, fed the shipped step file or `TRON_TUTORIAL`, never parsed here; shows the server's status and goal area, hides the round bar and death panel; never judges).
- `theme` — design tokens; new UI uses them.
- `tui/` — the terminal-style UI (`plans/menu.md`): `grid` (cell size and grid from the window, pixel to cell, cell rect to camera space), `panel` (a small floating grid with its own image, rasterised by the same `Raster`; the rider name tags in `render/player` are sprites showing one), `raster` (changed cells to RGBA with per-cell alpha, embedded Terminus font in `assets/fonts/`), `widgets` (gauge, text stack, panel, `draw_screen`: the menu list with selection, scroll and hit-boxes), `focus` (rows, the shared selection, key and pointer handling; knows nothing of what a row does), `fx` (`tachyonfx` effects (`wasm` feature: its rng reads the clock) on the frame after the draws, keyed by `Slot`; a draw system starts one with `Effects::start` when its thing appears: screen change, death panel, red rubber, banner, new chat line; all dropped when `FxSettings.enabled` is off), `Tui` (the frame buffer, `TuiSet` stages Begin, Draw, Fx, Raster, the overlay and egui cameras). Everything screen-space is drawn here: HUD gauges and ping badge (`render/hud`), round bar and banners (`render/round`), tutorial panel (`tutorial`), scoreboard (`render/scoreboard`), death panel (`render/death`), chat (`chat`: wrapped to 50 cells, stepped fade) and the menu. Their draw systems are ordered in `main.rs` via their `add_*`: chat, round bar, then HUD gauges, status badge and tutorial panel, scoreboard, death, then the menu (it wipes the frame and dims it).
- `menu` — one system (`menu_frame`) per frame: build the open screen as rows from game state (`build`, one function per `MenuScreen`; each row has a `Cmd` saying what it stands for), feed keys, mouse and touch to `Focus`, resolve the `Act` into a `UiAction`, apply it, rebuild, draw. `menu_controls` (PreUpdate) owns Escape only. Rows are one line each; a screen has pinned head and foot lines and scrolls its rows. The Look preview is Bevy gizmos (`LookGizmos`, overlay layer) drawn over the empty window (`Focus::hole`) the Look screen leaves in the grid. A new screen is a `MenuScreen` variant plus a `build` arm and a resolve arm if it has new row kinds.
- `render/` — arena, trails, riders, `shape`, `smooth` (render pose), `fx`, `fog` (fog of war: mask + fog camera, only while the server announces `FogRules`; see `docs/specs/fog.md`), `layers`, camera, HUD (`RUB`/`SPD` gauges, ping), `death`, `round` (round bar and banners), `scoreboard` (held Tab, end screen), bot `debug`.
- `sim` — latency simulator (`TRON_SIM_*`), the only `rand` user besides the first-launch look.

## Rules

- Camera order: fog mask -2, fog scene -1, main 0, terminal UI overlay 1 (layer `tui::OVERLAY_LAYER`), egui 2 (the primary egui context is on its own camera). The two UI cameras are `UiCamera`: every query for the world camera needs `Without<UiCamera>`.
- New UI draws into the terminal grid (`tui::Tui`, a draw system `in_set(TuiSet::Draw)` calling a pure `draw_*` on a `Buffer`), never egui (which only draws the dev debug panel).
- Menu input: the selection moves on hover only when the cursor moved. The key that ends a rebind capture belongs to the capture (`Memory::capturing`). Do not use `Modifier::REVERSED` for a selection: invert with explicit colours. Draw systems that paint the same cells must be ordered. Cell background sets alpha: `Reset` transparent, `Color::Black` (`tui::raster::BACKING`) translucent box for in-game text, `Rgb` opaque.
- Fog on means the world is drawn by a second camera and the main camera draws the fog and the walls on top (`render/fog.rs` header). Anything new that must show through fog draws with `Gizmos<FogGizmos>` (layers 0 and `FOG_LAYER`, so it shows with or without fog: walls, ghosts, bot debug); anything that must be hidden by it stays on the default layer.

- Own rider is `Predicted`; opponents and bots are step-interpolated. Do not add client-side guesses about other riders without a netcode decision (`NETWORK.md`).
- A one-shot player action is a message on a channel, never a `PlayerInput`.
- UI text states what the server said (for example the respawn refusal reason); it does not re-derive game state.

## Test

- `cargo check -p tron-zero-client` and clippy are the fast loop. Unit tests cover UI state (overlays, panels), not pixels.
- Do not launch the windowed client unless asked: an agent cannot play at game speed. What a client observes is tested through `nettest`.
- The wasm build is checked with `web/build.ps1` / `web/build.sh`. Known gap: the wasm check fails under sccache on Windows (command line too long); say so rather than skip silently.
