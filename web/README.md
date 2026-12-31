# Web client

The browser build of the game: `wasm32-unknown-unknown` + `wasm-bindgen`,
WebGL2 rendering, WebTransport to the server. Design: `docs/to_handle/web.md`.

## Browsers

The game needs standard WebAssembly exceptions: about Chrome/Edge 137, Firefox
131 or Safari 18.4. An older browser cannot load it and is told so.

## Build

One-time setup:

```
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <wasm-bindgen version in Cargo.lock> --locked
```

Luau is C++, so the build also needs a [WASI SDK](https://github.com/WebAssembly/wasi-sdk/releases)
(34 or newer): unpack it anywhere and set `WASI_SDK_PATH` to that folder (the
root `.env` works for `just` recipes). A plain `cargo` command for wasm32 fails
without the compiler variables these scripts set: use `just check-web` to
type-check.

Then (the scripts do the same thing; both refuse a mismatched CLI version):

```
./web/build.ps1     # Windows (PowerShell 5.1 or 7)
./web/build.sh      # Linux / macOS / Git Bash; this is what CI runs
```

Output is `web/dist`. Set `CITRONAD_MANAGER_URL` to bake the lobby URL
into the build; without it the page falls back to `http://localhost:3001`
(override with `?MANAGER_URL=...` on a local dev host only).

Fat LTO makes the `wasm-release` profile slow (tens of minutes, lots of RAM).
For iteration: `CARGO_PROFILE=release ./web/build.sh` (or
`-CargoProfile release` with the PowerShell script).

`wasm-opt` is off by default: in a measurement it saved 10% of the raw size but
nothing compressed, for 5 more minutes. Opt in with `WASM_OPT=1` / `-WasmOpt`
(needs binaryen).

## Smoke test

Loads `web/dist` in headless Chrome and waits for the Luau smoke log:

```
npm i --prefix web --no-save playwright-core@1
node web/smoke-test.mjs
```

## Serve locally

Any static server works; the wasm needs `application/wasm`:

```
python -m http.server 8080 --directory web/dist
```

The music bed is streamed with HTTP Range requests. `http.server` ignores
them, so locally the whole track is downloaded (the console warns). GitHub
Pages honours them.

Open `http://localhost:8080/?MANAGER_URL=http://localhost:3001`. Query
parameters stand in for environment variables in the browser, **but only when
the page is served from `localhost`, `*.localhost`, `127.0.0.1` or `[::1]`**.
On any other origin (production included) they are ignored, so a crafted link
cannot repoint the lobby or auto-join a foreign server:

| Parameter | Meaning |
|-----------|---------|
| `MANAGER_URL` | Lobby base URL |
| `CITRONAD_CERT_DIGEST` | Certificate hash of a local dev server, enables the pinned "Localhost" row (the server logs it at startup) |
| `CITRONAD_AUTOCONNECT=ip:webport` | Join straight away (with `CITRONAD_CERT_DIGEST`) |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Telemetry collector base URL. Without it a local page exports nothing; the deployed page exports to `https://telemetry.citron.ad`. The collector must allow the page's origin (CORS). |
| `CITRONAD_TELEMETRY=off` | No telemetry for this load |

The room list shows only rooms that announce a `webPort`. A room is joinable
from a browser when it also announces a `certHash` and an IP host.

Telemetry (`PRIVACY.md`, linked from the page corner and from Settings) is
sent with `fetch` every 30 s and, when the tab is hidden or closed, with a
keep-alive `fetch` (`visibilitychange`/`pagehide`): a hidden tab stops
running frames. A body over 60 KiB is not sent then.

## Browser notes

Verified in Chromium (Claude desktop browser pane): a room announcing
`127.0.0.1` with a self-signed `certHash` joins fine, so `ADVERTISED_HOST=127.0.0.1`
works for local testing. The server certificate is ECDSA P-256, <= 14 days, which
is what `serverCertificateHashes` requires. Session/browse/turn flow: join via the
room list, or `?CITRONAD_AUTOCONNECT=127.0.0.1:5001&CITRONAD_CERT_DIGEST=<hash>`.
Keyboard: arrows turn, Space brakes (and respawns), hold Tab for the scoreboard, Enter opens the chat box (Enter sends, Esc cancels).
The canvas prevents the browser's default key handling, so Tab never moves the page focus.

## Deploy

`.github/workflows/deploy.yml` job `client-web` builds on Linux with
`web/build.sh`; job `client-web-deploy` publishes `web/dist` to GitHub Pages (custom domain
`play.citron.ad`). One-time repository setup: Settings > Pages > Source:
GitHub Actions; custom domain `play.citron.ad`; DNS `CNAME play ->
<owner>.github.io`. Like the Windows job it builds the latest `client-v*` tag
(so `web/build.sh` must exist at that tag) and bakes `MANAGER_URL`.
