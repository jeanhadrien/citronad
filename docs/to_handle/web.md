# Web Client (WASM) and Browser Transport

Design decisions for the browser build. The desktop client (native UDP) stays
the lowest-latency way to play. Build, serve and deploy: `web/README.md`.

## Decisions

| Topic | Decision | Why |
|-------|----------|-----|
| Transport | **WebTransport datagrams** | The closest a browser gets to UDP: QUIC, unreliable unordered datagrams, no head-of-line blocking. Lightyear's reliable channels sit on top as they do on raw UDP. |
| Fallback | **None** (no WebSocket) | WebTransport has been Baseline since March 2026 (Chrome/Edge, Firefox 125+, Safari 26.4+ with cert hashes). A TCP fallback would stall on every lost packet, which the turn/ack design can't hide. Desktop is the answer for anything older. |
| Firefox | Default-reader fallback for datagrams; web packets capped at 1024 bytes | Its `datagrams.readable` is not a byte stream, and it silently drops datagrams above 1024 bytes. |
| Server listeners | **One Lightyear server entity, two transports**: UDP `PORT` (desktop), WebTransport `WEB_PORT` (browsers) | Same game, admission and session code. Two server entities break Lightyear's `Replicate::to_clients`; QUIC can't share the raw socket. |
| Certificate | **Self-signed ECDSA P-256, pinned by SHA-256** by default; a CA cert (`WEB_CERT`/`WEB_KEY`) when the server has a DNS name | Works for any IP host, no ACME. Browsers only accept pinned certs that are ECDSA and valid 14 days at most, so the server restarts itself before expiry. |
| Discovery | A room announces `webPort` and `certHash`; the browser lists only rooms with a `webPort` | A browser joins only a room with an IP host and a hash: Lightyear dials `https://<ip>:<port>`, so a CA cert on a DNS name can't be dialed. Other rooms are listed disabled. |
| Renderer | **WebGL2** | Runs everywhere; the GPU is never the bottleneck. WebGPU buys nothing here and costs a second code path. |
| Build | Speed over size; `wasm-opt` optional | Size is paid once per visit, frame time every frame. `wasm-opt` barely shrinks the compressed transfer and costs 5+ minutes. |
| Hosting | Static files on GitHub Pages (`play.citron.ad`) | No server logic needed; no load balancer to pay for. |

## Performance

- The main cost is **rollback re-simulation**: a mispredict re-runs up to a
  round trip of ticks in one frame, on the main thread (no thread pool without
  `SharedArrayBuffer` and COOP/COEP headers, which GitHub Pages can't set). Keep
  `simulate_riders` allocation-free.
- Sim float ops must be bit-identical between wasm and native, or prediction
  drifts from the server.
- Practice bots also run on the main thread. Their browser cost is
  **unmeasured**; if it overruns the tick, shrink the roster in
  `crates/script/modes/practice.luau`.
- Not worth doing: WebGPU, wasm threads, SIMD hand-tuning.

## Browser constraints

- **Query parameters stand in for env vars only on a local dev host.** On the
  production origin they are ignored: a crafted link could otherwise point the
  page at an attacker's lobby or server.
- **No `std::time::Instant`**: use `bevy::platform::time::Instant`.
- **Background tabs stop ticking.** QUIC keep-alives hold the transport, but
  the game session lease expires. After a long throttled period the client may
  not recover (**unverified**); reloading the page is the reliable way back.
  Accepted: a backgrounded lightcycle is dead anyway.
- **Chat input** reads key text: no IME; mobile on-screen keyboards are
  untested.
- **Mixed content:** the page is HTTPS, so the manager must be too.

## Latency

WebTransport adds QUIC framing and encryption but no extra round trips once
connected; it is not a relay. Expect browser ping within a millisecond or two
of desktop ping on the same network.

## Operations

- Open **UDP 5000** (desktop) and **UDP 5001** (browser). Nothing TCP is needed
  for gameplay.
- A self-signed server exits after `WEB_MAX_UPTIME_HOURS` (default 12 days) at
  the first moment no human is connected, and at most a day later regardless.
  A supervisor must restart it (systemd on GCE); it then announces a new hash.
