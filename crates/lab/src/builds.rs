//! Bot builds addressed by name: resolving a file's builds, and parameters
//! (knobs and weights) read and set by name.
//!
//! Suites, tune and ladder files write builds as `bots::spec::BuildSpec`
//! (`[[build]]`, `[[pool]]` or `[base]`, by file). Knobs and weights are
//! matched by name against the serde form of the bots crate's types, so a knob
//! or weight added or renamed there needs no change here. Roster files
//! (`bots::roster`) are the same shape with every knob and weight written out,
//! plus the planner `[tuning]` shared by their builds; builds written inline
//! run with the built-in roster's tuning.

use std::collections::BTreeMap;
use std::path::Path;

use bots::config::{BotBuild, Difficulty};
use bots::spec::{BuildSpec, merged};
use toml::{Table, Value};

/// The `roster` value that names the server's embedded roster.
const BUILTIN: &str = "builtin";

/// Where a file's builds come from: a roster file (relative paths resolve
/// against `base`; `"builtin"` is the roster the server seats, embedded in the
/// bots crate) and inline specs, in this order.
pub fn resolve(
    roster: Option<&Path>,
    specs: &[BuildSpec],
    base: &Path,
) -> Result<Vec<BotBuild>, String> {
    let mut builds = match roster {
        Some(path) if path == Path::new(BUILTIN) => bots::roster::builtin()?,
        Some(path) => bots::roster::load(&base.join(path))?,
        None => Vec::new(),
    };
    for spec in specs {
        builds.push(spec.build()?);
    }
    let mut names = std::collections::HashSet::new();
    if let Some(build) = builds.iter().find(|b| !names.insert(b.name.as_str())) {
        return Err(format!("duplicate build name {:?}", build.name));
    }
    Ok(builds)
}

/// One tunable number of a build.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub value: f64,
    /// Whole-number knob (ticks, variety): set values are rounded.
    pub integer: bool,
}

fn table_params(table: &Table, out: &mut BTreeMap<String, Param>) {
    for (name, value) in table {
        let param = match value {
            Value::Integer(v) => Param {
                value: *v as f64,
                integer: true,
            },
            Value::Float(v) => Param {
                value: *v,
                integer: false,
            },
            _ => continue,
        };
        out.insert(name.clone(), param);
    }
}

fn tables(build: &BotBuild) -> Result<(Table, Table), String> {
    Ok((
        Table::try_from(&build.knobs).map_err(|e| e.to_string())?,
        Table::try_from(build.weights).map_err(|e| e.to_string())?,
    ))
}

/// Every numeric knob and weight of a build by name. A name used by both is
/// an error: parameters are addressed by bare name.
pub fn params(build: &BotBuild) -> Result<BTreeMap<String, Param>, String> {
    let (knobs, weights) = tables(build)?;
    let mut out = BTreeMap::new();
    table_params(&knobs, &mut out);
    let before = out.len();
    table_params(&weights, &mut out);
    if out.len() != before + weights.len() {
        return Err("a knob and a weight share a name".into());
    }
    Ok(out)
}

/// `build` with the named knobs and weights set (knobs re-clamped).
pub fn with_params(build: &BotBuild, set: &[(String, f64)]) -> Result<BotBuild, String> {
    let known = params(build)?;
    let (own_knobs, _) = tables(build)?;
    let (mut knobs, mut weights) = (Table::new(), Table::new());
    for (name, value) in set {
        let param = known
            .get(name)
            .ok_or_else(|| format!("unknown parameter {name:?}"))?;
        let value = if param.integer {
            Value::Integer(value.round() as i64)
        } else {
            Value::Float(*value)
        };
        if own_knobs.contains_key(name) {
            knobs.insert(name.clone(), value);
        } else {
            weights.insert(name.clone(), value);
        }
    }
    let mut out = build.clone();
    out.knobs = merged(&build.knobs, &knobs, "knob")?;
    out.knobs.clamp();
    out.weights = merged(&build.weights, &weights, "weight")?;
    Ok(out)
}

/// Names of the budget knobs (`bots::config::BotKnobs`).
pub fn knob_names() -> Result<Vec<String>, String> {
    let knobs = Table::try_from(Difficulty(1500).knobs()).map_err(|e| e.to_string())?;
    Ok(knobs.keys().cloned().collect())
}

/// Knob values of the authoring preset at `level`.
pub fn preset_knobs(level: u32) -> Result<BTreeMap<String, Param>, String> {
    let mut out = BTreeMap::new();
    let table = Table::try_from(Difficulty(level).knobs()).map_err(|e| e.to_string())?;
    table_params(&table, &mut out);
    Ok(out)
}

/// Shortest decimal text of a number as stored (`f32` for weights and
/// knobs, so `0.15` prints as `0.15`; `f64` for durations in seconds, which
/// an `f32` would round).
fn number(value: &Value) -> String {
    match value {
        Value::Integer(v) => v.to_string(),
        Value::Float(v) if f64::from(*v as f32) == *v => format!("{:?}", *v as f32),
        Value::Float(v) => format!("{v:?}"),
        other => other.to_string(),
    }
}

/// `number` for any value: arrays and inline tables of numbers too.
fn text(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(text).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Table(table) => {
            let items: Vec<String> = table
                .iter()
                .map(|(name, value)| format!("{name} = {}", text(value)))
                .collect();
            format!("{{ {} }}", items.join(", "))
        }
        other => number(other),
    }
}

/// A build as a `[[build]]` entry with every knob and weight written out:
/// valid in rosters and suites (rename the array to `pool` for tune and
/// ladder files).
pub fn roster_entry(build: &BotBuild) -> Result<String, String> {
    let (knobs, weights) = tables(build)?;
    let mut out = format!(
        "[[build]]\nname = {}\npersonality = {}\n",
        Value::String(build.name.clone()),
        Value::try_from(build.personality).map_err(|e| e.to_string())?
    );
    for (title, table) in [("knobs", knobs), ("weights", weights)] {
        out += &format!("[build.{title}]\n");
        for (name, value) in table {
            out += &format!("{name} = {}\n", number(&value));
        }
    }
    Ok(out)
}

/// A whole roster file: the tuning its builds share, then the builds.
pub fn roster_file(builds: &[BotBuild], header: &str) -> Result<String, String> {
    let tuning = builds.first().ok_or("a roster needs a build")?.tuning;
    if builds.iter().any(|b| b.tuning != tuning) {
        return Err("the builds of a roster must share one tuning".into());
    }
    let mut out = String::new();
    for line in header.lines() {
        out += &format!("# {line}\n");
    }
    for (section, value) in Table::try_from(tuning).map_err(|e| e.to_string())? {
        out += &format!("\n[tuning.{section}]\n");
        let Value::Table(table) = value else {
            return Err(format!("tuning.{section} is not a table"));
        };
        for (name, value) in table {
            out += &format!("{name} = {}\n", text(&value));
        }
    }
    for build in builds {
        out += &format!("\n{}", roster_entry(build)?);
    }
    Ok(out)
}
