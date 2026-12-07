# `scene/` — scenes set up on the arena

Root rules: `../../AGENTS.md`.

## Purpose

A scene is what is set up before riders ride: extra walls, and per rider a
start (fixed pose or safe spawn), speed, rubber, a laid trail, and a script of
turns or a bot build. Read from TOML, checked, handed to a runner as resolved
types. The lab's scenarios wrap one; so does each tutorial step (`step`). It
also reads the game part of a room's config file (`room`), so every runner
plays the same file.

## Boundaries

- Depends on `shared/` and `bots/` only. No runner types, no ECS world access.
- The scene decides where riders begin (`Scene::place`, seeded by
  `rider_seed`/`brain_seed`); the runner only inserts the result on its own
  entities. Never copy this logic into a runner.
- Tutorial vocabulary (steps, goals, fails, prompts) stays in `step.rs`; the
  scene core knows none of it.
- `step::Judge` is the one evaluator of an attempt: pure, fed by each runner
  (`game::tutorial`, `lab::tutorial`). Runners never judge on their own.
- Times: the reader picks the unit. Lab scenarios use ticks (goldens need exact
  turns), step files use seconds.
- `Scene::check_limits` is for hosted scenes and checks authored files against
  `SimParams::DEFAULT`, never tuned values. The lab does not call it (custom arenas).
- `room::GameConfig` owns a room config's game tables (`room::TABLES`:
  `[match]`, `[round]`, `[physics]`, `[arena]`, `[bots]`, and the optional mode
  keys `mode`, `[teams]`, `[spawns]`, `[[zone]]`, `[scoring]`, `[[rule]]`). It
  takes them out of the parsed file and refuses unknown keys; the runner checks
  what is left.
  Never add a runner's table here.
- The file formats become a public contract once community servers load them:
  keep keys stable, add rather than rename.

## Map

- `lib.rs` — `Scene`, `Rider`, `Time`, script parsing, `check_limits`.
- `place.rs` — `Scene::place`, `rider_seed`, `brain_seed`.
- `room.rs` — `GameConfig`, seconds/ticks conversion. `room/mode.rs` — the mode tables, their checks and the `shared` types they resolve to.
- `rooms/` — the shipped rooms (game tables only), embedded and listed in `room::PRESETS`.
- `step.rs` — the step file, `Goal`, `Fail`, `Judge`. `tutorials/basics.toml` — the shipped tutorial.
- `fixtures/riders.toml` — test steps, not shipped; run by both the lab and the `game` tests.

## Known facts

- Inner walls stop riders from both sides in both windings
  (`crates/lab/scenarios/inner_wall.toml`): riders close in and never touch.
- Scene walls are owner-less segments: they grind at `ARENA_WALL_GRIND`.

## Test

`cargo nextest run -p citronad-scene` (parsing, limits, the judge, room
tables). Every shipped server config loads in both runners
(`crates/server/src/config.rs`, `crates/lab/tests/server_config.rs`). Every
shipped step's `solution` passes, and idling and its `must_fail` near misses
fail, in `cargo nextest run -p citronad-lab --test tutorial`. A new step: sweep
the turn time in the lab to find the pass window, put `solution` mid-window and
a `must_fail` just before it.
