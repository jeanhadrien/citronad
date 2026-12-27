# Fog of war

Status: **not playable**. The config, the replicated `FogRules` and the
visibility query work, but the client fog drawing was written for the old 2D
cameras and is switched off since the world is 3D. A room with fog shows (and
sounds) everything until fog is redone in 3D.

v1 is a client-side experiment to find out whether fog is fun: the server only
says whether fog is on, and each client hides what its rider cannot see.

## Rules

You see the union of these areas:

| Source | Area | Blocked by trails |
|--------|------|-------------------|
| **Cone** | In front of your rider, along its heading. | Yes: every trail, your own included, and the walls. |
| **Proximity** | A circle around your rider. | No. |
| **Glow** | Around every trail part you can see (cone or proximity), and around **all of your own trail**, seen or not. | No: the glow reaches behind the trail. |
| **Sparks** | A circle around a rider grinding **your trail**, visible only to you. It stays a short time after the grind ends and shrinks to nothing. | No. |

- The glow radius is the room's live `grind_range` unless the room overrides
  it, so anyone close enough to grind a trail you can see is inside its glow.
- **Always visible:** the arena walls and the floor.
- **Hidden in fog:** other riders, their trails, name labels and effects
  (sparks, derez). A hidden effect would give away the rider.
- **Memory (ghosts):** a trail segment you have seen stays drawn, dimmed, where
  you saw it. Ghosts never fade. A ghost shows the segment, never the rider.
  It disappears when the server clears the trail (death), so a death in the
  fog still shows up as trails vanishing. Accepted for v1: the kill feed and
  the scoreboard announce deaths anyway.
- **Your whole trail glows**, however long. Laying trail lights the map: an
  intended play, to review after testing.
- **The dead stay in fog.** A dead or waiting player keeps the vision of the
  place of death: cone and proximity frozen at the last pose, plus the ghosts.
  Their trail is cleared, so its glow is gone. A player who has not ridden yet
  sees only the arena.
- **Grinding your trail** is the only grind that reveals something. A grind on
  a wall, on the grinder's own trail or on a third rider's trail shows nothing.
- Hidden riders are silent (`docs/to_handle/audio.md`).

The cone range should stay below what the camera shows, or the fog edge is
never on screen.

## Config

- Off without a `[fog]` table with `enabled = true`; off in the shipped
  configs. Keys and defaults: `crates/server/src/config.rs`.
- The radii, the cone and the sparks duration are room values. Glow and Sparks
  can be turned off; the cone and the proximity circle cannot.
- The server decides; the client never does. A change on a hosted server
  (workbench, Match tab) applies at the next break.
- Fog applies in every match phase. No fog in the tutorial or in practice.

## Design

- **Visibility is computed from what is drawn** (smoothed own head, drawn
  opponent trails), so the fog matches the picture, not the simulation.
- **The visibility query is a pure function in `shared/`**, so bots or
  server-side fog can call it later.
- The browser renders with **WebGL2**: no compute shaders, which rules out the
  off-the-shelf Bevy fog and 2D light crates looked at in 2026-11.

## Out of scope (v1)

- Anti-cheat. A patched client sees everything. Real fog needs server-side
  interest management (Lightyear visibility). Its catch: a client that does
  not know about a hidden trail predicts its rider through it, then rolls
  back to a death.
- Bots. They still see the whole arena.
- A death flash that reveals the place of a death.
- Own-trail glow limited to the last N seconds of trail.
