//! The script API: thin wrappers over [`EngineApi`]. Getters read the tick's
//! view; everything else queues a command that applies after the tick.

use bevy_math::Vec2;
use game::api::{
    DeathView, EngineApi, Heading, MAX_SCRIPT_ENTRIES, MAX_TRAIL_CORNERS, MAX_WALLS, ModeCue,
    SpawnKind, SpawnRiderSpec, Time, parse_script,
};
use mlua::{
    FromLuaMulti, IntoLuaMulti, Lua, LuaSerdeExt, LuaString, MaybeSend, MultiValue, Table,
    UserDataRef, Value,
};
use serde::Deserialize;
use serde::de::IntoDeserializer;
use shared::{MAX_HUD_BARS, MAX_HUD_COUNTERS, MAX_HUD_TEXT, SimParams, Turn, clip_text};
use tracing::{Level, debug};

use crate::hud::HudSpec;
use crate::rider::{Rider, handle_value, handle_values};
use crate::slot::ApiSlot;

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

/// Use the tick's [`EngineApi`] from a callback.
pub(crate) fn with_api<R>(
    lua: &Lua,
    f: impl for<'a> FnOnce(&mut EngineApi<'a>) -> R,
) -> mlua::Result<R> {
    lua.app_data_ref::<ApiSlot>()
        .ok_or_else(|| mlua::Error::runtime("no engine API in this VM"))?
        .with(f)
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

/// Register every global of the script API, before the sandbox.
pub(crate) fn register(lua: &Lua) -> mlua::Result<()> {
    crate::rider::register_cache(lua)?;
    print(lua)?;
    arena(lua)?;
    riders(lua)?;
    input(lua)?;
    events(lua)?;
    hud(lua)?;
    audio(lua)?;
    mode(lua)?;
    session(lua)?;
    rng(lua)
}

/// What `tutorial.luau` reads from a mode's `session`.
fn session(lua: &Lua) -> mlua::Result<()> {
    let session = library(lua, "session")?;
    function(lua, &session, "hz", |lua, ()| {
        with_api(lua, |api| api.view().hz)
    })?;
    function(lua, &session, "no_humans", |lua, ()| {
        with_api(lua, |api| api.view().no_humans)
    })?;
    function(lua, &session, "finish", |lua, ()| {
        with_api(lua, |api| api.end_experience())
    })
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

fn arena(lua: &Lua) -> mlua::Result<()> {
    let arena = library(lua, "arena")?;
    function(lua, &arena, "size", |lua, ()| {
        with_api(lua, |api| {
            let size = api.view().arena_size;
            (size.width, size.height)
        })
    })?;
    function(lua, &arena, "physics", |lua, ()| {
        let physics = with_api(lua, |api| api.view().physics)?;
        lua.to_value(&physics)
    })?;
    function(lua, &arena, "paused", |lua, ()| {
        with_api(lua, |api| api.view().paused)
    })?;
    function(lua, &arena, "tick", |lua, ()| {
        with_api(lua, |api| api.view().tick)
    })?;
    function(lua, &arena, "hz", |lua, ()| {
        with_api(lua, |api| api.view().hz)
    })?;
    function(lua, &arena, "dt", |lua, ()| {
        with_api(lua, |api| api.view().dt)
    })?;
    function(lua, &arena, "set_walls", |lua, walls: Value| {
        cap_list(&walls, "walls", MAX_WALLS)?;
        let walls: Vec<[f32; 4]> = lua.from_value(bounded(lua, walls, 0)?)?;
        with_api(lua, |api| api.set_walls(walls))
    })?;
    function(lua, &arena, "set_physics", |lua, overrides: Table| {
        // Missing fields come from `SimParams::DEFAULT`, unknown ones fail.
        let physics: SimParams = lua.from_value(bounded(lua, Value::Table(overrides), 0)?)?;
        with_api(lua, |api| api.set_physics(physics))
    })?;
    function(lua, &arena, "set_paused", |lua, paused: bool| {
        with_api(lua, |api| api.set_paused(paused))
    })?;
    function(lua, &arena, "pause", |lua, ()| {
        with_api(lua, |api| api.set_paused(true))
    })?;
    function(lua, &arena, "resume", |lua, ()| {
        with_api(lua, |api| api.set_paused(false))
    })?;
    function(lua, &arena, "spawn", |lua, spec: Table| {
        cap_list(&spec.get("trail")?, "trail corners", MAX_TRAIL_CORNERS)?;
        cap_list(&spec.get("script")?, "script entries", MAX_SCRIPT_ENTRIES)?;
        let spec: SpawnSpec = lua.from_value(bounded(lua, Value::Table(spec), 0)?)?;
        let hz = with_api(lua, |api| api.view().hz)?;
        let spec = spec.into_spec(hz).map_err(mlua::Error::runtime)?;
        let handle = with_api(lua, |api| api.spawn_rider(spec))?;
        handle_value(lua, handle)
    })?;
    function(lua, &arena, "retire", |lua, rider: UserDataRef<Rider>| {
        let handle = rider.0;
        with_api(lua, |api| api.retire_rider(handle))
    })?;
    function(lua, &arena, "retire_all", |lua, ()| {
        with_api(lua, |api| api.retire_all())
    })?;
    function(
        lua,
        &arena,
        "riders_in_rect",
        |lua, (x1, y1, x2, y2): (f32, f32, f32, f32)| {
            let handles = with_api(lua, |api| {
                api.view()
                    .riders_in_rect(Vec2::new(x1, y1), Vec2::new(x2, y2))
            })?;
            handle_values(lua, handles)
        },
    )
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
    pub(crate) fn into_spec(self, hz: f64) -> Result<SpawnRiderSpec, String> {
        let kind = self.kind.as_deref().unwrap_or(match () {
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
        let kind = match kind {
            "human" => SpawnKind::Human,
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

fn riders(lua: &Lua) -> mlua::Result<()> {
    let riders = library(lua, "riders")?;
    function(lua, &riders, "all", |lua, ()| {
        let handles = with_api(lua, |api| {
            api.view().riders.iter().map(|r| r.handle).collect()
        })?;
        handle_values(lua, handles)
    })?;
    function(lua, &riders, "player", |lua, ()| {
        let handle = with_api(lua, |api| api.view().player().map(|r| r.handle))?;
        handle.map(|handle| handle_value(lua, handle)).transpose()
    })?;
    function(lua, &riders, "by_name", |lua, name: LuaString| {
        let name = name.to_str()?;
        let handle = with_api(lua, |api| api.view().rider_by_name(&name).map(|r| r.handle))?;
        handle.map(|handle| handle_value(lua, handle)).transpose()
    })
}

fn input(lua: &Lua) -> mlua::Result<()> {
    fn turn(lua: &Lua) -> mlua::Result<Option<&'static str>> {
        with_api(lua, |api| match api.view().human_input.turn {
            Turn::None => None,
            Turn::Left | Turn::LeftFor(_) => Some("left"),
            Turn::Right | Turn::RightFor(_) => Some("right"),
        })
    }
    let input = library(lua, "input")?;
    function(lua, &input, "turn", |lua, ()| turn(lua))?;
    function(lua, &input, "turned", |lua, ()| Ok(turn(lua)?.is_some()))?;
    function(lua, &input, "brake", |lua, ()| {
        with_api(lua, |api| api.view().human_input.brake)
    })?;
    function(lua, &input, "brake_pressed", |lua, ()| {
        with_api(lua, |api| api.view().human_input.brake_pressed)
    })
}

/// A death as scripts see it, in `events.deaths()` and `on_death`.
pub(crate) fn death_table(lua: &Lua, death: &DeathView) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("victim", handle_value(lua, death.victim)?)?;
    table.set("victim_name", death.victim_name.as_str())?;
    if let Some(killer) = death.killer {
        table.set("killer", handle_value(lua, killer)?)?;
    }
    table.set("killer_name", death.killer_name.as_deref())?;
    table.set("is_wall", death.is_wall)?;
    table.set("is_self", death.is_self)?;
    Ok(table)
}

fn events(lua: &Lua) -> mlua::Result<()> {
    let events = library(lua, "events")?;
    function(lua, &events, "deaths", |lua, ()| {
        let deaths = with_api(lua, |api| api.view().deaths.clone())?;
        deaths
            .iter()
            .map(|death| death_table(lua, death))
            .collect::<mlua::Result<Vec<_>>>()
    })?;
    function(lua, &events, "zones", |lua, ()| {
        let zones = with_api(lua, |api| api.view().zones.clone())?;
        zones
            .into_iter()
            .map(|zone| {
                let table = lua.create_table()?;
                table.set("id", zone.handle.0)?;
                table.set("name", zone.name)?;
                table.set("x", zone.center.x)?;
                table.set("y", zone.center.y)?;
                table.set("radius", zone.radius)?;
                table.set("team", zone.team)?;
                table.set("progress", zone.progress)?;
                table.set("captured", zone.captured)?;
                Ok(table)
            })
            .collect::<mlua::Result<Vec<_>>>()
    })?;
    function(lua, &events, "time_up", |lua, ()| {
        with_api(lua, |api| api.view().time_up)
    })?;
    function(lua, &events, "no_humans", |lua, ()| {
        with_api(lua, |api| api.view().no_humans)
    })
}

fn hud(lua: &Lua) -> mlua::Result<()> {
    let hud = library(lua, "hud")?;
    function(lua, &hud, "set", |lua, spec: Table| {
        cap_list(&spec.get("counters")?, "counters", MAX_HUD_COUNTERS)?;
        cap_list(&spec.get("bars")?, "bars", MAX_HUD_BARS)?;
        let spec: HudSpec = lua.from_value(bounded(lua, Value::Table(spec), 0)?)?;
        let hud = spec.into_hud().map_err(mlua::Error::runtime)?;
        with_api(lua, |api| api.set_hud(hud))
    })?;
    function(lua, &hud, "clear", |lua, ()| {
        with_api(lua, |api| api.set_hud(Default::default()))
    })?;
    function(
        lua,
        &hud,
        "announce",
        |lua, (text, color): (LuaString, Option<u32>)| {
            let text = take_clipped_str(&text, MAX_HUD_TEXT);
            with_api(lua, |api| api.announce(text, color.unwrap_or(WHITE)))
        },
    )
}

fn audio(lua: &Lua) -> mlua::Result<()> {
    let audio = library(lua, "audio")?;
    function(lua, &audio, "cue", |lua, name: LuaString| {
        let cue = match take_clipped_str(&name, 32).as_str() {
            "tick" => ModeCue::Tick,
            "pass" => ModeCue::Pass,
            "fail" => ModeCue::Fail,
            "done" => ModeCue::Done,
            "chime" => ModeCue::Chime,
            "beep" => ModeCue::Beep,
            "go" => ModeCue::Go,
            other => {
                return Err(mlua::Error::runtime(format!("unknown audio cue {other:?}")));
            }
        };
        with_api(lua, |api| api.play_cue(cue))
    })
}

fn mode(lua: &Lua) -> mlua::Result<()> {
    let mode = library(lua, "mode")?;
    function(
        lua,
        &mode,
        "end_round",
        |lua, (winner, reason): (Option<UserDataRef<Rider>>, Option<LuaString>)| {
            let winner = winner.map(|rider| rider.0);
            let reason = reason.map(|reason| take_clipped_str(&reason, MAX_HUD_TEXT));
            with_api(lua, |api| api.end_round(winner, reason))
        },
    )?;
    function(lua, &mode, "end_experience", |lua, ()| {
        with_api(lua, |api| api.end_experience())
    })
}

fn rng(lua: &Lua) -> mlua::Result<()> {
    let rng = library(lua, "rng")?;
    function(lua, &rng, "float", |lua, ()| {
        with_api(lua, |api| api.draw_f32())
    })?;
    function(lua, &rng, "bool", |lua, ()| {
        with_api(lua, |api| api.draw_u64() >> 63 == 1)
    })?;
    function(lua, &rng, "int", |lua, (lo, hi): (i64, i64)| {
        let exact = -MAX_EXACT..=MAX_EXACT;
        if lo > hi || !exact.contains(&lo) || !exact.contains(&hi) {
            return Err(mlua::Error::runtime(format!(
                "rng.int: bad range {lo}..{hi}"
            )));
        }
        let span = u128::from(hi.abs_diff(lo)) + 1;
        let draw = with_api(lua, |api| api.draw_u64())?;
        // The draw's place in `0..2^64`, scaled to the span.
        let offset = (u128::from(draw) * span) >> 64;
        Ok(lo + offset as i64)
    })
}
