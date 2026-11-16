//! Headless check of the client telemetry export, end to end: the real
//! decision, recorder, publish systems, log layer and flushes (the periodic
//! one through `ehttp::fetch`, then the final blocking one), with made-up
//! figures and no window.
//!
//! ```text
//! OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:14318 \
//!   cargo run -p tron-zero-client --example export_smoke
//! ```
//!
//! Then look for `service.name = tron-zero-client` and the printed session
//! id in the backend (`docs/guides/dev.md`, Telemetry).

use std::time::Duration;

use bevy::log::{BoxedLayer, LogPlugin};
use bevy::prelude::*;
use tron_zero_client::connection::Session;
use tron_zero_client::settings::PlayerName;
use tron_zero_client::stats::{FrameStats, NetStats};
use tron_zero_client::telemetry::{self, ConnectResult, DisconnectReason, TelemetryChoice};

/// Long enough for the first periodic export (`telemetry::pull::FIRST_EXPORT_SECS`).
const RUN_SECS: f64 = 12.0;
const FRAME: Duration = Duration::from_millis(50);

#[derive(Resource)]
struct PendingLogLayer(BoxedLayer);

fn take_log_layer(app: &mut App) -> Option<BoxedLayer> {
    Some(app.world_mut().remove_resource::<PendingLogLayer>()?.0)
}

fn main() {
    let export = telemetry::start();
    let mut app = App::new();
    if let Some(layer) = export.log_layer() {
        app.insert_resource(PendingLogLayer(layer));
    }
    app.add_plugins((
        MinimalPlugins,
        LogPlugin {
            custom_layer: take_log_layer,
            ..default()
        },
    ));
    app.insert_resource(PlayerName("Flynn".into()));
    app.init_resource::<Session>();
    app.insert_resource(FrameStats {
        fps: 144.0,
        frame_ms: 6.9,
        last_frame_ms: 7.1,
        frame_p99_ms: 9.5,
        hitches: 2,
    });
    let mut net = NetStats {
        connected: true,
        rtt: Duration::from_millis(42),
        jitter: Duration::from_millis(3),
        loss: 0.01,
        rollbacks: 12,
        rollback_depth: Some(4.0),
        ..default()
    };
    net.turns_since_launch.on_time = 30;
    net.turns_since_launch.applied_late = 2;
    app.insert_resource(net);
    telemetry::add_telemetry(&mut app, export.clone(), TelemetryChoice(true));
    if !export.sending() {
        error!("Telemetry is off: set OTEL_EXPORTER_OTLP_ENDPOINT");
        return;
    }
    info!(session = ::telemetry::session_id(), "Export smoke test");

    telemetry::connect_ended(ConnectResult::Admitted);
    telemetry::admitted_after(0.35);
    telemetry::session_ended(DisconnectReason::Left, Duration::from_secs(95));
    // Exported, with the player's name and the address scrubbed.
    warn!(
        target: "tron_zero_client",
        "Smoke test warning: Flynn lost contact with 10.1.2.3:5000"
    );
    // Not exported: neither a client target nor WARN.
    warn!(target: "tron_zero_server", "Smoke test: server target, never exported");
    info!(target: "tron_zero_client", "Smoke test: info, never exported");

    let start = std::time::Instant::now();
    while start.elapsed().as_secs_f64() < RUN_SECS {
        app.update();
        std::thread::sleep(FRAME);
    }
    export.flush_final();
    // The panic hook sends one scrubbed FATAL record, then Bevy's / the
    // default hook prints it as usual.
    let caught = std::panic::catch_unwind(|| panic!("Smoke test panic for Flynn"));
    info!(panicked = caught.is_err(), "Panic hook ran");
    info!(
        session = ::telemetry::session_id(),
        "Export smoke test done"
    );
}
