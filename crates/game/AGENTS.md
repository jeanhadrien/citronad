# `game/` — the game as ECS systems, for any runner

The rules that need an ECS world and hold whoever runs it. Runners: `server`
(online), `client` (scripts and practice) and `lab` (headless); each adds its
own transport, sessions, metrics and entropy. Root rules: `../../AGENTS.md`.

## Boundaries

- Depends on `shared/`, `bots/` and `scene/`. Never on `server/`, the client
  crates, `lab/` or `telemetry/`.
- No transport or replication components, no `rand`, no `metrics`, no env vars,
  no `std::time::Instant` (use `bevy_platform::time::Instant`). Wasm-safe.
- `game` spawns plain entities; the runner adds the network to them.
- What a runner brings is a resource (`Draws`, the bot resources, `SessionTick`,
  the `DeathLog`). A predicting client must never hold a `DeathLog`.
- Client crates don't depend on `scene`: what they need is re-exported here.
- Determinism: the discriminants of `Draw` and the hash inputs of `draw` are the
  seeded replay contract (guarded by `server::seed::replay`). Never change them.
- A round is judged through the `ModeDirector` seam (`director.rs`);
  `DeclarativeDirector` runs the room file's rules, `script/` wraps it.
- `ModeHud` is a component on the match status entity, never a resource (a
  resource is a component and could not sit there too).
- A scripted experience is an `ExperienceDirector` (`experience.rs`) speaking
  the vocabulary of `api.rs`. No scripting VM here: it lives in `script/`.
- `api.rs` names riders and zones by handles, never by `Entity`. A new power for
  modes is an `EngineCommand`, validated where it is applied (finite numbers,
  arena bounds, caps): scripts are untrusted. What a match mode sends every
  client is also rate limited (`round.rs`).
- A runner orders its human input before `experience::replay_resume_turn`.

## Rules

- A new `FixedUpdate` system joins a `GameSet` and a comment says why that one.
  Sim systems go in `GameSet::Simulate`: that set is what a countdown pauses.
- Every `add_*` is build-time (systems gated on a resource); every `begin_*` /
  `end_*` pair is runtime and symmetric, guarded by a symmetry test (snapshot
  resources, begin, tick, end, compare; the match is covered by practice's).
- `add_drive` is idempotent, so experience and practice registrations coexist.
- Seeded order never depends on entity bits: humans by `JoinOrder`, bots by seat.
- The match (lineup, scores, sides, teams, zones, director facts) works on player
  entities; pawn facts reach it through `rider::deaths_by_player`. A player on
  foot is alive (`player::is_alive`). Bots plan on riders (`Seat.entity`,
  `BotDebug.goal_target`).
- Nothing drains the `DeathLog`, `ShotLog`, `ZoneLog` or `LeftPawns` before
  `drain_deaths` at the end of `Publish`.
- A removed soldier is named in `rider::LeftPawns`, so the director still credits
  its kills.
- Walls change only while every rider is retired, followed by a countdown,
  a pause or a new placement by a director.

## Test

Browser check: `just check-web` (checks through the client; `game` alone misses
the `wasm_js` feature `getrandom` needs).
