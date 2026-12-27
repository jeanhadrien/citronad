# `client/` — desktop and browser client shell

Root rules: `../../AGENTS.md`. Browser decisions: `docs/to_handle/web.md`; build
and serve: `web/README.md`.

This crate only assembles the `client-*` subcrates. Subcrate-specific rules live
in each subcrate's own `AGENTS.md`: `../client-core/`, `../client-render/`,
`../client-session/`, `../client-ui/`, `../client-audio/`, `../client-lobby/`,
`../client-workbench/`.

Dev start-up options: `CITRONAD_AUTOCONNECT=host:port` joins a server,
`CITRONAD_OPEN_REPLAY=<file>` opens a replay.

## Boundaries

- No `client-*` crate depends on `bots/`, `scene/` or `lab/` directly (what the
  client needs of them, `game` re-exports).
- `client-host` (desktop only) is the sole client crate depending on
  `citronad-server`.
- The client decides nothing about the online game: it predicts its own rider
  with the shared sim and shows what the server replicates.
- The web build excludes `client-host`, `client-workbench`, benchmark, window
  settings and process priority: gate those on the target. Environment and
  storage differences go through `client_core::platform`.
- Only `main.rs` calls `client_audio::add_audio` and installs telemetry export;
  tests and `nettest` stay silent and offline.

## Test

- `cargo check -p citronad-client` and clippy are the fast loop. Unit tests live
  in the `client-*` crates and cover state, not pixels.
- Workbench Params tests: `cargo nextest run -p citronad-client --features workbench`.
- Wasm: `web/build.ps1` / `web/build.sh`. On Windows, sccache before 0.20 fails
  it (command line too long, `docs/guides/dev.md`). Say so rather than skip
  silently.
