# Spike: Luau scripting through `mlua`

**Result: it works** on Windows native, in the browser build and in CI. The
browser side needs a WASI SDK and three workarounds that `mlua` does not ship.

- `mlua` 0.12.3 (`mlua-sys` 0.14.0, `luau0-src` 0.24.1+luau748), features
  `luau` + `vendored`. No Lua 5.4/5.5 fallback was needed.
- Proof: `crates/game/src/lua_spike.rs` (Rust call, Rust error caught by
  `pcall`, coroutines resumed by the host, sandbox). Run by a native test and
  by the client at startup (`luau smoke test: 42,100,done`).
- Green CI: <https://github.com/jeanhadrien/citronad/actions/runs/52313966629>
  (commit `ac103a2`).

## Windows setup

Native needs nothing new: MSVC compiles Luau (about 30 s, once per profile).

Browser, once:

1. Unpack [WASI SDK 34](https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-34)
   and set `WASI_SDK_PATH` to the folder (shell, or the root `.env` for `just`).
2. `wasm-bindgen-cli` matching `Cargo.lock` (0.2.130, already required on `main`).

Pain points:

- A plain `cargo check --target wasm32-unknown-unknown` now **fails** (no
  `clang++`): only `web/build.ps1` / `build.sh` set the compiler variables. The
  same applies to rust-analyzer set to the wasm target.
- `sccache`, if configured, wraps the WASI clang too; no problem seen.

## Browser: what was needed

1. **Compiler flags** (`web/build.*`): WASI clang targeting `wasm32-wasip1`,
   standard Wasm exceptions (`-wasm-use-legacy-eh=false`).
2. **Link** (`crates/game/build.rs`): `c++abi`, `unwind`, `c`,
   `wasi-emulated-process-clocks`. A build script, because setting `RUSTFLAGS`
   would replace the flags in `.cargo/config.toml`.
3. **One allocator**: Rust uses WASI libc's `posix_memalign`/`free` in the
   browser build (as in `mlua`'s own wasm tests). This changes the allocator of
   the whole client, not just Luau.
4. **C++ static constructors** (not in `mlua`'s docs): nothing runs them, and
   `Lua::new()` then traps with `divide by zero`. The build succeeds; only
   running it shows this. `lua_spike` calls `__wasm_call_ctors` once. It runs
   every constructor in the module, so nothing else must call it.
5. **WASI imports**: 8 functions (environ, clock, fd, exit), provided by
   `web/wasi.js` through an import map. It captures the module memory by
   wrapping `WebAssembly.instantiate`, since `main` runs inside `init()`.
   `@bjorn3/browser_wasi_shim` is the library alternative if the list grows.

`mlua` tests `wasm32-unknown-unknown` under Wasmtime. The `wasm-bindgen` +
browser combination is ours to maintain.

**Verified:** `web/smoke-test.mjs` loads `web/dist` in headless Chrome (local
Windows, CI Windows and Linux). Under the shipped `wasm-release` profile
(fat LTO) it passed locally; CI builds `release` only. Firefox and Safari were
**not** tested.

**Browser floor** (from memory, check before shipping): standard Wasm
exceptions need about Chrome 137, Firefox 131, Safari 18.4. Older browsers
cannot load the game at all, not only the scripts.

## Size

`citronad-client_bg.wasm` after `wasm-bindgen`, no `wasm-opt`; bytes, `gzip -9`.
Baseline is `main` at `17073ec`.

| Profile | | main | spike | delta |
|---|---|---|---|---|
| `release` | raw | 101,636,413 | 102,972,537 | +1.34 MB |
| | gzip | 20,903,507 | 21,442,651 | +0.54 MB |
| `wasm-release` (shipped) | raw | 83,988,292 | 80,210,517 | -3.78 MB |
| | gzip | 18,704,215 | 18,543,370 | -0.16 MB |

Take the `release` delta as Luau's cost. The shrink under `wasm-release` is
unexplained; do not count on it.

Local `wasm-release` builds took 913 s (spike) and 817 s (`main`), one run
each on a `target/` of different warmth: not a fair comparison.

## CI

`.github/workflows/mlua-spike.yml`, cold cache:

| Job | Total | Main steps |
|---|---|---|
| Windows | 56 min | clippy 13 min, game tests 11 min, web build 27 min |
| Linux | 12 min | web build 11 min |

The Windows time is the whole workspace on a cold cache, not Luau.

The toolchain is pinned to 1.100.1: **clippy 1.101 fails on existing code**
(`items_after_test_module` in `shared`). `lint.yml` uses `stable`, so the next
PR to `main` will likely hit it, with or without this spike.

## Before merging anything like this

- `deploy.yml` `client-web`: add the "Install WASI SDK" step (copy it from the
  Linux job). `web/build.sh` does the rest.
- `deploy.yml` `server` / `Dockerfile.server`: `game` now pulls Luau into the
  server, so the builder image needs a C++ compiler. The Rust bookworm image
  should have `g++`; **not built or tested**.
- `lint.yml` and the Windows client job: no change expected.
- Move the allocator and constructor call to the client binary or a small
  `script` crate; do not leave them in `game`.
- Decide whether `server` and `lab` should carry Luau at all.

## Design risks for real scripting

- **Determinism across targets.** The browser predicts with WASI libm, the
  server computes with MSVC or glibc. `math.sin`, `pow` and friends can differ
  in the last bits. Scripts that touch predicted state need the same care as
  the sim (own math functions, or server-only scripts).
- `sandbox(true)` does not remove `os.clock`, `os.time` or `math.random`, and
  does not limit CPU. A real API must remove them and set an interrupt and a
  memory limit.

## Verdict

Native: smooth. CI: cheap (one download step). Browser: workable but fragile,
with a hand-kept shim, a linker-level constructor call and a toolchain path
that differs from plain `cargo`. Worth it if scripts must run **in the
browser** (prediction, offline play). If scripts can be server-only, skip the
browser half: it is where all the pain is.
