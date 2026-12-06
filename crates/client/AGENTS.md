# `client/` — desktop and browser client

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative). Browser decisions: `docs/to_handle/web.md`; build and serve: `web/README.md`. Telemetry fields: `PRIVACY.md`.

## Purpose

What a player sees and touches: connection, input, prediction of the own
rider, rendering, UI. Desktop (UDP) and browser (wasm32, WebTransport) from the
same code. It also plays the tutorial and a practice match as a local game
(`game` in the client's own world, no server).

## Boundaries

- Depends on `shared/`, `game/` and `telemetry/` (feature `pull`). On desktop
  only, `server::embedded` for the hosted server. Never `bots/`, `scene/` or
  `lab/` (what it needs of them, `game` re-exports).
- The only place with rendering, the terminal UI, `egui`, key bindings and
  persisted preferences.
- The client decides nothing about the online game: it predicts its own rider
  with the shared sim and shows what the server replicates.
- Target splits live in `platform.rs` and `host.rs`; other modules stay
  target-neutral. `workbench`, `draft` and `bench` are desktop only.

## Map

- `connection` — session lifecycle, readiness, autoconnect, quit. `sim` — latency simulator (`CITRONAD_SIM_*`).
- `input/` — key queue (turns, one-shot), `BrakeHold` (the held brake), `TurnOutbox` (redundant turn delivery). `look` — rider color and shape.
- `play` — what the in-game UI reads whatever feeds the game: `LocalRider`, `PlayMode`, `OnScreen` (a game is on screen), `LocalKind`, `GameView`.
- `local/` — the local game (tutorial and practice): start, the human's input and respawns, kill feed, pause, `stop`.
- `tutorial` — the menu's Tutorial and Practice buttons.
- `host` — "Host a server" (desktop). `draft` — the match draft the workbench edits.
- `settings`, `config` (bindings, room list, preferences), `browser` (server list), `local_scan`, `account` (manager account, ranked), `chat` (chat and kill feed).
- `tui/` — the terminal grid, drawn on the GPU: `grid` (sizes), `raster` (a `Buffer` to a cells image), `atlas` (glyph masks), `material` and `grid*.wgsl` (the overlay quad and the name tags), `panel`, `widgets`, `focus`, `fx` (tachyonfx).
- `menu` — every menu screen, built as rows from game state each frame. Spec: `docs/specs/menu.md`.
- `render/` — 3D arena, trail and wall meshes (`wall`), the trail material and its shader (`trail`), rider meshes (`rider`), light, camera, spectate, smooth (render pose), fog, HUD, round bar, scoreboard, death panel, bot debug, F3 overlay (`perf`).
- `stats` — `FrameStats`, `NetStats`, `GraphHistory`, `RemoteServerStats`.
- `telemetry` — client export; `decide` documents whether and where it sends.
- `workbench/` — feature `workbench`: F10 live-tuning panel (Client, Match, Session, Bots, Audio tabs; `audio_tab` edits the live `Bank` and previews a voice through `VoicePreview`). Each tab's Save writes into the file its defaults come from, through `source` (const literals, `toml_edit` for TOML): the workbench's only write paths into the repository. The feature also turns on Bevy's file watcher (hot reload) and seedling's audio-thread diagnostics; a release build has neither.
- `bench` — benchmark mode (`CITRONAD_BENCH_*`; `crates/perf`'s `client-frame`).
- `theme` — design tokens; new UI uses them.
- `audio/` — `bevy_seedling` graph (buses = pools; the music bus is two, stems through the music filter and stingers beside it), the sound bank (`assets/audio/sounds.toml`), cues, one-shot player, listener and rider voices (`voice`; `voice_params` is the one rider-to-sound mapping), music director and ducks (`music`; `music_state` is the state table), the streamed bed (`stream`: chunks through `platform::read_asset_range`, decoded per frame into a custom node; the only audio file never held whole). Spec: `docs/to_handle/audio.md`.

## Rules

- **UI:** new UI draws into the terminal grid (a `TuiSet::Draw` system calling
  a pure `draw_*` on a `Buffer`), never egui. egui is for the debug panel, the
  F3 overlay and the workbench only.
- **Camera order:** fog mask -2 and fog scene -1 (both unused while fog is
  inert), main 0, terminal UI 1, look preview 2, egui 3. The UI cameras and the
  look preview are `UiCamera`: a world-camera query needs `Without<UiCamera>`.
- **View centre:** the point the camera looks at is `CameraFocus`, never the
  camera transform (the camera sits behind and above it).
- **Draw order:** draw systems that paint the same cells must be ordered.
- **Sharp grid:** grid text stays pixel-sharp: glyphs come from the font's
  bitmap strikes, enlarged by whole multiples (`atlas::ladder`). Never draw
  outlines or resample. Cells need not be 1:2: read `Grid::cell`.
- **Menu opening:** only the player and the `OnScreen` transitions open or
  close the menu (`menu::add_menu_follow`); other modules never write
  `MenuState.open`. Main-screen entries never disappear: one that cannot act
  now is dimmed (`Activity` says which).
- **Menu input:** the selection moves on hover only when the cursor moved. The
  key that ends a rebind capture belongs to the capture. Never use
  `Modifier::REVERSED` for a selection: invert with explicit colours. Cell
  background sets alpha: `Reset` transparent, `Color::Black` translucent, `Rgb` opaque
  (implemented in `grid.wgsl`).
- **My rider:** every "my rider" query is `With<LocalRider>`. Draw systems use
  `GameView`/`PlayMode`, not `ConnectionPhase` or a Controlled match.
- **Room values** (`SimParams`, `NetParams`, `ArenaSize`) are read from the
  replicated Arena, never from `constants.rs`.
- **Fog:** its rendering is off during the 3D switch (`render/fog.rs` header);
  the `FogGizmos` group stays until fog is redone in 3D.
- **Trails:** the mesh builder (`render/wall.rs`) skips zero-length legs only.
  A U-turn's tiny middle leg is kept. Legs join on mitre planes and share no
  volume (the trail is blended). `UV_0` is (distance along the leg from the
  world origin, height): the stripes in `trail.wgsl` are stateless and stay on
  the world, with a phase jump at each corner. Shader switches are uniform
  values (`TrailParams`), never shader defs; `trail::warm_pipelines` makes the
  main camera specialize both alpha modes at startup. Keep one `UV_0` layout on
  every `wall` mesh, empty ones included.
- **Other riders** are step-interpolated. No client-side guesses about them
  without a netcode decision (`NETWORK.md`).
- A held state (the brake) is a `PlayerInput` field; a one-shot player action
  is a message on a channel, never a `PlayerInput` field.
- **Rollback:** systems that consume keys, send or stamp turns are
  `Without<Rollback>`: replays reuse Lightyear's recorded inputs.
- **Timeline resync** relabels ticks, it re-simulates nothing. Anything that
  holds a tick stamp follows `SyncEvent<InputTimelineConfig>` (as the turn
  outbox does), or it drifts from the prediction.
- UI text states what the server said; it does not re-derive game state.
- A figure (frame, network) is computed once, in `stats`; displays and
  exporters read the resource and compute nothing.
- **Params:** a module's tuning numbers are a `Resource + Reflect + Clone +
  Default` built from named consts, inited by the module with or without the
  workbench. A field's const is its name in capitals, a plain literal, so the
  workbench can find and save it (a test checks every field has one). A slider
  range is `#[reflect(@lo..=hi)]` in `f64`: a hint, never a clamp. A new group
  adds a struct plus one `Workbench::expose` line in `add_workbench`.
- **egui input:** egui absorbs the clicks and keys it takes. A system that reads
  keys or mouse buttons in `PreUpdate` runs `.after(EguiPreUpdateSet::ProcessInput)`;
  the menu's hover checks `EguiWantsInput` (the absorb leaves the cursor).
- **Audio:** only `main.rs` calls `audio::add_audio`; tests and `nettest` stay
  silent. Audio reads the drawn world and messages in `Update`, never the sim
  or `FixedUpdate`. A new sound moment is one `Sfx`, one `Events` field, one
  cue. `sounds.toml` is content (like a roster): its values are the tuning and
  the Rust defaults are neutral, an exception to the Params rule. Schedule on
  seedling's clock (`play_at`, `fade_at`) only what is never taken back: a
  scheduled event cannot be cancelled (pool nodes copy the timeline), so
  music fades are evaluated per frame on the audio clock. A workbench edit marks
  `Bank` changed and the director re-applies its state at once: the panel
  writes only on an edit, keep it so. A playing loop keeps its sample and
  spatial node from spawn: a reload reaches it only by despawning it (voices
  and stems compare their sample with the bank's and watch `Modified`).
  A drawn death outside a round is a retirement unless a kill line names
  it.
- **Telemetry:** a new metric gets its name in `telemetry::metric`, a fixed
  label vocabulary (never a player, an address or typed text) and a row in
  `PRIVACY.md`. Only `main.rs` installs the export.
- **Local game:** `local::stop` is the one exit and leaves the world as it
  found it. The "left clean" tests compare the resource set and entity count
  before start and after stop; a resource that legitimately stays goes in
  their `LAZY` list with a reason. The tutorial runs at 120 Hz only: it switches
  the client back from a rate a server left it at.

## Test

- `cargo check -p citronad-client` and clippy are the fast loop. Unit tests cover UI state, not pixels.
- `tests/local_tutorial.rs` plays every shipped step's `solution` through real
  key presses, and a short practice match. What an online client observes is
  tested through `nettest`.
- Wasm: `web/build.ps1` / `web/build.sh`. Known gap: the wasm check fails
  under sccache on Windows (command line too long). Say so rather than skip silently.
