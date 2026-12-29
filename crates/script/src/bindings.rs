//! What every binding of the script API is built from: registration, and the
//! clipped, bounded reads of what a script hands the host.

use bevy_math::Vec2;
use game::api::{
    Heading, MAX_SCRIPT_ENTRIES, RiderHandle, SpawnKind, SpawnRiderSpec, Time, parse_script,
};
use mlua::{FromLuaMulti, IntoLuaMulti, Lua, LuaString, MaybeSend, MultiValue, Table, Value};
use serde::Deserialize;
use serde::de::IntoDeserializer;
use shared::{MAX_HUD_TEXT, clip_text};
use tracing::{Level, debug};

use crate::runtime::charge;

/// The integers a Lua number holds exactly.
pub(crate) const MAX_EXACT: i64 = 1 << 53;
pub(crate) const WHITE: u32 = 0xFF_FFFF;
/// Longest line `print` logs, in bytes.
const MAX_PRINT_BYTES: usize = 512;
/// The longest list and the deepest nesting any table the host takes needs.
const MAX_ENTRIES: usize = MAX_SCRIPT_ENTRIES;
const MAX_DEPTH: u32 = 4;

/// At most `max_chars` of a Lua string, without copying the rest: what the
/// host allocates is outside the VM's memory limit.
pub(crate) fn take_clipped_str(value: &LuaString, max_chars: usize) -> String {
    let bytes = value.as_bytes();
    // No character takes more than four bytes.
    let head = &bytes[..bytes.len().min(max_chars.saturating_mul(4))];
    let mut text = String::from_utf8_lossy(head).into_owned();
    clip_text(&mut text, max_chars);
    text
}

/// A copy of a table the script gave, safe to deserialize: strings clipped,
/// entries and depth bounded.
pub(crate) fn bounded(lua: &Lua, value: Value, depth: u32) -> mlua::Result<Value> {
    match value {
        Value::String(text) if text.as_bytes().len() > MAX_HUD_TEXT => lua
            .create_string(take_clipped_str(&text, MAX_HUD_TEXT))
            .map(Value::String),
        Value::Table(table) => {
            if depth >= MAX_DEPTH {
                return Err(mlua::Error::runtime("tables nested too deep"));
            }
            let copy = lua.create_table()?;
            let mut entries = 0;
            for pair in table.pairs::<Value, Value>() {
                let (key, value) = pair?;
                entries += 1;
                charge(lua, 1)?;
                if entries > MAX_ENTRIES {
                    return Err(mlua::Error::runtime(format!(
                        "more than {MAX_ENTRIES} entries in a table"
                    )));
                }
                copy.raw_set(
                    bounded(lua, key, depth + 1)?,
                    bounded(lua, value, depth + 1)?,
                )?;
            }
            Ok(Value::Table(copy))
        }
        other => Ok(other),
    }
}

/// Refuse a list longer than `max`, before any of it is read.
pub(crate) fn cap_list(list: &Value, what: &str, max: usize) -> mlua::Result<()> {
    match list {
        Value::Table(table) if table.raw_len() > max => {
            Err(mlua::Error::runtime(format!("more than {max} {what}")))
        }
        _ => Ok(()),
    }
}

pub(crate) fn function<A, R>(
    lua: &Lua,
    table: &Table,
    name: &str,
    f: impl Fn(&Lua, A) -> mlua::Result<R> + MaybeSend + 'static,
) -> mlua::Result<()>
where
    A: FromLuaMulti,
    R: IntoLuaMulti,
{
    table.set(name, lua.create_function(f)?)
}

pub(crate) fn library(lua: &Lua, name: &str) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    lua.globals().set(name, &table)?;
    Ok(table)
}

/// `print` goes to the log: a server has no console to write on.
pub(crate) fn print(lua: &Lua) -> mlua::Result<()> {
    function(lua, &lua.globals(), "print", |_, values: MultiValue| {
        if !tracing::enabled!(Level::DEBUG) {
            return Ok(());
        }
        let mut line = String::new();
        for (index, value) in values.iter().enumerate() {
            if line.len() >= MAX_PRINT_BYTES {
                break;
            }
            if index > 0 {
                line.push('\t');
            }
            match value {
                Value::String(text) => line.push_str(&take_clipped_str(text, MAX_PRINT_BYTES)),
                other => line.push_str(&other.to_string()?),
            }
        }
        line.truncate(line.floor_char_boundary(MAX_PRINT_BYTES));
        debug!("Script: {line}");
        Ok(())
    })
}

/// The table `arena.spawn` takes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpawnSpec {
    name: String,
    kind: Option<String>,
    at: Option<[f32; 2]>,
    heading: Option<String>,
    speed: Option<f32>,
    rubber: Option<f32>,
    #[serde(default)]
    trail: Vec<[f32; 2]>,
    script: Option<Vec<String>>,
    build: Option<String>,
    difficulty: Option<u32>,
}

impl SpawnSpec {
    /// `target` is the table's `rider`: the human to place.
    pub(crate) fn into_spec(
        self,
        hz: f64,
        target: Option<RiderHandle>,
    ) -> Result<SpawnRiderSpec, String> {
        let kind = self.kind.as_deref().unwrap_or(match () {
            () if target.is_some() => "human",
            () if self.build.is_some() => "bot",
            () if self.name == "player" && self.script.is_none() => "human",
            () => "script",
        });
        if kind != "script" && self.script.is_some() {
            return Err(format!("a {kind} rider takes no `script`"));
        }
        if kind != "bot" && (self.build.is_some() || self.difficulty.is_some()) {
            return Err(format!("a {kind} rider takes no `build` or `difficulty`"));
        }
        if kind != "human" && target.is_some() {
            return Err(format!("a {kind} rider takes no `rider`"));
        }
        let kind = match kind {
            "human" => SpawnKind::Human { target },
            "script" => SpawnKind::Scripted {
                script: parse_script(
                    &self.name,
                    &self.script.unwrap_or_default(),
                    Time::Seconds(hz),
                )?,
            },
            "bot" => SpawnKind::Bot {
                build: self.build.ok_or("a bot needs a `build`")?,
                difficulty: self.difficulty,
            },
            other => return Err(format!("unknown rider kind {other:?}")),
        };
        let at = match (self.at, self.heading) {
            (Some(at), Some(heading)) => {
                let heading = Heading::deserialize(heading.as_str().into_deserializer())
                    .map_err(|e: serde::de::value::Error| e.to_string())?;
                Some((Vec2::from(at), heading))
            }
            (None, None) => None,
            _ => return Err("`at` and `heading` go together".to_owned()),
        };
        Ok(SpawnRiderSpec {
            name: self.name,
            kind,
            at,
            speed: self.speed,
            rubber: self.rubber,
            trail: self.trail.into_iter().map(Vec2::from).collect(),
        })
    }
}
