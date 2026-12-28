# `scene/` — scenes set up on the arena

What is set up before riders ride, read from TOML and handed to a runner as
resolved types: lab scenarios and the game tables of a room config (`room`), so every runner plays the same file.
Root rules: `../../AGENTS.md`.

## Boundaries

- Depends on `shared/` and `bots/` only. No runner types, no ECS world access.
- The scene decides where riders begin (`Scene::place`, seeded); the runner only
  inserts the result on its own entities. Never copy this logic into a runner.
- Times: the reader picks the unit. Lab scenarios use ticks (goldens need exact
  turns).
- `Scene::check_limits` checks authored files against `SimParams::DEFAULT`,
  never tuned values.
- `room::GameConfig` owns the game tables of a room config (`room::TABLES`) and
  refuses unknown keys in them; the runner checks what is left. Never add a
  runner's table here.
- The file formats become a public contract once community servers load them:
  keep keys stable, add rather than rename.

- A room's `script` is only resolved here (`GameConfig::mode_script`); the
  runner compiles it through `script/`. Room files come from strangers: a path
  they name never leaves their folder.

## Known facts

- Inner walls stop riders from both sides in both windings
  (`crates/lab/scenarios/inner_wall.toml`).
- Scene walls are owner-less segments: they grind at `ARENA_WALL_GRIND`.

## Test

Shipped server configs must load in both runners
(`crates/server/src/config.rs`, `crates/lab/tests/server_config.rs`).
