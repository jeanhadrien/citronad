# `scene/` — scenes set up on the arena

Root rules: `../../AGENTS.md`. Intent and slices: `plans/tutorial.md` (local, not committed).

## Purpose

A scene is what is set up before riders ride: extra walls, and per rider a
start (fixed pose or safe spawn), speed, rubber, a trail already laid, and a
script of turns or a bot build. Read from TOML, checked, then handed to a
runner as resolved types (`Rider::start` gives the `shared::spawn::Start`).
The lab wraps a scene in its scenario files; the tutorial's step file
(`step`) wraps one per step. Later perhaps community servers load scenes.
It also reads the game part of a room's config file (`room`), so the server
and the lab play the same file.

## Boundaries

- Depends on `shared/` and `bots/` only. No runner types, no ECS world access.
  The scene decides where riders begin (`Scene::place` on a `SpawnField` the
  runner gathers: file order, fixed `at` kept, else a safe spawn seeded by
  `rider_seed`; bot brains seeded by `brain_seed`); the runner inserts
  `shared::spawn::placed_at` on its own entities. Never copy this logic into
  a runner.
- Tutorial vocabulary (steps, goals, fails, prompts) stays in `step.rs`; the
  scene core (`lib.rs`) knows none of it.
- `step::Judge` is the one evaluator of an attempt: pure, fed the player's
  state and the tick's deaths by each runner (`game::tutorial`, run by the client's local game, and
  `lab::tutorial`). Runners never judge on their own.
- Times: the reader picks the unit (`Time`). Lab scenarios use ticks (goldens
  need exact turns), step files use seconds.
- `Scene::from_table` checks what every runner needs; `Scene::check_limits(size, &SimParams)`
  is for hosted scenes (caps, bounds, trails the game could have laid within the params' trail cap, speed and rubber against them, no
  respawn). It checks authored files, not tuned values: the tutorial passes `SimParams::DEFAULT` and never reads a tuning source. The lab does not call `check_limits`: its files use custom arenas.
- `room::GameConfig` owns the game tables of a room config file (`[match]`,
  `[round]`, `[physics]`, `[arena]`, `[bots] roster`; `room::TABLES`):
  `GameConfig::take(&mut Table, dir)` removes them from the parsed file and
  refuses unknown keys in them, the runner checks what is left (the server's
  `[server]`, `[net]`, `[session]`, `[fog]`). `rules(hz, needs_human)`: the
  runner says whether a match waits for a human (server `true`, lab `false`).
  Keys, defaults and checks are the ones the server always had; never add a
  runner's table here.
- The file format becomes a public contract once community servers load it:
  keep keys stable, add rather than rename.

## Map

- `lib.rs` — `Scene`, `Rider`, `Time`, script parsing, `check_limits`.
- `place.rs` — `Scene::place`, `Placement`, `rider_seed`, `brain_seed`.
- `room.rs` — `GameConfig` (the game tables of a room config: `take`, `parse`
  and `load` return the rest of the file; `rules(hz, needs_human)`,
  `arena_size`, `turn_interval`, `roster`, `roster_text`), `ticks_of` /
  `secs_of` (seconds to ticks of a rate, rounded), `NO_HUMAN_DELAY_SECS`.
- `rooms/practice.toml` — the practice room: only the game tables (`room::TABLES`), copied from the official config's, embedded as `room::PRACTICE`. `GameConfig::parse(PRACTICE, Path::new(""))` needs no filesystem (the builtin roster). The client's local practice match plays it (`game::practice`); the unit test checks it holds no table of a runner.
- `step.rs` — the step file (`parse`, `BUILTIN`), `Goal`, `Fail`, `Judge`.
- `tutorials/basics.toml` — the shipped tutorial, embedded in the client
  through `game::tutorial::TUTORIAL`.
- `fixtures/riders.toml` — test steps with scripted riders and a bot, not
  shipped; run by both the lab and the `game` tests (same turn tick, kill,
  guarded death).

## Known facts

- Inner walls stop riders from both sides in both windings
  (`crates/lab/scenarios/inner_wall.toml`): riders close in on them and never
  touch (`physics::approach_step`), so the exact-contact escape of `contacts`
  never applies.
- Scene walls are owner-less segments: they grind at `ARENA_WALL_GRIND` (1.0).

## Test

`cargo nextest run -p tron-zero-scene` (parsing, limits, the judge, the room
config's game tables). Every shipped server config loads in both runners:
`crates/server/src/config.rs` and `crates/lab/tests/server_config.rs`. Behaviour of
a scene is checked in the lab; every shipped step's `solution` passes, and
idling and its `must_fail` near misses do not, in
`cargo nextest run -p tron-zero-lab --test tutorial`. A new step: sweep the
turn time in the lab to find the pass window, put `solution` mid-window and a
`must_fail` just before it.
