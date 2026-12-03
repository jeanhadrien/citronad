//! Swapping the bots' roster while the server runs:
//! the apply at a break ([`apply_roster`], called by `tuning::apply_pending`)
//! and the key-by-key difference of two roster texts ([`roster_changes`]),
//! which the server logs and the client's export prints.
//!
//! Text that does not parse cannot be applied: a note says why and the old
//! roster keeps playing. Values are taken as written.

use std::collections::BTreeMap;
use std::fmt;

use bevy::prelude::*;
use toml::{Table, Value};

use game::bot::{BotRoster, swap_roster};
use game::round::MatchState;
use scene::room::secs_of;

use crate::bot::fill::BotFill;
use crate::tuning::{Tuning, hold_ticks, lock, rate_of};

/// Prefix of every note this module leaves.
const NOTE_PREFIX: &str = "roster: ";
/// The note of a break too short to apply in.
const SHORT_BREAK_NOTE: &str = "pending roster: breaks shorter than";

/// One key of a roster text that differs between two texts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RosterChange {
    /// `[tuning.search]` for a key of a table, `[[build]] name = "X":` for a
    /// key (or a whole build) of one build; empty for a top-level key.
    pub scope: String,
    /// The key, dotted inside a build (`knobs.reaction_secs`); empty when the
    /// whole build was added or removed.
    pub key: String,
    /// The value as TOML text; `None` when the key was absent.
    pub old: Option<String>,
    pub new: Option<String>,
}

impl fmt::Display for RosterChange {
    /// `[tuning.search] race_horizon_secs 3.5 -> 4.5`, `[[build]] name = "X": added`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let absent = "(absent)";
        let old = self.old.as_deref().unwrap_or(absent);
        let new = self.new.as_deref().unwrap_or(absent);
        let scope = if self.scope.is_empty() {
            String::new()
        } else {
            format!("{} ", self.scope)
        };
        if self.key.is_empty() {
            let what = if self.old.is_none() {
                "added"
            } else {
                "removed"
            };
            return write!(f, "{scope}{what}");
        }
        write!(f, "{scope}{} {old} -> {new}", self.key)
    }
}

/// Every leaf of `table` by its path; an array of tables with `name`s is keyed
/// by name (the builds), any other array is one leaf.
fn leaves(table: &Table, path: &mut Vec<String>, out: &mut BTreeMap<Vec<String>, String>) {
    for (key, value) in table {
        path.push(key.clone());
        match value {
            Value::Table(inner) => leaves(inner, path, out),
            other => {
                out.insert(path.clone(), other.to_string());
            }
        }
        path.pop();
    }
}

/// The builds of a roster by name, each as its own table.
fn builds(table: &Table) -> BTreeMap<String, &Table> {
    table
        .get("build")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_table)
        .filter_map(|b| Some((b.get("name")?.as_str()?.to_owned(), b)))
        .collect()
}

fn scope_of(path: &[String]) -> String {
    match path.len() {
        0 | 1 => String::new(),
        n => format!("[{}]", path[..n - 1].join(".")),
    }
}

/// The keys that differ between two roster texts, in key order: the planner
/// `[tuning]` and any other table by path, builds by name (a build only in one
/// text is one `added` or `removed` entry). Errors if a text is not TOML.
pub fn roster_changes(old: &str, new: &str) -> Result<Vec<RosterChange>, String> {
    let parse = |text: &str| text.parse::<Table>().map_err(|e| e.to_string());
    let (old, new) = (parse(old)?, parse(new)?);
    let mut out = Vec::new();

    let flat = |table: &Table| {
        let mut map = BTreeMap::new();
        let mut rest = table.clone();
        rest.remove("build");
        leaves(&rest, &mut Vec::new(), &mut map);
        map
    };
    diff(&flat(&old), &flat(&new), scope_of, &mut out);

    let (before, after) = (builds(&old), builds(&new));
    for (name, table) in &before {
        let scope = format!("[[build]] name = {name:?}:");
        if let Some(other) = after.get(name) {
            let flat = |table: &Table| {
                let mut map = BTreeMap::new();
                let mut rest = (*table).clone();
                rest.remove("name");
                leaves(&rest, &mut Vec::new(), &mut map);
                map
            };
            diff(&flat(table), &flat(other), |_| scope.clone(), &mut out);
        } else {
            out.push(RosterChange {
                scope,
                key: String::new(),
                old: Some(String::new()),
                new: None,
            });
        }
    }
    for name in after.keys().filter(|n| !before.contains_key(*n)) {
        out.push(RosterChange {
            scope: format!("[[build]] name = {name:?}:"),
            key: String::new(),
            old: None,
            new: Some(String::new()),
        });
    }
    Ok(out)
}

fn diff(
    old: &BTreeMap<Vec<String>, String>,
    new: &BTreeMap<Vec<String>, String>,
    scope: impl Fn(&[String]) -> String,
    out: &mut Vec<RosterChange>,
) {
    let mut paths: Vec<&Vec<String>> = old.keys().chain(new.keys()).collect();
    paths.sort();
    paths.dedup();
    for path in paths {
        let (a, b) = (old.get(path), new.get(path));
        if a == b {
            continue;
        }
        let in_table = scope(path).starts_with('[') && !scope(path).starts_with("[[");
        out.push(RosterChange {
            scope: scope(path),
            // A table's scope already names the path but the key; a build's
            // scope names only the build.
            key: if in_table {
                path.last().cloned().unwrap_or_default()
            } else {
                path.join(".")
            },
            old: a.cloned(),
            new: b.cloned(),
        });
    }
}

/// Apply a proposed roster when the match is in a break that allows it (the
/// same rule as the physics: not in a round, at least `TUNING_HOLD_SECS`
/// left). Runs from `tuning::apply_pending`.
pub(crate) fn apply_roster(world: &mut World) {
    let Some(tuning) = world.get_resource::<Tuning>() else {
        return;
    };
    let cell = tuning.0.state();
    if lock(&cell).pending_roster.is_none() {
        return;
    }
    let (left, len) = {
        let state = world.resource::<MatchState>();
        (state.break_ticks_left(), state.break_len())
    };
    let Some(left) = left else {
        return;
    };
    let hz = rate_of(world);
    let hold = hold_ticks(hz);
    if len.is_some_and(|len| len < hold) {
        lock(&cell).note(format!(
            "{SHORT_BREAK_NOTE} {:.1} s, so nothing can apply",
            secs_of(hold, hz)
        ));
        return;
    }
    if left < hold {
        return;
    }

    let (text, old) = {
        let mut state = lock(&cell);
        let text = state.pending_roster.take().unwrap_or_default();
        (text, state.roster.clone())
    };
    let fail = |why: String| {
        warn!(%why, "Roster not applied");
        lock(&cell).note(format!("{NOTE_PREFIX}{why}; the old roster keeps playing"));
    };
    if old.is_empty() {
        return fail("this room seats no bots".to_owned());
    }
    if text == old {
        return;
    }
    let builds = match bots::roster::parse(&text) {
        Ok(builds) => builds,
        Err(e) => return fail(e),
    };
    let changes = roster_changes(&old, &text).unwrap_or_default();
    // A filled room keeps its number of seats; the fill takes the new builds.
    let seated = world.get_resource::<BotRoster>().map_or(0, |r| r.0.len());
    let builds = match world.get_resource_mut::<BotFill>() {
        Some(mut fill) => {
            fill.builds = builds;
            fill.builds[..seated.min(fill.builds.len())].to_vec()
        }
        None => builds,
    };
    let seats = swap_roster(world, builds);
    info!(
        changes = %changes.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "),
        rebuilt = seats.rebuilt,
        added = seats.added,
        removed = seats.removed,
        "Roster applied"
    );
    let mut state = lock(&cell);
    state.roster = text;
    state
        .notes
        .retain(|n| !n.starts_with(NOTE_PREFIX) && !n.starts_with(SHORT_BREAK_NOTE));
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "[tuning.search]\nrace_horizon_secs = 3.5\nverify_top = 6\n\n\
        [[build]]\nname = \"A\"\n[build.knobs]\nnoise = 0.1\n\n\
        [[build]]\nname = \"B\"\n[build.knobs]\nnoise = 0.2\n";

    #[test]
    fn changed_keys_are_named_by_their_table_and_build() {
        let new = OLD
            .replace("race_horizon_secs = 3.5", "race_horizon_secs = 4.5")
            .replace("noise = 0.2", "noise = 0.3");
        let lines: Vec<String> = roster_changes(OLD, &new)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            lines,
            [
                "[tuning.search] race_horizon_secs 3.5 -> 4.5",
                "[[build]] name = \"B\": knobs.noise 0.2 -> 0.3",
            ]
        );
        assert!(roster_changes(OLD, OLD).unwrap().is_empty());
    }

    #[test]
    fn a_build_only_on_one_side_is_added_or_removed() {
        let new = OLD.replace("name = \"B\"", "name = \"C\"");
        let lines: Vec<String> = roster_changes(OLD, &new)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            lines,
            [
                "[[build]] name = \"B\": removed",
                "[[build]] name = \"C\": added"
            ]
        );
        assert!(roster_changes("not [toml", OLD).is_err());
    }
}
