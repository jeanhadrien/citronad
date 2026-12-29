//! Luau scripting on top of the game: [`ScriptMode`] is a mode written in Luau
//! ([`MODES`] ships the official ones), on a VM from [`new_lua`].

mod bindings;
mod hud;
mod mode;
mod presets;
mod runtime;
mod slot;

use std::sync::atomic::{AtomicU32, Ordering};

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, MultiValue, Table, Thread, Value, VmState};

pub use mode::ScriptMode;
pub use presets::{
    LoadedRoom, MODES, ModePreset, builtin_mode, load_mode, load_room, resolve_mode_path,
};

/// The tutorial the client ships.
pub const TUTORIAL: &str = include_str!("../modes/tutorial.luau");

/// Runs Luau's C++ static constructors. Nothing does it on
/// `wasm32-unknown-unknown`, and Luau traps (divide by zero) without them.
fn init_runtime() {
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    {
        unsafe extern "C" {
            fn __wasm_call_ctors();
        }
        static CTORS: std::sync::Once = std::sync::Once::new();
        // SAFETY: the linker defines it, and `Once` keeps it to one call. It
        // runs every constructor of the module, so nothing else may call it.
        CTORS.call_once(|| unsafe { __wasm_call_ctors() });
    }
}

/// A VM without wall clock, randomness, file access or a view of its own
/// memory. The host registers its globals, then calls [`Lua::sandbox`] before
/// running a script.
pub fn new_lua() -> mlua::Result<Lua> {
    init_runtime();
    let lua = Lua::new();
    // `require` reads the disk and the collector's figures differ run to run.
    // `loadstring` parses outside the memory limit, and one `buffer` call does
    // megabytes of work for one unit of budget.
    for name in [
        "require",
        "collectgarbage",
        "gcinfo",
        "loadstring",
        "buffer",
    ] {
        lua.globals().set(name, Value::Nil)?;
    }
    let os: Table = lua.globals().get("os")?;
    for name in ["clock", "date", "time"] {
        os.set(name, Value::Nil)?;
    }
    let math: Table = lua.globals().get("math")?;
    for name in ["random", "randomseed"] {
        math.set(name, Value::Nil)?;
    }
    deterministic_tostring(&lua)?;
    metered_table_functions(&lua)?;
    Ok(lua)
}

/// Luau's `tostring` prints memory addresses, which differ run to run: values
/// without a text of their own read as their type only.
fn deterministic_tostring(lua: &Lua) -> mlua::Result<()> {
    let original: Function = lua.globals().get("tostring")?;
    let tostring = lua.create_function(move |lua, value: Value| {
        let kind = match &value {
            Value::Table(table)
                if table
                    .metatable()
                    .is_none_or(|meta| !meta.contains_key("__tostring").unwrap_or(false)) =>
            {
                "<table>"
            }
            Value::Function(_) => "<function>",
            Value::Thread(_) => "<thread>",
            Value::LightUserData(_) => "<userdata>",
            Value::UserData(data) if !data.is::<mode::Rider>() => "<userdata>",
            _ => return original.call::<Value>(value),
        };
        lua.create_string(kind).map(Value::String)
    })?;
    lua.globals().set("tostring", tostring)
}

/// `table` functions that do a lot of work in one call pay for it from the
/// tick's budget before doing it.
fn metered_table_functions(lua: &Lua) -> mlua::Result<()> {
    let table: Table = lua.globals().get("table")?;
    for (name, cost) in [
        ("sort", sort_cost as fn(&Lua, &MultiValue) -> u64),
        ("move", move_cost),
        ("concat", concat_cost),
    ] {
        let original: Function = table.get(name)?;
        let metered = lua.create_function(move |lua, args: MultiValue| {
            runtime::charge(lua, cost(lua, &args))?;
            original.call::<MultiValue>(args)
        })?;
        table.set(name, metered)?;
    }
    Ok(())
}

/// `n log2 n` for `table.sort(t)`. A bad argument costs nothing: the original
/// refuses it.
fn sort_cost(_: &Lua, args: &MultiValue) -> u64 {
    let Some(Value::Table(table)) = args.front() else {
        return 0;
    };
    let n = table.raw_len() as u64;
    n.saturating_mul(u64::from(u64::BITS - n.leading_zeros()))
}

/// The elements of `table.move(a, from, to, ..)`.
fn move_cost(lua: &Lua, args: &MultiValue) -> u64 {
    match (integer(lua, args.get(1)), integer(lua, args.get(2))) {
        (Some(from), Some(to)) => span(from, to),
        _ => 0,
    }
}

/// The elements of `table.concat(t, sep, from, to)`.
fn concat_cost(lua: &Lua, args: &MultiValue) -> u64 {
    let Some(Value::Table(table)) = args.front() else {
        return 0;
    };
    let from = integer(lua, args.get(2)).unwrap_or(1);
    let to = integer(lua, args.get(3)).unwrap_or(table.raw_len() as i64);
    span(from, to)
}

fn integer(lua: &Lua, value: Option<&Value>) -> Option<i64> {
    let number = lua.coerce_number(value?.clone()).ok()??;
    // Saturates.
    Some(number as i64)
}

/// How many integers are in `from..=to`.
fn span(from: i64, to: i64) -> u64 {
    if to < from {
        0
    } else {
        to.abs_diff(from).saturating_add(1)
    }
}

/// Exercises what a target can get wrong: Rust calls and errors, coroutines,
/// the sandbox and the CPU and memory limits.
pub fn smoke_test() -> Result<String, String> {
    run().map_err(|e| e.to_string())
}

fn run() -> mlua::Result<String> {
    let lua = new_lua()?;
    let double = lua.create_function(|_, n: i32| Ok(n * 2))?;
    lua.globals().set("double", double)?;
    let fail = lua.create_function(|_, ()| Err::<(), _>(mlua::Error::runtime("from Rust")))?;
    lua.globals().set("fail", fail)?;
    lua.sandbox(true)?;
    check_limits(&lua)?;

    let script: Thread = lua
        .load(
            r#"
            assert(not pcall(fail), "a Rust error must reach pcall")
            assert(not pcall(function() math.pi = 3 end), "libraries must be read-only")
            assert(not (os.clock or os.date or os.time), "no wall clock")
            assert(not (math.random or math.randomseed), "no randomness")
            local co = coroutine.create(function(n)
                local m = coroutine.yield(double(n))
                coroutine.yield(m + 1)
                return "done"
            end)
            local _, a = coroutine.resume(co, 21)
            local _, b = coroutine.resume(co, 99)
            coroutine.yield(a)
            coroutine.yield(b)
            local _, c = coroutine.resume(co)
            return c
            "#,
        )
        .set_mode(ChunkMode::Text)
        .into_function()
        .and_then(|f| lua.create_thread(f))?;

    // The host drives the script tick by tick, as a game would.
    let a: i32 = script.resume(())?;
    let b: i32 = script.resume(())?;
    let c: String = script.resume(())?;
    Ok(format!("{a},{b},{c}"))
}

/// A runaway loop and a large allocation must both come back as errors.
fn check_limits(lua: &Lua) -> mlua::Result<()> {
    let budget = AtomicU32::new(1_000);
    let budget_spent = "script budget spent";
    lua.set_interrupt(move |_| {
        match budget.try_update(Ordering::Relaxed, Ordering::Relaxed, |b| b.checked_sub(1)) {
            Ok(_) => Ok(VmState::Continue),
            Err(_) => Err(mlua::Error::runtime(budget_spent)),
        }
    });
    let looped = lua
        .load("while true do end")
        .set_mode(ChunkMode::Text)
        .exec();
    lua.remove_interrupt();
    match looped {
        Err(e) if e.to_string().contains(budget_spent) => {}
        other => {
            return Err(mlua::Error::runtime(format!(
                "the interrupt did not stop a loop: {other:?}"
            )));
        }
    }

    const HEADROOM: usize = 1 << 20;
    lua.set_memory_limit(lua.used_memory() + HEADROOM)?;
    let allocated = lua
        .load(format!("local s = string.rep('x', {})", 4 * HEADROOM))
        .set_mode(ChunkMode::Text)
        .exec();
    lua.set_memory_limit(0)?;
    match allocated {
        Err(mlua::Error::MemoryError(_)) => Ok(()),
        other => Err(mlua::Error::runtime(format!(
            "the memory limit did not stop an allocation: {other:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn luau_runs_the_smoke_script() {
        assert_eq!(super::smoke_test().as_deref(), Ok("42,100,done"));
    }
}
