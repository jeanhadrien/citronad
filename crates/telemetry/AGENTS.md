# `telemetry/` — resource attributes, privacy scrub, OTLP export

Root rules: `../../AGENTS.md`. The client's fields: `PRIVACY.md`. Usage: `docs/guides/dev.md` § Telemetry.

## Purpose

Ship the figures the runners compute, and nothing private. The figures are
computed elsewhere (`server::stats`, the client's `stats`) and written to the
`metrics` facade; this crate says who is sending (resource attributes), scrubs
free text, and exports metrics and WARN/ERROR logs over OTLP/HTTP: feature
`otlp` (the server: native, the SDK's own threads, protobuf) or `pull` (the
client: native and wasm, flushed by the caller, JSON).

## Boundaries

- A leaf: knows no game crate. Used by `server` (`otlp`) and `client` (`pull`),
  installed from their `main.rs` only.
- Process-wide state (the `metrics` recorder, exporter threads, the panic
  hook) is installed only by a binary's `main`. The hosted server and tests
  never install it (one unit test installs `pull`, alone in its nextest process).
- `otlp`: off unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set (`install` returns
  `Ok(None)`). The exporters read the standard `OTEL_*` variables themselves.
- `pull`: the caller decides and passes the endpoint. No `OTEL_*` variable is
  read (a client must not let its environment add fields), no headers (a
  client holds no secret).
- Use the published crates (`metrics-opentelemetry`, `opentelemetry_sdk`,
  `opentelemetry-appender-tracing`, `opentelemetry-otlp`, `opentelemetry-proto`).
  Own code in `pull` is the flush only: collect, encode, POST. Keep every
  OpenTelemetry crate on the same minor, and `metrics` on Lightyear's.
- wasm: the `pull` paths take no thread and no `std::time` clock; the caller
  passes its clock to `flush`. Never use the periodic reader or the batch log
  processor in `pull`.
- Privacy: resource attributes pass `attr::ALLOWED`, and the production relay
  re-applies the same list (`deploy/telemetry/collector.yaml`): change both
  together, and `PRIVACY.md`. Log records come only
  from the caller's targets, at WARN and above, through `logs::clean` (scrubbed,
  or dropped when a field leaks). Metric labels are fixed vocabularies, never a
  player. `pull` records only metric names with the caller's prefix, and
  nothing while disabled.

## Map

- `lib.rs` — `Service`, `attr::*` and `ALLOWED`, `instance_id` (random per launch), `session_id`, `GIT_SHA` (`build.rs`).
- `scrub.rs` — `scrub`, `scrub_with` (plus caller secrets).
- `otlp.rs` — `Telemetry::install`, `log_layer`, `shutdown` (call on every exit path).
- `logs.rs` — the WARN/target log filter and `clean`, the privacy gate of every record.
- `pull.rs` — `ClientExport`: `install`, paced `flush` with backoff, `flush_final`, `set_enabled` (consent), `set_secrets`, `install_panic_hook`, `flush_on_page_hide` (wasm).

## Test

- `cargo nextest run -p citronad-telemetry --features otlp,pull`.
- wasm: `cargo check -p citronad-telemetry --target wasm32-unknown-unknown`
  with and without `--features pull` (on Windows, sccache before 0.20 fails
  there: `docs/guides/dev.md`).
- End to end: the server with `OTEL_EXPORTER_OTLP_ENDPOINT` set; the client
  path headless with `cargo run -p citronad-client --example export_smoke`.
