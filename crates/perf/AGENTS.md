# `perf/` — benchmarks and profiles of the game's programs

Root rules: `../../AGENTS.md`. Usage: `docs/guides/dev.md` § Benchmarks and § Profiling.

It answers "did it get slower?" (`run`: fixed workloads, results on Bencher per
commit), "why is it slow?" (`profile`: one run under samply or Tracy) and "how
many full rooms does a machine hold?" (`capacity`). The `cargo xtask` pattern.

## Boundaries

- Links none of the game crates: it drives them through command lines, env vars
  and files, so the dependency rule (`server` and `lab` never know each other)
  holds. It knows file formats only: bench files, the server config's tables, a
  roster's `[tuning]` / `[[build]]`, BMF.
- No program knows about `perf`: each one only learns to play a given input
  for a fixed length and write its numbers as BMF (`lab match --bmf`, the
  server's `BENCH_MATCHES` / `BENCH_BMF`, `nettest`'s `humans --bmf`).
- A run never fails on performance; it fails when a program does.
- `capacity`: a combination that did not happen as asked (players, bots, tick
  rate) is failed and shows no figures; a slow one is "behind", not failed.
  `serve` must work without the repo or a toolchain: everything it needs comes
  over the control connection, except the server binary.
- Builds are one package at a time (`cargo build -p X --bin Y`): building the
  server with `nettest` or `client` would turn on the client's Bevy features.
  `perf run` builds `release` without `bots/profiling`; `perf profile` adds
  what its instrument needs and the manifest says so.
- The Bencher key comes from the environment (`BENCHER_API_KEY`, or
  `BENCHER_API_TOKEN`); never in a file of the repo. `bencher`'s output is
  scrubbed of it before it is saved.
- Child processes get a cleared environment (`CLEARED_ENV` in `run.rs`): a new
  telemetry, lobby or dev-loop variable a program reads is added there.

## Tests

- `cargo nextest run -p citronad-perf`.
- End to end: `just perf ffa --only lab --no-upload` (seconds), `--only
  server,client-net --set server.repeat=1` (one match in real time).
