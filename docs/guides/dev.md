# Dev Build

Day-to-day development on Windows. Which commands to start for which setup
(web client, prod lobby, GCP): `docs/guides/run.md`. `just` lists the tasks.

## Prerequisites (one-time)

- Rust (MSVC host) from <https://rustup.rs>, and the Visual Studio C++ build
  tools.
- For the browser build only: a WASI SDK (`web/README.md`).
- PowerShell 7 (`pwsh`): the `just` recipes run in it.
- `winget install Casey.Just`
- `cargo install --locked cargo-nextest`

## Pitfalls

- Run cargo from Windows, not from WSL on the same checkout: WSL's bridge
  writes inconsistent mtimes and cargo rebuilds everything.
- The client's `dev` feature links Bevy as a DLL. Use it through `just client`
  or `just play`, which set the flags it needs to link on Windows and build in
  `target/dyn`; never with `--release` or for the web build.
- If a running game locks `target\debug\*.exe` ("Access is denied"),
  `cargo check`, `clippy` and library tests still work.
- sccache (your own `~/.cargo/config.toml`; the repo sets none): use 0.20 or
  newer. Older ones fail on crates with many dependencies with `The filename
  or extension is too long. (os error 206)`.
- Cargo builds that share a target directory wait for each other ("Blocking
  waiting for file lock").
- nextest skips doctests: `cargo test --workspace --doc`.

### Worktrees

A new git worktree has an empty `target/` and a cold first build. On Windows,
seed it from the main checkout's build:

```
just worktree C:\dev\citronad-foo feat/foo          # new branch from HEAD
./scripts/new-worktree.ps1 C:\dev\citronad-foo -SeedOnly -Dirs dyn   # reseed (delete target\dyn first)
git worktree remove C:\dev\citronad-foo             # drops only its links
```

The script hardlinks `target/dyn`, `debug` and `release`, and refuses while a
build runs in the base.

- Never hardlink or junction a `target/` by hand: a build in one tree would
  rewrite the other's fingerprints.
- A game running from one tree locks its exe and DLLs; the other tree cannot
  relink them until it has built its own.

## Local play (`just play`, `just play release`)

On Windows it opens a server window and a client window; on Linux and macOS the
server runs in the background and stops with the client. The client joins by
itself with a simulated 20 ms round trip.

Any of the variables below can live in a `.env` at the repo root (copy
`.env.example`), which `just` loads. A variable set in your shell wins. A bare
`cargo run` reads neither.

| Variable | Effect |
|----------|--------|
| `CITRONAD_SIM_LATENCY_MS` | Simulated round-trip latency of the client. `0` disables; `just play` defaults to 20. |
| `CITRONAD_SIM_JITTER_MS` | Uniform ± jitter, each direction. |
| `CITRONAD_SIM_LOSS_PCT` | Packet loss percentage, each direction. |
| `CITRONAD_TICK_HZ` | Tick rate of server and client (`just play` passes 120 to both, over the config). A client at another rate switches to the server's and joins again. The lab runs at 120 only. |
| `CITRONAD_AUTOCONNECT` | `host:port` to join at startup, retried until the server is up. Any menu action by hand turns it off. |
| `CITRONAD_CONFIG_FILE` | Use this settings file instead of the platform one. |
| `CITRONAD_BOT_DEBUG` | `1`, on server and client: bot overlay (goal, phase, target). |
| `MANAGER_URL` | Lobby for the server browser. |

Server game settings come from `SERVER_CONFIG=path` (keys and env vars:
`docs/guides/building.md`); `just play` uses
`crates/server/config/local.toml`.

The client's settings are in `%APPDATA%\citronad\client.json`.
`just reset-settings` moves it to `client.json.bak`, so you play as a new
player; rename it back to restore. The lobby URL is taken from `MANAGER_URL`,
else the settings file, else the build-time `CITRONAD_MANAGER_URL`, else
`http://localhost:3001`.

## Workbench (live tuning)

`just play` and `just client` build the desktop client with the `workbench`
feature (a plain `cargo run` does not). **F10** opens the panel. Hints are not
limits: typed values are never clamped or checked.

- **Save tab** writes changed values into the files their defaults come from
  (client consts, `shared` consts, `local.toml`, `rosters/default.toml`,
  `sounds.toml`). `git diff` is the review; committing is JH's call. After a
  `shared` const changes, `just bless`.
- **Match** and **Bots** tabs edit the hosted match: menu "Host a server", join
  it, then **Apply at next break** (a break between rounds with at least 0.5 s
  left; match rules apply at the next match). When you are not hosting they are
  read only. A roster change changes the bots' rating ids.
- **Lightcycle model**: edit `assets/lightcycle_volume.blend` (object
  `Tron_Lightcycle_Monocoque`), then `just export-model`. Needs Baku (`ba` on
  PATH, or `%LOCALAPPDATA%\baku\bin\ba.cmd`). A running workbench client
  reloads the model.
- **Audio**: `just audio-placeholders` regenerates the placeholder sounds
  (needs ffmpeg).

## Telemetry (local SigNoz)

The server exports metrics and WARN/ERROR logs over OTLP/HTTP only when
`OTEL_EXPORTER_OTLP_ENDPOINT` is set.

`just play` and `just dev-cloud` run through `scripts/with-otel.ps1` (`.sh`
elsewhere), which picks the endpoint:

1. `OTEL_EXPORTER_OTLP_ENDPOINT` if set.
2. A collector already answering on `localhost:4318` or `14318`.
3. `svc/signoz-otel-collector` in namespace `signoz` of the current `kubectl`
   context: it port-forwards to 4318 (14318 when something else holds 4318; on
   Rancher Desktop a `wslrelay` listener can sit there without answering).
4. Else telemetry is off, and `CITRONAD_TELEMETRY=off` keeps a release client
   off the public endpoint.

The local backend is SigNoz in the Rancher Desktop cluster:
`kubectl -n signoz port-forward svc/signoz 8080:8080`, then
<http://localhost:8080> (filter on `service.name`).

| Server variable | Effect |
|-----------------|--------|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Base URL; `/v1/metrics` and `/v1/logs` are appended. |
| `OTEL_EXPORTER_OTLP_HEADERS` | `key=value,...` sent with every export (a collector's token). Never logged. |
| `OTEL_METRIC_EXPORT_INTERVAL` | Milliseconds (60000 by default; 10000 is handy locally). |
| `OTEL_RESOURCE_ATTRIBUTES` | Extra resource attributes, e.g. `cloud.region=europe-west1`. The client ignores it. |

### Client export

What is sent, and when nothing is: `PRIVACY.md`. A debug build exports only
with `OTEL_EXPORTER_OTLP_ENDPOINT` set, and the Settings toggle must be on. In
the browser the endpoint is a URL parameter, read on a local dev host only, and
the collector must allow the page's origin (CORS).

Check the client path with no window:

```
kubectl -n signoz port-forward svc/signoz-otel-collector 14318:4318
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:14318 cargo run -p citronad-client --example export_smoke
```

It sends made-up figures, a warning and a caught panic, and prints its session
id. Look for that `service.instance.id` in ClickHouse
(`kubectl -n signoz exec chi-signoz-clickhouse-cluster-0-0-0 -c clickhouse --
clickhouse-client -q ...`), tables `signoz_metrics.time_series_v4` and
`signoz_logs.logs_v2`.

## Lobby and netcode tests

- Lobby: `just lobby` (first `bun install` in `server-manager/`). API:
  `server-manager/README.md`.
- `just dev-cloud` announces a loopback address on the **public** list; close
  the server window when done.
- `just test-net` runs real server and client apps over loopback UDP
  (`crates/nettest`). It uses the wall clock and unseeded loss: re-run a
  failure alone before treating it as real. Arrival-margin table:
  `cargo test -p citronad-nettest --test measure -- --ignored --nocapture`.
  Contract: `docs/specs/netcode.md`.

## Debugging netcode with a replay

### Headless cutoff

```powershell
just net-scenario cutoff
just net-scenario cutoff --turn-ticks 245..247 --rtt-ms 80
just net-scenario cutoff --turn-ticks 246 --rtt-ms 80 --jitter-ms 4 --loss 0.02
```

`nettest` runs the server and two headless clients over real loopback UDP.
Run it alone, not alongside `just test-net`. The first round measures when
A draws level with B by grinding B's trail. Each following round presses A's left
key once, one tick later per round. The range is inclusive; offsets are from
the round's unfreeze tick. Compare the requested press, the tick A predicted,
the server's actual turn or rejection, and who hit whose trail. Jitter and
loss apply in each direction; runs take real time and can differ.

On desktop, **History → Open file...** and select `server.ctrp` in the printed
`target\net-scenarios\citronad-cutoff-…` folder. Keep `A.ctrp` and `B.ctrp`
beside it. The files open in place, not as saved History entries. To play a
single client recording on its own timeline, open that file directly.

Pause with `Space`, step with the left/right arrows, and click **Server**,
**A** or **B** to switch recorded worlds at the same server playhead. Each
client viewpoint follows its own rider. Alignment uses that client's estimate
of server time. Between successive samples the last recorded view stays on
screen; outside coverage the viewpoint is unavailable. Select A or B before
opening `F4` to compare that client with truth.

### Online match

Every online match leaves a client track. A server with replays on (`[replay]
enabled`, the default) uploads its truth track to its manager at the end of the
match. Spec: `docs/specs/replay.md`.

1. `just lobby`, then `$env:SERVER_CONFIG = "crates/server/config/local.toml"; just server`.
   Without the lobby the truth track is dropped.
2. Start a client over a bad link:

   ```powershell
   $env:CITRONAD_SIM_LATENCY_MS = "120"; $env:CITRONAD_SIM_JITTER_MS = "25"
   $env:CITRONAD_SIM_LOSS_PCT = "3"; $env:CITRONAD_AUTOCONNECT = "127.0.0.1:5000"
   just client
   ```

3. Play a match and let the server finish it.
4. Menu, HISTORY, `FULL REPLAY` on its row to download the truth track, open it,
   then `F4`.

### Comparison drawer

In the drawer, `V` switches "same moment" / "same tick", and `N` / `B` jump to
the next / previous problem.

- Ghosts: green diamond = predicted, yellow circle = drawn, magenta square =
  received, red and white crosses = before and after a correction.
- "Same moment" offsets are ticks against the server now (predicted can be
  negative when input delay covers the round trip). The server time is the
  client's estimate, ± half the round trip at worst.
- "Same tick" offsets are how long after the server each side had that tick.

`CITRONAD_OPEN_REPLAY=<truth file>` opens a replay at start.

## Lab (headless scenarios)

`lab --help` and `lab <tournament|tune|ladder> --help` list every flag. A
scenario places riders and schedules their actions per tick
(`crates/lab/src/scenario.rs`, examples in `crates/lab/scenarios/`; y points
up):

```
just lab crates/lab/scenarios/grind.toml --sample 60 --png grind.png
just lab my.toml --until 150 --view 1190,0,60 --png zoom.png
just lab my.toml --frames frames --every 30
just lab crates/lab/scenarios/bot_duel.toml --seed 7     # bots: same seed, same game
```

The output is a JSONL event trace plus a `#` summary. After an intended
behaviour change, `just bless` regenerates the golden traces; review the diff.
A scenario without a golden fails. How bots decide: `crates/bots/AGENTS.md`.

### Tournaments (comparing bot builds)

```
just lab tournament crates/lab/suites/rounds4.toml --quick
just lab tournament crates/lab/suites/ffa4.toml --no-noise --threads 4 --json ffa4.json
```

Suite format: `crates/lab/src/tournament.rs`. To prove a bot change, run the
same suite before and after. `--quick` is the normal way to measure; full seed
counts are for a rare final check. Runs use half the cores unless `--threads`
says otherwise, and the results do not depend on the thread count.

Reading the columns:

- self-kill share: unforced wall and own-trail deaths / all deaths;
- forced kill: a wall or own-trail death where an opponent's recent trail
  closed the pocket (`crates/lab/src/forced.rs`). Lab only: the sim and the
  ranked rating still credit the obstacle faced;
- idle share: alive ticks with no living enemy in range and none closing in;
- win rate: last-standing setups only, and most rounds time out;
- pattern: share of the ridden path that repeats a motif
  (`crates/lab/src/pattern.rs`). It is a proxy: wandering bots score 0.05 to
  0.1 by chance, the artist 0.5 to 0.6. Compare builds, not absolute values;
- decision cost (last sections) is wall-clock: never compare it across
  machines or thread counts, never assert on it. Use `--threads 2` on a quiet
  machine, and trust p99.9 over the worst tick.

### Tune (sweeping a build's knobs and weights)

```
just lab tune crates/lab/tuning/rounds4.tune.toml --out best.toml --json sweep.json
```

Format: `crates/lab/src/tune.rs`. A parameter flagged DEAD changes no metric in
that setup. Few seeds make a noisy fitness: read a sweep as a hint.

### Ladder (generated difficulty rungs)

```
just lab ladder crates/lab/tuning/duel.ladder.toml --out ladder.toml
```

Format: `crates/lab/src/ladder.rs`. The report says whether each rung beats the
one below; the roster is written either way. After a brain change that moves
strengths, regenerate `crates/bots/rosters/ladder.toml` and rename the rungs by
hand. The server's roster, `crates/bots/rosters/default.toml`, is written by
hand and embedded at build time (`bots.roster` in a config loads another file).

## Benchmarks (perf)

`perf` plays a fixed workload (a bench file in `crates/perf/benches/`) and
uploads the numbers to [Bencher](https://bencher.dev/perf/citronad-rust)
(project `citronad-rust`, testbed `jh-desktop`). Targets: `lab`, `server`,
`client-net`, `client-frame` (a real window).

```
just perf ffa                                     # lab, server, client-net; uploaded
just perf ffa --only lab --set riders=32
just perf ffa --only lab --with timing            # plus the bot kernel counters
just perf ffa --only server --set round.secs=30   # other keys override the config
just perf ffa --no-upload
```

Results: `target/perf/<date>-<sha>[-dirty]-<label>/` (`manifest.json`,
`bencher.bmf`, per-repeat logs).

- Upload needs `BENCHER_API_KEY` and the CLI
  (`irm https://bencher.dev/download/install-cli.ps1 | iex`). It refuses a
  dirty tree unless `--allow-dirty`.
- Latencies are nanoseconds. The lab is within about 1% run to run; server and
  clients run on the wall clock and share the machine, so keep it quiet.
- A changed decision hash is a warning: the bots decide differently, so the
  times are not comparable.

## Capacity

`perf capacity` measures the CPU cost of full rooms (sweep files in
`crates/perf/capacity/`).

```
just capacity                      # default sweep, all on this machine
just capacity run my-sweep.toml
```

On one machine the simulated players share the CPU with the server: only two
machines size a VM. Build `perf` and `citronad-server` for the server's OS from
the same commit and copy both over:

```
./perf capacity serve --server-bin ./citronad-server   # server machine
just capacity run default --server SERVER_IP:7100      # players' machine
```

Open to the players' machine only: TCP 7100 (unauthenticated, it starts the
server with the config it is sent) and UDP from 5600, two ports per room.

- Size for the frame rate real players use (`fps` in the sweep): the server's
  cost rises with it.
- Shared-core VMs (e2-small) burst, so a short sweep overstates capacity: use a
  large `secs`.
- A `FAILED` row has no figures (a player missing, a client too slow, a server
  that exited). `kept up` means no tick dropped and late p99 under one tick.

## Profiling

`just profile <bench> --with samply|tracy [--only T]` runs one workload under a
profiler, captures in the run directory. Usual path: Bencher shows a
regression, Tracy shows which system grew, samply shows which lines.

### samply (CPU sampling)

Setup: `cargo install --locked samply`; the Windows Performance Toolkit
([ADK installer](https://go.microsoft.com/fwlink/?linkid=2243390), that
component only); for text reports
`npm install -g @firefox-devtools/profiler-cli`. samply asks for elevation and
writes about 1 GB a minute of temporary kernel trace: keep recordings short.

```
just profile ffa --only server --with samply
samply load target\perf\<run>\server\1.json.gz          # browser UI
profiler-cli load target\perf\<run>\server\1.json.gz --with-samply
profiler-cli thread list                                # then thread select t-N
profiler-cli thread samples-top-down --max-lines 60
profiler-cli stop --all                                 # always: the daemon locks the folder
```

Bot looks run on `BOT_THREADS` workers: read every busy thread, not only the
main one. Exclude the sleeping main loop with `--excludes-function <f-N>` (the
handle of `NtWaitForSingleObject`). Building with `--features profiling` keeps
the planner's phases as separate frames; never use it in a benchmark.

### Tracy (timeline)

```
just profile ffa --only server --with tracy
```

The GUI and `tracy-capture` must match the client library:
`tracy-client-sys` 0.31.0 (pinned in `crates/bots/Cargo.toml`) is **Tracy
0.15.0**. Unpack
[windows-0.15.0.zip](https://github.com/wolfpld/tracy/releases/tag/v0.15.0)
outside the repo and put `tracy-capture.exe` on `PATH` or in `TRACY_CAPTURE`.
A Bevy bump can move `tracy-client`: bump the pin and the GUI together.

## Manual checks

The windowed UI (menu, HUD, death panel, respawn) has no automated tests: it
needs a human running the client.
