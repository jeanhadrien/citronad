//! What runs a script in its sandboxed VM: the preludes, the limits of a tick
//! and the text of a failure.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, Table, VmState};

/// Interrupt checks (loop turns and calls) a script gets in one tick.
pub(crate) const TICK_BUDGET: u32 = 100_000;
/// What a script may allocate on top of the VM and the preludes.
pub(crate) const MEMORY_HEADROOM: usize = 4 << 20;
/// Longest error kept, so a script cannot flood the HUD.
const MAX_ERROR_CHARS: usize = 4096;

/// The task scheduler's host side.
pub(crate) struct Scheduler {
    pub spawn: Function,
    pub step: Function,
}

/// Register `task` and `geom`, before the sandbox. Tasks count seconds with
/// `session.hz()`; `session` and `input` must be registered.
pub(crate) fn load_preludes(lua: &Lua) -> mlua::Result<Scheduler> {
    let globals = lua.globals();
    let clock: Table = globals.get("session")?;
    let input: Table = globals.get("input")?;
    let scheduler: Table = lua
        .load(include_str!("prelude/task.luau"))
        .set_name("=task")
        .set_mode(ChunkMode::Text)
        .call((clock, input))?;
    let task: Table = scheduler.get("task")?;
    globals.set("task", &task)?;
    let geom: Table = lua
        .load(include_str!("prelude/geom.luau"))
        .set_name("=geom")
        .set_mode(ChunkMode::Text)
        .call(())?;
    globals.set("geom", geom)?;
    Ok(Scheduler {
        spawn: task.get("spawn")?,
        step: scheduler.get("step")?,
    })
}

/// Interrupt the VM after [`TICK_BUDGET`] checks; `spent` tells it happened.
pub(crate) fn limit_cpu(lua: &Lua, spent: Arc<AtomicBool>) {
    let left = AtomicU32::new(TICK_BUDGET);
    lua.set_interrupt(move |_| {
        let paid = left.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(1)
        });
        if paid.is_ok() {
            Ok(VmState::Continue)
        } else {
            spent.store(true, Ordering::Relaxed);
            Err(mlua::Error::runtime("script budget spent"))
        }
    });
}

/// The error of a run under [`limit_cpu`], `None` when it was clean. A script
/// may `pcall` the budget error away: the flag still tells.
pub(crate) fn failure(result: mlua::Result<()>, spent: &AtomicBool) -> Option<String> {
    let error = match result {
        Err(e) if spent.load(Ordering::Relaxed) => format!("{}\n{e}", budget_message()),
        Err(e) => e.to_string(),
        Ok(()) if spent.load(Ordering::Relaxed) => budget_message(),
        Ok(()) => return None,
    };
    Some(clip(error))
}

fn budget_message() -> String {
    format!(
        "script budget spent: over {TICK_BUDGET} loop turns and calls in one tick \
         (a loop without task.wait_tick?)"
    )
}

pub(crate) fn clip(mut error: String) -> String {
    if let Some((end, _)) = error.char_indices().nth(MAX_ERROR_CHARS) {
        error.truncate(end);
    }
    error
}
