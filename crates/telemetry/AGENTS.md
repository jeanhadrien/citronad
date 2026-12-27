# `telemetry/` — resource attributes, privacy scrub, OTLP export

Ships the figures the runners write to the `metrics` facade (and WARN/ERROR
logs) over OTLP/HTTP, and nothing private. Two exports: feature `otlp` (server:
native, the SDK's threads, protobuf) and `pull` (client: native and wasm,
flushed by the caller, JSON). Root rules: `../../AGENTS.md`. The client's
fields: `PRIVACY.md`. Usage: `docs/guides/dev.md` § Telemetry.

## Boundaries

- A leaf: knows no game crate.
- Process-wide state (the `metrics` recorder, exporter threads, the panic hook)
  is installed only by a binary's `main`. The hosted server and tests never
  install it (one unit test installs `pull`, alone in its nextest process).
- `otlp`: off unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set. The exporters read the
  standard `OTEL_*` variables themselves.
- `pull`: the caller decides and passes the endpoint. No `OTEL_*` variable is
  read (a client must not let its environment add fields), no auth headers (a
  client holds no secret).
- Use the published OpenTelemetry crates; own code in `pull` is the flush only
  (collect, encode, POST). Keep every OpenTelemetry crate on the same minor, and
  `metrics` on Lightyear's.
- wasm: the `pull` paths take no thread and no std clock; the caller passes its
  clock to `flush`. Never use the periodic reader or the batch log processor in
  `pull`.
- Privacy: resource attributes pass `attr::ALLOWED` (the server's
  `OTEL_RESOURCE_ATTRIBUTES` bypasses it), and the production relay filters again
  with that list plus `cloud.region` (`deploy/telemetry/collector.yaml`): change
  them together, and `PRIVACY.md`. Log records come only from the caller's
  targets, at WARN and above, through `logs::clean` (scrubbed, or dropped when an
  attribute leaks). Metric labels are fixed vocabularies, never a player. `pull`
  records only metric names with the caller's prefix, and nothing while disabled.

## Test

- `cargo nextest run -p citronad-telemetry --features otlp,pull`.
- wasm: `cargo check -p citronad-telemetry --target wasm32-unknown-unknown` with
  and without `--features pull` (on Windows, sccache before 0.20 fails there:
  `docs/guides/dev.md`).
- End to end: the server with `OTEL_EXPORTER_OTLP_ENDPOINT` set; the client path
  headless with `cargo run -p citronad-client --example export_smoke`.
