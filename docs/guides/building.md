# Production Build

Shipping builds and runtime configuration. Dev
builds live in `docs/guides/dev.md`; releases and hosting for friends in `docs/guides/release.md`.

## Ports and configuration

The game server listens on **UDP** (raw, unauthenticated, unencrypted) bound to
`0.0.0.0`. The lobby manager speaks HTTP.

Server (`citronad-server`). Game settings come from a TOML config file;
deployment settings from env vars.

**Config file** (`SERVER_CONFIG=path`; unset: the official config built into
the binary, `crates/server/config/official.toml`). Every key is required unless marked optional; a
parse error (an unknown key, a wrong type) or a failed rule check stops the server (exit 2); `[net]` has no value checks. Format in `crates/server/src/config.rs`. The game is a Luau mode (`mode`); `[match]`, `[round]`, `[bots]`, `[physics]` and `[arena]` are optional, as is every key in them, and only replace what the mode sets up (`crates/scene/src/room.rs`).

| Key | Effect |
|-----|--------|
| `mode` | A shipped mode (`practice`, `rounds`, `ffa`, `fortress`, `sumo`, `tutorial`) or a `.luau` file in the config's folder or below. A missing or broken one stops the server. |
| `server.name` | Name shown in the server browser. |
| `server.max_players` | Human capacity; the next player is rejected `ServerFull`. Bots do not count. |
| `server.min_riders` | Optional: seat only the bots needed to reach this many riders (the first builds of the roster), none while no human is connected. Seats change outside a round. Absent: the whole roster is seated. |
| `match.*`, `round.*` | Optional overrides of the mode's match: `match.rounds`, `match.intermission_secs`, `match.end_screen_secs`; `round.secs` (0: no limit), `round.respawn` (`anytime` or `next_round`), `round.last_standing`, `round.end_without_humans`, `round.end_without_humans_secs`, `round.respawn_delay_secs` (a bot's wait before it rides again with `respawn = "anytime"`), `round.countdown_secs`, `round.wind_down_secs`, `round.turn_interval_secs` (shortest time between two turns of a rider, in (0, 1]; see STEER in `docs/specs/gameplay/mechanics.md`). An overridden `match.intermission_secs` also sets the countdown, unless `round.countdown_secs` is given. Ignored, with a warning, by a mode without a match (but for the turn interval). See `docs/specs/gameplay/match.md`. |
| `fog.*` | Optional `[fog]` table, no fog without it: `fog.enabled`, `fog.glow` (true), `fog.sparks` (true), `fog.cone_angle` (degrees, 120), `fog.cone_range` (units, 380), `fog.proximity_radius` (90), `fog.glow_radius` (absent: the room's `grind_range`), `fog.sparks_radius` (150), `fog.sparks_secs` (2); the radii default to the consts of `shared/src/visibility.rs`. See `docs/to_handle/fog.md`. |
| `physics.*` | Optional `[physics]` overrides: the match physics (`shared::SimParams` field names: `base_speed`, `max_speed_mult`, `grind_range`, `base_rubber`, `trail_max_length`, `spawn_clearance`, ...); an unset one keeps the mode's value. Replicated to clients with the arena. A negative or non-finite number stops the server. |
| `arena.*` | Optional `[arena]` overrides: `arena.width`, `arena.height` (above 0), `arena.walls` (inside the arena). The bots' grids follow the arena (`bots::space::Grid`, any size, non-square). |
| `net.*` | Optional `[net]` table: the turn timing in ticks (`late_window_ticks`, `max_lead_ticks`, `queue_cap`, `batch_max`, `resend_ticks`; defaults the `TURN_*` constants). Replicated to clients with the arena; the server's turn queue and the client's outbox read it from there. Unchecked. |
| `session.tick_hz` | Optional: ticks per second of the session (120); `CITRONAD_TICK_HZ` overrides it. A client at another rate is refused, switches to the server's rate and joins again. |
| `session.seed` | Optional integer: seeds every draw the server makes alone (bot brains, bot and human spawn spots, round-start spots; `crates/server/src/seed.rs`), from the seed, what is drawn, the round or life, and the bot's seat or the human's admission order. The same config and seed replay a match's bot decisions and spawns (when humans act still varies). Absent: random draws, as in production. |
| `bots.roster` | Optional override: `builtin` (`crates/bots/rosters/default.toml`) or a roster file, inside the config's folder or by absolute path. One bot per build. A mode without a match seats its own riders. |
| `replay.enabled` | Optional `[replay]` table, on by default: record matches and upload each truth file to the manager (saved locally when hosted). |

The official config plays five 90-second last-standing rounds at 60 Hz, with
bots only up to three riders. `local.toml` (`just play`, which overrides its
tick rate to 120) and `dev-cloud.toml` (`just dev-cloud`) have the same match
rules (the `practice` mode) and seat every bot.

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
| `BENCH_HUMANS` / `BENCH_SECS` | unset | With `BENCH_MATCHES`: measure only while that many humans are in the room / stop after this many seconds. |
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
`CITRONAD_CONFIG_FILE`, `CITRONAD_TICK_HZ` (ticks per second the client starts at, 120 by default; a server at another rate switches it), `CITRONAD_AUTOCONNECT=host:port`, `CITRONAD_SIM_LATENCY_MS`,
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

## Server (Linux)

CI builds and deploys the production image (`.github/workflows/deploy.yml`);
the manual route is in `deploy/gce/README.md`. To run the image elsewhere:

```
docker build -f Dockerfile.server -t citronad-server .
docker run --rm -p 5000:5000/udp -p 5001:5001/udp -e MANAGER_URL=... -e ADVERTISED_HOST=... citronad-server
```

For a bare binary, build in WSL (needs `rustup` and `build-essential`):
`cargo build --profile dist -p citronad-server`, output in `target/dist/`.
Building from `/mnt/c/...` is slow; copy the repo into the WSL filesystem if
you do it often.

## Client (desktop: Windows, Linux, macOS)

```
cargo build --profile dist -p citronad-client
```

Ship `target/dist/citronad-client` (`.exe` on Windows) with `crates/client/assets`
next to it as `assets/` (the release archives do this; on macOS `.app` bundles,
`assets/` lives under `Contents/Resources/assets/`). Bevy reads `assets/` from
the exe's folder (or `../Resources/assets` inside a macOS `.app`), or from
`crates/client/assets` under `cargo run`; to run `target/release/*` in place,
set `BEVY_ASSET_ROOT=crates/client`.

On Linux, building needs `pkg-config`, `libasound2-dev`, `libwayland-dev`,
`libxkbcommon-dev` and `g++` (Luau C++); runtime needs `libasound2` and Vulkan
drivers. Release builds run on Ubuntu 22.04 so the glibc baseline stays at 2.35.

## Client (web)

See `web/README.md`. `--release` uses Cargo defaults so local runs link fast;
shipped builds use `--profile dist` (native) and `wasm-release` (browser).
