//! The Session tab: the tick rate of the session.
//! A rate is a property of a session, not of a match: the server and every
//! client must run the same one (the hello refuses a mismatch), so it cannot
//! change at a break. "Restart room" stops the hosted server, switches this
//! client to the new rate, starts the room again with the match tuning and the
//! roster it had, and joins it.

use bevy::prelude::*;
use bevy_egui::egui;

use super::source::{self, LOCAL_CONFIG};
use super::{Entry, Field, Workbench, WorldAction};
use client_host::host::HostState;
use client_session::connection::Session;
use tracing::{info, warn};

/// Name of the tab.
pub const SESSION_TAB: &str = "Session";

/// Colour of a hint.
const WARN: egui::Color32 = egui::Color32::from_rgb(255, 200, 80);

/// What the tab edits: the rate the next restart uses.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct SessionDraft {
    pub tick_hz: f64,
}

impl Default for SessionDraft {
    fn default() -> Self {
        Self {
            tick_hz: shared::TICK_HZ,
        }
    }
}

/// Put the draft on the Session tab, with its head and its TOML export.
pub fn add_session_tab(app: &mut App) {
    Workbench::expose_custom::<SessionDraft>(
        app,
        SESSION_TAB,
        "shared/src/tick_rate.rs",
        &[Field::new("tick_hz", "TICK_HZ").range(30.0, 480.0)],
        session_export,
        session_save,
    );
    Workbench::head_for(app, SESSION_TAB, session_head);
    app.add_systems(Startup, seed_draft);
}

/// The draft starts at the rate the client runs.
fn seed_draft(rate: Option<Res<shared::TickRate>>, mut draft: ResMut<SessionDraft>) {
    if let Some(rate) = rate {
        draft.tick_hz = rate.hz();
    }
}

fn base_hz(default: &dyn Reflect) -> f64 {
    default
        .downcast_ref::<SessionDraft>()
        .map_or(shared::TICK_HZ, |d| d.tick_hz)
}

/// The `[session]` table of a server config that sets the rate, when it is not
/// the default one.
fn session_export(world: &World, default: &dyn Reflect) -> String {
    match world.get_resource::<SessionDraft>() {
        Some(draft) if (draft.tick_hz - base_hz(default)).abs() > f64::EPSILON => {
            format!("[session]\ntick_hz = {}", draft.tick_hz)
        }
        _ => String::new(),
    }
}

/// The rate into `local.toml`; the compiled rate removes the key.
fn session_save(world: &mut World, entry: &Entry) -> Result<String, String> {
    let Some(draft) = world.get_resource::<SessionDraft>() else {
        return Ok(String::new());
    };
    let hz = draft.tick_hz;
    if (hz - base_hz(entry.default.as_ref())).abs() <= f64::EPSILON {
        return Ok(String::new());
    }
    let value = (hz != shared::TICK_HZ).then(|| hz.into());
    source::edit_toml(LOCAL_CONFIG, |doc| {
        source::set_key(doc, "session", "tick_hz", value);
    })?;
    Ok(format!("Saved tick_hz = {hz} to {LOCAL_CONFIG}"))
}

fn session_head(ui: &mut egui::Ui, world: &World, _: &str, asked: &mut Vec<WorldAction>) -> bool {
    let current = world
        .get_resource::<shared::TickRate>()
        .map_or(shared::TICK_HZ, |rate| rate.hz());
    ui.label(format!("This client and its room run at {current} Hz."));
    let Some(draft) = world.get_resource::<SessionDraft>() else {
        return false;
    };
    let Some(host) = world.get_resource::<HostState>() else {
        return false;
    };
    if host.restarting() {
        ui.colored_label(WARN, "Restarting the room...");
        return true;
    }
    if draft.tick_hz != current {
        ui.colored_label(
            WARN,
            "The rate changes with the room: press Restart room to play at it.",
        );
    }
    if host.tuning().is_none() {
        ui.label("Host a server from the menu to restart it at another rate.");
        return true;
    }
    if ui.button("Restart room").clicked() {
        let hz = draft.tick_hz;
        asked.push(Box::new(move |world: &mut World| {
            let current = world
                .get_resource::<shared::TickRate>()
                .map_or(shared::TICK_HZ, |rate| rate.hz());
            let started = world.resource_scope(|world, mut host: Mut<HostState>| {
                let mut session = world.resource_mut::<Session>();
                host.restart(hz, current, &mut session)
            });
            if started {
                info!(hz, "Restarting the room");
            } else {
                warn!("Room not restarted: no hosted match, or one is under way");
            }
        }));
    }
    ui.separator();
    true
}
