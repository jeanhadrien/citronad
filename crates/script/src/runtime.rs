//! What runs a script in its sandboxed VM: the preludes, the limits of a tick
//! and the text of a failure.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, Table, VmState};

/// Interrupt checks (loop turns and calls) a script gets in one tick, shared
/// with the bulk work [`charge`] counts.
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

/// What is left of a run's [`TICK_BUDGET`], kept in the VM's app data.
#[derive(Clone)]
struct Budget {
    left: Arc<AtomicU32>,
    spent: Arc<AtomicBool>,
}

impl Budget {
    fn pay(&self, units: u32) -> mlua::Result<()> {
        let paid = self
            .left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(units)
            });
        if paid.is_ok() {
            Ok(())
        } else {
            self.left.store(0, Ordering::Relaxed);
            self.spent.store(true, Ordering::Relaxed);
            Err(mlua::Error::runtime("script budget spent"))
        }
    }
}

/// Interrupt the VM after [`TICK_BUDGET`] checks; `spent` tells it happened.
pub(crate) fn limit_cpu(lua: &Lua, spent: Arc<AtomicBool>) {
    let budget = Budget {
        left: Arc::new(AtomicU32::new(TICK_BUDGET)),
        spent,
    };
    lua.set_app_data(budget.clone());
    lua.set_interrupt(move |_| budget.pay(1).map(|()| VmState::Continue));
}

/// Take `units` of work the interrupt does not see from the run's budget.
/// Nothing outside a run.
pub(crate) fn charge(lua: &Lua, units: u64) -> mlua::Result<()> {
    let Some(budget) = lua.app_data_ref::<Budget>().map(|budget| budget.clone()) else {
        return Ok(());
    };
    budget.pay(u32::try_from(units).unwrap_or(u32::MAX))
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
        "script budget spent: over {TICK_BUDGET} loop turns, calls and table entries in one \
         tick (a loop without task.wait_tick?)"
    )
}

pub(crate) fn clip(mut error: String) -> String {
    if let Some((end, _)) = error.char_indices().nth(MAX_ERROR_CHARS) {
        error.truncate(end);
    }
    error
}
