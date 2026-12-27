# `client-workbench/` — F10 live-tuning panel

Desktop-only optional crate (feature `workbench` on `citronad-client`).
Root rules: `../../AGENTS.md`.

## Params contract

- A module's tuning numbers are a `Resource + Reflect + Clone + Default` built
  from named consts, initialized by the module with or without the workbench.
- Each field's const is its name in `UPPER_SNAKE_CASE`, a plain literal, so the
  workbench can find and save it back to source (a test checks every field has
  one).
- A slider range is `#[reflect(@lo..=hi)]` in `f64`: a hint, never a clamp.
- A new group adds a struct plus one `Workbench::expose` line in
  `add_client_workbench` (`crates/client/src/lib.rs`).

## Test

The Params const tests only build with
`cargo nextest run -p citronad-client --features workbench`.
