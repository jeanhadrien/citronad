//! Citronad — client assembly shell.
//!
//! Wires the client subcrates (`client-core`, `client-audio`, `client-tui`,
//! `client-render`, `client-session`, `client-host`, `client-lobby`,
//! `client-ui`, `client-workbench`) together with saved preferences (`config`)
//! and desktop benchmark mode (`bench`). `main.rs` adds windowing and runs the
//! app.

pub use client_audio as audio;
pub use client_core::{platform, play, settings, theme};
#[cfg(not(target_family = "wasm"))]
pub use client_host::{draft, host};
pub use client_lobby::{account, browser, local_scan, telemetry};
pub use client_render as render;
pub use client_session::{
    add_input_and_prediction, add_network, attach_local_input, connection, input, local, look,
    set_tick_rate, sim, stats,
};
pub use client_tui as tui;
pub use client_ui as ui;
pub use client_ui::{chat, menu, tutorial};
#[cfg(all(feature = "workbench", target_family = "wasm"))]
compile_error!("the `workbench` feature is desktop only; the web build never enables it");
#[cfg(all(feature = "workbench", not(target_family = "wasm")))]
pub use client_workbench as workbench;

// Benchmark mode (`CITRONAD_BENCH_BMF`): desktop only, it writes a file.
#[cfg(not(target_family = "wasm"))]
pub mod bench;
pub mod config;

#[cfg(all(feature = "workbench", not(target_family = "wasm")))]
use bevy::prelude::*;

/// Register the workbench and expose every client `*Params` resource on the
/// Client tab. Lives in the assembly shell so `client-workbench` stays generic
/// and does not depend on `client-render`, `client-tui`, `client-ui` or
/// `client-lobby`.
#[cfg(all(feature = "workbench", not(target_family = "wasm")))]
pub fn add_client_workbench(app: &mut App) {
    use workbench::Workbench;
    Workbench::expose::<tui::grid::GridParams>(app);
    Workbench::expose::<tui::fx::FxParams>(app);
    Workbench::expose::<chat::ChatParams>(app);
    Workbench::expose::<ui::hud::HudParams>(app);
    Workbench::expose::<play::PlayThresholds>(app);
    Workbench::expose::<render::camera::CameraParams>(app);
    Workbench::expose::<render::arena::ArenaLookParams>(app);
    Workbench::expose::<render::player::RiderLookParams>(app);
    Workbench::expose::<render::trail::TrailParams>(app);
    Workbench::expose::<render::light::LightParams>(app);
    Workbench::expose::<render::smooth::SmoothParams>(app);
    Workbench::expose::<render::fx::WorldFxParams>(app);
    Workbench::expose::<render::fog::FogViewParams>(app);
    Workbench::expose::<ui::round::PanelParams>(app);
    Workbench::expose::<render::zone::ZoneLookParams>(app);
    Workbench::expose::<client_core::team::TeamTintParams>(app);
    Workbench::expose::<tui::focus::MenuParams>(app);
    Workbench::expose::<tui::raster::RasterParams>(app);
    Workbench::expose::<ui::perf::PerfParams>(app);
    Workbench::expose::<stats::StatsParams>(app);
    Workbench::expose::<render::debug::DebugDrawParams>(app);
    Workbench::expose::<connection::SessionParams>(app);
    Workbench::expose::<local_scan::ScanParams>(app);
    Workbench::expose::<look::LookParams>(app);
    Workbench::expose::<account::AccountParams>(app);
    workbench::add_workbench(app);
}

#[cfg(all(test, feature = "workbench", not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn one_export_prints_client_lines_and_the_match_tables() {
        use crate::draft::MatchDraft;
        use crate::workbench::{Workbench, value};
        use bevy::reflect::PartialReflect;

        let mut app = App::new();
        add_client_workbench(&mut app);
        app.world_mut()
            .resource_mut::<tui::grid::GridParams>()
            .min_cols = 96;
        // A const that lives in another file than its struct is named there.
        app.world_mut()
            .resource_mut::<ui::round::PanelParams>()
            .kills_w = 9;
        {
            let mut draft = app.world_mut().resource_mut::<MatchDraft>();
            draft.physics.base_speed = 400.0;
            draft.turn_interval_secs = 0.07;
        }
        let text = app.world().resource::<Workbench>().export(app.world());
        let kills = ui::round::PanelParams::default().kills_w;
        assert_eq!(
            text,
            format!(
                "client-tui/src/grid.rs: MIN_COLS 80 -> 96\n\
                 client-ui/src/scoreboard.rs: KILLS_W {kills} -> 9\n\n\
                 [physics]\n\
                 base_speed = 400.0 # BASE_SPEED in shared/src/constants.rs\n\n\
                 # add under [round]:\n\
                 turn_interval_secs = 0.07 # MIN_TURN_INTERVAL_SECS in shared/src/constants.rs"
            )
        );
        // A dotted field is a path into the nested struct, and resets there.
        let path = value::path_of("physics.base_speed");
        let draft = app.world().resource::<MatchDraft>();
        let now = value::resolve(draft.as_partial_reflect(), &path).and_then(value::Scalar::read);
        assert_eq!(now, Some(value::Scalar::F32(400.0)));
    }

    #[test]
    fn the_shipped_params_start_at_their_defaults() {
        use crate::workbench::Workbench;

        let mut app = App::new();
        add_client_workbench(&mut app);
        let bench = app.world().resource::<Workbench>();
        assert_eq!(bench.tabs[1].name, "Match");
        assert_eq!(bench.tabs[2].name, "Bots");
        assert_eq!(bench.export(app.world()), "");
    }

    #[test]
    fn every_client_const_is_found_in_the_source() {
        use crate::workbench::{Workbench, locate_const};

        let mut app = App::new();
        add_client_workbench(&mut app);
        let bench = app.world().resource::<Workbench>();
        for entry in &bench.tabs[0].entries {
            for field in &entry.fields {
                assert!(
                    locate_const(&entry.file, &field.konst).is_ok(),
                    "{}.{}: no const {} (the const of a field is its name in capitals)",
                    entry.title,
                    field.field,
                    field.konst
                );
            }
        }
    }
}
