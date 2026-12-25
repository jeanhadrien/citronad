//! Client lobby and telemetry: LAN server discovery (`local_scan`), room
//! browser (`browser`), manager accounts & ranked queue (`account`), and
//! OTLP telemetry export (`telemetry`). Target-neutral (desktop + wasm32).

pub mod account;
pub mod browser;
pub mod local_scan;
pub mod replays;
pub mod telemetry;
