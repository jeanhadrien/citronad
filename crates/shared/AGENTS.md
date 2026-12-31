# `shared/` — rules of the game and wire protocol

Everything that holds whoever runs the game: the sim, the rules around it, and
what goes on the wire. Root rules: `../../AGENTS.md`. Normative specs:
`docs/specs/gameplay/` and `docs/specs/netcode.md`.

## Boundaries

- Depends on nobody in this workspace; keep it runner-agnostic (no coupling to
  `server`, `client-*` or `lab`).
- No rendering, no HTTP, no `rand`, no wall clock, no file or env access.
- `match_rules.rs` is outside the sim and `PROTOCOL_ID`. `visibility.rs` (fog)
  is render-only and outside `PROTOCOL_ID`.

## Rules

- **Determinism:** client and server must stay bit-identical. Geometry is
  `f64`, speeds and rubber `f32`; drawing and planning take the `f32` views.
  Headings are ±X/±Y swaps; arithmetic is `+ - * /` and `sqrt` only (no
  `powi`/`exp`). Obstacle order differs between peers: break ties by
  `Contact::rank`, never by order.
- **Trigonometry:** never in predicted state. A soldier walks along a
  world-space `Walk` the client computed; only the server's shots turn an
  `Aim` into a direction.
- **Physics:** its law lives once, in `physics.rs`, for the sim and the bots.
  Tunables are read from `&TickParams`; callers with no arena pass the defaults.
- **Order:** within a rider's tick, turn → sense → move → rubber is
  load-bearing. A new `FixedUpdate` system declares its order against
  `simulate_riders` with a comment saying why. Build the obstacle snapshot in
  one piece before any mutation.
- **Replication:** every replicated component gets one line in `protocol.rs`
  with its reason: `predict()`, `replicate_once()`, `replicate_diff()`, plain
  `replicate()` (room values change only while every rider is retired, with a
  hold longer than a rollback), or local-only.
- **Player vs pawn:** a player is a room seat and outlives its pawns (rider,
  soldier). What the sim steps, predicts or collides goes on the pawn; what a
  seat keeps across lives and rounds goes on the player. The sim and the
  `DeathLog` name pawns; match facts (scores, sides, zone owners) name players.
- **Few components per entity:** each replicated component costs replication
  work. A new field joins the group with the same cadence and prediction need
  before it becomes a component of its own.
- **Script-written data is capped:** whatever a mode script can put on the wire
  (`hud.rs`, announcements, round reasons) gets a length limit where `game`
  applies it.
- **Change detection is bandwidth:** replicon sends every component change
  detection flags, so sim systems write replicated state with `set_if_neq`,
  never an unconditional write through `Mut`.
- **Trail diffs:** on the server, `simulate_riders` changes a replicated rider's
  `Trail` only through `apply_diff` (`TrailDiff`). Any other write in the tick
  resets replicon's diff history and sends a snapshot: keep new writers to
  spawn and death.
- **Messages vs inputs:** a held state (brake, a soldier's walk and aim) is a
  `PlayerInput` field; a one-shot action (a shot) is a Lightyear message.
- **Protocol:** new messages and channels go at the end of `register_protocol`,
  so the hello ids stay stable. `PROTOCOL_ID` = hand-bumped `PROTOCOL_VERSION`
  plus a fingerprint of the sim constants. A constant change bumps it by itself;
  a logic change or a change to a replicated type needs a manual bump and a
  re-stamp of the lab goldens.
- A number that must not move `PROTOCOL_ID` stays out of `constants.rs` (e.g.
  `SPAWN_FORWARD_SECS`, the fog radii).
- `drawn.rs` is the one rule for where an opponent is drawn (renderer and replay
  recorder). It mirrors a crate-private Lightyear sampling: recheck it on a
  Lightyear upgrade.

## Test

A sim change usually changes lab goldens: see `../lab/AGENTS.md`.
