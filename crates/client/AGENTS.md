# `client/` — desktop and browser client

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative). Browser decisions: `docs/to_handle/web.md`; build and serve: `web/README.md`. Telemetry fields: `PRIVACY.md`.

This crate only assembles the `client-*` crates. The rules below cover all of
them; paths name the crate that holds the code.

Dev start-up options: `CITRONAD_AUTOCONNECT=host:port` joins a server,
`CITRONAD_OPEN_REPLAY=<file>` opens a replay.

## Boundaries

- No `client*` crate depends on `bots/`, `scene/` or `lab/` directly (what the
  client needs of them, `game` re-exports).
- `client-host` (desktop only) is the sole client crate depending on
  `citronad-server`.
- The client decides nothing about the online game: it predicts its own rider
  with the shared sim and shows what the server replicates.
- The web build has no `client-host` and no `client-workbench`, and no
  benchmark, window settings or process priority: gate those on the target.
  Environment and storage differences go through `client_core::platform`.

## Rules

- **UI:** new UI builds on `bevy_ui` + `bevy_flair` (`assets/ui/app.css`),
  never egui. egui is for the debug panel, the F3 and netcode overlays and the
  workbench only. Sizes, places and theme colors live in the stylesheet;
  layouts must hold at every interface size (media widths are in UI units,
  after `UiScale`).
- **Text colors from code:** `bevy_flair` owns `TextColor` (an inherited CSS
  property) and overwrites one inserted by hand. A color chosen in code (a
  rider's, a team's, a fade) is an inline style: `client-ui`'s `shell::ink`.
- **Camera order:** fog mask -2 and fog scene -1 (both unused while fog is
  inert), main 0 (also `IsDefaultUiCamera` for `bevy_ui`), look preview 2,
  egui 3. Cameras drawn over the UI pass are `Msaa::Off`, so no MSAA resolve
  runs over it, and clear to `Color::NONE` so they blend over it. The look
  preview and egui cameras are `UiCamera`: a world-camera query needs
  `Without<UiCamera>`.
- **View centre:** the point the camera looks at is `CameraFocus`, never the
  camera transform (the camera sits behind and above it).
- **UI over the world:** what follows a rider on screen (name tags) runs after
  `client_render::follow_player` and reads the drawn `Rendered` head, never the
  sim `Pose`. The look preview's viewport is measured after UI layout
  (`client_core::ui::LookPreviewSet`).
- **Menu opening:** only the player and the `OnScreen` transitions
  (`client_core::play::add_menu_follow`) open or close the menu; other modules
  never write `MenuState.open`. Main-screen entries never disappear: one that
  cannot act now is dimmed (`Activity` says which).
- **Menu rebuild:** the menu tree is rebuilt only when `menu::state_hash`
  changes or an action marks it dirty: anything a screen shows goes into the
  hash, except what the player types into a text field
  (`../client-ui/AGENTS.md` § Text fields). In-game overlays that change every
  frame (HUD, name tags) are spawned once and mutated in place.
- **Key bindings:** every rebindable key is a `KeyAction` read from
  `KeyBindings`, never a `KeyCode` in the code that acts on it. Rules and
  validation live in `client_core::keys` (`docs/specs/menu.md` § Key bindings).
  A new action never takes a saved key; a saved key the rules refuse is dropped
  alone.
- **Menu input:** the key that ends a rebind capture belongs to the capture. A
  text edit or capture ends when the menu closes, changes screen or a game
  comes or goes.
- **My rider:** every "my rider" query is `With<LocalRider>`, "my soldier"
  `With<LocalSoldier>`; whether it lives (first-person view) is
  `FirstPerson::active`. Draw systems use `GameView`/`PlayMode`, not
  `ConnectionPhase` or a Controlled match.
- **On foot** (`docs/specs/gameplay/soldier.md`): while the own soldier lives
  the keys and the mouse are its own; the dead rider's turn, spectate and
  respawn keys stand aside. The aim lives in `FirstPerson` at frame rate (the
  camera reads it, never the tick's quantized `Aim`). The cursor is grabbed
  only while `FirstPerson::engaged`; `pointer_free` gates aiming and firing,
  so a click that asks a browser for the pointer lock never fires.
- **Rider vs player:** what is drawn or heard is a rider (`shared::Rider`) or
  a soldier (`shared::Soldier`); its name, look and team are its player's,
  read through `client_core::play::RiderPlayers` (`soldier_*` for soldiers).
  A query never mixes the two.
- **Room values** (`SimParams`, `NetParams`, `ArenaSize`) are read from the
  replicated Arena, never from `constants.rs`.
- **Fog:** its rendering is off during the 3D switch (`client-render/src/fog.rs`
  header); the `FogGizmos` group stays until fog is redone in 3D.
- **Trails** (`client-render`): the mesh builder (`wall.rs`) skips zero-length
  legs only. A U-turn's tiny middle leg is kept. Legs join on mitre planes and
  share no volume (the trail is blended). `UV_0` is (distance along the leg from
  the world origin, height): the stripes in `trail.wesl` are stateless and stay
  on the world, with a phase jump at each corner. Shader switches are uniform
  values (`TrailParams`), never shader defs; `trail::warm_pipelines` makes the
  main camera specialize both alpha modes at startup. Keep one `UV_0` layout on
  every `wall` mesh, empty ones included; the same for `UV_1` (closeness to
  the emitter, read by the trail shader's head fade and glow).
- **Trail head and body poise** are drawing only: `client-render`'s `poise.rs`
  (yaw lag, lean) and `trail_head.rs` (the head bending into the body) never
  feed back into the sim, hits, smoothing or the camera. The trail head reads
  the body's poise of the same frame (`sync_trails` after `sync_riders`); the
  look preview, a still pose, uses the same two modules.
- **Rider model:** `assets/models/lightcycle.glb` is baked by
  `just export-model` (`scripts/export_model.js`, Baku) from
  `assets/lightcycle_volume.blend` at the repo root; never edit the .glb by
  hand. Its frame is a contract with `client-render/src/rider.rs` (a test
  checks it): unit length, nose tip on x = 0, body along -X, tyres on z = 0,
  Z up, no glTF Y-up swap. The nose is drawn `anchor_offset` lengths ahead of
  the drawn head. Every rider shares the model.
- **Other riders** are step-interpolated. No client-side guesses about them
  without a netcode decision (`docs/specs/netcode.md`).
- A held state (the brake) is a `PlayerInput` field; a one-shot player action
  is a message on a channel, never a `PlayerInput` field.
- **Rollback:** systems that consume keys, send or stamp turns skip while the
  `Rollback` resource exists: replays reuse Lightyear's recorded inputs.
- **Timeline resync** relabels ticks, it re-simulates nothing. Anything that
  holds a tick stamp follows `LocalTimelineShift` (as the turn outbox does), or
  it drifts from the prediction.
- **Buttons:** clickable nodes are `widgets::UiButton` (CSS `:hover` comes from
  `Hovered`). Presses arrive through `PointerPress` observers; menu ones are
  queued and applied by `menu_keyboard_and_clicks`, behind its alert, egui
  and rebind guards.
- UI text states what the server said; it does not re-derive game state.
- A figure (frame, network) is computed once, in `client-session`'s `stats`;
  displays and exporters read the resource and compute nothing.
- **Params:** a module's tuning numbers are a `Resource + Reflect + Clone +
  Default` built from named consts, inited by the module with or without the
  workbench. A field's const is its name in capitals, a plain literal, so the
  workbench can find and save it (a test checks every field has one). A slider
  range is `#[reflect(@lo..=hi)]` in `f64`: a hint, never a clamp. A new group
  adds a struct plus one `Workbench::expose` line in `add_client_workbench`
  (`src/lib.rs`).
- **egui input:** egui absorbs the clicks and keys it takes. A system that reads
  keys or mouse buttons in `PreUpdate` runs `.after(EguiPreUpdateSet::ProcessInput)`;
  the menu's hover checks `EguiWantsInput` (the absorb leaves the cursor).
- **Audio:** only `main.rs` calls `audio::add_audio`; tests and `nettest` stay
  silent. Audio reads the drawn world and messages in `Update`, never the sim
  or `FixedUpdate`. A new sound moment is one `Sfx`, one `Events` field, one
  cue. `assets/audio/sounds.toml` is content (like a roster): its values are the
  tuning and the Rust defaults are neutral, an exception to the Params rule.
  Schedule on seedling's clock (`play_at`, `fade_at`) only what is never taken
  back: a scheduled event cannot be cancelled (pool nodes copy the timeline), so
  music fades are evaluated per frame on the audio clock. A workbench edit marks
  `Bank` changed and the director re-applies its state at once: the panel
  writes only on an edit, keep it so. A playing loop keeps its sample and
  spatial node from spawn: a reload reaches it only by despawning it (voices
  and stems compare their sample with the bank's and watch `Modified`).
  A drawn death outside a round is a retirement unless a kill line names
  it. Spec: `docs/to_handle/audio.md`.
- **Telemetry:** a new metric gets its name in `telemetry::metric`
  (`client-lobby`), a fixed label vocabulary (never a player, an address or
  typed text) and a row in `PRIVACY.md`. Only `main.rs` installs the export.
- **Local game:** `local::stop` (`client-session`) is the one exit and leaves
  the world as it found it. The "left clean" tests compare the resource set and
  entity count before start and after stop; a resource that legitimately stays
  goes in their `LAZY` list with a reason. The tutorial runs at 120 Hz only: it
  switches the client back from a rate a server left it at.

## Test

- `cargo check -p citronad-client` and clippy are the fast loop. Unit tests live
  in the `client-*` crates and cover UI state, not pixels.
- The workbench tests (every Params field has a const) only build with
  `cargo nextest run -p citronad-client --features workbench`.
- `crates/client-session/tests/local_tutorial.rs` plays every shipped step's
  `solution` through real key presses, and a short practice match, headlessly.
  What an online client observes is tested through `nettest`.
- Wasm: `web/build.ps1` / `web/build.sh`. On Windows, sccache before 0.20
  fails it (command line too long, `docs/guides/dev.md`). Say so rather than skip silently.
