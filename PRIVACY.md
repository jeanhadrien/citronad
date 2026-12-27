# Privacy: what the game sends

Citronad can send anonymous performance and reliability figures, so we can
see how the game runs for real players (frame rate, ping, connection failures,
crashes) and fix what breaks. It sends nothing until you turn it on. This page
lists every field sent, from the code
as it is (`crates/client-lobby/src/telemetry.rs`, `crates/telemetry/`). If this page
and the code ever disagree, the code is wrong.

## Turning it on and off

- **Settings > Telemetry > "Anonymous Telemetry"**: off by default. Off, nothing
  is recorded or sent from that moment on, and anything waiting to be sent is
  dropped. The choice is saved with your other settings. If you turn it on
  again in the same launch, three running totals (hitches, rollbacks, turn
  verdicts) resume from the game's own counts, which kept running meanwhile.
- `CITRONAD_TELEMETRY=off` in the environment turns it off for one launch,
  whatever the setting says.
- Development builds send nothing unless a developer points them at a
  collector (`OTEL_EXPORTER_OTLP_ENDPOINT`). The browser version on a local
  page (`localhost`) sends nothing either.

Release builds send to `https://telemetry.citron.ad`, an OpenTelemetry
collector we run on Google Cloud. It passes the fields below, and nothing
else, to Grafana Cloud (Grafana Labs), where we view them; they are kept 14
days. If it cannot be reached, the game retries less and less
often (at most once every 15 minutes), never shows an error, and does not
try to send on quit or crash while it is failing.

## No identity

- No account id, no install id, nothing saved to link two launches. Each
  launch draws a random 128-bit **instance id**, kept in memory only. Its
  first 8 characters are the **session id** shown in the performance overlay
  (F3, "Network" or "Full"): quote it in a bug report so we can find that
  launch's records.
- We can count launches, sessions per day, versions and crashes. We cannot
  count unique or returning players.

## Sent with every record (resource attributes)

| Field | Value |
|-------|-------|
| `service.name` | `citronad-client` |
| `service.version` | the game's version, e.g. `1.0.0` |
| `service.instance.id` | the random per-launch id above |
| `os.type` | `windows`, `linux`, `darwin`, ... (`unknown` in a browser) |
| `citronad.target` | `native` or `wasm` (browser) |
| `citronad.protocol_id` | the network protocol version, 8 hex digits |
| `citronad.git_sha` | the commit the game was built from |

Nothing else can be attached: the list is enforced in code
(`telemetry::attr::ALLOWED`), and environment variables such as
`OTEL_RESOURCE_ATTRIBUTES` are ignored by the game.

## Metrics

Sent every 30 seconds (the first after 10 seconds), and once more when you
quit the game or hide the browser tab. Names and label values are fixed in
the code; no label ever holds a player, an address or free text.

| Metric | Kind | Labels | What |
|--------|------|--------|------|
| `client.frame.time` | histogram (ms) | | time of every frame |
| `client.frame.hitch.total` | counter | | frames over 25 ms |
| `client.fps` | gauge | | frames per second |
| `client.rtt` | histogram (ms) | | ping, once a second while connected |
| `client.jitter` | histogram (ms) | | ping variation, same |
| `client.loss` | histogram (0..1) | | packet loss, same |
| `client.rollback.total` | counter | | prediction corrections |
| `client.rollback.depth` | histogram (ticks) | | size of those corrections |
| `client.turns.total` | counter | `outcome`: `on_time`, `applied_late`, `rejected_late`, `rejected_other` | how your turns were judged by the server |
| `client.connect.total` | counter | `result`: `admitted`, `rejected`, `failed`, `timed_out`, `cancelled` | how each connection attempt ended |
| `client.connect.admit_time` | histogram (s) | | time to join a server |
| `client.session.duration` | histogram (s) | | how long you stayed on a server |
| `client.disconnect.total` | counter | `reason`: `left`, `failed`, `timed_out` | how a session ended |
| `client.screen` | gauge (0 or 1) | `state`: `menu`, `playing`, `spectating` | what the game is showing |
| `client.display` | gauge (1) | `backend`: `vulkan`, `dx12`, `metal`, `gl`, `webgpu`, `noop`, `unknown`; `resolution`: `below_720p`, `720p`, `1080p`, `1440p`, `2160p_and_up`, `unknown` | graphics API and window height bucket |

Each data point also carries its start and end times. The meter is named
`citronad`.

## Log records

- **Warnings and errors of the game itself** (not of the libraries it uses,
  not of a server you host): time, severity (`WARN`/`ERROR`), the module it
  comes from (e.g. `citronad_client_session::connection`) and the message. The
  message is **scrubbed** first: IP addresses, e-mail addresses, the user-name
  part of home folders (`C:\Users\<user>`), this computer's user and host
  names, your player name and the lobby's host name are replaced by
  placeholders. The message's fields are sent as written; a record whose
  fields would need scrubbing is dropped whole. At most 32 records wait
  between two sends (the oldest go first), each cut to 1 KiB.
- **A crash** (Rust panic): one `FATAL` record, `panicked at <source file>:<line>:<column>: <message>`,
  scrubbed the same way, sent at once.

## Never sent

Your player name, account id, credentials, join tickets, chat, rating, key
bindings, rider look, the list of servers, any IP address (yours or a
server's), a server address you typed, your computer's host name or user
name, file paths containing your user name, and anything from a server you
host (its own figures stay inside it).

## What other players learn

A game server shows the other players on it your player name, rider look,
score, ping and chat. It never sends them your IP address or port: the
identifier it attaches to your rider is a counter, not derived from your
connection. The server's operator does see your address, as any host does.

## What the network sees

Like any web request, a send reveals your IP address and HTTP client (the
browser's user agent, or the game's HTTP library natively) to the collector.
The collector does not pass them on, and its request log, which would record
them, is not kept (`deploy/telemetry/`). Grafana Cloud only ever sees the
collector's address.
