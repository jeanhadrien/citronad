# `nettest/` — real server and clients over loopback

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative). Measurements: `NETWORK.md`.

## Purpose

Run the real server app and real client apps in one process, over loopback
UDP with a link conditioner, and assert on what the client sees. The only
end-to-end test of the netcode. Also the simulated humans of the benchmarks.

## Boundaries

- Depends on `server/`, `client-session/`, and `client-core/` (plus `shared/`, `game/`, and
  `bots/` for the simulated humans only) — never `citronad-client` (no GPU, audio, or UI crates). Test code only: no game logic, no
  helper the apps themselves would need.
- Assert invariants, not exact numbers: wall-clock time, unseeded conditioner.

## Map

- `src/server.rs`, `src/client.rs` — app harnesses, scripted key presses. `src/analysis.rs` — trace helpers.
- `src/humans.rs`, `src/bin/humans.rs` — simulated humans for `crates/perf` (idle or bot-driven headless clients, against a server here or on another machine). Benchmark tool only; the tests never use it.
- `tests/` — behaviour per topic (turns, session, chat, look, ownership, web, rounds, room modes, tuned rooms, overlay, hosted server, soldiers, interpolation). `tests/measure.rs` — measurements (`--ignored --nocapture`).

## Rules

- `cargo nextest run -p citronad-nettest` takes about two minutes and binds
  real UDP ports. Run it once, alone, at the end of a change a client can
  observe (server, client, protocol).
- Never run two copies at once, including from parallel agents or worktrees:
  overlapping runs fail spuriously.
- Re-run a failure alone before believing it.
- A new client-observable behaviour gets one test that plays through it with a
  real client, not a unit test of both ends.
