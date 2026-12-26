# Dev Build

Day-to-day development on Windows. Builds run natively on Windows for fast iteration and a visible game window. Which commands to start for which setup (web client, prod lobby, GCP): `docs/guides/run.md`.

## Prerequisites (one-time)

- **Windows Rust** — install via `https://win.rustup.rs/x86_64` (MSVC host). Pins to `stable` via `rust-toolchain.toml`.
- **MSVC C++ build tools** — Visual Studio 2022 Build Tools with the `VC.Tools.x86.x64` workload. rustup detects it automatically.
- **bacon** and **cargo-nextest** — `cargo install --locked bacon cargo-nextest` (watch loop and test runner).
- **just** — `winget install Casey.Just` (or `cargo install --locked just`): the task runner. `just` in the repo lists the tasks of the root `justfile` (play, dev-cloud, lint, tests, lab, perf, profile, web, lobby); on Windows they run in PowerShell 7 (`pwsh`).
- Open a **new** shell after install so `%USERPROFILE%\.cargo\bin` is on PATH. Verify: `where cargo` prints `C:\Users\<you>\.cargo\bin\cargo.exe`.

## Repo location

`C:\dev\citronad` — the Windows filesystem. Editable from WSL at `/mnt/c/dev/citronad`, but **run all cargo commands from Windows**. WSL's 9P bridge can write inconsistent mtimes that force cargo to recompile everything; staying on the Windows side for builds avoids that.

## The dev loop

From PowerShell / Windows Terminal, in `C:\dev\citronad`:

```
cargo run -p citronad-client --features dev   # builds + runs the client (opens a window)
cargo run -p citronad-server     # builds + runs the headless server
cargo check -p citronad-client   # type-check only, no codegen — fastest feedback
cargo clippy --workspace --all-targets -- -D warnings   # the lint gate
cargo fmt -- --check
cargo nextest run --workspace    # tests (config: .config/nextest.toml)
cargo test --workspace --doc     # doctests (nextest skips them)
```

The common ones are also `just` tasks: `just lint`, `just test`, `just test-sim`,
`just test-lab`, `just bless`, `just test-net`, `just server`, `just client`.

The client's `dev` feature links Bevy as a DLL (`bevy/dynamic_linking`), so an
edit re-links only our code (about 2.7 s instead of 3.4 s for a client-only
change). Dev only: never with `--release` or for the web build. Building with
and without it keeps two builds of Bevy in `target/`.
Launch it through `cargo run`, which puts the Bevy and std DLLs on `PATH`.

If a running game locks `target\debug\*.exe` ("Access is denied"), `cargo check`,
`clippy` and `cargo test` for library crates still work; only linking the
binaries fails.

If you use sccache (a `rustc-wrapper` in your own `~/.cargo/config.toml`; the
repo does not set one), use version 0.20 or newer. Since Cargo 1.100, rustc
gets one `-L dependency=` path per dependency, and sccache 0.17 to 0.19 start
rustc with that whole line instead of an argument file: builds of crates with
many dependencies (`bevy_internal`, `web-sys`) stop with `The filename or
extension is too long. (os error 206)`. Update with `cargo install --locked sccache`.

### Worktrees

A new git worktree has an empty `target/`, so its first build is a cold one
(several minutes; sccache misses most crates, because absolute paths enter its
keys). On Windows, start it from this checkout's build instead:

```
just worktree C:\dev\citronad-foo feat/foo          # new branch from HEAD, seeded from the main checkout
./scripts/new-worktree.ps1 C:\dev\citronad-foo -SeedOnly -Dirs dyn   # reseed (delete target\dyn first)
git worktree remove C:\dev\citronad-foo             # drops only its links
```

`scripts/new-worktree.ps1` hardlinks the compiled outputs of `target/dyn`,
`debug` and `release` (shared on disk, about 0.1 GB of real copies) and copies
what Cargo rewrites in place (fingerprints, dep-info, build-script outputs).
It refuses while a build runs in the base (stop bacon). The first build in the
new worktree recompiles what differs from the base and the crates that bake
their checkout's path in (`env!("CARGO_MANIFEST_DIR")`): seconds, not minutes.

- Never hardlink or junction a `target/` by hand: a build in one tree would
  rewrite the other's fingerprints.
- A game running from one tree locks its exe and DLLs; the other tree cannot
  relink them until it has built its own.
- Each tree owns only what it rebuilds. To reclaim space, delete its
  `target\<dir>` and reseed.

### Watch loop (bacon)

`bacon` re-runs a job on save and shows the errors in place. Jobs live in
`bacon.toml`:

```
bacon                 # clippy over the workspace (the lint gate), the default
bacon test            # cargo nextest run -p citronad-shared
bacon server          # restart the server on each change
bacon client          # restart the client (dev feature) on each change
```

Inside bacon, `?` lists the keys (`c` clippy, `t` test, `q` quit);
`bacon test -- -p citronad-lab` targets another package. Set
`CITRONAD_BOT_DEBUG=1` first for the bot overlay (each
bot's goal and phase, a line to the rider the goal is about). Split panes in Windows Terminal
with `Alt+Shift+D` / `Alt+Shift+-`.

Typical setup: one pane on `bacon` (a clean pane means CI's lint gate passes),
and `just play` when you want to play. Keep a single bacon
running: every cargo command shares `target/`, so a second one waits on
"Blocking waiting for file lock". `bacon client` restarts the game window on
every save (including `shared`), which suits visual tweaks, not long sessions.

## What to expect

- **First build:** several minutes — cargo downloads and compiles ~850 dependency crates (bevy + lightyear are large). One-time.
- **Edit your own code → `cargo run`:** seconds. Cargo recompiles only the crate you changed and re-links. Dependencies stay cached in `target/`.
- **No edit → `cargo run`:** ~1–2s. Cargo fingerprints, finds nothing stale, launches the existing `.exe`.
- **Big rebuilds only when:** you `cargo clean`, change a `Cargo.toml` dependency version, or toggle features. Rare.

If a build mysteriously rebuilds from scratch, you probably touched the repo from WSL. Run `git status` from Windows and rebuild from there.

## Targets

- `citronad-shared` — lib, the simulation core (no transport, no rendering).
- `citronad-bots` — lib, the bot brain.
- `citronad-scene` — lib, scenes, tutorial steps and a room config's game tables.
- `citronad-game` — lib, the game as ECS systems shared by the server, the client's local play and the lab.
- `citronad-server` — lib + bin, headless server.
- `citronad-client` — lib + bin, rendering and UI; the lib holds the logic so tests can drive it without a window.
- `citronad-lab` — lib + bin, headless deterministic scenario runner (see below).
- `citronad-nettest` — lib + tests, real server and clients over loopback UDP (see below).
- `citronad-telemetry` — lib, OTLP export (see § Telemetry).
- `citronad-perf` — bin, benchmarks and profiling (see § Benchmarks).
- `server-manager/` — Bun/TypeScript lobby service (see its README).

The browser client (`wasm32-unknown-unknown`) is built with `web/build.ps1` / `web/build.sh`; see `web/README.md` and `docs/guides/building.md`.

## One-click local test (`just play`)

```
just play            # dev profile
just play release    # --release (longer first build, fastest game)
```

Opens two windows on Windows (on Linux/macOS the server runs in the
background of the same shell and stops with the client): the server (with
its bot roster) and the client, which
joins `127.0.0.1:5000` by itself and plays with a **simulated 20 ms round-trip
ping**. The dev profile already builds dependencies at `opt-level = 3` and the sim/server
crates at 1 (`citronad-client` at 0 for faster incremental rebuilds; see `Cargo.toml`), so it is playable and shares `target/` with
`bacon`; use `release` only if the frame rate disappoints.

Environment variables (all opt-in, read by the client; `CITRONAD_BOT_DEBUG=1` is read by both server and client and enables the bot overlay):

| Variable | Effect |
|----------|--------|
| `CITRONAD_SIM_LATENCY_MS` | Simulated **round-trip** latency. `just play` reads it at startup and defaults it to 20; `0` disables. Unset disables only a bare `cargo run`. |
| `CITRONAD_TICK_HZ` | Tick rate of the session, read by the server and the client (`just play` passes it to both). Default 120. A client at another rate is refused with the server's rate, switches to it and joins again. The tutorial (a local game of the client) switches the client back to 120; the lab runs at 120 only. The workbench Session tab restarts the hosted room at another rate. |
| `CITRONAD_SIM_JITTER_MS` | Uniform ± jitter applied to each direction. |
| `CITRONAD_SIM_LOSS_PCT` | Packet loss percentage applied to each direction. |
| `CITRONAD_AUTOCONNECT` | `host:port` to join at startup; retries every 1.5 s until the server is up. Any menu action by hand (Cancel, Disconnect, Quit) turns it off, as does reaching play once. |
| `CITRONAD_CONFIG_FILE` | Use this settings file instead of the platform one. |
| `CITRONAD_TUTORIAL` | Play this step file instead of the shipped tutorial (desktop client only; `docs/guides/run.md` § 1c). |
| `MANAGER_URL` | Lobby base URL for the server browser (see Settings file for precedence). |

Any of these can live in a `.env` at the repo root instead of your shell: `just`
loads it (`set dotenv-load` in the justfile) into every recipe and the processes
it starts, so one file covers cmd, PowerShell and bash, with no `set VAR=x` /
`$env:VAR = 'x'` difference between them. Copy `.env.example` to `.env` and
uncomment what you need (`.env` is gitignored). A variable set in your shell wins
over the file, so `CITRONAD_TICK_HZ=60 just play` still overrides it; a bare
`cargo run` outside `just` reads neither.

Server game settings (room name and capacity, match rules, bot roster) come
from a config file: `SERVER_CONFIG=path`, else the official one built into the
binary (`crates/server/config/official.toml`, five last-standing rounds at
60 Hz, bots only up to three riders).
`just play` uses `crates/server/config/local.toml` (five
last-standing rounds, `docs/to_handle/match-rules.md`). Keys and the server's env vars (`PORT`,
`WEB_PORT`, the lobby ones) are in `docs/guides/building.md`. `bots.roster`
names a roster file (see § Ladder) to seat instead of the built-in one,
`crates/bots/rosters/default.toml` (embedded at build time: four hard bots,
one medium and the artist Escher); an invalid file stops the server.

**How the simulation works.** Lightyear's link conditioner only delays what a
peer *receives*, so a client-only conditioner would shape just the server ->
client direction. The client therefore splits the requested RTT: half goes to
the conditioner on its receive side, half to a small uplink queue
(`crates/client/src/sim.rs`) that holds outgoing packets before they reach the
socket. Loopback adds ~0 ms, so the RTT you experience is the requested one.
`crates/nettest/tests/session.rs` checks this against Lightyear's own RTT
estimate (100 ms requested -> ~100 ms measured). Jitter and loss apply to each
direction independently; the uplink keeps packet order (jitter stretches, never
reorders). When active the client logs a `NETWORK SIMULATION ACTIVE` warning
and the in-game badge (top right) shows an amber `sim 20ms` next to the
measured `ping`.

## Workbench (live tuning)

`just play` and `just client` build the client with the cargo feature
`workbench` (desktop only; the web build never enables it, and a plain
`cargo run -p citronad-client` does not have it: add `--features workbench`,
with `--release` too). **F10** opens the panel (not while a key is being
rebound, the chat box is open or a panel field has the keyboard; nothing else
is bound to F10). It is egui, over the game; a click or a key the panel takes
does not reach the game or the menu (click outside a field to give the keys
back). The Client tab edits every client params resource live. Each field shows
its const name; sliders are only hints, a typed value is never clamped or
checked.

- **Filter**: shows only the fields whose name or const contains the text (a
  matching section shows all its fields).
- `reset` puts one field back to the default, `Reset tab` the whole tab.
- **Keep as A** keeps the tab's values aside; edit on (that is B), then **Swap
  to A / B** flips between the two, **Drop** forgets the one not playing.
- **Save tab** writes the yellow values into the files their defaults come
  from: a client const's literal (Client), the `shared` consts and
  `crates/server/config/local.toml` (Match), `local.toml` (Session),
  `rosters/default.toml` (Bots), `sounds.toml` (Audio). Saved values stop being
  yellow. A const that is not a plain literal is listed as not saved. `git diff`
  is the review, and committing is JH's call.
- `Export changes` writes `file: CONST old -> new` for every field that differs
  to the log (`info!`) and the clipboard.

**Audio tab**: tune the sound bank live and save it into `sounds.toml`
(Save tab); `just audio-placeholders` regenerates the placeholder files (needs ffmpeg).
See `docs/to_handle/audio.md` (Dev loop).

**Lightcycle model**: edit `assets/lightcycle_volume.blend` (object
`Tron_Lightcycle_Monocoque`), then `just export-model` rewrites
`crates/client/assets/models/lightcycle.glb`. Needs Baku (`ba` on PATH, or
`%LOCALAPPDATA%\baku\bin\ba.cmd`). A running workbench client reloads the model.
Size, anchor, yaw lag, lean and trail head bend: Client tab,
`RiderLookParams`; trail head fade and glow: `TrailParams`.

**Match tab** (the hosted match's physics, arena, turn timing, match rules, fog):
`just client`, menu "Host a server", join it, F10, tab "Match". Editing the
draft changes nothing by itself: **Apply at next break** proposes it to the
hosted server, which applies it in a break between rounds with at least 0.5 s
left (a proposal made in a round lands for the next one; one in the last half
second of a break waits a round), and match rules at the next match. The status
line says "applied", "draft not sent yet" or "pending, next round"; the notes
under it are the server's (a guard that fired, a break too short to apply in),
the yellow hints are what the draft will do (non-finite values, a zero grind
offset, an arena the bots cannot see). Nothing is refused: nonsense applies and
the server keeps running. When you are not hosting (for example `just play`),
the tab lists the room's replicated values read only. `Export changes` also
prints the Match tab's changes as TOML: new `[physics]`, `[arena]` and `[net]`
tables with a `# CONST in file` comment per key, and the `[match]`, `[round]`
and `[fog]` keys bare under a `# add under [round]:` comment, since a config
already has those tables. **Save tab** writes the physics, arena and net keys
into their `shared` consts (every room's default: no config sets them) and the
match, round and fog keys into `local.toml` (each config sets its own). After a
const changes, re-bless the lab goldens (`just bless`).

**Bots tab** (the hosted match's bot roster, `rosters/default.toml` as text):
the roster is shown as a tree (numbers, booleans and strings; tables and the
`[[build]]` entries, labelled by name, are collapsing headers) and as raw text.
A tree edit rewrites its values in the text (comments and key order stay); a
text edit re-parses, and text that does not parse stays as typed with its error
shown. Save tab writes the text into `rosters/default.toml`; the bots' rating
ids change with it. A changed value turns yellow, and `reset` puts it back to the roster the
server started with; `Reset all` does it for the whole text. **Apply at next
break** sends the text; the server applies it at the same kind of break as the
Match tab (at least 0.5 s left, not in a round): it rebuilds every bot's brain
from its build (same seats and seeds, so a bot keeps its name and color),
seats a bot for each added build and removes the last seats for removed ones.
Text that does not parse is a note ("roster: ...") and the old roster keeps
playing; values are taken as written. When you are not hosting the tab says the
roster is only editable when hosting. `Export changes` appends the roster's
changed keys under their table paths (`# [tuning.search] race_horizon_secs 3.333333333 -> 4.166666667`,
`# [[build]] name = "X": knobs.noise 0.1 -> 0.2`).

## Telemetry (local SigNoz)

The server exports metrics and its WARN/ERROR logs over OTLP/HTTP when
`OTEL_EXPORTER_OTLP_ENDPOINT` is set, and does nothing at all (no recorder,
no thread) when it is not. Code: `crates/telemetry` and `crates/server/src/stats.rs`.

`just play` and `just dev-cloud` start the server (and `just play` its
client too) through `scripts/with-otel.ps1` (`.sh` elsewhere), which picks
the endpoint:

1. `OTEL_EXPORTER_OTLP_ENDPOINT` already set: used as is.
2. A collector already answers on `localhost:4318` or `14318`: reused.
3. `kubectl` (current context) reaches `svc/signoz-otel-collector` in
   namespace `signoz`: it runs `kubectl -n signoz port-forward
   svc/signoz-otel-collector 4318:4318` for the life of the server and stops
   it with it (closing the server window ends it too). When something else
   holds local port 4318 (on Rancher Desktop a `wslrelay` listener can sit
   there without answering), it forwards `14318:4318` instead.
4. Otherwise the command runs with telemetry off; one line says so, and
   `CITRONAD_TELEMETRY=off` keeps a release client off the public endpoint.

The client of `just play` runs the wrapper with `CITRONAD_OTEL_REUSE=1`: it never
forwards itself, it waits up to 15 s for step 2 (the server's forward), so
both export to the same collector.

The local backend is SigNoz in the Rancher Desktop cluster (context
`rancher-desktop`). Its UI: `kubectl -n signoz port-forward svc/signoz
8080:8080`, then <http://localhost:8080> (Metrics explorer, Logs; filter on
`service.name = citronad-server` or `citronad-client`). A bare `cargo run`
of the server or a debug client exports only when you set the variable
yourself.

| Variable | Effect |
|----------|--------|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Base URL (`http://localhost:4318`); `/v1/metrics` and `/v1/logs` are appended. Unset: telemetry off. |
| `OTEL_EXPORTER_OTLP_HEADERS` | `key=value,...` sent with every export (a collector's token; the production relay takes none). Never logged. |
| `OTEL_METRIC_EXPORT_INTERVAL` | Milliseconds between metric exports (60000 by default; 10000 is handy locally). |
| `OTEL_RESOURCE_ATTRIBUTES` | Extra resource attributes, e.g. `cloud.region=europe-west1`. |

What is sent: resource attributes `service.name`, `service.version`,
`service.instance.id` (random per launch, never saved), `os.type`,
`citronad.protocol_id`, `citronad.git_sha`, `citronad.target`, `citronad.ranked`,
`citronad.official`; the `server.*` metrics of `stats::metric` and Lightyear's
`transport/*`, `channel/*`, `packets/*`; WARN/ERROR events of our own crates,
scrubbed (`telemetry::scrub`: addresses, home paths, user and host names; a
record whose fields hold one is dropped). Never a player name, account,
ticket, chat or address, and no per-player label.

### Client export

The client (native and browser) exports through `telemetry::pull`: the same
`metrics` recorder and SDK as the server, but on a manual reader that a Bevy
system flushes (first export after 10 s, then every 30 s, plus a last one on
quit, page hide or panic) as OTLP/JSON POSTs with `ehttp`. Every field sent:
`PRIVACY.md`. Code: `crates/client-lobby/src/telemetry.rs` (decision, toggle,
publish systems, metric names) and `crates/telemetry/src/pull.rs`.

Whether a launch exports (`telemetry::decide`, first match wins):

| Build | `CITRONAD_TELEMETRY=off` | `OTEL_EXPORTER_OTLP_ENDPOINT` | Result |
|-------|----------------------|-------------------------------|--------|
| any | set | any | off |
| any | unset | set | that endpoint |
| debug (native) | unset | unset | off |
| release, browser on a local page | unset | unset | off |
| release (native, or the deployed page) | unset | unset | `https://telemetry.citron.ad` |

In the browser both variables are URL query parameters, read only on a local
dev host (`?OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:14318`; the
collector must then allow the page's origin, CORS). On top, the Settings
toggle "Send helpful stats to devs" (saved in `client.json`, off by
default) turns recording and sending on or off at once. Failures are silent
(`debug!` only) with a backoff doubling up to 15 minutes. The F3 overlay
(`net`, `full`) shows the short session id: the first 8 hex digits of
`service.instance.id`.

Check the client path headless (no window), end to end:

```
kubectl -n signoz port-forward svc/signoz-otel-collector 14318:4318
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:14318 cargo run -p citronad-client --example export_smoke
```

It records made-up figures, a scrubbed warning and a caught panic, exports
through both the periodic and the final path, and prints its session id; in
ClickHouse (`kubectl -n signoz exec chi-signoz-clickhouse-cluster-0-0-0 -c
clickhouse -- clickhouse-client -q ...`) look in
`signoz_metrics.time_series_v4` and `signoz_logs.logs_v2` for that
`service.instance.id`.

## Settings file

The client persists the player name, turn and brake key bindings, rider look (color,
shape), theme, effects toggle, performance overlay level (F3), audio volumes and mute (F8), telemetry toggle, saved accounts
and an optional `manager_url`
to `client.json` in the platform config dir under `citronad\`
(`%APPDATA%\citronad\client.json` on Windows; `CITRONAD_CONFIG_FILE` overrides).
`just reset-settings` moves it to `client.json.bak`, so the next launch plays
as a new player; rename it back to restore.
Preferences are written debounced and atomically after a change. Reading or writing can fail without
consequence: a missing, corrupt or illegal file falls back to defaults and a
failed save is only logged. Manager URL precedence: `MANAGER_URL` env, file,
build-time `CITRONAD_MANAGER_URL`, `http://localhost:3001`.

## Lobby (server-manager)

The server browser needs the Node/Bun lobby service in `server-manager/`
(see its README for the API). To run the full loop locally:

```
cd server-manager
bun install          # first time only
bun run dev          # listens on :3001 (PORT to override)
```

Then start the Rust server (`MANAGER_URL` defaults to `http://localhost:3001`)
and open the client's Rooms screen. The server registers, heartbeats every 2 s
and re-registers on a 404; without the manager it retries every 5 s and the
client still lists any server it detects on this machine. Server env vars (`MANAGER_URL`,
`ADVERTISED_HOST`, `ALLOW_LOOPBACK_ANNOUNCE`, ...) are in `docs/guides/building.md`;
the API and the announce protocol are in `server-manager/README.md`.

`just dev-cloud [config]` starts a local server that announces itself to the
Cloud Run manager (with `ALLOW_LOOPBACK_ANNOUNCE=1` and `ADVERTISED_HOST=127.0.0.1`,
so it puts a loopback address on a **public** list; close the server window
when done) and a client pointed at the same manager.

## Netcode harness (nettest)

`crates/nettest` runs the real server app and real client app(s) in one
process over loopback UDP, with Lightyear's link conditioner (latency, jitter,
loss) and the client's own `CITRONAD_SIM_*` uplink queue. Tests script key presses
and assert on the client/server traces.

```
cargo nextest run -p citronad-nettest                                    # serialized, wall-clock
cargo test -p citronad-nettest --test measure -- --ignored --nocapture   # arrival-margin table
```

It uses wall-clock timing and an unseeded conditioner, so a failure should be
re-run alone before treating it as real. Under nextest each test is its own
process, so `.config/nextest.toml` serializes the package with a test group
and retries a failure once (a pass on retry is reported as `FLAKY`). The contract it checks is
`docs/specs/netcode.md`; measurements are in `NETWORK.md`.

## Debugging netcode with a replay

Every online match leaves a client track, and a server with replays on (the
default; off in `official.toml`) uploads its truth track to the manager it is
registered with at the end of the match.
Spec: `docs/specs/replay.md` (DBG rules).

1. Start the lobby, `just lobby`, then a server that records:
   `$env:SERVER_CONFIG = "crates/server/config/local.toml"; just server`.
   Without the lobby the truth track is dropped.
2. Start a client over a bad link (PowerShell):

   ```powershell
   $env:CITRONAD_SIM_LATENCY_MS = "120"; $env:CITRONAD_SIM_JITTER_MS = "25"
   $env:CITRONAD_SIM_LOSS_PCT = "3"; $env:CITRONAD_AUTOCONNECT = "127.0.0.1:5000"
   just client
   ```

3. Play a match, and let the server finish it.
4. Menu, REPLAYS, `SERVER` on its row to download the truth track, open it,
   then `F4`.

In the drawer: `V` switches "same moment" / "same tick", `N` and `B` jump to
the next and previous problem, the usual keys play, step and seek.

Reading it:

- Ghosts: green diamond = predicted, yellow circle = drawn, magenta square =
  received, red and white crosses = before and after a correction. A ghost's
  trail lies on top of the walls.
- On a slow link most corrections simulate no tick again (the client is behind
  the server); they are listed like the others.
- "Same moment" offsets are ticks against the server now. Predicted can be
  negative: input delay then covers the whole round trip.
- "Same tick" offsets are how long after the server each side had that tick.
- The server time of "same moment" is the client's estimate: usually within a
  few ticks, ± half the round trip at worst.

`CITRONAD_OPEN_REPLAY=<truth file>` opens a replay at start.

## Lab (headless scenarios)

`lab --help` and `lab <tournament|tune|ladder> --help` list every flag.

The sim is deterministic and tick-stepped, so situations can be scripted and
replayed exactly instead of played at 120 Hz. A scenario places riders and
schedules their actions per tick. The walls and riders are a scene
(`crates/scene/src/lib.rs`); the lab keys around it are in
`crates/lab/src/scenario.rs`:

```toml
until = 300
walls = [[-1000, 6, 1100, 6]]   # optional extra segments

[[rider]]
name = "a"
at = [-900, 0]
heading = "+x"                  # y points up, as in the client
script = ["120 left", "200 right", "260 respawn"]
```

```
cargo run -p citronad-lab -- crates/lab/scenarios/grind.toml --sample 60 --png grind.png
cargo run -p citronad-lab -- my.toml --until 150 --view 1190,0,60 --png zoom.png
cargo run -p citronad-lab -- my.toml --frames frames --every 30
```

Output is a JSONL trace (`turn`, `enter/leave_rubber_zone`, `slide_start/end`,
`death` with its cause, `respawn`, optional `sample`) plus a `#` summary, and
PNGs on request. Respawns use the server's safe-spawn search (`shared::spawn`). The summary
also counts kills and groups deaths by cause.

### Bot arenas

A rider with `bot = "<personality>"` (and `difficulty`, plus optional `[rider.knobs]` and `[rider.weights]`, the vocabulary of a suite build) is driven by the same brain
and decision driver (`bots::drive`) as the server's bots; leave out `at`/`heading` and it
gets a seeded safe spawn. `respawn_after = 240` is the server's bot
respawn delay. `scenarios/bot_duel.toml` is a weak bot against a strong one (the weak one dies and respawns):

```
cargo run -p citronad-lab -- crates/lab/scenarios/bot_duel.toml --seed 7
cargo run -p citronad-lab -- crates/lab/scenarios/bot_duel.toml --seed 7 --until 900 --png arena.png
```

Each brain seeds its misjudgments (`noise`: it reads a wall as farther or a pocket
as larger than it is, it never acts at random) from its own seed: the lab
derives it from the scenario seed, the rider and the life, the server draws a
random one per bot. Same seed, same game, so a bad bot death can be replayed,
zoomed with `--view` and re-run after a tweak. Bot tuning changes the
`bot_duel` and `rounds` golden traces: bless them once the change is intended.

The brain plans one or two turns at a time, scores each candidate by a weighted
sum (personality = weights, `bots::objective`; difficulty = reaction, horizon,
variety, noise, `bots::config`), and checks the best ones with the real physics
before riding them. `crates/lab/puzzles/` holds hard spots (closed room, dead
end, narrow gap) with one bot each; `tests/gates.rs` requires strong builds to
solve them and a small tournament to stay under a self-kill rate.

Fighting: the planner adds three terms, `pressure` (squeeze or seal the
target's territory, or cut it off), `control` (own share of the race over
riding straight) and `engage` (head toward the nearest opponent), all gated by
a safety factor and by contact distance. `Personality::Passive` ("passive" in a
scenario or suite) zeroes them: use it as the reference opponent.
`puzzles/intercept.toml` has a scripted straight rider the duelist must cut
off. `puzzles/hunt.toml` starts the bot beside a straight rider's trail: it must
grind to speed, pass the rider and cut it off (only the duelist at D4000 does).
`suites/fight.toml` runs each personality (all at difficulty 2000) and Passive in
1v1 rounds.

Speed and rubber: `grind` is the speed a line earns riding
beside trails and walls (`bots::grind`, the sim's own constants; the bot's own
trail is left out on purpose, bots that coil along it box themselves in), and
capped at 1.5x so the bot hunts once it is fast. `lanes` adds candidates aimed
beside the obstacle ahead and to each side. `rubber` prices the burn a line
causes against what it faces (late turns inside the rubber zone) as a share of
the rubber left; personalities differ in how dear it is. A target that burned
its rubber is prey. The fight terms only choose among lines within the bot's
risk (`Weights::risk`) of the best survival score. Bots do not grow bolder as a
round ages: a stalled round ends on its time limit. A competent evader always
has an open side, so kills need it boxed in; most deaths in rounds stay
self-kills.

Teams and zones: one goal steers a bot at a time (Fight or Draw; Hold, Guard or
Breach given by the team coach in a room whose teams have bases). Teammates are
never targets, and zones mean what the room's rules make of them. Model:
`crates/bots/AGENTS.md`.

The bots' grids follow the arena (`bots::space::Grid`, any size, non-square; `crates/lab/suites/arena-sizes.toml` measures 1000 to 12000, figures in `crates/bots/AGENTS.md`); a scenario's `[physics]` table sets the room's physics (`shared::SimParams` keys).

`tier = "full"` (or `t1`, `t2`) at the top of a scenario pins the bots' level
of detail; without it the tier follows the number of living riders, as on the
server.

### Rounds (last rider standing)

A `[match]` block (`shared::MatchRules`: respawn policy, end condition, number
of rounds) turns a scenario into a match. It replaces the riders'
`respawn_after`. With `respawn = "never"` and `last_standing = true`, nobody
respawns during a round and the round ends when at most one rider is alive (or
at `time_limit`). The winner is the last rider alive: a time-out with several
alive, or the last riders dying on the same tick, has no winner. (The server names
the top scorer of a timed-out one-round match, `shared::round_winner`; the lab
keeps no scores.) Then every
rider is reset and placed again with the safe-spawn search and a new seed, and
the next round starts at once (the lab ignores `intermission`). The rounds are
played by `shared::MatchFlow`, as on the server, and numbered from 1. The trace
has `round_start` and `round_end` (with the winner and the reason) events;
`round_end` carries the round's last tick. The
run stops when the match is over, `until` stays the hard cap (set it to at
least `rounds * time_limit`).

```
cargo run -p citronad-lab -- crates/lab/scenarios/rounds.toml --seed 7
```

### Tournaments (comparing bot builds)

`lab tournament <suite.toml>` plays bot builds against each other and prints
one markdown table per setup. A suite (format in `crates/lab/src/tournament.rs`)
lists builds (`roster = "builtin"` for the bots the server seats, or a roster file;
plus `[[build]]` entries with personality, difficulty and knob overrides),
setups (rider count, `[setup.match]` rules, arena, optional `tier` pin) and a
seed count. Each setup plays every lineup of builds over every seed, with each
lineup rotated through all seats so spawn position does not favour a build.
Matches run in parallel (`rayon`) on half the machine's cores unless `--threads N`
says otherwise (tournament, tune and ladder alike); the report is identical
whatever the thread count.

```
cargo run --release -p citronad-lab -- tournament crates/lab/suites/rounds4.toml --quick
cargo run --release -p citronad-lab -- tournament crates/lab/suites/ffa4.toml
cargo run --release -p citronad-lab -- tournament crates/lab/suites/rounds4.toml --json rounds4.json
cargo run --release -p citronad-lab -- tournament crates/lab/suites/ffa4.toml --no-noise --threads 4
```

`--quick` cuts the seed count to the suite's `quick_seeds` (default: an eighth of
`seeds`): the normal way to measure, well under a minute per baseline suite on 4
threads. The full counts are for a rare final check. `--no-noise` sets `noise = 0` on every build (how much of the play is
misjudgment, how much the planner itself); `--json PATH` also
writes the report as JSON. Columns are measured separately, with no combined
score:

- rounds (matches for a one-round setup) played; win rate (last-standing setups
  only; most rounds time out, see the line above the table);
- kills per minute of alive time, direct and forced kills (see below); deaths by
  cause (wall, own trail, other trail); self-kill share = unforced wall and
  own-trail deaths / all deaths;
- median life in ticks (a survivor's life counts up to the round or match end,
  so a median at the time limit means most riders never died);
- idle share: alive ticks with no living enemy within `IDLE_RANGE`
  (`crates/lab/src/stats.rs`) and the nearest enemy not getting closer;
- rubber share: alive ticks in the rubber zone; mean speed multiplier;
- pattern: share of the ridden path that is a repeated motif, see
  "Pattern score" below;
- a kill matrix (row killed column) of direct and forced kills; a mutual head-on
  counts a kill for both.

Forced kills (`crates/lab/src/forced.rs`, lab only: the sim and the ranked rating
still credit the obstacle faced). A wall or own-trail death is forced when, just
before it, the rider's reachable room (the bots' 20-unit room grid, `bots::space`) was below a pocket
(300 cells) and the trail an opponent laid in the last 240 ticks closed it: without
it the room is at least 300 cells and twice as large. The opponent giving back
the most room gets the kill. A rider coiling alone has no opponent trail in its
pocket and stays a self-kill; `lab <scenario>` prints each such death and who
forced it, to check against `--frames`.

A suite build is `name`, `bot` (personality, lowercase: `trapper`, `duelist`, ...), optional `difficulty`
(the authoring preset its knobs start from), `[build.knobs]` (any knob of
`bots::config::BotKnobs`) and `[build.weights]` (any weight of
`bots::objective::Weights`). Knobs and weights are matched by name against the
bots crate's serde form, so a weight added or renamed there works in suites
with no lab change; an unknown name is an error. `roster = "file.toml"` (or
`"builtin"`, the roster the server seats) adds a
roster file (see "Ladder").

The last sections, decision cost, are wall-clock and depend on the machine and
the thread count: never compare them across runs with other settings, and never
assert on them. They give the mean and p99 microseconds per `Brain::act` (per
build, then per setup) and per tick: the sum of the looks of one tick (a tick
nobody looked in counts 0), with its mean, p99, p99.9 and worst value and where
the worst one was. The worst tick of a run on a busy desktop is mostly noise from
the OS (it lands on a different tick each run): trust p99.9 more, and repeat a
run for noise. Next come the looks per detail level (deterministic; one level,
`full`, until the attention levels land) and the decision hash of each setup (a
hash of every bot decision, see `crates/lab/tests/decisions.rs`). The cost tables
want a quiet machine: `--threads 2` and nothing else heavy running.

Baseline suites live in `crates/lab/suites/` (1v1, FFA with 4, 8, 16 and 32
riders under today's rules, and last rider standing over 5 rounds with 4, 8, 16
and 32 riders; `arena-sizes` plays 8 bots in 1000 to 12000 arenas); a release run of
all of them takes a few minutes, `--quick` about 30 seconds each (`rounds4` is
the slowest). To prove a bot change, run the same suite
before and after and compare the columns that the change targets.

### Pattern score (the `pattern` column)

JH's idea of fun includes bots that draw repeatable shapes with their trails.
`crates/lab/src/pattern.rs` scores it from the turn events of each life:

- A path is a sequence of legs: the turn side (left or right) and the length
  ridden before the next turn. A life's first turn only sets the heading and
  the leg after the last turn is unfinished, so neither is a leg.
- A stretch of legs is patterned when, for a period `p` of 1 to 4 legs, each
  leg has the side of the leg `p` before it and the length difference to that
  leg stays the same from one leg to the next (within 15 units + 10%). Zero
  difference is a repeated motif (staircase `L R L R`, zigzag, square wave
  `L R R L`); a constant nonzero difference is a growing one (square spiral:
  always left, legs +60 each). It must run for two periods (three if it
  grows, since two legs always form a progression).
- Score = length of the patterned legs / length of the whole path ridden
  (alive ticks x speed, so a straight life, a single turn or a random walk
  score near 0 and a clean staircase or spiral near 1). Summed over lives and
  rounds, not averaged per life.

It is a proxy. It does not see shapes drawn by more than 4 distinct legs,
mirrored or rotated repeats of a bigger figure, curves of many small legs
that vary by more than the tolerance, or whether the pattern is worth looking
at; U-turns count as two ordinary turns with a short leg. Wandering bots land
around 0.05 to 0.1 by chance; compare builds, not absolute values.

### Artists (the `style` term)

An artist rides a figure instead of a fight: legs of one length (`stride`, in
units) and a repeating cycle of turn sides (`motif`: 0 staircase, 1 square
wave), `crates/bots/src/style.rs`. `Personality::Artist` has `style` on and the
fight and grind weights at zero (it never hunts and holds a constant speed, so
legs stay equal); fighters keep `style = 0`. The planner adds the turns that
continue the figure to its candidates and rates every line by how well it
continues the figure (a turn when the leg reaches the stride, on the side the
cycle asks for, rates 1; the mirrored side costs a little, which lets it turn
away from a wall); `style` only counts for a line with room, so survival wins.
Use it in a scenario or suite with `bot = "artist"` and `[rider.weights]` /
`[build.weights]` `motif = 1.0`, `stride = 200.0`. The game's artist is
`Escher (Artist)` in `crates/bots/rosters/default.toml` (and `ladder.toml`).
It draws about 50-60% `pattern` in a crowd against 5-25% for the fighters, with
no wall deaths. A meander (R R L L) was tried and dropped: it jams against walls.
`tests/gates.rs` gates the pattern score and the artist's own-fault deaths.
To look at it: `lab <scenario with an artist> --png out.png --until 1000`.

### Tune (sweeping a build's knobs and weights)

`lab tune <tune.toml>` sweeps the parameters of one build for a game setup. The
file (format in `crates/lab/src/tune.rs`, example in
`crates/lab/tuning/rounds4.tune.toml`) names the base build, the parameters to
sweep with their ranges (any knob or weight, by bare name), the setups, the
reference pool, the seeds and the fitness: a weighted sum of tournament
metrics (`win_rate`, `kills_per_min`, `direct_deaths_per_round`, `forced_deaths_per_round`,
`self_kill_share`, `own_deaths_per_round`,
`median_life_ticks`, `idle_share`, `rubber_share`, `mean_speed`, `pattern`),
penalties being negative weights. The candidate always plays; its seat rotates
and the other seats take a window of the pool that moves with the seed.

```
cargo run --release -p citronad-lab -- tune crates/lab/tuning/rounds4.tune.toml
cargo run --release -p citronad-lab -- tune crates/lab/tuning/rounds4.tune.toml --out best.toml --json sweep.json
```

- Each parameter moves over its range (`[sweep] steps` values), the others at
  the base, and every metric is printed along it. A parameter whose every
  metric stays identical is flagged DEAD (a knob that does nothing in this
  setup, or whose range is too small).
- `--out` writes the base build with the single parameter value that scored
  best as a `[[build]]` entry (paste it in a suite or a roster file); `--json`
  writes the full report.
- Fitness is deterministic for a build and a seed set, and the report is the
  same on any `--threads`. Cost is about parameters x steps x (seeds x riders)
  matches of `rounds` rounds each. Few seeds make a noisy fitness: read a
  sweep as a hint, not as a result. Rounds that time out count in `idle_share`
  and `win_rate` like any other.

### Ladder (generated difficulty rungs)

`lab ladder <ladder.toml>` (format in `crates/lab/src/ladder.rs`, example in
`crates/lab/tuning/duel.ladder.toml`) degrades one build along its budget
knobs, from itself to the weakest budget (`degrade_to`, an authoring preset;
`[degrade]` overrides single knobs), in `candidates` steps. Each step is
measured against the reference pool (`strength` = any tournament metric,
default `win_rate`), `rungs` of them are picked evenly spaced in measured
strength, and every pair of rungs plays head to head (both seats, `check_seeds`
seeds, the first setup's rules with two riders) to check that each higher rung
wins more rounds than each lower one. The report says whether the ladder is
monotonic; the roster is written either way.

```
cargo run --release -p citronad-lab -- ladder crates/lab/tuning/duel.ladder.toml --out ladder.toml
```

`strength = "duels"` (what the game's ladder uses) needs no pool: every
candidate plays every other head to head in 1v1 rounds and its strength is its
share of decided rounds. A pool metric such as `win_rate` against the presets
barely separates builds (most rounds end on the time limit, and the budget
knobs move survival more than winning), `-name` flips a metric where lower is
better. `duel.ladder.toml` also degrades past the presets (`[degrade]`), because
rungs close to each other do not separate in a quick check.

The output is a roster file (`bots::roster`: the planner `[tuning]` shared by
its builds, then `[[build]]` entries with personality, every knob and every
weight). The lab reads it with `roster = "ladder.toml"` in a suite or a pool.

Roster `[tuning]` (`bots::tuning`) holds the planner's global constants: room
and safety, search budget, engagement, targeting, cuts, lanes, the artist's rating, goals, teams, the lethal edge, and the load tiers (riders alive from which
every bot plans with a shorter horizon, less variety and a smaller flood).
Every key is required and read as written. It is part of every build's rating
id. Builds written inline in a suite, scenario, tune or ladder file run with
the built-in roster's tuning.

The ladder roster is `crates/bots/rosters/ladder.toml`: the five rungs of the
last `duel.ladder.toml` run, weakest first (`Wisp (Novice)`, `Drifter (Easy)`,
`Warden (Medium)`, `Raptor (Hard)`, `Apex (Expert)`; names carry a difficulty
label and are at most 16 characters), renamed by hand.
`tests/roster.rs` checks that each rung beats the one below. After a brain
change that moves strengths, regenerate the rungs and rename them.

The server's roster is `crates/bots/rosters/default.toml`, written by hand, in
the order a room with `server.min_riders` seats it: `Ghost (Hard)`
(survivalist), `Atlas (Hard)` (territorialist), `Moth (Medium)` (adaptive,
Warden's budget), `Viper (Hard)` (trapper), `Blade (Hard)` (duelist), and
Escher. The hard bots have budgets around Raptor's and the presets of their
personality. In a quick 1v1 round robin with
Raptor each hard bot wins at least as many rounds as Raptor. `bots::roster::builtin`
embeds it, so the binary needs no file; `bots.roster` in the server config loads another one.
The lab measures builds from roster files (`roster = "builtin"` is this one);
`difficulty = N` (`bots::config::Difficulty`) stays only as the shorthand of
scenarios, puzzles and suites for a budget curve, and as the weakest end
(`degrade_to`) of a ladder. No bot is defined twice.

Tests: `cargo nextest run -p citronad-shared` (unit, property and rollback tests) and
`cargo nextest run -p citronad-lab` (mechanics assertions + golden traces for every
scenario; a scenario without a golden fails). After an intended behaviour change, regenerate goldens with
`LAB_BLESS=1 cargo nextest run -p citronad-lab` and review the diff.

## Benchmarks (perf)

`crates/perf` (binary `perf`, `crates/perf/AGENTS.md`) answers "did it get
slower?": it plays a fixed workload the same way every time, folds the
repeats and uploads the numbers to [Bencher](https://bencher.dev/perf/citronad-rust)
(public project `citronad-rust`, testbed `jh-desktop`), so a regression shows
on a plot per commit. `just perf` and `just profile` only call it.

A workload is a bench file (`crates/perf/benches/*.toml`, format in
`crates/perf/src/bench.rs`): x matches of a server config (`config`, with
`[overrides]`) with a roster (`roster`, cycled up to `bots` seats) and z
simulated humans (`[humans]`: `count`, `behaviour = "idle"` or
`"bot:<build>"`, `rtt_ms`). Each target is one process of that match:

| Target | What runs | Numbers (BMF) |
|---|---|---|
| `lab` | `lab match`: the match offline, the humans played by stand-ins of their build, the bots on the server's path, one thread | `bots/tick/*` (the whole `drive_with` of a tick), `sim/tick/*` (`simulate_riders`); the decision hash goes to the manifest |
| `server` | the release server in bench mode (`BENCH_MATCHES`, `BENCH_BMF`, `BOT_VALVE=off`, `BOT_THREADS`) and the `humans` process (`crates/nettest`) | `update/*` (a main-loop iteration that ran a tick: receive, ticks, bots, replication, send), `tick/*`, `bots/tick/*`, `busy` (% of the wall time spent in iterations), `cpu` (cores used by the whole process), `late/*` (how late iterations start), `late/dropped`, `ticks/rate`, `humans`, `bots`, `window`, `rounds` |
| `client-net` | the same session's headless humans | `frame/*` (each client's `app.update()`), `rollbacks`, `replayed_ticks`, `joined`, `turns`, `tick_hz/*` |
| `client-frame` | the real client as one of the humans, windowed, vsync off, with its sounds | `frame/<view>/*` and `hitches/<view>`: every frame from launch to exit (the whole match, joining included), for `all` and per view (`menu`, `connecting`, `match_over`, `between`, `riding`, `spectating`; a view with no frames is absent). A hitch is a frame over the overlay's threshold (25 ms) |

Latencies are nanoseconds (`*/mean`, `/p99`, `/p999`, `/max`), measured
only while a round is played. Benchmark names are `<label>/<target>/<name>`,
the label being the bench name plus every `--set` value that differs from the
file (`ffa.riders=32`), so runs with other parameters never share a history.

```
just perf ffa                                     # lab, server, client-net; uploaded
just perf ffa --only lab --set riders=32          # 31 bots and the human
just perf ffa --only lab --with timing            # plus the bot kernel counters (kernel/<name>)
just perf ffa --only server --set round.secs=30   # any key not of the bench file is a config override
just perf ffa --no-upload                         # local only
```

Each run writes `target/perf/<date>-<sha>[-dirty]-<label>/`: `manifest.json`
(sha, dirty flag, parameters, targets, instruments, build commands, threads,
testbed, the lab's decision hash, the upload's result), `input/` (the config,
roster and humans every target was given), `<target>/<n>.bmf|.log|.json` per
repeat, and `bencher.bmf` (the medians, the smallest and largest repeat as
bounds). `repeat` (default 5; `server.repeat = 3` in `ffa`: a server run is a
match in real time) is how many times each target plays.

- Builds: release, one package at a time (`cargo build -p X --bin Y`), never
  `bots/profiling`; `--with timing` builds the lab with `bots/timing` (8-10%
  slower; its numbers only under `kernel/`).
- Upload: needs `BENCHER_API_KEY` (the project key `bencher_run_...` or a user
  key; `BENCHER_API_TOKEN` is read too) and the `bencher` CLI
  (`irm https://bencher.dev/download/install-cli.ps1 | iex`). Never from a
  dirty tree unless `--allow-dirty` (the numbers would be filed under HEAD),
  never for `just profile`; `--branch` sets the Bencher branch (default: the
  git branch). Each upload sets a t-test threshold on `latency` (upper
  boundary 0.99): an alert marks the plot, a run never fails on it.
- A failed session (a program failed, or the client's window was closed)
  ends the run: the finished repeats are still folded into `bencher.bmf`,
  nothing is uploaded and `perf` exits with an error.
- Decisions: the lab's decision hash is compared with the last run of the
  same label; a change is a warning (the bots decide differently, so the
  times are not comparable).
- Noise: the lab is deterministic and within about 1% run to run; the server
  and the clients run on the wall clock over real UDP (a wider spread, fewer
  repeats). Server, humans and client share the machine: keep z and the
  machine fixed.

## Capacity

`perf capacity` answers "how much CPU does a full room cost, and how many does
this machine hold?". A sweep file (`crates/perf/capacity/*.toml`) lists modes
(room presets of `crates/scene/rooms/`), tick rates, humans, bots and rooms run
at once (one server process each). Every combination is measured for `secs`
seconds of played rounds.

The simulated players run at `fps` frames per second (60 by default), spread
over the frame. A client sends a packet every frame, so the server's cost rises
with its players' frame rate: size for the rate real players use.

```
just capacity                      # the default sweep, all on this machine
just capacity run my-sweep.toml
```

On two machines, build `perf` and `citronad-server` for the server's OS from
the same commit as the players' side and copy both over; nothing else is
needed there.

```
# server machine
./perf capacity serve --server-bin ./citronad-server
# players' machine (repo)
just capacity run default --server SERVER_IP:7100
```

Open to the players' machine only: TCP 7100 (control, unauthenticated: it
starts the server with the config it is sent) and UDP from 5600, two ports per
room.

`target/perf/<date>-capacity/` gets `table.md`, `results.json` and the
players' logs; the rooms' logs stay on the server machine (`capacity-rooms/`,
or `rooms/` here when local).

- `cores/room`: CPU time of the server process over wall time, all threads.
- `late`: how long after its deadline a tick started.
- `kept up`: no tick dropped, late p99 under one tick, the tick rate held.
- `FAILED`: a player missing or gone, a wrong bot count, a client at another
  rate or below its frame rate, no turn sent, or a server that exited. No figures. Slow clients of a
  server that did not keep up are not a failure: they follow its clock.

The rooms run without a lobby or ranked reporting, so their cost is not
counted, and replays are recorded but uploaded nowhere. On one machine the
simulated players share the CPU with the server: only two machines size a VM.

Shared-core VMs (such as e2-small) burst above their sustained CPU, so a short
sweep overstates their capacity. Size them with a long run (a large `secs`).

## Profiling

`just profile <bench> --with samply|tracy [--only T]` is one run of the same
workload under a profiler, captures in the run directory, nothing uploaded.
The usual path: a Bencher plot shows a regression, Tracy shows which system or
kernel grew, samply shows which lines.

### samply (CPU sampling)

[samply](https://github.com/mstange/samply) samples the call stacks about
1000 times a second, with no code change. `--with samply` builds the measured
program with `--profile profiling` (release plus debug info,
`target/profiling/`; `release` is untouched) and records it with `samply
record --save-only`, started from the binary's folder so it finds the
`.pdb`; symbols are read from the PDB when the profile is loaded, every
thread is kept. The capture is `<target>/<n>.json.gz`.

```
just profile ffa --only lab --with samply
just profile ffa --only server --with samply      # the humans are not profiled
```

One-time setup (Windows): `cargo install --locked samply`; the Windows
Performance Toolkit (samply drives `xperf`: the ADK installer,
`https://go.microsoft.com/fwlink/?linkid=2243390`, "Windows Performance
Toolkit" only); for text reports `npm install -g
@firefox-devtools/profiler-cli`. samply asks for elevation (UAC) on each
recording and writes a kernel trace of the whole machine next to the profile
(about 1 GB a minute, removed after): keep recordings to a match or two.

```
samply load target\perf\<run>\lab\1.json.gz       # browser: flame graph, call tree, inlined frames
profiler-cli load target\perf\<run>\lab\1.json.gz --with-samply
profiler-cli thread list                          # threads by CPU: read every busy one
profiler-cli thread select t-N
profiler-cli thread samples                       # hot functions, self and total time
profiler-cli thread functions --search citronad --limit 30
profiler-cli thread samples-top-down --max-lines 60
profiler-cli stop --all                           # always: the daemon locks the folder
```

The server's bot looks run on `BOT_THREADS` workers (1 in `ffa`): read the
main thread and every busy worker, not one of them. Samples include waiting:
drop the server's sleeping main loop with `--excludes-function <f-N>` (the
handle of `NtWaitForSingleObject`) so the shares are of the CPU used. To keep
the planner's phases (race, `Space::build`, flood) as separate frames, build
by hand with `--features profiling` (`inline(never)`: it changes the code it
measures, so never in a benchmark).

### Tracy (instrumentation, timeline)

[Tracy](https://github.com/wolfpld/tracy) shows named spans on a timeline:
which system or kernel ran in which tick, spikes, frame to frame. The feature
`tracy` of `lab`, `server` and `client` turns on Bevy's `trace_tracy` (a span
per system and schedule; server and client) and a zone per bot kernel
(`bots/tracy`, on the same `kernel::Timer` the `timing` counters use; the
per-step kernels are left out), plus a frame per lab tick. `--with tracy`
builds with it, runs `tracy-capture` beside the program (`TRACY_NO_EXIT=1`,
so nothing is lost at exit) and keeps `<target>/<n>.tracy`.

```
just profile ffa --only lab --with tracy
just profile ffa --only server --with tracy
```

The GUI and `tracy-capture` must be the release the client speaks to:
`tracy-client` 0.19.1 / `tracy-client-sys` 0.31.0 (pinned in
`crates/bots/Cargo.toml`) is **Tracy 0.15.0**. Download
`windows-0.15.0.zip` from the
[v0.15.0 release](https://github.com/wolfpld/tracy/releases/tag/v0.15.0),
unpack it outside the repo (e.g. `%LOCALAPPDATA%\tools\tracy-0.15.0`) and put
`tracy-capture.exe` on `PATH` or its path in `TRACY_CAPTURE`. Open a capture
with `tracy-profiler.exe <file>.tracy`; `tracy-csvexport <file>.tracy` lists
the zones as text. A Bevy bump can move `tracy-client`: bump the pin and the
GUI together. Tracy's own sampling on Windows needs an elevated process; not
used.

## Gameplay smoke check

### Menu and localhost connection

The client starts disconnected, with a menu over an empty grid (unless
`CITRONAD_AUTOCONNECT` is set, see above). Type a **Name** (16 characters max,
saved), start the server separately, then open **Server browser** and click
**Connect** on the localhost row (always listed first). It appears once a
server answers a probe on `127.0.0.1` ports 5000-5003; the menu re-probes
about every 1.5 s while it is open and offline (never during play). A server
hosted from the menu (**Host a server**, see `docs/guides/run.md`) is listed
too. A second
local server needs its own `PORT` and `WEB_PORT` (e.g.
`PORT=5002 WEB_PORT=5012`); 5001 is the default WebTransport port and never
answers. The browser build cannot probe UDP, so it lists localhost
only on a local dev host with `?CITRONAD_CERT_DIGEST=` (see `docs/guides/run.md`). Full rooms show
a disabled **Full** button. **Quit game** leaves the server first (so the rider
is removed at once) and then exits; the window close button does the same.

The first message of every session is a hello carrying the protocol id
(`PROTOCOL_ID` in `protocol.rs`: `PROTOCOL_VERSION`, which you bump by hand when
the wire format or gameplay logic changes, mixed with a fingerprint of every
constant in `constants.rs`, which updates itself; a test fails if a new constant
is not listed in `SIM_CONSTANTS`) and the requested name. The server only spawns
the rider (and starts replicating to the link) after accepting it: a version
mismatch or a full server (`server.max_players` humans; bots do not count) is answered
with a reason the menu shows, and the link is closed about a second later, once
the client has said goodbye or the rejection had time to be retransmitted. The
server trims the name, strips control and invisible format characters (bidi
overrides, zero-width), caps it at 16 characters, falls back to `Player` and
appends ` 2`, ` 3`... if another player or bot already uses it (compared
ignoring case and spaces).

- The menu distinguishes connecting, synchronizing, and ready. A locally opened
  UDP socket alone is not readiness: the server must answer, timeline sync must
  complete, and the arena and controlled rider must arrive.
  Pending status identifies the clock, arena, or controlled rider/input buffer.
  Client logs record these transitions; the server logs its first valid heartbeat.
- Connecting/synchronizing offers **Cancel**. An attempt times out after
  10 seconds; an established session stops after 5 seconds without a heartbeat
  reply. Errors remain visible, and connecting again is an explicit click.
- **Escape** goes back one menu screen (Look to Settings; Settings, Servers and
  Leaderboard to Main). On the main screen it closes the menu during play and
  does nothing otherwise; with the menu closed it opens it. Up/Down (or
  Left/Right) move the selection, Enter acts, Left/Right change sliders and
  choices; the mouse hovers, clicks and drags sliders (a tap clicks). The live
  session and camera continue behind the menu: your rider keeps moving and can
  die. This is not a pause or invulnerability mode.
- While the menu is open, turning and respawn keys are captured and queued turns
  are cleared. The frame that closes the menu is also captured, so Enter cannot
  simultaneously close the menu and respawn. The death prompt returns after it closes.
- **Disconnect** leaves the session and returns to the menu. Lightyear removes
  replicated entities before reconnection becomes available. The camera, menu,
  and death overlay are reused; input and respawn UI state are reset.
- A leave message is flushed before closing the client socket. Delivery is
  best-effort at shutdown; the server's 5-second heartbeat lease removes
  abandoned riders/links if the leave is lost or the client exits abruptly.

Manual checks: connect with no server, cancel and retry, then start the server
and connect. Open/close the overlay during rapid turns and while dead; check
that no menu keys become turns or respawn requests. Disconnect/reconnect several
times and confirm one controlled rider, one camera, and no old trails. Stop the
server during play and verify a timeout with a retry option. With a second
client, verify the departing rider disappears (within the lease timeout if the
leave is lost). These runtime checks have not been run by a human yet (see `NETWORK.md`).

### Riding and respawning

After connecting, use **A / Left Arrow** and **D / Right Arrow**
to turn left and right relative to the rider's heading.

Each physical keypress queues one relative turn; holding a key does not repeat.
Multiple presses in one frame (including A + Left Arrow) keep their OS event
order and execute on consecutive 120 Hz ticks, not all in one tick. The queue
has no fixed burst limit. Keyboard collection precedes simulation; fresh input
is consumed only when the network input buffer is ready and never during
rollback. Local prediction adds no configured input-delay ticks.

- On death, the trail disappears, the stationary rider becomes a red crossed-out
  circle, and a **YOU DIED** overlay names the first brake key (default
  **Space**) to respawn (Enter opens the chat box and never respawns). Holding
  the key does not repeat. Humans never auto-respawn.
  The client sends a request and waits; only the server resets the existing
  owned rider. Repeated requests while waiting do not allocate another rider.
- The server checks the connection owner, dead human status and life generation.
  If predicted death precedes authoritative death, the request can be rejected:
  wait for confirmation and press the brake key again. A rejected/no-space
  request displays a retry prompt; it does not move the rider or restore rubber.
- Initial human spawn and manual respawn search the actual arena walls, live
  trails and rider positions. Candidates require an 85-unit boundary margin
  and an 80-unit clearance corridor extending 300 units in the chosen heading.
  If no safe candidate is found, the human stays dead and may manually retry.
  This is clearance from **current** geometry, not immunity from moving riders
  or trails grown later. Bots use the same search: when one dies, the same
  entity is placed again after 240 ticks (4 s) with a fresh brain.
- Queue several turns just before dying; press turn keys while dead, then
  respawn. No pre-death/dead-state turns should execute in the new life. Fresh
  turns after respawn still all execute, one turn interval apart (0.03 s by
  default), in OS event order. Disconnect
  and reconnect: there must be no carried-over turn queue, extra camera, overlay,
  or controlled rider.
- Approach an arena wall without turning. The rider should slow before contact,
  consume rubber, then die and lose its trail rather than immediately die at the
  boundary or cross it.
- Turn away before rubber runs out. Movement should resume and rubber should
  regenerate. Passing close alongside a wall or trail should accelerate the
  rider; returning to open space should gradually restore base speed.
- Cross an opponent's trail, then loop back toward your own older trail. Both
  should engage the same rubber response, including the opponent's growing
  segment. A normal turn must not count as crashing into your own new corner.
- Survive long enough to reach the trail cap. The oldest end should shorten
  continuously, including on a long straight; it must not disappear wholesale.
- Connect a second client and compare trail corners, shrinking tails, and death
  cleanup on both views. Check rapid consecutive turns for duplicate trails or
  visible disagreement after server corrections.

### Player HUD

The HUD (`render/hud.rs`, drawn in the terminal grid) shows `RUB`, `BRK`
(only in a room with a brake) and `SPD` gauges with their readouts at bottom left and a status badge at top right
(amber `sim Nms` when the latency simulator is on, `MUTED` when muted; ping
is in the F3 overlay). There is no
slide/collision indicator or control hint. The meter color follows the theme and the rubber
fraction; the bar follows depletion/regeneration immediately, without
smoothing, and reads the local predicted rider, not remote/confirmed copies.

The meter is hidden while dead, outside a ready session, or while the menu is
open. Death uses a centered panel with the respawn instructions and
server-response feedback.

Manual checks: resize the window, deplete/recover rubber, accelerate alongside a
wall, die and respawn, then disconnect/reconnect. Check that meters remain inside
the window, reset with the new life, and disappear behind the menu without
covering it. These visual checks require running the client.

Death feedback and manual human respawn are implemented; multiplayer respawn, latency/rollback,
no-space retries and disconnect behavior still need the runtime smoke checks
above. Unit tests and nettest cover the logic, not the windowed UI.

### Performance overlay (F3)

**F3** cycles the performance overlay (bottom right): off (default), `fps`
(one number) and `net` (fps; frame time, its p99 over the last 300 frames and
hitches over 25 ms since launch; ping, jitter and packet loss; rollbacks per
second, mean depth in ticks over 5 s and total; late turns out of all turn
verdicts seen on this connection; the input delay in ticks) and `full` (everything `net` shows, a graph
of the last 240 frame times and pings, and the server's figures: tick p50/p99
and overruns, riders and bots, this link's loss as the server sees it, and the
link's bytes/s in and out as the server counts them; "no data" while offline or
before the first figures arrive). Settings > "Performance overlay" sets the same level, and it is
saved in `client.json` (`overlay`). F3 is ignored while a key binding is being
captured or the chat box is open. It shows in menus too.

Where the figures come from (computed once per frame into `FrameStats` and
`NetStats`, `crates/client/src/stats.rs`; the overlay only reads them): FPS and
frame time from Bevy's `FrameTimeDiagnosticsPlugin`; ping and jitter from
Lightyear's `Link`; loss is the share of packets *this client sent* that were
never acked, over the transport's 5 s window (`Transport::packet_loss`, a
vendored accessor); rollbacks from Lightyear's `PredictionMetrics`. A turn is
late when the server executed it after the tick the client predicted (it costs
a rollback) or rejected it as `TooLate`. The server reports only the newest
verdict per ack on an unreliable channel, so the turn counts are a sample.

The server figures come from the server's own `ServerStats` (the same values
it exports over OTLP), sent once a second only while the client is at `full`:
the client subscribes when it reaches `full` on a live session (or connects at
`full`) and unsubscribes when it leaves it (`FiguresSubscription`,
`stats::sync_figures_subscription`); the latest figures are kept in
`RemoteServerStats`. The server's loss is the share of packets *the server
sent* on this link that were never acked, so it is the downlink twin of the
client's own loss line. From `net` up the last line is the session id (see
§ Telemetry, client export), for bug reports.
