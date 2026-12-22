# `shared/` — rules of the game and wire protocol

Root rules: `../../AGENTS.md`. Gameplay rules: `docs/specs/gameplay/mechanics.md` (normative). Netcode spec: `docs/specs/netcode.md` (normative).

## Purpose

Everything that holds whoever runs the game: the simulation, the rules around
it, and what goes on the wire.

## Boundaries

- Depends on nobody in this workspace. It must not mention a runner (server,
  client, lab), even in comments. Network-role words of the wire format
  (`SimulationRole::Server`) are fine.
- No rendering, no HTTP, no `rand`, no wall clock, no file or env access.

## Map

- `systems/rider.rs` — `simulate_riders`: turn → sense → move → rubber. The order is load-bearing.
- `systems/soldier.rs` — `simulate_soldiers`, right after it: walk (predicted), then the server's shots (`ShotOrders` in, `ShotLog` out) and splats. `soldier.rs` — its pure physics. Spec: `docs/specs/gameplay/soldier.md`.
- `physics.rs` — `step_rider` and `step_riders*`, pure. Contacts are exact; the rubber approach never reaches an obstacle. Its law lives here once, for the sim and the bots.
- `params.rs` — `SimParams` (tunable physics), `NetParams` (turn timing), `TickParams` (what the physics reads, derived at the tick length).
- `constants.rs` — every gameplay number: the defaults, fingerprinted in `PROTOCOL_ID`.
- `tick_rate.rs` — `TickRate`: seconds to ticks at the session's rate.
- `components/` — player (the seat: `Player`, `Profile`, `Standing`, `PawnOf`/`Pawn`), rider (the lightcycle pawn: `Rider`, `Pose`, `Life`, `Drive`, `PlayerInput`), soldier (the on-foot pawn: `Soldier`, `SoldierOf`/`OnFoot`, `Footing`, `SoldierState`, `Aim`, `Walk`), trail (rollbackable corners), arena, round (`MatchStatus`, `Score` in `Standing`, `Announcement`, `FogRules`), teams (`Teams`, balance helpers), zone (`Zone` state and `step_zone`; spec `docs/specs/gameplay/zones.md`).
- `spawn.rs` — safe-spawn search, placement and `SpawnLayout`. `math.rs` — rotations, arena walls.
- `match_rules.rs` — `MatchRules` and `MatchFlow`, the pure match state machine. Outside the sim and `PROTOCOL_ID`. Spec: `docs/specs/gameplay/match.md`.
- `mode.rs` — mode rules: triggers and actions, evaluated before the flow advances.
- `visibility.rs` — fog of war query (render-only, not in `PROTOCOL_ID`). Spec: `docs/to_handle/fog.md`.
- `elimination.rs` — rated elimination events from the death log.
- `protocol.rs` — components, messages, channels, `PROTOCOL_ID`. `probe.rs` — UDP discovery. `polyline.rs` — render helpers. `drawn.rs` — where an opponent is drawn, shared by the renderer and the replay recorder.

## Rules

- **Determinism:** client and server must stay bit-identical. Geometry is
  `f64`/`DVec2`, speeds and rubber `f32`; drawing and planning take the `f32`
  views. Headings are ±X/±Y swaps (no trig at turn sites), arithmetic is
  `+ - * /` only (no `powi`/`exp`).
- **Physics params:** every physics function takes `&TickParams`. Callers with
  no arena (unit tests, scene validators) pass the defaults.
- **System order:** a new `FixedUpdate` system declares `.after(simulate_riders)`
  / `.before(...)` with a comment saying why. Build the obstacle snapshot in one
  piece before any mutation.
- **Replication:** every replicated component gets one line in `protocol.rs`
  with its reason: `predict()`, `replicate_once()`, `replicate_diff()` (`Trail`, below), plain `replicate()` (room
  values change only while every rider is retired, with a hold longer than a
  rollback), or local-only.
- **Player vs pawn:** a player is a room seat (identity, look, standing,
  team) and outlives its pawns; a rider is the lightcycle a player drives,
  linked by `PawnOf` (the player's `Pawn` is always its rider); a soldier is
  its on-foot pawn, its own entity linked by `SoldierOf`. What the sim steps,
  predicts or collides goes on the pawn; what a seat keeps across lives and
  rounds goes on the player. The sim and the `DeathLog` name pawns; match
  facts (scores, sides, zone owners) name players.
- **Trigonometry:** never in predicted state. A soldier walks along a
  world-space `Walk` the client computed; only the server's shots turn an
  `Aim` into a direction.
- **Few components per entity:** every replicated component costs replication
  work, so state that changes together lives together (rider: `Pose`, `Life`,
  `Drive`; player: `Profile`, `Standing`). A new field joins the group with the
  same cadence and prediction need before it becomes a component of its own.
- **Change detection is bandwidth:** replicon sends every component change
  detection flags, so sim systems write replicated state with `set_if_neq`,
  never an unconditional write through `Mut`.
- **Trail diffs:** on the server, `simulate_riders` changes a replicated rider's
  `Trail` only through `apply_diff` (`TrailDiff`). Any other write to it in the
  tick resets replicon's diff history and sends a snapshot: keep new writers to
  spawn and death.
- **Messages vs inputs:** a held state (the brake, a soldier's walk and aim)
  is a `PlayerInput` field; a one-shot action (a shot) is a Lightyear message,
  never a `PlayerInput` field.
- **Protocol:** new messages and channels go at the end of `register_protocol`,
  so the hello ids stay stable. `PROTOCOL_ID` = hand-bumped `PROTOCOL_VERSION`
  plus a fingerprint of the sim constants. A constant change bumps it by
  itself; a logic change with the same constants, or a change to a replicated
  type, needs a manual bump and a re-stamp of the lab goldens.
- A number that must not move `PROTOCOL_ID` stays out of `constants.rs` (for
  example `SPAWN_FORWARD_SECS` in `spawn.rs`, the fog radii in `visibility.rs`).

## Test

`cargo nextest run -p citronad-shared` (unit, property, rollback; fast).
A sim change usually changes lab goldens: see `../lab/AGENTS.md`.
