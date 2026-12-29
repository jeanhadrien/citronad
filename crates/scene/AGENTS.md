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
- `room::RoomOverrides` owns the game keys of a room config
  (`room::OVERRIDE_TABLES`) and refuses unknown keys in them; the runner checks
  what is left. Never add a runner's table here. `room::GameConfig` is the older
  full format, still read by the client and the lab.
- The file formats become a public contract once community servers load them:
  keep keys stable, add rather than rename.

- A room's mode is only named here; the runner loads it through `script/`. Room
  files come from strangers: a path they name never leaves their folder. The
  one exception is an absolute `bots.roster` in an operator's file on disk
  (`perf` writes one).

## Known facts

- Inner walls stop riders from both sides in both windings
  (`crates/lab/scenarios/inner_wall.toml`).
- Scene walls are owner-less segments: they grind at `ARENA_WALL_GRIND`.

## Test

Shipped server configs must load in both runners
(`crates/server/src/config.rs`, `crates/lab/tests/server_config.rs`).
