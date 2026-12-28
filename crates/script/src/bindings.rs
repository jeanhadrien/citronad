//! The script API: thin wrappers over [`EngineApi`]. Getters read the tick's
//! view; everything else queues a command that applies after the tick.

use bevy_math::Vec2;
use game::api::{
    DeathView, EngineApi, Heading, ModeCue, SpawnKind, SpawnRiderSpec, Time, parse_script,
};
use mlua::{
    FromLuaMulti, IntoLuaMulti, Lua, LuaSerdeExt, MaybeSend, MultiValue, Table, UserDataRef, Value,
};
use serde::Deserialize;
use serde::de::IntoDeserializer;
use shared::{SimParams, Turn};
use tracing::debug;

use crate::hud::HudSpec;
use crate::rider::{Rider, handle_value, handle_values};
use crate::slot::ApiSlot;

/// The integers a Lua number holds exactly.
const MAX_EXACT: i64 = 1 << 53;
const WHITE: u32 = 0xFF_FFFF;

/// Use the tick's [`EngineApi`] from a callback.
pub(crate) fn with_api<R>(
    lua: &Lua,
    f: impl for<'a> FnOnce(&mut EngineApi<'a>) -> R,
) -> mlua::Result<R> {
    lua.app_data_ref::<ApiSlot>()
        .ok_or_else(|| mlua::Error::runtime("no engine API in this VM"))?
        .with(f)
}

fn function<A, R>(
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

fn library(lua: &Lua, name: &str) -> mlua::Result<Table> {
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
    rng(lua)
}

/// `print` goes to the log: a server has no console to write on.
fn print(lua: &Lua) -> mlua::Result<()> {
    function(lua, &lua.globals(), "print", |_, values: MultiValue| {
        let line = values
            .iter()
            .map(Value::to_string)
            .collect::<mlua::Result<Vec<_>>>()?
            .join("\t");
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
        let walls: Vec<[f32; 4]> = lua.from_value(walls)?;
        with_api(lua, |api| api.set_walls(walls))
    })?;
    function(lua, &arena, "set_physics", |lua, overrides: Table| {
        // Missing fields come from `SimParams::DEFAULT`, unknown ones fail.
        let physics: SimParams = lua.from_value(Value::Table(overrides))?;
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
        let spec: SpawnSpec = lua.from_value(Value::Table(spec))?;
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
struct SpawnSpec {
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
    fn into_spec(self, hz: f64) -> Result<SpawnRiderSpec, String> {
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
                    &in_ticks(self.script.unwrap_or_default(), hz)?,
                    Time::Ticks,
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

/// Script entries are in seconds of this session, whose rate `scene` does not
/// know: turn their times into ticks.
fn in_ticks(entries: Vec<String>, hz: f64) -> Result<Vec<String>, String> {
    entries
        .into_iter()
        .map(|entry| {
            let (secs, action) = entry
                .trim()
                .split_once(char::is_whitespace)
                .ok_or_else(|| format!("expected \"<seconds> <action>\", got {entry:?}"))?;
            let ticks = secs
                .parse::<f64>()
                .ok()
                .map(|secs| (secs * hz).round())
                .filter(|ticks| (0.0..=f64::from(u32::MAX)).contains(ticks))
                .ok_or_else(|| format!("bad time in {entry:?}"))?;
            Ok(format!("{} {action}", ticks as u32))
        })
        .collect()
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
    function(lua, &riders, "by_name", |lua, name: mlua::LuaString| {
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
        let spec: HudSpec = lua.from_value(Value::Table(spec))?;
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
        |lua, (text, color): (String, Option<u32>)| {
            with_api(lua, |api| api.announce(text, color.unwrap_or(WHITE)))
        },
    )
}

fn audio(lua: &Lua) -> mlua::Result<()> {
    let audio = library(lua, "audio")?;
    function(lua, &audio, "cue", |lua, name: mlua::LuaString| {
        let cue = match &*name.to_str()? {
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
        |lua, (winner, reason): (Option<UserDataRef<Rider>>, Option<String>)| {
            let winner = winner.map(|rider| rider.0);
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
