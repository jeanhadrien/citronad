//! Desktop-only embedded server hosting ("Host a server") and match-draft
//! tuning (`MatchDraft`). The sole client crate depending on `citronad-server`.

#[cfg(target_family = "wasm")]
compile_error!("citronad-client-host is desktop only");

pub mod draft;
pub mod host;

pub use server::embedded::{RosterChange, roster_changes};
