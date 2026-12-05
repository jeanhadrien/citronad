# Fog of war

Status: implemented 2026-11 (config, replicated `FogRules`, `shared::visibility`, client fog in `crates/client/src/render/fog.rs`). A room option, on only when the config's `[fog]` table has `enabled = true`; off in the shipped configs. The client fog render is switched off while the world moves to 3D, to be redone in 3D. v1
is a client-side experiment to find out whether fog is fun: the server only
says whether fog is on, and each client hides what its rider cannot see.

## Rules

You see the union of these areas:

| Source | Area | Blocked by trails |
|--------|------|-------------------|
| **Cone** | `fog.cone_angle` (120°) wide, `fog.cone_range` (380 units) deep, centered on the rider's heading. | Yes: every trail, your own included. |
| **Proximity** | A circle of `fog.proximity_radius` (default `FOG_PROXIMITY_RADIUS`, 90) around your rider. | No. |
| **Glow** | `fog.glow_radius` (default: the room's live `grind_range`, 72 with the default physics) around every trail part you can see (cone or proximity), and around **all of your own trail**, seen or not. | No: the glow reaches behind the trail. |
| **Sparks** | A circle of `fog.sparks_radius` (default `FOG_SPARKS_RADIUS`, 150) around a rider grinding **your trail**, visible only to you. It stays `fog.sparks_secs` (default `FOG_SPARKS_SECS`, 2 s) after the grind ends and shrinks to nothing. | No. |

With the glow radius left at its default (the live grind range), anyone close
enough to grind a trail you can see is inside its glow, whatever the room's
physics. The radii are room values like the cone: the consts of
`shared/src/visibility.rs` are only their defaults.

- **Always visible:** the arena walls and the floor.
- **Hidden in fog:** other riders, their trails, and their effects
  (sparks, derez). A hidden effect would give away the rider.
- **Memory (ghosts):** a trail segment you have seen stays drawn, dimmed, where
  you saw it. Ghosts never fade. A ghost shows the segment, never the rider.
  It disappears when the server clears the trail (death), so a death in the
  fog still shows up as trails vanishing. Accepted for v1: the kill feed and
  the scoreboard announce deaths anyway.
- **Your whole trail glows**, however long. Laying trail lights the map: an
  intended play, to review after testing.
- **The dead stay in fog.** A dead or waiting player keeps the vision of the
  place of death: cone and proximity frozen at the last pose, plus the
  ghosts. Their trail is cleared, so its glow is gone. A player who has not
  ridden yet sees only the ghosts and the arena.
- **Grinding your trail** reads the replicated `Grinding` component: what
  each side sensor grinds, a wall or the trail of a named rider
  (`Contact<Entity>`, mapped to the client's entities by replication).
  Grinding a wall, its own trail or a third rider's trail reveals nothing to
  you. The spark particles still show every grind, but they are drawn under
  the fog.

Numbers in parentheses are starting values, to tune by playing. The cone
range should stay below what the camera shows, or the fog edge is never on
screen. The camera shows 800 units of height (`VIEW_HEIGHT` in `render/camera.rs`), so 400
above and below the rider, hence the default of 380. The camera does not zoom
out with fog. At the 3.0x cap, 380 units is about 0.35 s of travel.

## Config

A new optional `[fog]` table in the server config (`crates/server/config/`).
Without it, there is no fog.

| Key | Meaning |
|-----|---------|
| `fog.enabled` | Turn fog on. |
| `fog.glow` | Optional, `true` by default. The Glow rule. |
| `fog.sparks` | Optional, `true` by default. The Sparks rule. |
| `fog.cone_angle` | Optional, `120` by default. Full width of the cone, in degrees. |
| `fog.cone_range` | Optional, `380` by default. Depth of the cone, in world units. |
| `fog.proximity_radius` | Optional, `90` by default (`FOG_PROXIMITY_RADIUS`). Radius of the always-seen circle. |
| `fog.glow_radius` | Optional, absent by default: the room's live `grind_range`. A number overrides it. |
| `fog.sparks_radius` | Optional, `150` by default (`FOG_SPARKS_RADIUS`). |
| `fog.sparks_secs` | Optional, `2` by default (`FOG_SPARKS_SECS`). How long the Sparks circle lasts after the grind. |

The cone and the proximity circle are not optional. The server replicates
these settings (the radii included) as a `FogRules` component on the match
status entity (absent when fog is off). The client reads them and never
decides on its own. The workbench's Match tab (`docs/guides/dev.md`) edits all
of them on a hosted server: fog turns on or off, and the radii change, at the
next break, by writing or removing `FogRules` (the client already follows its
presence). Fog applies in every match phase. The shipped configs
(`official.toml`, `local.toml`, `dev-cloud.toml`) keep it off
(`[fog] enabled = false`).

## Design

- **Visibility is computed from what is drawn:** the local rider's smoothed
  head and opponents' interpolated trails (`Rendered`). The fog then matches
  the picture, not the simulation.
- **The visibility query lives in `shared/`** as a pure, deterministic
  function: viewer pose and trail segments in, visible region and seen segment
  ids out. Only the client calls it in v1. Bots and server-side fog can call
  it later without moving code.
- **Rendering:** fog is an opaque overlay with holes cut where you can see.
  Riders, trails, name labels and effects are drawn below the overlay, so the
  fog hides them for free. Ghosts and arena walls are drawn above it. The
  floor grid under the fog is drawn dimmed by the fog shader itself (from
  world coordinates), so the grid is never drawn over trails.
- **Tutorial:** no fog.
- **Debug:** F3 shows the arena without fog (debug builds only).

## Implementation

Research notes (2026-11). No new dependency is needed.

**Libraries considered, none fits:**

| Option | Why not |
|--------|---------|
| `bevy_firefly` (2D lights, polyline occluders, Bevy 0.19) | WebGPU only. The browser client renders with WebGL2 (`docs/to_handle/web.md`). |
| `bevy_fog_of_war` (foxzool) | Compute shaders (not in WebGL2), tile chunks, no segment occluders. |
| `geo-visibility` (angular sweep) | `f64` and `geo` types, pulls `geo-clipper` (C++ bindings), a poor fit for wasm and `shared/`. |
| Grid shadowcasting crates | For tile maps; we have segments. |

**Visibility polygon (CPU, `shared/`, about 100 lines, glam `f32`):**

- Every trail and wall is axis-aligned, so a ray against a segment is one
  division and a range check.
- Input size is small: at most `TRAIL_MAX_LENGTH` (2400) units of trail per
  rider, so a few hundred segments for ten riders, plus four walls.
- Broad phase: keep the segments whose bounding box meets the cone's.
- Rays: toward each kept segment end, plus and minus a tiny angle (the
  classic method: [Red Blob Games, 2D visibility](https://www.redblobgames.com/articles/visibility/),
  [ncase, Sight & Light](https://ncase.me/sight-and-light/)), plus fixed rays
  every ~2° for the cone's arc and edges. A hit past the range is cut to the
  range. Sort the hits by angle.
- Each polygon vertex keeps the id of the segment it hit. Two neighbouring
  vertices on the same segment are a visible part of it. That gives the
  Glow area and the ghosts, with no extra query.
- Estimate: ~600 rays x ~300 segments = ~200k cheap tests, below 1 ms native
  in release. `shortcut: O(rays x segments), switch to a sorted angular
  sweep (Red Blob's article, or geo-visibility's algorithm) if
  \`just profile client\` shows it.`

**Mask (GPU, WebGL2-safe, Bevy built-ins only):**

- The visibility polygon is star-shaped around the viewer, so a triangle fan
  from the head is a valid mesh. No triangulation library is needed.
- Glow areas are rectangles: an axis-aligned segment grown by the radius in
  both axes (square ends instead of round ones). Proximity and Sparks are
  `Circle` meshes.
- One mesh, rebuilt every frame on the CPU (cone fan, proximity and sparks
  circles as 32-gon fans, glow rectangles), is drawn white on black by a mask
  camera on its own `RenderLayers` into a texture at half the window size
  (linear filtering gives soft edges). It has the main camera's transform and
  projection (all cameras are `Camera2d`, so `follow_player` moves them).
- Gizmos draw after every sprite and mesh of their camera, so a fog quad in
  the main camera could not sit over trails. While fog is on, the world is
  drawn by a *scene camera* (order -1) and the main camera (order 0) moves to its own layer and draws
  only the fog quad (`Material2d`, `fog.wgsl`, alpha = 1 - mask, dim grid from
  world coordinates) and the walls (gizmo group `FogGizmos` with
  `render_layers`). Ghosts are drawn on that layer too.
- Sparks state (a circle per rider grinding your trail, `sparks_secs` countdown) is
  kept client-side. Glow is one rectangle per seen trail leg (the hull of its
  visible pieces, the parts inside the proximity circle included, clipped by
  `clip_to_circle`) plus one per leg of the own trail.
- Debug builds: F3 toggles fog off and on.

**Ghosts:**

- One `lo..hi` hull per leg (a shortcut), kept per leg of other riders.
  A laid leg never moves; only the head leg grows.
- `Trail::prune` shifts leg indices, so a ghost is keyed by rider and the
  bits of its leg's start corner. A leg no longer in the trail (death, tail
  cut) loses its ghost. Shortcut: the oldest leg's start moves while the
  tail is cut, so that leg never keeps a ghost.
- Ghosts are drawn dimmed toward the floor color (`GHOST_DIM`) as gizmos on
  `FOG_LAYER`, except over the part of a leg seen right now (cone or
  proximity, plus its glow margin), where the real trail shows. Shortcut:
  a part revealed only by Sparks still gets a ghost over the real trail. They are never drawn for the own trail.
- The dead: the scene keeps the local rider's last alive pose (eye, heading);
  cone and proximity use it while the rider is dead or waiting. It starts
  empty, and dies with the fog scene.
- Not handled: a new round that places a rider with the same start corner
  in the same frame its trail was replaced would keep a stale ghost.

## Out of scope (v1)

- Anti-cheat. A patched client sees everything. Real fog needs server-side
  interest management (Lightyear visibility). Its catch: a client that does
  not know about a hidden trail predicts its rider through it, then rolls
  back to a death.
- Bots. They still see the whole arena.
- A death flash that reveals the place of a death.
- Sound of hidden riders: they are silent (`docs/to_handle/audio.md`).
- Own-trail glow limited to the last N seconds of trail.
