//! Luau scripting on top of the game: [`ScriptExperience`] plays a script as an
//! experience, [`ScriptMatchDirector`] judges a match with one, both on a VM
//! from [`new_lua`].

mod bindings;
mod director;
mod experience;
mod hud;
mod rider;
mod runtime;
mod slot;

use std::sync::atomic::{AtomicU32, Ordering};

use game::{GameConfig, ModeScript, RoomMode};
use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, Table, Thread, Value, VmState};

pub use director::ScriptMatchDirector;
pub use experience::ScriptExperience;
pub(crate) use runtime::ScriptRuntime;

/// The tutorial the client ships.
pub const TUTORIAL: &str = include_str!("../modes/tutorial.luau");

/// [`TUTORIAL`], ready to play.
pub fn tutorial() -> Result<ScriptExperience, String> {
    ScriptExperience::from_source("tutorial", TUTORIAL)
}

/// The shipped free for all where kills make the killer faster.
pub const SPEED_KILL: &str = include_str!("../modes/speed_kill.luau");

/// The shipped match mode a room names.
pub fn builtin_mode(name: &str) -> Option<&'static str> {
    match name {
        "speed_kill" => Some(SPEED_KILL),
        _ => None,
    }
}

/// The mode of a room as a match plays it, its script compiled when it has
/// one. `seed` fixes the script's `rng`.
pub fn room_mode(config: &GameConfig, seed: u64) -> Result<RoomMode, String> {
    let mut mode = RoomMode::of(config);
    let Some(script) = config.mode_script()? else {
        return Ok(mode);
    };
    let (name, source) = match script {
        ModeScript::Builtin(name) => {
            let source = builtin_mode(name)
                .ok_or_else(|| format!("script: no shipped mode named {name:?}"))?;
            (name.to_owned(), source.to_owned())
        }
        ModeScript::File(path) => {
            let source = std::fs::read_to_string(&path)
                .map_err(|e| format!("script: {}: {e}", path.display()))?;
            // Not the path: the name reaches players.
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("script");
            (name.to_owned(), source)
        }
    };
    let director = ScriptMatchDirector::new(&name, &source, config.mode_rules(), seed)
        .map_err(|e| format!("script: {e}"))?;
    mode.director = Box::new(director);
    Ok(mode)
}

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
            Value::UserData(data) if !data.is::<rider::Rider>() => "<userdata>",
            _ => return original.call::<Value>(value),
        };
        lua.create_string(kind).map(Value::String)
    })?;
    lua.globals().set("tostring", tostring)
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
