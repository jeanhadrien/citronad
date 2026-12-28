# Ways to Run It

One page per question: "I want to …, what do I
start?" Details live in the linked docs; this page only routes. Most entry
points are `just` tasks (`justfile` at the root; `just` lists them).

## The pieces

| Piece | Local | Production |
|-------|-------|------------|
| Game server | `cargo run -p citronad-server` (UDP 5000 desktop, UDP 5001 browser) | GCE VM `citronad-eu` (`deploy/gce/README.md`); a release leaves it running |
| Lobby (server-manager) | `just lobby` (:3001) | `https://server-manager.citron.ad` (Cloud Run) |
| Desktop client | `just client` | Windows zip on each `client-v*` GitHub Release |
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

Server with bots + a client that joins by itself with a simulated 20 ms ping,
no lobby involved. Rules: `crates/server/config/local.toml`
(`docs/specs/gameplay/match.md`); set `SERVER_CONFIG` to play another file.
A bare `cargo run -p citronad-server` runs the official config. If you join
during a last-standing round, you wait for the next one. `just` reads
`CITRONAD_SIM_LATENCY_MS` when it starts (`0` removes the simulated ping).

### 1b. Host a server from the client (desktop)

Menu, **HOST** tab, **SELF-HOST**, **START SERVER**, then **JOIN MY SERVER**.
It listens on all interfaces, on the first free UDP port of 5000-5003, so
friends on the LAN can join (Windows asks for a firewall permission the first
time). It does not announce to a lobby. Saved room configs go to `rooms/` in
your config folder. Use `just play` instead for separate logs or the latency
simulator.

### 1c. Tutorial and Practice (desktop and browser)

Both run inside the client, with no server. To try another tutorial script
without a rebuild, set `CITRONAD_TUTORIAL=path` before starting the desktop
client (the browser always plays `crates/script/modes/tutorial.luau`). Check
the shipped one's steps: `cargo nextest run -p citronad-lab --test tutorial`. The Practice room is
`crates/scene/rooms/practice.toml`.

### 1d. Scripted modes (Luau)

A match mode: put `script = "speed_kill"` (a shipped mode) or
`script = "my_mode.luau"` (a file in the config's folder or below, written with
`/`) above the first table of a server config. It runs on top of the file's
`[scoring]` and `[[rule]]`; a missing or unparsable script stops the server.
HOST and Practice text has no folder: shipped modes only. **Speed Kill** is also
a Practice and HOST preset.

A solo experience (the tutorial's kind, not a match mode): start the desktop
client with `CITRONAD_MODE=path.luau`.

### 2. Web client against a local server

```
web\build.ps1 -CargoProfile release          # once per client change, a few minutes
cargo run --release -p citronad-server      # copy cert_hash from the "WebTransport listener starting" line
python -m http.server 8080 --directory web/dist
```

Open in Chrome/Edge:
`http://localhost:8080/?CITRONAD_AUTOCONNECT=127.0.0.1:5001&CITRONAD_CERT_DIGEST=<cert_hash>`

The hash changes on every server restart. Desktop clients (`just client`)
can join the same server at the same time.
Build options and URL parameters: `web/README.md`.

### 3. Full local stack, lobby included

```
cd server-manager && bun run dev             # terminal 1
cargo run -p citronad-server                # terminal 2, announces to localhost:3001 by default
just client                                 # terminal 3, Server browser lists the room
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

Merge the release-please PR on `main`. Rebuild and redeploy without a new
version: `gh workflow run deploy.yml --ref main`. Details:
`docs/guides/release.md`.

### 7. Without any window

- Mechanics, bots: `cargo nextest run -p citronad-lab`, scenarios in `crates/lab/scenarios/` (`docs/guides/dev.md` § Lab).
- Netcode over real UDP/WebTransport: `cargo nextest run -p citronad-nettest`.
