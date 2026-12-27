# `client-render/` — 3D world rendering

Root rules: `../../AGENTS.md`. Client shell: `../client/AGENTS.md`.

## Rules

- **No UI crates:** zero `bevy_ui` and zero `bevy_egui`.
- **Camera order:** fog mask -2 and fog scene -1 (both unused while fog is
  inert), main 0 (also `IsDefaultUiCamera` for `bevy_ui`), look preview 2,
  egui 3. Cameras drawn over the UI pass are `Msaa::Off` (no MSAA resolve over
  UI) and clear to `Color::NONE`. Look preview and egui cameras are `UiCamera`:
  a world-camera query needs `Without<UiCamera>`.
- **View centre:** the point the camera looks at is `CameraFocus`, never the
  camera transform (the camera sits behind and above it).
- **Fog:** rendering is off during the 3D switch (`fog.rs`); the `FogGizmos`
  group stays until fog is redone in 3D.
- **Trails:** `wall.rs` skips zero-length legs only (a U-turn's tiny middle
  leg is kept). Legs join on mitre planes and share no volume (the trail is
  blended). `UV_0` is (distance along the leg from the world origin, height):
  stripes in `trail.wesl` are stateless and world-locked, with a phase jump at
  each corner. Shader switches are uniform values (`TrailParams`), never shader
  defs; `trail::warm_pipelines` makes the main camera specialize both alpha
  modes at startup. Keep one `UV_0` layout on every `wall` mesh (empty ones
  included), and the same for `UV_1` (closeness to emitter, for head fade and
  glow).
- **Trail head and body poise** are drawing only: `poise.rs` (yaw lag, lean)
  and `trail_head.rs` (head bending into body) never feed back into the sim,
  hits, smoothing or the camera. The trail head reads the same frame's body
  poise (`sync_trails` after `sync_riders`); the look preview reuses both.
- **Rider model:** `crates/client/assets/models/lightcycle.glb` is baked by
  `just export-model` (`scripts/export_model.js`, Baku) from
  `assets/lightcycle_volume.blend`; never edit the `.glb` by hand. Frame
  contract with `rider.rs` (checked by a test): unit length, nose tip on
  x = 0, body along -X, tyres on z = 0, Z up, no glTF Y-up swap. Nose is drawn
  `anchor_offset` lengths ahead of the drawn head; every rider shares the model.
- **Other riders** are step-interpolated. No client-side guesses about them
  without a netcode decision (`docs/specs/netcode.md`).
