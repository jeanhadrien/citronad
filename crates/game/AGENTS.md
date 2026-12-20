# `game/` — the game as ECS systems, for any runner

Root rules: `../../AGENTS.md`.

## Purpose

The rules of the game that need an ECS world and hold whoever runs it: who is
a human, how players are seated and their riders placed, how bots are driven, how the match
and the tutorial run, how a seeded draw is made. Three runners use it: the
`server` (online), the `client` (local play: tutorial and practice) and the
`lab` (headless). Each runner adds what is its own: transport, sessions,
metrics, entropy.

## Boundaries

- Depends on `shared/`, `bots/` and `scene/`. Never on `server/`, `client/`,
  `lab/` or `telemetry/`.
- No transport or replication components, no `rand`, no `metrics`, no env
  vars, no `std::time::Instant` (use `bevy_platform::time::Instant`). Wasm-safe.
- `game` spawns plain entities; the runner adds the network to them.
- What a runner brings is a resource (`Draws`, `BotDebugConfig`, `BotFan`,
  `BotValve`, `BotPin`, `BotLooks`, `SessionTick`, the `DeathLog`). A
  predicting client must never hold a `DeathLog`.
- Runners name no `scene` type: what they need is re-exported here.
- Determinism: the discriminants of `Draw` and the hash inputs of `draw` are
  the seeded replay contract (`server::seed::replay` guards it). Never change them.

## Map

- `lib.rs` — `GameSet`, the fixed tick in order: `Spawn`, `Input`, `Simulate`, `Observe`, `Direct`, `Break`, `Publish`. `GameRules` is every set but `Simulate`.
- `arena.rs` — `spawn_arena`.
- `player.rs` — `Human`, `Seated` (every non-human player), `InitialSpawn`, `Respawns`, `Players` (the match's lineup), `retire`.
- `rider.rs` — a player's rider: spawning both, finding one from the other, deaths and kill lines named by players, `stop`.
- `soldier.rs` — a human's on-foot life (`step_soldiers`, in `Direct` before `advance_match`, so the round's end sees who stands): going on foot at a rider's death, back on a cycle at a wall or after shooting a soldier (`RideOwed` retries an unsafe spot), retiring soldiers outside `Playing`, the `ShotFired` of each shot. A soldier it removes is named in `rider::LeftPawns`, so the director still credits its kills. The sim's half is `shared::simulate_soldiers`.
- `respawn.rs` — the rules half of a human's respawn and first spawn; the runner resolves who asks and replies.
- `round.rs` — the match: `MatchState`, `advance_match`, `may_spawn`, scores, walls, `sim_running` (countdown pause), `publish_status`, `drain_deaths`.
- `director.rs` — `RoomMode` (a room's mode tables) and the `ModeDirector` seam: who judges a round. `DeclarativeDirector` runs the file's rules; scripting would be another implementation.
- `zone.rs` — zone entities, reset at each countdown, stepped while `Playing`, `ZoneLog`, and what each zone means to a bot (`zone_roles`: lethal edge and destination from the director's rules, base = a team-owned conquest zone). `team.rs` — team assignment and balance.
- `bot/` — seats, the roster, `add_drive` (bot driving), `respawn_bots`, `place_bot`; `debug`, `valve` (`BotValve`, the load cap).
- `draws.rs` — `Draw`, `Draws` (seeded or entropy), SplitMix64.
- `script.rs` — a scene rider's scripted moves (tutorial and lab).
- `tutorial.rs` — the tutorial director: attempts, walls, scene placement, the `scene::step::Judge`; status in the `TutorialStatus` resource. Scripts and judge are written for 120 Hz.
- `practice.rs` — a match on demand with no server (the client's practice).
- `testing.rs` — test helpers (`resource_names`).

## Rules

- A new `FixedUpdate` system joins a `GameSet` and a comment says why that one.
- Every `add_*` is build-time (systems gated on a resource); every `begin_*` /
  `end_*` pair is runtime and symmetric. Each pair has a symmetry test (warm up,
  snapshot resources, begin, tick, end, compare): a `begin_*` insert that its
  `end_*` forgets fails there.
- `add_drive` is idempotent, so the tutorial's and the practice's registrations coexist.
- Seeded order never depends on entity bits: humans by `JoinOrder`, bots by seat.
- The match (lineup, scores, sides, teams, zones, director facts) works on
  player entities; the sim's pawn facts reach it through `rider::deaths_by_player`
  (`PawnOwners` finds the player of a rider or a soldier). A player on foot is
  alive (`player::is_alive`).
  Bots plan on riders (`Seat.entity`, `BotDebug.goal_target`).
- Nothing drains the `DeathLog`, the `ShotLog`, the `ZoneLog` or `LeftPawns` before `drain_deaths` at the end of `Publish`.
- Sim systems go in `GameSet::Simulate`: that set is what a countdown pauses.
- Walls change only while every rider is retired, followed by a countdown.

## Test

`cargo nextest run -p citronad-game` (valve, debug writer, draws, the match,
bot respawns, the tutorial director with the `riders.toml` fixtures). The
seeded-replay guard is `server::seed::replay`. Browser check:
`cargo check -p citronad-game -p citronad-client --target wasm32-unknown-unknown`
(not alone: `getrandom` needs the client's `wasm_js` feature).
