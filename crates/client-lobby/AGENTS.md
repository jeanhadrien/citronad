# `client-lobby/` — discovery, browser, accounts & telemetry

Root rules: `../../AGENTS.md`. Telemetry contract: `../../PRIVACY.md`.

## Rules

- **Telemetry:** every new metric gets its name in `telemetry::metric`, a fixed
  label vocabulary (never a player, an address or typed text) and a row in
  `PRIVACY.md`. Only `crates/client/src/main.rs` installs the export.
