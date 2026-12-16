# Production Build

Shipping builds and runtime configuration. Dev
builds live in `docs/guides/dev.md`; releases and hosting for friends in `docs/guides/release.md`.

## Ports and configuration

The game server listens on **UDP** (raw, unauthenticated, unencrypted for now;
see `NETWORK.md`) bound to `0.0.0.0`. The lobby manager speaks HTTP.

Server (`citronad-server`). Game settings come from a TOML config file;
deployment settings from env vars.

**Config file** (`SERVER_CONFIG=path`; unset: the official config built into
the binary, `crates/server/config/official.toml`). Every key is required unless marked optional; a
parse error (an unknown key, a wrong type) or a failed rule check stops the server (exit 2); the optional `[physics]`, `[arena]` and `[net]` tables have no value checks. Format in `crates/server/src/config.rs`; the game's tables (`[match]`, `[round]`, `[bots]`, `[physics]`, `[arena]`) are read by `crates/scene/src/room.rs`, which the lab uses too (`Scenario::from_config`).

| Key | Effect |
|-----|--------|
| `server.name` | Name shown in the server browser. |
| `server.max_players` | Human capacity; the next player is rejected `ServerFull`. Bots do not count. |
| `server.min_riders` | Optional: seat only the bots needed to reach this many riders (the first builds of the roster), none while no human is connected. Seats change outside a round. Absent: the whole roster is seated. |
| `match.*`, `round.*` | Match and round rules: `match.rounds`, `match.intermission_secs`, `match.end_screen_secs`; `round.secs` (0: no limit), `round.respawn` (`anytime` or `next_round`), `round.last_standing`, `round.end_without_humans` (optional, true), `round.end_without_humans_secs` (optional, 4), `round.respawn_delay_secs` (optional, 2: a bot's wait before it rides again with `respawn = "anytime"`), `round.turn_interval_secs` (optional, 0.03: shortest time between two turns of a rider, in (0, 1], replicated to clients with the arena; see STEER in `docs/specs/gameplay/mechanics.md`). See `docs/to_handle/match-rules.md`. |
| `fog.*` | Optional `[fog]` table, no fog without it: `fog.enabled`, `fog.glow` (true), `fog.sparks` (true), `fog.cone_angle` (degrees, 120), `fog.cone_range` (units, 380), `fog.proximity_radius` (90), `fog.glow_radius` (absent: the room's `grind_range`), `fog.sparks_radius` (150), `fog.sparks_secs` (2); the radii default to the consts of `shared/src/visibility.rs`. See `docs/to_handle/fog.md`. |
| `physics.*` | Optional `[physics]` table, every key optional: the match physics (`shared::SimParams` field names: `base_speed`, `max_speed_mult`, `grind_range`, `base_rubber`, `trail_max_length`, `spawn_clearance`, ...); the default of each is its `constants.rs` number. Replicated to clients with the arena. Not range checked: a value applies as written, nonsense included. |
| `arena.*` | Optional `[arena]` table: `arena.width`, `arena.height` (default 1500 x 1100, any size). Unchecked. The bots' grids follow the arena (`bots::space::Grid`, any size, non-square). |
| `net.*` | Optional `[net]` table: the turn timing in ticks (`late_window_ticks`, `max_lead_ticks`, `queue_cap`, `batch_max`, `resend_ticks`; defaults the `TURN_*` constants). Replicated to clients with the arena; the server's turn queue and the client's outbox read it from there. Unchecked. |
| `session.tick_hz` | Optional: ticks per second of the session (120); `CITRONAD_TICK_HZ` overrides it. A client at another rate is refused, switches to the server's rate and joins again. |
| `session.seed` | Optional integer: seeds every draw the server makes alone (bot brains, bot and human spawn spots, round-start spots; `crates/server/src/seed.rs`), from the seed, what is drawn, the round or life, and the bot's seat or the human's admission order. The same config and seed replay a match's bot decisions and spawns (when humans act still varies). Absent: random draws, as in production. |
| `bots.roster` | `builtin` (`crates/bots/rosters/default.toml`) or a roster file path, relative to the config file. One bot per build. |

The official config plays five 90-second last-standing rounds. Other files there: `local.toml` (the same rules, `just play`), `dev-cloud.toml` (`just dev-cloud`).

**Env vars** (all optional):

| Variable | Default | Effect |
|----------|---------|--------|
| `SERVER_CONFIG` | unset | Path of the config file above. |
| `PORT` | `5000` | UDP port to bind (also the default advertised port). |
| `MANAGER_URL` | `http://localhost:3001` | Lobby to register with. |
| `RANKED_KEY` | none | `<keyId>.<secret>` from the manager's `add-key.ts`: registers the room as ranked (join tickets required, results move ratings). For community servers. |
| `RANKED_IDENTITY` | none | `gcp`: register as ranked with the VM service account's ID token from the GCE metadata server instead of a key. The manager must trust the account and set `IDENTITY_AUDIENCE` equal to `MANAGER_URL` (see `deploy/gce/README.md`). Wins over `RANKED_KEY`. |
| `ADVERTISED_HOST` | `127.0.0.1` | Public host clients should use. A loopback value with a non-local `MANAGER_URL` is refused (no announce, game still runs). |
| `ADVERTISED_PORT` | `PORT` | Public port, if NAT maps it differently. |
| `WEB_PORT` | `5001` | UDP port of the WebTransport listener for browser players (QUIC; open it in the firewall next to `PORT`). `0` disables it. Equal to `PORT` is refused at startup. The room is announced with `webPort`/`certHash` only once the listener is open. |
| `ADVERTISED_WEB_PORT` | `WEB_PORT` | Public WebTransport port, if NAT maps it differently. Announced as `webPort`. |
| `WEB_CERT` / `WEB_KEY` | unset | PEM certificate chain and key (e.g. Let's Encrypt) for the WebTransport listener. Unset: a self-signed 14-day ECDSA certificate is generated and its SHA-256 announced as `certHash`. |
| `WEB_MAX_UPTIME_HOURS` | `288` | Self-signed only (certificates die after 14 days). Past this many hours the server exits cleanly (after unregistering) at the first moment no human is connected; at the hard limit (+24 h, at most 332 h) it exits regardless. A supervisor must restart it with a fresh certificate: systemd `Restart=always` around `docker run --rm` on GCE (a plain `docker run --rm` alone would not come back). Clamped to 1..=331 with a warning. |
| `ADVERTISED_SECURE` | unset | `true` marks the room `secure` in the lobby. Informational: no client acts on it (browsers always use WebTransport over TLS). |
| `ALLOW_LOOPBACK_ANNOUNCE` | unset | `1`/`true` (dev only) turns the loopback refusal into a warning. |
| `BOT_THREADS` | cores, at most 4 | Threads the bots' looks run on; below 2: in order. The decisions do not depend on it, the timings do. |
| `BOT_VALVE` | `on` | `off`: the load valve never caps the bots' detail level (benchmarks: the bots' work then does not follow the machine's speed). Any value other than `on`/`off` stops the server (exit 2). With the valve on, `BotValve::capped_ticks` counts the looking ticks planned under a cap. |
| `BENCH_MATCHES` | unset | Benchmark mode (`crates/perf`): play this many matches of the config, write the main loop's timings as BMF to `BENCH_BMF`, exit. Never announces. A value that is not a positive number, or no `BENCH_BMF`, stops the server (exit 2). |
| `BENCH_BMF` | unset | With `BENCH_MATCHES`: where the BMF goes. |
| `CITRONAD_BOT_DEBUG` | unset | Truthy: replicate bot decision snapshots for the client debug overlay (extra bandwidth; not for public servers). |
| `RUST_LOG` | `info` | Standard Bevy/tracing filter. |
| `DEBUG_PORT` | unset | Localhost-only HTTP debug port (`127.0.0.1:<DEBUG_PORT>`): serves `/debug/stats` (JSON) and `/healthz`. Unset or `0` disables it. |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | unset | OTLP/HTTP collector base URL for metrics and WARN/ERROR logs (production: `https://telemetry.citron.ad`, the relay in `deploy/telemetry/`). Unset: telemetry fully off. See `docs/guides/dev.md` § Telemetry. |
| `OTEL_EXPORTER_OTLP_HEADERS` | unset | Headers for the collector, e.g. `authorization=Bearer <token>`. A secret: env only, never logged. |
| `OTEL_METRIC_EXPORT_INTERVAL` | `60000` | Milliseconds between metric exports. |
| `OTEL_RESOURCE_ATTRIBUTES` | unset | Extra resource attributes, e.g. `cloud.region=europe-west1`. |
| `GIT_SHA` (build time) | `git rev-parse` | Commit reported as `citronad.git_sha`; container builds have no `.git` and pass it as a build arg (`Dockerfile.server`). |

Client (`citronad-client`): `MANAGER_URL` (runtime) / `CITRONAD_MANAGER_URL`
(build time; the release workflow bakes in the production lobby),
`CITRONAD_CONFIG_FILE`, `CITRONAD_TICK_HZ` (ticks per second the client starts at, 120 by default; a server at another rate switches it), `CITRONAD_TUTORIAL`, `CITRONAD_AUTOCONNECT=host:port`, `CITRONAD_SIM_LATENCY_MS`,
`CITRONAD_SIM_JITTER_MS`, `CITRONAD_SIM_LOSS_PCT`, `CITRONAD_BOT_DEBUG`, `CITRONAD_TELEMETRY=off`
(no telemetry for this launch) and `OTEL_EXPORTER_OTLP_ENDPOINT` (where the
client exports; unset, release builds use `https://telemetry.citron.ad`
and debug builds export nothing; in the browser both are query parameters on
a local dev host only). Semantics are in
`docs/guides/dev.md`; the fields sent are in `PRIVACY.md`. Settings live in `client.json` under the platform config dir.

Manager (`server-manager/`): `PORT` (3001; `MANAGER_PORT` fallback), `HOST`,
`LOG_LEVEL`, `TRUST_PROXY`, `REGISTER_LIMIT_PER_MIN` and the ranked/store
settings; see its README. It runs on Cloud Run at
`https://server-manager.citron.ad`.

## Server — Linux (prod target)

The server deploys on Linux. Two ways to produce a Linux binary from a Windows dev machine:

### Option A — build in WSL (recommended)

WSL needs `rustup` and the Linux C toolchain, installed once:

```
sudo apt update && sudo apt install -y build-essential
```

Then build the server targeting Linux, from WSL:

```
cd /mnt/c/dev/citronad
cargo build --profile dist -p citronad-server
```

Output: `target/x86_64-unknown-linux-gnu/dist/citronad-server` (or `target/dist/...` if the host triple already matches). Copy to the server.

Caveat: building from `/mnt/c/...` reads source over the 9P bridge. For a one-shot release build that's fine; for repeated prod builds, copy the repo into the WSL filesystem first (`cp -r /mnt/c/dev/citronad ~/citronad && cd ~/citronad`).

### Option B — `cross` (hermetic, Docker)

No WSL toolchain touches needed; runs the build in a container:

```
cargo install cross --git https://github.com/cross-rs/cross
cross build --profile dist -p citronad-server --target x86_64-unknown-linux-gnu
```

Requires Docker Desktop with WSL2 backend. Slower than Option A per build, but reproducible across machines.

### Option C — container image (GCE VM)

`Dockerfile.server` (context = repo root) builds a slim Debian image: cargo-chef
dependency caching, non-root user, `ca-certificates` for the HTTPS announcer,
`EXPOSE 5000/udp 5001/udp`. The server is PID 1 and exits on SIGTERM (`ctrlc`).

```
docker build -f Dockerfile.server -t citronad-server .
docker run --rm -p 5000:5000/udp -p 5001:5001/udp -e MANAGER_URL=... -e ADVERTISED_HOST=... citronad-server
```

`cloudbuild.server.yaml` builds and pushes it to Artifact Registry
(`gcloud builds submit --config cloudbuild.server.yaml --substitutions=_TAG=v1 .`).
The server crate depends on Bevy with default features off (`bevy_log`,
`bevy_state` only): no winit/alsa/udev in the image.

## Client — Windows (native)

```
cargo build --profile dist -p citronad-client
```

Output: `target/dist/citronad-client.exe` (`--release` for a quicker local build: `target/release/`). Distribute the `.exe` with the `crates/client/assets` folder next to it as `assets/` (the sounds; the release zip does this). Bevy reads `assets/` from the exe's folder, or from `crates/client/assets` under `cargo run`; to run `target/release/*.exe` in place, set `BEVY_ASSET_ROOT=crates/client`. No runtime DLLs are expected for a static release build; verify with a clean-machine test.

## Client - WASM (web)

The browser client plays over WebTransport against rooms that announce a
`webPort` and `certHash` (see `docs/to_handle/web.md`); build, serve and deploy steps are
in `web/README.md`.

```
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <wasm-bindgen version in Cargo.lock> --locked
./web/build.ps1              # or ./web/build.sh -> web/dist (serve with any static server)
```

`[profile.wasm-release]` is fat LTO, one codegen unit, `opt-level = 3` (tens of
minutes, lots of RAM); for iteration pass `-CargoProfile release` /
`CARGO_PROFILE=release`. `--cfg=web_sys_unstable_apis` and the getrandom
`wasm_js` cfg live in `.cargo/config.toml`. Browsers have no environment
variables: `platform::env_var` reads URL query parameters of the same name
(`?MANAGER_URL=...`) **only when the page is served from a local dev host**
(`localhost`, `*.localhost`, `127.0.0.1`, `[::1]`); on the production origin
they are ignored, so a crafted link cannot repoint the lobby or auto-join a
foreign server. There, settings come from the build-time `CITRONAD_MANAGER_URL`
and saved preferences (`localStorage`). The Quit button is hidden.

Bevy features: the workspace dependency has `default-features = false` and each
crate opts in. The client enables only the 3D world render (`bevy_camera`, `bevy_pbr`,
gizmos), `bevy_winit`, no bevy text or default font; `bevy_egui` runs with
`render` only (no `bevy_ui`, picking, URL opening). No UI, gamepad or scene
support is compiled in. Sound is `bevy_seedling` (cpal; on Linux it needs
`libasound2-dev` and `pkg-config`); sounds are files in `assets/audio/`, not embedded.

Size of `citronad-client_bg.wasm` (`wasm-release`; rows 1-4 2026-11-02, rows 5-6 2026-11-26, in MiB):

| Build | raw | gzip -9 | brotli -q 11 |
|-------|-----|---------|--------------|
| Bevy default features, names kept | 57.5 MB | n/a | 8.7 MB |
| Trimmed bevy/egui features, names kept | 57.1 MB | 12.6 MB | 7.6 MB |
| + name/producers sections stripped | 43.7 MB | 10.1 MB | 6.0 MB |
| + `wasm-opt -O3` (opt-in) | 39.1 MB | 9.9 MB | 6.0 MB |
| Stripped, code before audio | 46.6 MB | 10.9 MB | 6.4 MB |
| + audio (`bevy_seedling`) (**current**) | 51.3 MB | 12.0 MB | 7.0 MB |

Feature trimming alone barely moves the needle (Bevy's ECS monomorphisation
dominates the code); the debug `name` section was 11 MB of the raw file.
`wasm-opt -O3` (5 minutes) saves 10% raw but nothing on the wire, so it is
opt-in (`WASM_OPT=1` / `-WasmOpt`); frame time was not measurable in the pane.

## Release notes

- `rust-toolchain.toml` pins `stable` + `clippy`/`rustfmt` for every contributor; no per-machine drift.
- `Cargo.lock` is committed (workspace with binaries) — reproducible builds.
- `release` uses Cargo defaults (`opt-level = 3`) so the lab and local runs link fast. Shipped builds use `[profile.dist]`: release plus fat LTO, one codegen unit and stripped symbols (slow to build, smaller and faster binary).
