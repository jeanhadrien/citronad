# `telemetry/` — resource attributes, privacy scrub, OTLP export

Root rules: `../../AGENTS.md`. Plan, signals and privacy rules: `plans/telemetry.md`.

## Purpose

Ship the figures the runners compute, and nothing private. The figures
themselves are computed elsewhere (`server::stats`, the client's
`FrameStats`/`NetStats`) and written to the `metrics` facade; this crate
says who is sending (resource attributes), scrubs free text, and exports
metrics and WARN/ERROR logs over OTLP/HTTP: feature `otlp` (the server:
native, the SDK's own threads, protobuf) or `pull` (the client: native and
wasm, flushed by the caller, JSON).

## Boundaries

- A leaf: knows no game crate. Used by `server` (its `main.rs` only,
  `otlp`) and `client` (`pull`; installed from its `main.rs` only); never by
  `shared`, `bots`, `scene` or `lab`.
- Process-wide state (the `metrics` recorder, exporter threads, the panic
  hook) is installed only by a binary's `main`: `Telemetry::install`,
  `pull::ClientExport::install` / `install_panic_hook`. The hosted server
  (`server::embedded`) and tests never call them (one unit test installs
  `pull`, alone in its nextest process).
- `otlp`: off unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set: `install` returns
  `Ok(None)` and starts nothing. The exporters read the standard `OTEL_*`
  variables themselves (headers, interval, resource attributes). `pull`:
  the caller decides and passes the endpoint; no `OTEL_*` variable is read
  (a client must not let its environment add fields), no headers (a client
  holds no secret).
- Published crates for export: `metrics-opentelemetry` (recorder; versioned
  `0.<metrics><otel>`), `opentelemetry_sdk`, `opentelemetry-appender-tracing`;
  `otlp` adds `opentelemetry-otlp` (HTTP protobuf, blocking reqwest with
  rustls), `pull` adds `opentelemetry-proto` (messages and their OTLP/JSON
  serde, no gRPC) and `ehttp`. Own code in `pull` is the flush only: collect
  the SDK's `ManualReader` (feature `experimental_metrics_custom_reader`),
  encode, POST. Keep every OpenTelemetry crate on the same minor and
  `metrics` on Lightyear's.
- wasm: `pull` and the bare crate build for `wasm32-unknown-unknown`
  (getrandom 0.4 `wasm_js` is a dependency of this crate on that target, no
  `--cfg` needed). At run time the paths used there take no thread and no
  `std::time` clock: the SDK times data points with `opentelemetry::time::now`
  (`js-sys` `Date` in a browser) and the caller passes its own clock to
  `flush`; never use the periodic reader or the batch log processor in
  `pull`.
- Privacy: resource attributes pass the `attr::ALLOWED` list; log records
  come only from the targets the caller names, at WARN and above, and go
  through `logs::clean` (`scrub_with` the caller's secrets: body rewritten; a
  record whose fields leak is dropped). Metric labels are fixed vocabularies
  chosen by the caller, never a player. `pull` records only metric names
  with the caller's prefix (everything else in the process, a hosted
  server's `server.*` or Lightyear's `transport/*`, gets a no-op handle) and
  nothing at all while disabled. The client's field list is `PRIVACY.md`.

## Map

- `lib.rs` — `Service`, `service::*` names, `attr::*` keys and `ALLOWED`,
  `attributes`, `instance_id` (random per launch), `session_id` (its first 8
  hex digits, shown in the client overlay), `os_type`, `target`,
  `endpoint_from_env`, `GIT_SHA` (from `build.rs`: `GIT_SHA` env, else
  `git rev-parse`, else `unknown`), `InstallError`.
- `scrub.rs` — `scrub`, `scrub_with` (plus caller secrets), `needs_scrub`.
- `otlp.rs` (feature `otlp`, native only) — `Telemetry::install` (resource,
  exporters, meter and logger providers, global `metrics` recorder with
  histogram bounds), `log_layer` (for `LogPlugin::custom_layer`), `shutdown`
  (call on every exit path), the `Scrubbed` log processor.
- `logs.rs` (`otlp` or `pull`) — `LogLayer`, the WARN/target filter on the
  `tracing` bridge, `clean` (the privacy gate of every record).
- `pull.rs` (feature `pull`, native and wasm) — `ClientExport`: `install`
  (manual reader, the `Allowed` recorder filter, the `Queue` log processor:
  clean, then a bounded queue of `LOG_CAPACITY` proto records), `flush(now)`
  (due-time pacing: `FIRST_EXPORT_SECS`, then `EXPORT_INTERVAL_SECS`,
  `backoff` doubling to `MAX_BACKOFF_SECS`; one export in flight; failures at
  `debug!` only), `flush_final` (native `ehttp::fetch_blocking`, browser
  keep-alive `fetch`), `set_enabled` (consent: off records and sends
  nothing), `set_secrets`, `install_panic_hook` (one scrubbed FATAL record,
  chained to the previous hook, never re-entered), `flush_on_page_hide`
  (wasm: `visibilitychange` hidden and `pagehide`).

## Test

- `cargo nextest run -p tron-zero-telemetry --features otlp,pull`
  (attributes, scrub, the log processor against the SDK's in-memory
  exporter, the pull recorder filter, consent and JSON).
- wasm: `cargo check -p tron-zero-telemetry --target wasm32-unknown-unknown`
  with and without `--features pull` (with `RUSTC_WRAPPER` empty on Windows:
  sccache fails there).
- End to end: the server with `OTEL_EXPORTER_OTLP_ENDPOINT` pointing at a
  collector; the client path headless with
  `cargo run -p tron-zero-client --example export_smoke`
  (`docs/guides/dev.md` § Telemetry).
