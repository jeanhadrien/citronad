# `telemetry/` — resource attributes, privacy scrub, OTLP export

Root rules: `../../AGENTS.md`. Plan, signals and privacy rules: `plans/telemetry.md`.

## Purpose

Ship the figures the runners compute, and nothing private. The figures
themselves are computed elsewhere (`server::stats`, later the client's
`FrameStats`/`NetStats`) and written to the `metrics` facade; this crate
says who is sending (resource attributes), scrubs free text, and (feature
`otlp`) exports metrics and WARN/ERROR logs over OTLP/HTTP.

## Boundaries

- A leaf: knows no game crate. Used by `server` (its `main.rs` only) and, in
  P4, `client`; never by `shared`, `bots`, `scene` or `lab`.
- Process-wide state (the `metrics` recorder, exporter threads) is installed
  only by a binary's `main`: `Telemetry::install`. The hosted server
  (`server::embedded`) and tests never call it.
- Off unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set: `install` returns
  `Ok(None)` and starts nothing. The exporters read the standard `OTEL_*`
  variables themselves (headers, interval, resource attributes).
- Published crates only for export (no exporter code of ours):
  `metrics-opentelemetry` (recorder; versioned `0.<metrics><otel>`),
  `opentelemetry_sdk`, `opentelemetry-otlp` (HTTP protobuf, blocking reqwest
  with rustls), `opentelemetry-appender-tracing`. Keep the four on the same
  OpenTelemetry minor and `metrics` on Lightyear's.
- Privacy: resource attributes pass the `attr::ALLOWED` list; log records
  come only from the targets the caller names, at WARN and above, and go
  through `scrub` (body rewritten; a record whose fields leak is dropped).
  Metric labels are fixed vocabularies chosen by the caller, never a player.

## Map

- `lib.rs` — `Service`, `service::*` names, `attr::*` keys and `ALLOWED`,
  `attributes`, `instance_id` (random per launch), `os_type`, `target`,
  `endpoint_from_env`, `GIT_SHA` (from `build.rs`: `GIT_SHA` env, else
  `git rev-parse`, else `unknown`).
- `scrub.rs` — `scrub`, `scrub_with` (plus caller secrets), `needs_scrub`.
- `otlp.rs` (feature `otlp`, native only) — `Telemetry::install` (resource,
  exporters, meter and logger providers, global `metrics` recorder with
  histogram bounds), `log_layer` (for `LogPlugin::custom_layer`), `shutdown`
  (call on every exit path), the `Scrubbed` log processor.

## P4 (client export), where it plugs in

Without `otlp` the crate is attributes and scrub only. Alone it does not
yet build for `wasm32-unknown-unknown`: `rand` needs getrandom's `wasm_js`
backend, which the client's dependencies select (check it in the P4 spike).
The client path adds a module beside `otlp.rs`: the same recorder on
an SDK `ManualReader`, collected by a Bevy system and POSTed with `ehttp`
(native and wasm), the panic hook calling `scrub`. A process that hosts a
server and exports itself sees the hosted server's `server.*` and Lightyear
metrics in its own recorder: filter them there.

## Test

- `cargo nextest run -p tron-zero-telemetry --features otlp` (attributes,
  scrub, the log processor against the SDK's in-memory exporter).
- End to end: run the server with `OTEL_EXPORTER_OTLP_ENDPOINT` pointing at a
  collector (`docs/guides/dev.md` § Telemetry).
