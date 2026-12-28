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
- `math` functions differ in the last bits between targets, so script results
  are server-authoritative: `set_speed_mult` and `set_rubber` reach predicted
  state only through replication. Never run a script in prediction.
- `unsafe` stays in `slot.rs` (the lent `EngineApi`) and the wasm constructors.
  Callbacks reach the API through `bindings::with_api`, and never call back into
  the VM from inside it.
- Native and browser: Luau is C++, so wasm32 builds need a WASI SDK
  (`WASI_SDK_PATH`, `web/README.md`). The `#[global_allocator]` it needs lives
  in the client binary, never in a library.

## Two kinds of script

- An experience (`ScriptExperience`) places riders itself; a match mode
  (`ScriptMatchDirector`) sits on the room's declarative rules and cannot spawn,
  pause, or change walls or physics. Its hooks run on `Playing` ticks only,
  `input` reads nothing, and a task outlives the round.
- Room files name a match mode; every runner builds it with `room_mode`, never
  `RoomMode::of`.

## Script API

Globals: `arena`, `riders`, `input`, `events`, `hud`, `audio`, `mode`, `rng`
(`bindings.rs`, rider handles in `rider.rs`), `task` and `geom` (`prelude/`).

- `modes/` holds the shipped scripts; a new match mode also goes in
  `builtin_mode` and `scene::room::SHIPPED_MODES`.
  `modes/tutorial.luau`: a step's `physics`
  forgives a mistake or leaves out what is not taught yet, never changes how the
  bike rides. Its step solutions are in `crates/lab/tests/tutorial.rs` and
  `crates/client-session/tests/local_tutorial.rs`: retune them with it. The
  brake corridor is tuned by hand and has none: don't add one.
- Entry points, returned in a table or global: `on_start`, `on_round_start`,
  `on_death(death)`, `on_tick`, `run` (spawned as a task). They run in that
  order, then the tasks. `task.wait_*` works only in a task.
- Reads show the tick's view; writes apply after the tick. A rider spawned this
  tick reads as `nil` (and not `alive`) until the next.
- Tables the host takes reject unknown keys.
- A failed script's tick is dropped. An experience pauses and shows the error;
  a match goes on, tells players only that the script failed (the trace is
  logged), and rebuilds it on later rounds a limited number of times.
- Script times are seconds (`task`, `arena.spawn`'s `script`), converted with
  `arena.hz()`.

## Test

`cargo nextest run -p citronad-script`; browser: `just check-web`, then
`web/smoke-test.mjs` to run it.
