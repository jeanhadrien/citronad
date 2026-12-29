//! A mode's script API: thin wrappers over [`ModeSetup`] during init and
//! [`ModeApi`] during a tick. Getters read the tick's view; writes queue a
//! command that applies after the tick.

use bevy_math::{Rect, Vec2};
use game::api::{
    BUILTIN_ROSTER, DeathView, HumanInputView, MAX_SCRIPT_ENTRIES, MAX_TRAIL_CORNERS, MAX_WALLS,
    MatchSetup, ModeApi, ModeCue, ModeSetup, RiderHandle, RiderView, RoundWinner, ZoneEventKind,
    ZoneEventView, is_inside,
};
use mlua::{Lua, LuaSerdeExt, LuaString, Table, UserDataRef, Value};
use shared::{MAX_HUD_BARS, MAX_HUD_COUNTERS, MAX_HUD_TEXT, MatchPhase, SimParams, Turn};

use super::rider::{Rider, handle_value, handle_values, register_cache};
use super::spec;
use crate::bindings::{
    MAX_EXACT, SpawnSpec, WHITE, bounded, cap_list, function, library, print, take_clipped_str,
};
use crate::hud::HudSpec;
use crate::slot::{ModeSlot, SetupSlot};

/// The team names of the setup, for the zones a tick adds.
pub(super) struct TeamNames(pub Vec<String>);

impl TeamNames {
    pub fn of(setup: &ModeSetup) -> Self {
        let teams = setup.match_config.iter().flat_map(|m| &m.teams.0);
        Self(teams.map(|team| team.name.clone()).collect())
    }
}

/// Use the setup from a callback, during init only.
fn init<R>(lua: &Lua, what: &str, f: impl FnOnce(&mut ModeSetup) -> R) -> mlua::Result<R> {
    let slot = lua
        .app_data_ref::<SetupSlot>()
        .filter(|slot| slot.is_lent())
        .ok_or_else(|| mlua::Error::runtime(format!("`{what}` can only be called during init")))?;
    slot.with(f)
}

/// Use the tick's [`ModeApi`] from a callback.
pub(super) fn tick<R>(
    lua: &Lua,
    what: &str,
    f: impl for<'a> FnOnce(&mut ModeApi<'a>) -> R,
) -> mlua::Result<R> {
    let slot = lua
        .app_data_ref::<ModeSlot>()
        .filter(|slot| slot.is_lent())
        .ok_or_else(|| mlua::Error::runtime(format!("`{what}` is only available during a tick")))?;
    slot.with(f)
}

fn initializing(lua: &Lua) -> bool {
    lua.app_data_ref::<SetupSlot>()
        .is_some_and(|slot| slot.is_lent())
}

/// Register every global of a mode's API, before the sandbox.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_cache(lua)?;
    print(lua)?;
    session(lua)?;
    arena(lua)?;
    riders(lua)?;
    zones(lua)?;
    matches(lua)?;
    bots(lua)?;
    hud(lua)?;
    audio(lua)?;
    input(lua)?;
    events(lua)?;
    rng(lua)
}

fn session(lua: &Lua) -> mlua::Result<()> {
    let session = library(lua, "session")?;
    function(lua, &session, "name", |lua, name: LuaString| {
        let name = take_clipped_str(&name, MAX_HUD_TEXT);
        init(lua, "session.name", |setup| setup.name = name)
    })?;
    function(lua, &session, "tick", |lua, ()| {
        tick(lua, "session.tick", |api| api.view().tick)
    })?;
    function(lua, &session, "hz", |lua, ()| {
        tick(lua, "session.hz", |api| api.view().hz)
    })?;
    function(lua, &session, "dt", |lua, ()| {
        tick(lua, "session.dt", |api| api.view().dt)
    })?;
    function(lua, &session, "is_local", |lua, ()| {
        tick(lua, "session.is_local", |api| api.view().is_local)
    })?;
    function(lua, &session, "no_humans", |lua, ()| {
        tick(lua, "session.no_humans", |api| api.view().no_humans)
    })?;
    function(lua, &session, "finished", |lua, ()| {
        tick(lua, "session.finished", |api| api.view().finished)
    })?;
    function(lua, &session, "finish", |lua, ()| {
        tick(lua, "session.finish", |api| api.finish())
    })
}

fn arena(lua: &Lua) -> mlua::Result<()> {
    let arena = library(lua, "arena")?;
    function(
        lua,
        &arena,
        "set_size",
        |lua, (first, height): (Value, Option<f32>)| {
            let (width, height) = match (first, height) {
                (Value::Table(size), None) => (size.get("width")?, size.get("height")?),
                (Value::Number(width), Some(height)) => (width as f32, height),
                (Value::Integer(width), Some(height)) => (width as f32, height),
                _ => return Err(mlua::Error::runtime("arena.set_size takes width, height")),
            };
            init(lua, "arena.set_size", |setup| {
                setup.arena.size.width = width;
                setup.arena.size.height = height;
            })
        },
    )?;
    function(lua, &arena, "set_turn_interval", |lua, secs: f64| {
        init(lua, "arena.set_turn_interval", |setup| {
            setup.arena.turn_interval_secs = secs;
        })
    })?;
    function(lua, &arena, "set_walls", |lua, walls: Value| {
        cap_list(&walls, "walls", MAX_WALLS)?;
        let walls: Vec<[f32; 4]> = lua.from_value(bounded(lua, walls, 0)?)?;
        if initializing(lua) {
            init(lua, "arena.set_walls", |setup| setup.arena.walls = walls)
        } else {
            tick(lua, "arena.set_walls", |api| api.set_walls(walls))
        }
    })?;
    function(lua, &arena, "set_physics", |lua, overrides: Table| {
        // Missing fields come from `SimParams::DEFAULT`, unknown ones fail.
        let physics: SimParams = spec::read(lua, overrides)?;
        if initializing(lua) {
            init(lua, "arena.set_physics", |setup| {
                setup.arena.physics = physics
            })
        } else {
            tick(lua, "arena.set_physics", |api| api.set_physics(physics))
        }
    })?;
    function(lua, &arena, "size", |lua, ()| {
        tick(lua, "arena.size", |api| {
            let size = api.view().arena_size;
            (size.width, size.height)
        })
    })?;
    function(lua, &arena, "physics", |lua, ()| {
        let physics = tick(lua, "arena.physics", |api| api.view().physics)?;
        lua.to_value(&physics)
    })?;
    function(lua, &arena, "paused", |lua, ()| {
        tick(lua, "arena.paused", |api| api.view().paused)
    })?;
    function(lua, &arena, "set_paused", |lua, paused: bool| {
        tick(lua, "arena.set_paused", |api| api.set_paused(paused))
    })?;
    function(lua, &arena, "pause", |lua, ()| {
        tick(lua, "arena.pause", |api| api.set_paused(true))
    })?;
    function(lua, &arena, "resume", |lua, ()| {
        tick(lua, "arena.resume", |api| api.set_paused(false))
    })?;
    function(lua, &arena, "spawn", |lua, spec: Table| {
        cap_list(&spec.get("trail")?, "trail corners", MAX_TRAIL_CORNERS)?;
        cap_list(&spec.get("script")?, "script entries", MAX_SCRIPT_ENTRIES)?;
        let Value::Table(copy) = bounded(lua, Value::Table(spec), 0)? else {
            return Err(mlua::Error::runtime("arena.spawn takes a table"));
        };
        // A handle, not data to deserialize.
        let target: Option<UserDataRef<Rider>> = copy.get("rider")?;
        copy.raw_set("rider", Value::Nil)?;
        let spec: SpawnSpec = lua.from_value(Value::Table(copy))?;
        let hz = tick(lua, "arena.spawn", |api| api.view().hz)?;
        let spec = spec
            .into_spec(hz, target.map(|rider| rider.0))
            .map_err(mlua::Error::runtime)?;
        let handle = tick(lua, "arena.spawn", |api| api.spawn_rider(spec))?;
        handle_value(lua, handle)
    })?;
    function(lua, &arena, "retire", |lua, rider: UserDataRef<Rider>| {
        let handle = rider.0;
        tick(lua, "arena.retire", |api| api.retire_rider(handle))
    })?;
    function(lua, &arena, "retire_all", |lua, ()| {
        tick(lua, "arena.retire_all", |api| api.retire_all())
    })
}

/// The handles of the tick's riders `keep` holds for, in the view's order.
fn handles(
    lua: &Lua,
    what: &str,
    keep: impl Fn(&RiderView) -> bool,
) -> mlua::Result<Vec<mlua::AnyUserData>> {
    let handles = tick(lua, what, |api| {
        let riders = api.view().riders.iter();
        riders.filter(|r| keep(r)).map(|r| r.handle).collect()
    })?;
    handle_values(lua, handles)
}

fn riders(lua: &Lua) -> mlua::Result<()> {
    let riders = library(lua, "riders")?;
    function(lua, &riders, "all", |lua, ()| {
        handles(lua, "riders.all", |_| true)
    })?;
    function(lua, &riders, "alive", |lua, ()| {
        handles(lua, "riders.alive", |r| r.alive)
    })?;
    function(lua, &riders, "humans", |lua, ()| {
        handles(lua, "riders.humans", |r| r.is_human)
    })?;
    function(lua, &riders, "player", |lua, ()| {
        let handle = tick(lua, "riders.player", |api| {
            api.view().player().map(|r| r.handle)
        })?;
        handle.map(|handle| handle_value(lua, handle)).transpose()
    })?;
    function(lua, &riders, "by_name", |lua, name: LuaString| {
        let name = name.to_str()?;
        let handle = tick(lua, "riders.by_name", |api| {
            api.view().rider_by_name(&name).map(|r| r.handle)
        })?;
        handle.map(|handle| handle_value(lua, handle)).transpose()
    })?;
    // The living riders inside `{ x1, y1, x2, y2 }`.
    function(
        lua,
        &riders,
        "in_rect",
        |lua, [x1, y1, x2, y2]: [f32; 4]| {
            let area = Rect::from_corners(Vec2::new(x1, y1), Vec2::new(x2, y2));
            handles(lua, "riders.in_rect", |r| {
                r.alive && area.contains(r.position)
            })
        },
    )
}

fn zones(lua: &Lua) -> mlua::Result<()> {
    let zones = library(lua, "zones")?;
    function(lua, &zones, "add", |lua, table: Table| {
        if initializing(lua) {
            let names = init(lua, "zones.add", |setup| TeamNames::of(setup))?;
            let zone = spec::zone(lua, table, &names.0)?;
            init(lua, "zones.add", |setup| {
                spec::room_for_zone(&setup.zones)?;
                setup.zones.push(zone);
                Ok(())
            })?
        } else {
            let zone = {
                let names = lua.app_data_ref::<TeamNames>();
                let names = names.as_ref().map_or(&[][..], |names| &names.0);
                spec::zone(lua, table, names)?
            };
            tick(lua, "zones.add", |api| api.add_zone(zone))
        }
    })?;
    function(lua, &zones, "clear", |lua, ()| {
        if initializing(lua) {
            init(lua, "zones.clear", |setup| setup.zones.clear())
        } else {
            tick(lua, "zones.clear", |api| api.clear_zones())
        }
    })?;
    function(lua, &zones, "list", |lua, ()| {
        let zones = tick(lua, "zones.list", |api| api.view().zones.clone())?;
        zones
            .into_iter()
            .map(|zone| {
                let center = lua.create_table()?;
                center.set("x", zone.center.x)?;
                center.set("y", zone.center.y)?;
                let table = lua.create_table()?;
                table.set("id", zone.handle.0)?;
                table.set("name", zone.name)?;
                table.set("center", center)?;
                table.set("radius", zone.radius)?;
                table.set("team", zone.team)?;
                table.set("progress", zone.progress)?;
                table.set("captured", zone.captured)?;
                Ok(table)
            })
            .collect::<mlua::Result<Vec<_>>>()
    })
}

/// The setup's match, started from the defaults the first time.
fn match_config(setup: &mut ModeSetup) -> &mut MatchSetup {
    setup.match_config.get_or_insert_with(MatchSetup::default)
}

fn phase_name(phase: MatchPhase) -> &'static str {
    match phase {
        MatchPhase::Free => "free",
        MatchPhase::Break => "break",
        MatchPhase::Countdown => "countdown",
        MatchPhase::Playing => "playing",
        MatchPhase::WindDown => "wind_down",
        MatchPhase::MatchOver => "match_over",
    }
}

/// What `match.end_round` takes.
#[derive(Default)]
struct EndRound {
    winner: Option<RoundWinner>,
    reason: Option<String>,
    end_match: bool,
}

impl EndRound {
    fn read(table: &Table) -> mlua::Result<Self> {
        for pair in table.pairs::<Value, Value>() {
            let (key, _) = pair?;
            let known = matches!(&key, Value::String(key)
                if ["winner", "winner_team", "reason", "end_match"].iter().any(|k| *key == *k));
            if !known {
                return Err(mlua::Error::runtime(
                    "match.end_round takes winner, winner_team, reason, end_match",
                ));
            }
        }
        let rider: Option<UserDataRef<Rider>> = table.get("winner")?;
        let team: Option<u8> = table.get("winner_team")?;
        let reason: Option<LuaString> = table.get("reason")?;
        Ok(Self {
            // A rider of a team wins for it, so the rider says the most.
            winner: rider
                .map(|rider| RoundWinner::Rider(rider.0))
                .or(team.map(RoundWinner::Team)),
            reason: reason.map(|reason| take_clipped_str(&reason, MAX_HUD_TEXT)),
            end_match: table.get::<Option<bool>>("end_match")?.unwrap_or(false),
        })
    }
}

/// The `match` global.
fn matches(lua: &Lua) -> mlua::Result<()> {
    let table = library(lua, "match")?;
    function(lua, &table, "configure", |lua, config: Table| {
        let config: spec::MatchTable = spec::read(lua, config)?;
        init(lua, "match.configure", |setup| {
            config.apply(match_config(setup));
        })
    })?;
    function(lua, &table, "set_teams", |lua, list: Table| {
        let teams = spec::teams(lua, list)?;
        init(lua, "match.set_teams", |setup| {
            match_config(setup).teams = teams;
        })
    })?;
    function(lua, &table, "set_spawns", |lua, spawns: Table| {
        let spawns = spec::spawns(lua, spawns)?;
        init(lua, "match.set_spawns", |setup| {
            match_config(setup).spawns = spawns;
        })
    })?;
    function(lua, &table, "enabled", |lua, ()| {
        tick(lua, "match.enabled", |api| api.view().match_view.is_some())
    })?;
    function(lua, &table, "phase", |lua, ()| {
        tick(lua, "match.phase", |api| {
            api.view().match_view.map(|m| phase_name(m.phase))
        })
    })?;
    function(lua, &table, "round", |lua, ()| {
        tick(lua, "match.round", |api| {
            api.view().match_view.map(|m| m.round)
        })
    })?;
    function(lua, &table, "rounds", |lua, ()| {
        tick(lua, "match.rounds", |api| {
            api.view().match_view.map(|m| m.rounds)
        })
    })?;
    function(lua, &table, "secs_left", |lua, ()| {
        tick(lua, "match.secs_left", |api| {
            api.view().match_view.and_then(|m| m.secs_left)
        })
    })?;
    function(lua, &table, "time_up", |lua, ()| {
        tick(lua, "match.time_up", |api| {
            api.view().match_view.is_some_and(|m| m.time_up)
        })
    })?;
    function(
        lua,
        &table,
        "add_score",
        |lua, (rider, delta): (UserDataRef<Rider>, i32)| {
            let handle = rider.0;
            tick(lua, "match.add_score", |api| api.add_score(handle, delta))
        },
    )?;
    function(
        lua,
        &table,
        "add_team_score",
        |lua, (team, delta): (u8, i32)| {
            tick(lua, "match.add_team_score", |api| {
                api.add_team_score(team, delta)
            })
        },
    )?;
    function(lua, &table, "end_round", |lua, options: Option<Table>| {
        let end = match options {
            Some(options) => EndRound::read(&options)?,
            None => EndRound::default(),
        };
        tick(lua, "match.end_round", |api| {
            api.end_round(end.winner, end.reason, end.end_match)
        })
    })
}

fn bots(lua: &Lua) -> mlua::Result<()> {
    let bots = library(lua, "bots")?;
    function(lua, &bots, "set_roster", |lua, name: LuaString| {
        let roster = take_clipped_str(&name, MAX_HUD_TEXT);
        // A runner reads a roster from disk: it never leaves the mode's folder.
        if roster != BUILTIN_ROSTER && !is_inside(&roster) {
            return Err(mlua::Error::runtime(
                "bots.set_roster takes \"builtin\" or a path inside the mode's folder",
            ));
        }
        init(lua, "bots.set_roster", |setup| setup.bots.roster = roster)
    })?;
    function(lua, &bots, "set_min_riders", |lua, riders: u32| {
        init(lua, "bots.set_min_riders", |setup| {
            setup.bots.min_riders = Some(riders);
        })
    })
}

fn hud(lua: &Lua) -> mlua::Result<()> {
    let hud = library(lua, "hud")?;
    function(lua, &hud, "set", |lua, table: Table| {
        cap_list(&table.get("counters")?, "counters", MAX_HUD_COUNTERS)?;
        cap_list(&table.get("bars")?, "bars", MAX_HUD_BARS)?;
        let table: HudSpec = spec::read(lua, table)?;
        let hud = table.into_hud().map_err(mlua::Error::runtime)?;
        tick(lua, "hud.set", |api| api.set_hud(hud))
    })?;
    function(lua, &hud, "clear", |lua, ()| {
        tick(lua, "hud.clear", |api| api.set_hud(Default::default()))
    })?;
    function(
        lua,
        &hud,
        "announce",
        |lua, (text, color): (LuaString, Option<u32>)| {
            let text = take_clipped_str(&text, MAX_HUD_TEXT);
            tick(lua, "hud.announce", |api| {
                api.announce(text, color.unwrap_or(WHITE))
            })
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
        tick(lua, "audio.cue", |api| api.play_cue(cue))
    })
}

fn turn_name(turn: Turn) -> Option<&'static str> {
    match turn {
        Turn::None => None,
        Turn::Left | Turn::LeftFor(_) => Some("left"),
        Turn::Right | Turn::RightFor(_) => Some("right"),
    }
}

/// The first human's input, nothing pressed without one.
fn first_input(lua: &Lua, what: &str) -> mlua::Result<HumanInputView> {
    tick(lua, what, |api| {
        api.view().player_input().unwrap_or_default()
    })
}

fn input(lua: &Lua) -> mlua::Result<()> {
    let input = library(lua, "input")?;
    function(lua, &input, "turn", |lua, ()| {
        Ok(turn_name(first_input(lua, "input.turn")?.turn))
    })?;
    function(lua, &input, "turned", |lua, ()| {
        Ok(turn_name(first_input(lua, "input.turned")?.turn).is_some())
    })?;
    function(lua, &input, "brake", |lua, ()| {
        Ok(first_input(lua, "input.brake")?.brake)
    })?;
    function(lua, &input, "brake_pressed", |lua, ()| {
        Ok(first_input(lua, "input.brake_pressed")?.brake_pressed)
    })?;
    function(
        lua,
        &input,
        "for_rider",
        |lua, rider: UserDataRef<Rider>| {
            let handle = rider.0;
            let input = tick(lua, "input.for_rider", |api| {
                api.view().inputs.get(&handle).copied()
            })?;
            input
                .map(|input| {
                    let table = lua.create_table()?;
                    table.set("turn", turn_name(input.turn).unwrap_or("none"))?;
                    table.set("brake", input.brake)?;
                    table.set("brake_pressed", input.brake_pressed)?;
                    Ok(table)
                })
                .transpose()
        },
    )
}

/// A death as scripts see it, in `events.deaths()` and `on_death`.
pub(super) fn death_table(lua: &Lua, death: &DeathView) -> mlua::Result<Table> {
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

/// A zone event as scripts see it, in `events.zone_events()` and the zone
/// hooks.
pub(super) fn zone_event_table(lua: &Lua, event: &ZoneEventView) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("zone", event.zone.0)?;
    let kind = match event.kind {
        ZoneEventKind::Entered => "entered",
        ZoneEventKind::Exited => "exited",
        ZoneEventKind::Conquered => "conquered",
    };
    table.set("kind", kind)?;
    let rider = |handle: RiderHandle| handle_value(lua, handle);
    table.set("rider", event.rider.map(rider).transpose()?)?;
    table.set("team", event.team)?;
    Ok(table)
}

fn events(lua: &Lua) -> mlua::Result<()> {
    let events = library(lua, "events")?;
    function(lua, &events, "deaths", |lua, ()| {
        let deaths = tick(lua, "events.deaths", |api| api.view().deaths.clone())?;
        deaths
            .iter()
            .map(|death| death_table(lua, death))
            .collect::<mlua::Result<Vec<_>>>()
    })?;
    function(lua, &events, "zone_events", |lua, ()| {
        let events = tick(lua, "events.zone_events", |api| {
            api.view().zone_events.clone()
        })?;
        events
            .iter()
            .map(|event| zone_event_table(lua, event))
            .collect::<mlua::Result<Vec<_>>>()
    })
}

fn rng(lua: &Lua) -> mlua::Result<()> {
    let rng = library(lua, "rng")?;
    function(lua, &rng, "float", |lua, ()| {
        tick(lua, "rng.float", |api| api.draw_f32())
    })?;
    function(lua, &rng, "bool", |lua, ()| {
        tick(lua, "rng.bool", |api| api.draw_u64() >> 63 == 1)
    })?;
    function(lua, &rng, "int", |lua, (lo, hi): (i64, i64)| {
        let exact = -MAX_EXACT..=MAX_EXACT;
        if lo > hi || !exact.contains(&lo) || !exact.contains(&hi) {
            return Err(mlua::Error::runtime(format!(
                "rng.int: bad range {lo}..{hi}"
            )));
        }
        let span = u128::from(hi.abs_diff(lo)) + 1;
        let draw = tick(lua, "rng.int", |api| api.draw_u64())?;
        // The draw's place in `0..2^64`, scaled to the span.
        let offset = (u128::from(draw) * span) >> 64;
        Ok(lo + offset as i64)
    })
}
