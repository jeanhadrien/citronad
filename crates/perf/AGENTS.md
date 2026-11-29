# `perf/` — benchmarks and profiles of the game's programs

Root rules: `../../AGENTS.md`. Usage: `docs/guides/dev.md` § Benchmarks and § Profiling.

## Purpose

Answer "did it get slower?" (fixed workloads, the same way every time, results
on Bencher per commit) and "why is it slow?" (one run under samply or Tracy).
The `cargo xtask` pattern: a binary `perf` that builds the programs, runs them
as child processes on a bench file's workload, collects their numbers and
uploads them. `just perf <bench>` and `just profile <bench>` only call it.

## Boundaries

- Links none of the game crates (no `shared`, `bots`, `scene`, `server`,
  `lab`, `client`, `nettest`): it drives them through command lines, env vars
  and files, so the dependency rule (`server` and `lab` never know each
  other) holds. It knows file formats only: bench files, the server config's
  tables, a roster's `[tuning]` / `[[build]]`, BMF.
- No program knows about `perf`: each one only learns to play a given input
  for a fixed length and write its numbers as BMF (`lab match --bmf`, the
  server's `BENCH_MATCHES` / `BENCH_BMF`, `nettest`'s `humans --bmf`).
- A run never fails on performance; it fails when a program does.
- Builds are one package at a time (`cargo build -p X --bin Y`): building the
  server with `nettest` or `client` would turn on the client's Bevy features.
  `perf run` builds `release` without `bots/profiling`; `perf profile` adds
  what its instrument needs (`--profile profiling` for samply, `--features
  tracy`) and the manifest says so.
- The Bencher key comes from the environment (`BENCHER_API_KEY`, or
  `BENCHER_API_TOKEN`); never in a file of the repo. `bencher`'s output is
  scrubbed of it before it is saved.

## Map

- `main.rs` — the verbs (`run`, `profile`), the run directory
  (`target/perf/<date>-<sha>[-dirty]-<label>/`), the manifest, the decision
  hash check (warns when the lab's bots decided differently from the last run
  of the same label), the summary.
- `bench.rs` — bench files, `--set` (bench keys, `riders`, else a config
  override), the label (`ffa`, `ffa.bots=31`; repeat counts and timeouts are
  not part of it).
- `workload.rs` — the run's `input/`: `config.toml` (overrides, `[session]
  seed`, `bots.roster` pointing at `roster.toml`), `roster.toml` (cycled up to
  `bots` seats, `Name 2`, `Name 3`...), `humans.toml` (one build per human,
  `Human k`, for `behaviour = "bot:<build>"`).
- `run.rs` — targets (`lab`, `server`, `client-net`, `client-frame`),
  instruments (`timing`, `tracy`, `samply`), the builds they need, the child
  processes (env cleared of telemetry, lobby, ranked and dev-loop variables
  and cargo's `CARGO_MANIFEST_DIR`, `CITRONAD_TELEMETRY=off`), samply and
  `tracy-capture` wrappers, timeouts. A server outlives the client by
  `GRACE_SECS` at most: it would wait for a human that left. A failed session
  ends the run, keeps the finished repeats and blocks the upload.
  The server targets share one session per repeat: the server in bench mode
  (`BOT_VALVE=off`, `BOT_THREADS`, `WEB_PORT=0`, a free port) and the
  `humans` process, which stops when the server's BMF appears.
- `frame.rs` — the `client-frame` target (the real client as one human, its
  assets from `crates/client` through `BEVY_ASSET_ROOT`).
- `cargo.rs` — builds, executable path from `--message-format=json`.
- `bencher.rs` — the fold (median, min and max as bounds), name prefixes,
  `bencher run --adapter json --file` with a t-test threshold on `latency`.
- `benches/` — bench files (`ffa.toml`).

## Tests

- `cargo nextest run -p citronad-perf` — bench parsing, `--set`, labels,
  build lookup, the fold, dates.
- End to end: `just perf ffa --only lab --no-upload` (seconds), `--only
  server,client-net --set server.repeat=1` (one match in real time).
