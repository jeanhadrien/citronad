//! One script in its sandboxed VM, run a tick at a time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use game::api::{DeathView, EngineApi};
use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, Table, Value, VmState};

use crate::slot::ApiSlot;
use crate::{bindings, new_lua};

/// Interrupt checks (loop turns and calls) a script gets in one tick.
pub(crate) const TICK_BUDGET: u32 = 100_000;
/// What a script may allocate on top of the VM and the preludes.
pub(crate) const MEMORY_HEADROOM: usize = 4 << 20;
/// Longest error kept, so a script cannot flood the HUD.
const MAX_ERROR_CHARS: usize = 4096;

#[derive(Default)]
struct Hooks {
    on_start: Option<Function>,
    on_round_start: Option<Function>,
    on_tick: Option<Function>,
    on_death: Option<Function>,
}

pub(crate) struct ScriptRuntime {
    lua: Lua,
    slot: ApiSlot,
    /// The script, until the first tick runs it.
    chunk: Option<Function>,
    hooks: Hooks,
    spawn: Function,
    step: Function,
    round_started: bool,
    error: Option<String>,
}

impl ScriptRuntime {
    /// Compile `source`; `name` is what error traces call it. Nothing of the
    /// script runs before the first [`ScriptRuntime::tick`].
    pub fn new(name: &str, source: &str) -> Result<Self, String> {
        Self::load(name, source).map_err(|e| clip(e.to_string()))
    }

    fn load(name: &str, source: &str) -> mlua::Result<Self> {
        let lua = new_lua()?;
        let slot = ApiSlot::default();
        lua.set_app_data(slot.clone());
        bindings::register(&lua)?;

        let Scheduler { spawn, step } = load_preludes(&lua, "arena")?;

        lua.sandbox(true)?;
        lua.set_memory_limit(lua.used_memory() + MEMORY_HEADROOM)?;
        let chunk = lua
            .load(source)
            .set_name(format!("={name}"))
            // Never bytecode: Luau does not verify it.
            .set_mode(ChunkMode::Text)
            .into_function()?;
        Ok(Self {
            spawn,
            step,
            lua,
            slot,
            chunk: Some(chunk),
            hooks: Hooks::default(),
            round_started: false,
            error: None,
        })
    }

    /// A match round begins: `on_round_start` runs on the next tick.
    pub fn round_start(&mut self) {
        self.round_started = true;
    }

    /// What stopped the script.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Run one tick. Once a tick has failed, the script stays stopped and the
    /// same error comes back.
    pub fn tick(&mut self, api: &mut EngineApi<'_>) -> Result<(), String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let view = api.view();
        let spent = Arc::new(AtomicBool::new(false));
        limit_cpu(&self.lua, spent.clone());
        let slot = self.slot.clone();
        let result = slot.lend(api, || self.run(&view.deaths));
        self.lua.remove_interrupt();

        let Some(error) = failure(result, &spent) else {
            return Ok(());
        };
        self.error = Some(error.clone());
        Err(error)
    }

    fn run(&mut self, deaths: &[DeathView]) -> mlua::Result<()> {
        if let Some(chunk) = self.chunk.take() {
            self.start(chunk)?;
        }
        if std::mem::take(&mut self.round_started)
            && let Some(hook) = &self.hooks.on_round_start
        {
            hook.call::<()>(())?;
        }
        if let Some(hook) = &self.hooks.on_death {
            for death in deaths {
                hook.call::<()>(bindings::death_table(&self.lua, death)?)?;
            }
        }
        if let Some(hook) = &self.hooks.on_tick {
            hook.call::<()>(())?;
        }
        self.step.call(())
    }

    /// Run the script, find its hooks and start it.
    fn start(&mut self, chunk: Function) -> mlua::Result<()> {
        let returned = match chunk.call::<Value>(())? {
            Value::Table(table) => Some(table),
            _ => None,
        };
        let globals = self.lua.globals();
        let find = |name: &str| -> mlua::Result<Option<Function>> {
            let mut value = match &returned {
                Some(table) => table.get::<Value>(name)?,
                None => Value::Nil,
            };
            if value.is_nil() {
                value = globals.get(name)?;
            }
            match value {
                Value::Nil => Ok(None),
                Value::Function(function) => Ok(Some(function)),
                other => Err(mlua::Error::runtime(format!(
                    "`{name}` must be a function, not a {}",
                    other.type_name()
                ))),
            }
        };
        self.hooks = Hooks {
            on_start: find("on_start")?,
            on_round_start: find("on_round_start")?,
            on_tick: find("on_tick")?,
            on_death: find("on_death")?,
        };
        let run = find("run")?;
        if let Some(hook) = &self.hooks.on_start {
            hook.call::<()>(())?;
        }
        match run {
            Some(run) => self.spawn.call(run),
            None => Ok(()),
        }
    }
}

/// The task scheduler's host side.
pub(crate) struct Scheduler {
    pub spawn: Function,
    pub step: Function,
}

/// Register `task` and `geom`, before the sandbox. `clock` names the global
/// whose `hz()` tasks count seconds with; `input` must be registered.
pub(crate) fn load_preludes(lua: &Lua, clock: &str) -> mlua::Result<Scheduler> {
    let globals = lua.globals();
    let clock: Table = globals.get(clock)?;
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
