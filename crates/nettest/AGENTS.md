# `nettest/` — real server and clients over loopback

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative).

The only end-to-end test of the netcode. Also the simulated humans of the
benchmarks (`humans` binary, used by `crates/perf`; the tests never use it).

## Boundaries

- Never depends on `citronad-client` (no GPU, audio or UI crates): clients are
  built from `client-session` and `client-core`. `bots/` is for the simulated
  humans only.
- Test code only: no game logic, no helper the apps themselves would need.
- Assert invariants, not exact numbers: wall-clock time, unseeded conditioner.

## Rules

- `cargo nextest run -p citronad-nettest` takes about two minutes and binds
  real UDP ports. Run it once, alone, at the end of a change a client can
  observe (server, client, protocol).
- Never run two copies at once, including from parallel agents or worktrees:
  overlapping runs fail spuriously.
- Re-run a failure alone before believing it. nextest retries once
  (`.config/nextest.toml`): read a FLAKY result, do not ignore it.
- A new client-observable behaviour gets one test that plays through it with a
  real client, not a unit test of both ends.
- Measurements are ignored tests: `tests/measure.rs` and `tests/latency_bench.rs`
  (`--run-ignored all --no-capture`).
