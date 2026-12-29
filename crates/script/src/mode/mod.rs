//! A mode written in Luau: [`ScriptMode`] runs its `init` into a
//! [`ModeSetup`], then plays it as a [`ModeController`].

mod bindings;
mod rider;
mod spec;

use core::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use game::api::{BannerKind, HudBanner, ModeApi, ModeHud, ModeSetup, ZoneEventKind};
use game::mode::ModeController;
use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, Table, Value};
use tracing::warn;

use self::bindings::{TeamNames, death_table, zone_event_table};
pub(crate) use self::rider::Rider;
use crate::new_lua;
use crate::runtime::{MEMORY_HEADROOM, Scheduler, clip, failure, limit_cpu, load_preludes};
use crate::slot::{ModeSlot, SetupSlot};

/// Times in a row a failed script is rebuilt for a new round or new players.
const MAX_RECOVERIES: u32 = 3;
/// What players are told: the error names the server's files and code.
const PUBLIC_ERROR: &str = "Mode script error";

/// What a failed script shows.
fn error_hud(error: String) -> ModeHud {
    ModeHud {
        banner: Some(HudBanner {
            text: "Script error".to_owned(),
            kind: BannerKind::Error,
        }),
        error: Some(error),
        ..ModeHud::default()
    }
}

#[derive(Default)]
struct Hooks {
    on_start: Option<Function>,
    on_match_start: Option<Function>,
    on_round_start: Option<Function>,
    on_tick: Option<Function>,
    on_death: Option<Function>,
    on_zone_enter: Option<Function>,
    on_zone_exit: Option<Function>,
    on_zone_conquered: Option<Function>,
    run: Option<Function>,
}

/// The hooks the host has to call on the next tick.
#[derive(Clone, Copy, Default)]
struct Pending {
    match_started: bool,
    round_started: bool,
}

/// One sandboxed VM, its script initialized.
struct Vm {
    lua: Lua,
    slot: ModeSlot,
    scheduler: Scheduler,
    hooks: Hooks,
    /// `on_start` ran and `run` was spawned.
    started: bool,
}

impl Vm {
    fn load(name: &str, source: &str) -> Result<(ModeSetup, Self), String> {
        let mut setup = ModeSetup::default();
        let (lua, slot, setup_slot, scheduler, chunk) =
            Self::sandbox(name, source).map_err(|e| clip(e.to_string()))?;

        let spent = Arc::new(AtomicBool::new(false));
        limit_cpu(&lua, spent.clone());
        let mut hooks = Hooks::default();
        let result = setup_slot.lend(&mut setup, || {
            hooks = init(&lua, chunk)?;
            Ok(())
        });
        lua.remove_interrupt();
        if let Some(error) = failure(result, &spent) {
            return Err(error);
        }
        lua.set_app_data(TeamNames::of(&setup));
        let vm = Self {
            lua,
            slot,
            scheduler,
            hooks,
            started: false,
        };
        Ok((setup, vm))
    }

    /// The VM with every global registered, and the script compiled.
    fn sandbox(
        name: &str,
        source: &str,
    ) -> mlua::Result<(Lua, ModeSlot, SetupSlot, Scheduler, Function)> {
        let lua = new_lua()?;
        let slot = ModeSlot::default();
        let setup_slot = SetupSlot::default();
        lua.set_app_data(slot.clone());
        lua.set_app_data(setup_slot.clone());
        bindings::register(&lua)?;
        let scheduler = load_preludes(&lua)?;

        lua.sandbox(true)?;
        lua.set_memory_limit(lua.used_memory() + MEMORY_HEADROOM)?;
        let chunk = lua
            .load(source)
            .set_name(format!("={name}"))
            // Never bytecode: Luau does not verify it.
            .set_mode(ChunkMode::Text)
            .into_function()?;
        Ok((lua, slot, setup_slot, scheduler, chunk))
    }

    fn run(&mut self, pending: Pending, api_view: &game::api::ModeView) -> mlua::Result<()> {
        if !std::mem::replace(&mut self.started, true) {
            call(&self.hooks.on_start)?;
            if let Some(run) = &self.hooks.run {
                self.scheduler.spawn.call::<()>(run)?;
            }
        }
        if pending.match_started {
            call(&self.hooks.on_match_start)?;
        }
        if pending.round_started {
            call(&self.hooks.on_round_start)?;
        }
        if let Some(hook) = &self.hooks.on_death {
            for death in &api_view.deaths {
                hook.call::<()>(death_table(&self.lua, death)?)?;
            }
        }
        for event in &api_view.zone_events {
            let hook = match event.kind {
                ZoneEventKind::Entered => &self.hooks.on_zone_enter,
                ZoneEventKind::Exited => &self.hooks.on_zone_exit,
                ZoneEventKind::Conquered => &self.hooks.on_zone_conquered,
            };
            if let Some(hook) = hook {
                hook.call::<()>(zone_event_table(&self.lua, event)?)?;
            }
        }
        if let Some(hook) = &self.hooks.on_tick {
            hook.call::<()>(api_view.dt)?;
        }
        self.scheduler.step.call(())
    }
}

fn call(hook: &Option<Function>) -> mlua::Result<()> {
    match hook {
        Some(hook) => hook.call(()),
        None => Ok(()),
    }
}

/// Run the script and its `on_init`, and find its hooks: in the table it
/// returned, else among its globals.
fn init(lua: &Lua, chunk: Function) -> mlua::Result<Hooks> {
    let returned = match chunk.call::<Value>(())? {
        Value::Table(table) => Some(table),
        _ => None,
    };
    let find = |name: &str| find_hook(lua, returned.as_ref(), name);
    call(&find("on_init")?)?;
    Ok(Hooks {
        on_start: find("on_start")?,
        on_match_start: find("on_match_start")?,
        on_round_start: find("on_round_start")?,
        on_tick: find("on_tick")?,
        on_death: find("on_death")?,
        on_zone_enter: find("on_zone_enter")?,
        on_zone_exit: find("on_zone_exit")?,
        on_zone_conquered: find("on_zone_conquered")?,
        run: find("run")?,
    })
}

fn find_hook(lua: &Lua, returned: Option<&Table>, name: &str) -> mlua::Result<Option<Function>> {
    let mut value = match returned {
        Some(table) => table.get::<Value>(name)?,
        None => Value::Nil,
    };
    if value.is_nil() {
        value = lua.globals().get(name)?;
    }
    match value {
        Value::Nil => Ok(None),
        Value::Function(function) => Ok(Some(function)),
        other => Err(mlua::Error::runtime(format!(
            "`{name}` must be a function, not a {}",
            other.type_name()
        ))),
    }
}

/// A mode written in Luau. A script that fails stops and says so (and pauses a
/// mode without a match); a match goes on, and the next round starts the script
/// afresh, a limited number of times in a row. A mode without a match starts
/// afresh when the runner resets it, within the same limit once it has failed.
pub struct ScriptMode {
    name: String,
    source: String,
    vm: Vm,
    pending: Pending,
    error: Option<String>,
    /// Failed rounds since the last clean one.
    failures: u32,
    /// The script has run a tick since the round began.
    ran: bool,
}

impl ScriptMode {
    /// Compile `source`, run it and its `on_init`, and return what they set up
    /// with the mode ready to play it. `name` is what error traces call the
    /// script. The error names the script's code: not for players of a server.
    pub fn load(name: &str, source: &str) -> Result<(ModeSetup, Self), String> {
        let (setup, vm) = Vm::load(name, source)?;
        let mode = Self {
            name: name.to_owned(),
            source: source.to_owned(),
            vm,
            pending: Pending::default(),
            error: None,
            failures: 0,
            ran: false,
        };
        Ok((setup, mode))
    }

    /// What stopped the script.
    pub fn last_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// A fresh VM, unless the script has failed too many times in a row.
    fn rebuild(&mut self) {
        if self.error.is_some() && self.failures > MAX_RECOVERIES {
            return;
        }
        // The setup is already the runner's: this one is dropped.
        match Vm::load(&self.name, &self.source) {
            Ok((_, vm)) => {
                self.vm = vm;
                self.error = None;
            }
            Err(error) => warn!(script = %self.name, "Script not rebuilt: {error}"),
        }
    }

    /// Forget the past failures after a run without one.
    fn settle(&mut self) {
        if std::mem::take(&mut self.ran) && self.error.is_none() {
            self.failures = 0;
        }
    }

    /// Show that the script stopped; the detail only where nothing is sent.
    fn show_error(&self, api: &mut ModeApi) {
        let Some(error) = &self.error else {
            return;
        };
        let shown = if api.view().is_local {
            error.clone()
        } else {
            PUBLIC_ERROR.to_owned()
        };
        api.set_hud(error_hud(shown));
    }
}

impl fmt::Debug for ScriptMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptMode")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl ModeController for ScriptMode {
    fn on_match_start(&mut self) {
        self.pending.match_started = true;
    }

    fn on_round_start(&mut self) {
        self.settle();
        if self.error.is_some() {
            self.rebuild();
        }
        self.pending.round_started = true;
    }

    fn on_reset(&mut self) {
        self.settle();
        self.pending = Pending::default();
        self.rebuild();
    }

    fn on_tick(&mut self, api: &mut ModeApi) {
        // Every tick: a round's reset would hide it.
        if self.error.is_some() {
            self.show_error(api);
            return;
        }
        let view = api.view();
        let pending = std::mem::take(&mut self.pending);
        let spent = Arc::new(AtomicBool::new(false));
        limit_cpu(&self.vm.lua, spent.clone());
        let slot = self.vm.slot.clone();
        let result = slot.lend(api, || self.vm.run(pending, view));
        self.vm.lua.remove_interrupt();
        self.ran = true;

        let Some(error) = failure(result, &spent) else {
            return;
        };
        self.failures += 1;
        warn!(script = %self.name, failures = self.failures, "Script failed: {error}");
        self.error = Some(error);
        // Half a tick is not a state the script meant.
        api.discard_commands();
        // A match goes on; a mode on its own has nobody else to run it.
        if view.match_view.is_none() {
            api.set_paused(true);
        }
        self.show_error(api);
    }
}
