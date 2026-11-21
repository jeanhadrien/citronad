//! Roster files: the planner tuning and a list of complete bot builds in
//! TOML, written by tuning tools and loadable by anything that seats bots.
//!
//! ```toml
//! [tuning.room]        # every table and key of `tuning::Tuning`, required
//! need_cells = 300.0
//! # ...
//!
//! [[build]]
//! name = "Rung 1"
//! personality = "trapper"
//! [build.knobs]
//! reaction_secs = 0.058333333   # durations are seconds (7 ticks at 120 Hz)
//! horizon_secs = 0.333333333
//! variety = 2
//! noise = 0.28
//! [build.weights]
//! space = 1.0
//! # ... every weight of `objective::Weights`
//! ```
//!
//! The default roster of the game is `rosters/default.toml` in this crate; any
//! runner can read the same file by path.
//!
//! Durations (`[tuning]` keys ending in `_secs`, the knobs `reaction_secs` and
//! `horizon_secs`) are seconds, converted to ticks at the session's rate when a
//! brain is built (`Brain::new`); the keys of the older tick-denominated format
//! are refused with the new name. Every knob, weight and tuning value is written out, so a roster keeps
//! playing the same after the presets change. Every build of a file shares
//! its tuning.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;

use crate::config::{BotBuild, BotKnobs, Personality};
use crate::objective::Weights;
use crate::tuning::Tuning;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    tuning: Tuning,
    build: Vec<Entry>,
}

/// A build as written in a file: everything but the tuning.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    personality: Personality,
    knobs: BotKnobs,
    weights: Weights,
}

/// Parse a roster; names must be unique and there must be at least one build.
pub fn parse(text: &str) -> Result<Vec<BotBuild>, String> {
    let raw: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    if let Some(tuning) = raw.get("tuning").and_then(toml::Value::as_table) {
        crate::tuning::reject_tick_keys(tuning)?;
    }
    for build in raw
        .get("build")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(knobs) = build.get("knobs").and_then(toml::Value::as_table) {
            crate::config::reject_tick_knobs(knobs)?;
        }
    }
    let file: File = raw.try_into().map_err(|e: toml::de::Error| e.to_string())?;
    if file.build.is_empty() {
        return Err("roster has no [[build]]".into());
    }
    let mut names = HashSet::new();
    if let Some(entry) = file.build.iter().find(|b| !names.insert(b.name.as_str())) {
        return Err(format!("duplicate build name {:?}", entry.name));
    }
    Ok(file
        .build
        .into_iter()
        .map(|e| {
            BotBuild {
                name: e.name,
                personality: e.personality,
                knobs: e.knobs,
                weights: e.weights,
                tuning: file.tuning,
            }
            .at(crate::tuning::REFERENCE_HZ)
        })
        .collect())
}

/// The text of the roster the game seats by default, embedded at build time.
pub const BUILTIN_TEXT: &str = include_str!("../rosters/default.toml");

/// The roster the game seats by default, embedded at build time
/// (`rosters/default.toml`: one medium bot, four hard ones and the artist).
pub fn builtin() -> Result<Vec<BotBuild>, String> {
    parse(BUILTIN_TEXT).map_err(|e| format!("built-in roster: {e}"))
}

/// The tuning of the built-in roster: what a build authored outside a roster
/// file (a scenario, a suite) runs with.
pub fn builtin_tuning() -> Result<Tuning, String> {
    builtin()?
        .first()
        .map(|b| b.tuning)
        .ok_or_else(|| "built-in roster is empty".into())
}

/// Read and parse a roster file.
pub fn load(path: &Path) -> Result<Vec<BotBuild>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}
