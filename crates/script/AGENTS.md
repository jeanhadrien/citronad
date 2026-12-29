# `script/` — sandboxed Luau scripting

The Luau (`mlua`) runtime for game scripts, above `game`. Root rules:
`../../AGENTS.md`.

## Boundaries

- Depends on `shared/` and `game/`; only this crate depends on `mlua`, so
  `game` stays pure Rust.
- Scripts see the script API, never ECS internals (worlds, entities, components).
  Bindings stay thin over `game::api`: a rule or a check on a command belongs in
  `game`.
- Scripts are untrusted (a community room ships them). Create VMs with
  `new_lua`, register globals and preludes before `sandbox(true)`, load every
  chunk as `ChunkMode::Text` (bytecode is unverified), and bound CPU
  (`TICK_BUDGET`) and memory (`MEMORY_HEADROOM`).
- The budget counts loop turns and calls, not the work of one C function, and
  the memory limit does not see what the host allocates: no global that does
  bulk work, and bindings clip strings and cap lists before copying them.
- Deterministic: no wall clock, randomness, `require`, collector figures or
  addresses. `tostring` hides addresses, but `string.format`, interpolation and
  `pairs` order over userdata or table keys do not: never iterate a table keyed
  by riders with `pairs`, iterate `riders.all()`.
- `math` functions differ in the last bits between targets: a script never
  mutates predicted physics state (`Drive`, `Pose`, `Trail`) of a riding rider,
  and never runs in prediction.
- `unsafe` stays in `slot.rs` (what the host lends: a setup or a tick's API) and
  the wasm constructors. Callbacks reach it through `mode/bindings.rs` `init` /
  `tick` (legacy: `bindings::with_api`), and never call back into the VM from
  inside it.
- Native and browser: Luau is C++, so wasm32 builds need a WASI SDK
  (`WASI_SDK_PATH`, `web/README.md`). The `#[global_allocator]` it needs lives
  in the client binary, never in a library.

## Two hosts

- `ScriptMode` (`mode/`, registry in `presets.rs`) is the current one: a
  `game::mode::ModeController`. New work goes here.
- `ScriptExperience`, `ScriptMatchDirector`, `room_mode` and their `bindings.rs`
  / `rider.rs` are what the runners still use; delete them once none does, and
  add nothing to them.

## Script API (`ScriptMode`)

Globals: `session`, `arena`, `riders`, `zones`, `match`, `bots`, `hud`, `audio`,
`input`, `events`, `rng`, `task` and `geom` (`prelude/`).

- A global is registered once for both phases: one that only works at init or
  during a tick says so.
- An official mode plays as its room file in `scene/rooms/` does;
  `tests/modes.rs` compares them.
- `modes/` holds the shipped scripts. `modes/tutorial.luau`: a step's `physics`
  forgives a mistake or leaves out what is not taught yet, never changes how the
  bike rides. Its step solutions are in `crates/lab/tests/tutorial.rs` and
  `crates/client-session/tests/local_tutorial.rs`: retune them with it. The
  brake corridor is tuned by hand and has none: don't add one.
- Hooks, returned in a table or global: `on_init`, `on_start`,
  `on_match_start`, `on_round_start`, `on_death(death)`,
  `on_zone_enter|exit|conquered(event)`, `on_tick(dt)`, `run` (a task). They run
  in that order, then the tasks. `task.wait_*` works only in a task.
- Reads show the tick's view; writes apply after the tick. A rider spawned this
  tick reads as `nil` (and not `alive`) until the next.
- Tables the host takes reject unknown keys.
- A failed script's tick is dropped. A mode without a match pauses; a match goes
  on and rebuilds the script on later rounds a limited number of times. Online
  players are told only that it failed (the trace is logged).
- `load` errors name the script's code and the host's files: a runner does not
  send them to players.
- Script times are seconds (`task`, `arena.spawn`'s `script`), converted with
  the session's rate.

## Test

`cargo nextest run -p citronad-script`; browser: `just check-web`, then
`web/smoke-test.mjs` to run it.
