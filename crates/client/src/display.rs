//! The desktop window: its fixed setup and the player's Graphics settings
//! (mode, monitor, vsync, frame cap).

use bevy::ecs::system::NonSendMarker;
use bevy::prelude::*;
use bevy::window::{
    Monitor, MonitorSelection, PresentMode, PrimaryWindow, WindowMode, WindowPosition,
    WindowResizeConstraints,
};
use bevy::winit::WINIT_WINDOWS;
use bevy_framepace::{FramepacePlugin, FramepaceSettings, Limiter};
use client_core::settings::{DisplaySettings, MonitorId, Monitors};

const TITLE: &str = "Citronad";
/// Embedded application logo (`assets/logo.png`) for the native window/taskbar icon.
const WINDOW_ICON_PNG: &[u8] = include_bytes!("../../../assets/logo.png");
/// The smallest window, in logical pixels, the menu stays usable in (SIZE-4).
const MIN_WIDTH: f32 = 800.0;
const MIN_HEIGHT: f32 = 600.0;

/// The primary window before the player's settings apply.
pub fn primary_window() -> Window {
    Window {
        title: TITLE.into(),
        resize_constraints: WindowResizeConstraints {
            min_width: MIN_WIDTH,
            min_height: MIN_HEIGHT,
            ..default()
        },
        // One frame queued at most: less input lag.
        desired_maximum_frame_latency: std::num::NonZero::new(1),
        ..default()
    }
}

/// Set the native window/taskbar icon from the embedded logo (Windows/Linux;
/// macOS uses the `.app` bundle's `.icns`).
pub fn set_window_icon(_main: NonSendMarker) {
    let Ok(decoded) = image::load_from_memory(WINDOW_ICON_PNG) else {
        warn!("Could not decode embedded window icon");
        return;
    };
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    let Ok(icon) = winit::window::Icon::from_rgba(rgba.into_raw(), width, height) else {
        warn!("Could not build winit window icon");
        return;
    };
    WINIT_WINDOWS.with_borrow(|windows| {
        for window in windows.windows.values() {
            window.set_window_icon(Some(icon.clone()));
        }
    });
}

/// The frame limiter, off: its own default paces to the monitor.
pub fn add_framepace(app: &mut App) {
    app.add_plugins(FramepacePlugin);
    app.insert_resource(FramepaceSettings {
        limiter: Limiter::Off,
    });
}

/// List the monitors and apply [`DisplaySettings`] to the window.
pub fn add_display(app: &mut App) {
    app.init_resource::<Monitors>();
    app.add_systems(Update, apply_display);
}

/// Where the window was last put: the mode and the monitor asked for.
type Placement = (bool, Option<Entity>);

fn apply_display(
    settings: Res<DisplaySettings>,
    connected: Query<(Entity, &Monitor)>,
    mut monitors: ResMut<Monitors>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut limiter: ResMut<FramepaceSettings>,
    mut placed: Local<Option<Placement>>,
) {
    let mut found: Vec<(Entity, MonitorId)> = connected
        .iter()
        .map(|(entity, monitor)| {
            let id = MonitorId {
                name: monitor.name.clone(),
                x: monitor.physical_position.x,
                y: monitor.physical_position.y,
            };
            (entity, id)
        })
        .collect();
    // Left to right, so the numbers Settings shows stay put.
    found.sort_by_key(|(_, id)| (id.x, id.y));
    let ids = Monitors(found.iter().map(|(_, id)| id.clone()).collect());
    let listed = *monitors != ids;
    if listed {
        *monitors = ids;
    }
    if !(listed || settings.is_changed()) {
        return;
    }
    let Ok(mut window) = windows.single_mut() else {
        return;
    };

    let present = if settings.vsync {
        // Not `AutoVsync`: it may pick `FifoRelaxed`, which tears.
        PresentMode::Fifo
    } else {
        PresentMode::AutoNoVsync
    };
    if window.present_mode != present {
        window.present_mode = present;
    }
    let cap = settings
        .fps_cap
        .map_or(Limiter::Off, |fps| Limiter::from_framerate(f64::from(fps)));
    limiter.limiter = cap;

    // A saved monitor that is gone leaves the choice to the system.
    let target = settings
        .monitor
        .as_ref()
        .and_then(|saved| monitors.find(saved))
        .map(|index| found[index].0);
    let placement = (settings.fullscreen, target);
    if *placed == Some(placement) {
        return;
    }
    *placed = Some(placement);
    let selection = target.map(MonitorSelection::Entity);
    window.mode = if settings.fullscreen {
        WindowMode::BorderlessFullscreen(selection.unwrap_or(MonitorSelection::Current))
    } else {
        WindowMode::Windowed
    };
    if !settings.fullscreen
        && let Some(selection) = selection
    {
        window.position = WindowPosition::Centered(selection);
    }
}
