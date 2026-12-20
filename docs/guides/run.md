# Ways to Run It

One page per question: "I want to …, what do I
start?" Details live in the linked docs; this page only routes. Most entry
points are `just` tasks (`justfile` at the root; `just` lists them).

## The pieces

| Piece | Local | Production |
|-------|-------|------------|
| Game server | `cargo run -p citronad-server` (UDP 5000 desktop, UDP 5001 browser) | GCE VM `citronad-eu`, stopped by default (`deploy/gce/README.md`) |
| Lobby (server-manager) | `just lobby` (:3001) | `https://server-manager.citron.ad` (Cloud Run) |
| Desktop client | `cargo run -p citronad-client` | Windows zip on each `client-v*` GitHub Release |
| Web client | `just web`, then any static server on `web/dist` | `https://play.citron.ad` (GitHub Pages) |

Two rules explain most surprises:

- **The server always announces to a lobby**: `MANAGER_URL`, default
  `http://localhost:3001`. With no lobby running it retries quietly; the game
  still works through direct connect.
- **The client picks its lobby** from `MANAGER_URL` (env var on desktop, URL
  parameter on a localhost page), else the one saved in settings, else the one
  baked into a CI build (prod), else `http://localhost:3001`. A lobby URL saved
  in the settings screen beats the build default, so check it when the room
  list looks wrong.

## Scenarios

### 1. Play against bots, desktop (the everyday loop)

```
just play            # or: just play release
```

Server with bots + a client that joins by itself with a simulated 20 ms ping.
The server plays **5 last-standing rounds** from
`crates/server/config/local.toml` (see `docs/to_handle/match-rules.md`). Set
`SERVER_CONFIG` to another config file before running it, e.g. a
copy with `rounds = 1`, `respawn = "anytime"` and `last_standing = false` for
one long round with respawns. The bots are
the built-in roster (four hard bots of different personalities,
`Moth (Medium)` and the artist `Escher (Artist)`; the old difficulty ladder is
`crates/bots/rosters/ladder.toml`); `bots.roster` in a config file seats the
builds of another roster file instead (`docs/guides/dev.md` § Ladder). A bare
`cargo run -p citronad-server` runs the official config. If a last-standing round is already running when you join, you wait for the
next one. Hold Tab for the scoreboard. No lobby involved. `just` reads
`CITRONAD_SIM_LATENCY_MS` when it starts (`0` removes the simulated ping): set
`$env:CITRONAD_SIM_LATENCY_MS = 0` in PowerShell, or `CITRONAD_SIM_LATENCY_MS=0` in
bash, before `just play`. Restart on save instead: `bacon server` and
`bacon client` (see `docs/guides/dev.md`).

### 1b. Host a server from the client (desktop)

Menu, **HOST** tab, **SELF-HOST**, **Start server**: the client runs a server
with the built-in bots on its own thread, with the room config in the tab's
editor (default: the local-play rules, `crates/server/config/local.toml`; pick
a preset, **Load** a `.toml` file, or edit and **Save** it to your config
folder's `rooms/`). It listens on
all interfaces, on the first free UDP port of 5000-5003, so friends on the LAN
can join (Windows asks for a firewall permission the first time). **Join my
server** dials it; **Stop server** or quitting the client stops it. It does not
announce to a lobby. Use `just play` instead for separate logs or the latency
simulator.

### 1c. Tutorial (desktop and browser)

Menu, **Tutorial**: the client plays the tutorial itself, with no server (the
`game` crate runs in the client's own world), on desktop and in the browser. It
judges each step and restarts it on a failure. Escape opens the menu and
pauses the game; **Resume** (or Escape again) goes on, **Leave tutorial** ends
it. The next start begins at step 1. It runs at the compiled tick rate (120 Hz)
and switches a client a server left at another rate back to it.

Steps come from `crates/scene/tutorials/basics.toml` (format in
`crates/scene/src/step.rs`, times in seconds). To try another file without a
rebuild, set `CITRONAD_TUTORIAL=path` before starting the desktop client (the
browser always plays the shipped steps); a bad file shows
"Tutorial failed: ..." in the menu. Check that every step's `solution` passes
and its `must_fail` scripts do not:
`cargo nextest run -p citronad-lab --test tutorial`.

### 1d. Practice (desktop and browser)

Menu, **Practice**: a match against the default roster's bots, with no server
(the same local game as the tutorial, `game::practice`). The rules are
`crates/scene/rooms/practice.toml` (game tables only: five last-standing rounds
of 90 seconds, `[bots] roster = "builtin"`); spots and bot brains are random
each time. The round bar, scoreboard (Tab), death panel (the brake key, Space by default, places you again
when the rules allow it) and the kill feed work as online; Enter (chat) does
nothing. Escape pauses; **Resume** goes on, **Leave practice** ends it. It runs
at the client's tick rate. The bots run on the client's main thread under the
bot valve (it lowers their detail level when a tick runs long).

### 2. Web client against a local server

```
web\build.ps1 -CargoProfile release          # once per client change, a few minutes
cargo run --release -p citronad-server      # copy cert_hash from the "WebTransport listener starting" line
python -m http.server 8080 --directory web/dist
```

Open in Chrome/Edge:
`http://localhost:8080/?CITRONAD_AUTOCONNECT=127.0.0.1:5001&CITRONAD_CERT_DIGEST=<cert_hash>`

The hash changes on every server restart. Desktop clients (scenario 1's
`cargo run -p citronad-client`) can join the same server at the same time.
Build options and URL parameters: `web/README.md`.

### 3. Full local stack, lobby included

```
cd server-manager && bun run dev             # terminal 1
cargo run -p citronad-server                # terminal 2, announces to localhost:3001 by default
cargo run -p citronad-client                # terminal 3, Server browser lists the room
```

For the web client, serve `web/dist` as in scenario 2 and open
`http://localhost:8080/?MANAGER_URL=http://localhost:3001`; the room is
joinable without copying the hash, because the server announces it.

### 4. Your PC's server on the production lobby

Only you can join it (it advertises `127.0.0.1`), but the room is visible to
everyone on the public list. Useful to test the prod lobby with local code:
the desktop client and `https://play.citron.ad` on this PC both list it
and can join it.

```
just dev-cloud            # room "JH dev" (crates/server/config/dev-cloud.toml); or pass another config file
```

To let **friends** join a server on your PC instead: forward UDP 5000 and
5001 on your router to this PC, then start the server with
`MANAGER_URL=https://server-manager.citron.ad`,
`ADVERTISED_HOST=<your public IP>` and `SERVER_CONFIG=<a config file with your
room name>` (no `ALLOW_LOOPBACK_ANNOUNCE`). More in `docs/guides/release.md`.

### 5. The production server on GCP

```
gcloud compute instances start citronad-eu --zone europe-west1-b --project citronad-game
gcloud compute instances stop  citronad-eu --zone europe-west1-b --project citronad-game
```

It registers with the prod lobby about 30 s after boot; join from
`https://play.citron.ad` or the released desktop client. Stop it when done
(about $0.02/h running). Deploying new server code (Cloud Build, then VM
update): `deploy/gce/README.md`.

### 6. Shipping a release

Push `main`; release-please opens or updates its release PR.
Merging it tags `client-v*` and runs `.github/workflows/deploy.yml`: Windows
zip on the Release, web build to Pages. Rebuild without a new version:
`gh workflow run deploy.yml --ref main`. Details: `docs/guides/release.md`.

### 7. Without any window

- Mechanics, bots: `cargo nextest run -p citronad-lab`, scenarios in `crates/lab/scenarios/` (`docs/guides/dev.md` § Lab).
- Netcode over real UDP/WebTransport: `cargo nextest run -p citronad-nettest`.
