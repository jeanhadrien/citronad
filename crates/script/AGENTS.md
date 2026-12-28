# `script/` — sandboxed Luau scripting

The Luau (`mlua`) runtime for game scripts, above `game`. Root rules:
`../../AGENTS.md`.

## Boundaries

- Depends on `shared/` and `game/`; only this crate depends on `mlua`, so
  `game` stays pure Rust.
- Scripts see a script API, never ECS internals (worlds, entities, components).
- Deterministic and sandboxed: create VMs with `new_lua` (no wall clock, no
  randomness), call `sandbox(true)` before running a script, and bound its CPU
  (interrupt) and memory.
- `math` functions differ in the last bits between targets: a script result
  must not feed predicted state.
- Native and browser: Luau is C++, so wasm32 builds need a WASI SDK
  (`WASI_SDK_PATH`, `web/README.md`). The `#[global_allocator]` it needs lives
  in the client binary, never in a library.

## Test

`cargo nextest run -p citronad-script`; browser: `just check-web`, then
`web/smoke-test.mjs` to run it.
