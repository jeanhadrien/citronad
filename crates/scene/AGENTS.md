# `scene/` — scenes set up on the arena

What is set up before riders ride, read from TOML and handed to a runner as
resolved types: lab scenarios, tutorial steps (`step`) and the game tables of a
room config (`room`), so every runner plays the same file.
Root rules: `../../AGENTS.md`.

## Boundaries

- Depends on `shared/` and `bots/` only. No runner types, no ECS world access.
- The scene decides where riders begin (`Scene::place`, seeded); the runner only
  inserts the result on its own entities. Never copy this logic into a runner.
- Tutorial vocabulary (steps, goals, fails, messages) stays in `step.rs`; the
  scene core knows none of it.
- `step::Judge` is the one evaluator of an attempt. Runners never judge on their
  own.
- Times: the reader picks the unit. Lab scenarios use ticks (goldens need exact
  turns), step files use seconds.
- `Scene::check_limits` checks authored files against `SimParams::DEFAULT`
  (a tutorial step: its own `physics`), never tuned values.
- A step's `physics` forgives a mistake or leaves out what is not taught yet. It
  never changes how the bike rides: speed and turns feel as in a match.
- `room::GameConfig` owns the game tables of a room config (`room::TABLES`) and
  refuses unknown keys in them; the runner checks what is left. Never add a
  runner's table here.
- The file formats become a public contract once community servers load them:
  keep keys stable, add rather than rename.

## Known facts

- Inner walls stop riders from both sides in both windings
  (`crates/lab/scenarios/inner_wall.toml`).
- Scene walls are owner-less segments: they grind at `ARENA_WALL_GRIND`.

## Test

Shipped server configs must load in both runners
(`crates/server/src/config.rs`, `crates/lab/tests/server_config.rs`). Every
shipped step's `solution` passes, and idling and its `must_fail` near misses
fail: `cargo nextest run -p citronad-lab --test tutorial` (also runs
`fixtures/riders.toml`, test steps that are not shipped). A new step: sweep the
turn time in the lab to find the pass window, put `solution` mid-window and a
`must_fail` just before it. A step JH tunes by hand (the brake corridor) has no
`solution` and no check: don't add one.
