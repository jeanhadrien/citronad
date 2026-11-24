# `shared/` — rules of the game and wire protocol

Root rules: `../../AGENTS.md`. Gameplay rules: `docs/specs/core-gameplay-mechanics.md` (normative).

## Purpose

Everything that holds whoever runs the game: the simulation, the rules around
it, and what goes on the wire. The server, the client, the lab and the bots all
build on it.

## Boundaries

- Depends on nobody in this workspace. It must not mention the server, the
  client or the lab, even in comments or names (network-role words of the wire
  format, such as `SimulationRole::Server`, are fine).
- No rendering, no HTTP, no `rand`, no wall clock, no file or env access.
- A piece belongs here when it is a rule of the game (rider reset, spawn
  search, match flow, death attribution). How one runner drives or observes the
  game (env vars, replication targets, traces, metrics, seeds) stays in that runner.

## Map

- `systems/` — `simulate_players` at 120 Hz (`TICK_HZ`): turn → sense → move → rubber. The order is load-bearing.
- `tick_rate.rs` — `TickRate`, the session's ticks per second (a resource; `TICK_HZ` is the default, `TRON_TICK_HZ` the dev override, `Option<Res<TickRate>>` so a lab or a unit test runs at 120): `ticks(secs)`, `duration()`, `tick_secs()` (bit-equal to `TICK_SECS` at 120, tested), `or_keep(hz)` (a rate no timestep can be made of keeps the current one; callers `warn!`). Every duration written in seconds becomes ticks through it at its use (rules, turn interval, `NetParams::at(hz)`, the bots); the per-tick consts of `constants.rs` are defaults at 120 only. `protocol::session_protocol_id(hz)` is the hello id: `PROTOCOL_ID` at 120, mixed with the rate otherwise, so a mismatched peer is refused with "server runs at N Hz" (`rate_of_session_id`).
- `physics.rs` — `step_rider`, pure; contacts are exact (`ray_hit`: axis-aligned subtractions, no tolerance) and the rubber approach (`approach_step`, `g(t) = (v/k)/(1+kt)`) never reaches an obstacle; its law lives there once, for the sim and the bots' rubber estimate: `approach_rate` (`c`, the growth of `1 / gap` per braking tick), `braking_gap` (where a tick starts braking, about `v/k`) and `approach_ticks` (`RiderState` carries the turn `cooldown` and `interval`); `step_riders` is the whole tick, and `step_riders_into` the same without allocating (caller-held `StepBuffers`, for the bots' rollouts); `step_riders_sensing` lets rider `i` sense only `sensed(i)` (a forecaster that culls per rider). `Contact<Id>` (in `components/player.rs`: a wall or the trail of rider `Id`; physics uses an opaque `u64`, entity bits in the sim and an index in the bots) names what the front ray and each side grind touched; the sim turns it into `DeathCause` and the replicated `Grinding` (`Contact<Entity>` per side, entity-mapped). `constants.rs` — every gameplay number (the compiled defaults, fingerprinted in `PROTOCOL_ID`).
- `params.rs` — `NetParams` (the `TURN_*` timing in ticks, a component on the `Arena` beside `SimParams`: applied with the room at a break and replicated; the server's turn queue and the client's outbox and stamp memory read it from the Arena, the `TURN_*` consts are its defaults; `batch_max` bounds only the outbox and the server's oversize check, `TurnBatch` is a plain `Vec`), `SimParams` (every tunable physics number, a component on the `Arena`, which requires it; `SimParams::DEFAULT` is built from `constants.rs`) and `TickParams` (what the physics reads: the inputs plus the derived values, `TickParams::from(&SimParams, tick_secs)` is a `const fn` written with the old expressions so the defaults are bit-identical to the old consts, tested). Every physics function (`step_rider*`, `nearest`, `grind_strength`, `rubber_zone`, `normal_step`, `approach_step`, `turn_penalty`, ...) takes `&TickParams` (`ray_hit` takes none: contacts are exact; nor does `visibility_polygon`); `simulate_players` builds it from the Arena's `SimParams`. Callers that have no arena (unit tests, the lab's rider views, the scene validators) pass the defaults; the client reads the replicated `SimParams` from the Arena (trail cap, HUD, fog, bot debug). `SPAWN_FORWARD_SECS` lives in `spawn.rs`, not `constants.rs`, so `PROTOCOL_ID` does not move.
- `components/` — incl. `trail.rs` (the rollbackable trail of corners; `Trail::points(head, cap)`, `points_into`, `points_f32` (drawing and planning precision), `points_f32_into`, `prune` take the cap, `TickParams::trail_max_length`) and `round.rs` (replicated `MatchStatus`, `Score` and its credits from the death log).
- `spawn.rs` — safe-spawn search (`SpawnRules`: clearance, forward, wall margin and starting rubber, from the room's `SimParams`; the fallback grid is capped at 512 steps a side, so a zero clearance cannot hang it), `SpawnField` (spawn inputs, gathered with the arena's `SimParams`; `placed` gives the room's rubber), `placed_at` (a rider placed with a `Start`: pose, speed, rubber, laid trail) and `placed` (its fresh-life case). `math.rs` — rotations, arena walls, seeded spawn.
- `match_rules.rs` — `MatchRules` (respawn, end conditions, rounds, start condition), `Roster` (what the flow sees) and `MatchFlow`, the pure match state machine, incl. `may_spawn`. Outside the sim: not read by `simulate_players`, not in `PROTOCOL_ID`.
- `visibility.rs` — fog of war: `visibility_polygon` (cone fan around a viewer, blocked by `Segment`s) and `visible_parts`, plus the fog radii consts (render-only, not sim, so not in `constants.rs` or `PROTOCOL_ID`; they are the defaults of `FogRules`, which carries the room's radii). `FogRules` (replicated, on the status entity; cone, `proximity_radius`, `glow_radius: Option` (`None`: the live `grind_range`), `sparks_radius`, `sparks_secs`; `FogRules::DEFAULT`) is in `components/round.rs`. Spec: `docs/specs/fog.md`.
- `elimination.rs` — rated elimination events from the death log.
- `protocol.rs` — components, messages, channels, `PROTOCOL_ID`, turn constants. `probe.rs` — UDP discovery datagram. `polyline.rs` — render-only helpers.

## Rules

- **Determinism:** geometry (`Position`, `Trail` corners, `Segment`, distances, steps) is `f64`/`DVec2`, speeds, rates and rubber `f32`; drawing and planning take `Position::pos_f32`/`Trail::points_f32`. Headings as ±X/±Y swaps (no trig at turn sites), arithmetic `+ - * /` only (no `powi`/`exp`), no unsorted `HashMap` iteration. Client and server must stay bit-identical.
- **Constants:** gameplay numbers are named consts in `constants.rs` (or module-local next to their sole use): the defaults. Live values are `SimParams`/`NetParams`/`ArenaSize` on the `Arena`; a reader never takes a number from `constants.rs` when the room may have set another.
- **System order:** a new `FixedUpdate` system declares `.after(simulate_players)` / `.before(...)` with a comment saying why. Build the obstacle snapshot in one piece before any mutation.
- **Replication:** every replicated component gets one line in `protocol.rs` with its reason: `predict()` (position, rubber), `replicate_once()` (id, name), plain `replicate()` (color, shape, `WallSegments`, `SimParams`, `NetParams`, `ArenaSize`: a director or the room's tuning changes them only while every rider is retired, with a hold longer than a rollback), or local-only (`ActionState<PlayerInput>`). Cardinal turns and trail heads use discrete `step` interpolation.
- **Messages vs inputs:** a one-shot action is a Lightyear message, never a `PlayerInput`.
- **Protocol id:** `PROTOCOL_ID` = hand-bumped `PROTOCOL_VERSION` + fingerprint of every sim constant. A constant change bumps it by itself; a logic change with the same constants, or a change to a replicated type, needs a manual bump and a re-stamp of the lab goldens.

## Gameplay invariants (summary)

120 ticks/s, base speed 200 u/s, 1500x1100 arena, at most one turn per tick and
two turns of a rider at least its `TurnInterval` apart (the room's
`turn_interval_secs`, default `MIN_TURN_INTERVAL_SECS` 0.03 s = 4 ticks, rounded
up; a turn inside the predicted `TurnCooldown` is not executed; each turn costs
5% of cruise speed, floored at 0.3x), trail cap `TRAIL_MAX_LENGTH` (2000),
rubber max 120 (pinned, `BASE_RUBBER / (RUBBER_COST * step)` ticks to die: about
43 at base speed with regen, 28 at the cap, above the 12-tick late window), speed capped at `MAX_SPEED_MULT` 3.0 and earned by
grinding within `GRIND_RANGE` of any trail (own trail from
`OWN_GRIND_MIN_FROM_HEAD` legs back; arena walls pay 1.0x), deterministic
spawn search. Manual human respawn when the match allows it; riders are
placed at each round start (`docs/specs/match-rules.md`).

## Wire model (summary; contract in `docs/specs/netcode-design.md`)

Forward-only authoritative server, immediate local prediction, client
reconciliation only. A trail is one `Trail(Vec<DVec2>)` of corners, sent on
turns. Turns are sequenced `TurnCommand`s resent in each tick's `TurnBatch`
(<= 16 commands, 48 ticks), decided once by the server within a 12-tick late
window (the defaults; the room's `NetParams`). The first message of a link is `SessionHello`; nothing replicates
before admission. Chat and the kill feed (`KillLine`, one per death) are server-to-client messages on `ChatChannel`. A link may subscribe to `ServerFigures` (`FiguresSubscription`
on `SessionChannel`); the figures then come about once a second on the
sequenced-unreliable `FiguresChannel`. New messages and channels are appended
at the end of `register_protocol`, so the hello ids stay stable.

## Test

`cargo nextest run -p tron-zero-shared` (unit, property, rollback; fast).
A sim change usually changes lab goldens: see `../lab/AGENTS.md`.
`MatchFlow::break_ticks_left` and `set_rules` serve the room's tuning (`crates/server/src/tuning.rs`).
