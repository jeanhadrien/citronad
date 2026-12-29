//! Citronad — headless game server entry point.

use bevy::prelude::*;
use citronad_server::{
    add_game, add_web, announce, bench, bot, config, debug_http, new_app, ranked, stats, web,
};
use std::sync::Arc;
use telemetry::{KeyValue, Telemetry};

/// Crates whose WARN/ERROR events are exported as logs. Libraries are left
/// out: the exporter's own HTTP stack would feed itself, and network crates
/// log peer addresses.
const LOG_TARGETS: &[&str] = &[
    "citronad_server",
    "citronad_shared",
    "citronad_bots",
    "citronad_scene",
    "game",
    "script",
];

/// Env vars whose presence makes the server ranked (read properly, with
/// validation, by `announce`). Only presence is used here, for one resource
/// attribute that has to exist before the log subscriber.
const RANKED_ENV: [&str; 2] = ["RANKED_KEY", "RANKED_IDENTITY"];

/// The export's log layer, waiting for `LogPlugin` to pick it up.
#[derive(Resource)]
struct PendingLogLayer(telemetry::LogLayer);

fn take_log_layer(app: &mut App) -> Option<bevy::log::BoxedLayer> {
    let layer = app.world_mut().remove_resource::<PendingLogLayer>()?;
    Some(layer.0)
}

/// OTLP export when `OTEL_EXPORTER_OTLP_ENDPOINT` is set, else `Ok(None)`.
/// Runs before logging (its layer joins the subscriber), so the resource
/// attributes come from env vars only, never from the config file.
fn install_telemetry() -> Result<Option<Telemetry>, telemetry::InstallError> {
    let service = telemetry::Service {
        name: telemetry::service::SERVER,
        version: env!("CARGO_PKG_VERSION"),
        protocol_id: shared::protocol::PROTOCOL_ID,
    };
    let set = |var: &str| std::env::var(var).is_ok_and(|v| !v.trim().is_empty());
    let extra = [
        KeyValue::new(telemetry::attr::RANKED, RANKED_ENV.iter().any(|v| set(v))),
        KeyValue::new(telemetry::attr::OFFICIAL, !set(config::CONFIG_ENV)),
    ];
    Telemetry::install(&service, extra, &stats::histogram_bounds(), LOG_TARGETS)
}

fn main() {
    let mut app = new_app();

    // Telemetry first (deployment setting, env only; unset: nothing at all),
    // then logging: it installs the global subscriber, and every config
    // warning below would otherwise be dropped silently.
    let telemetry = install_telemetry();
    if let Ok(Some(telemetry)) = &telemetry {
        app.insert_resource(PendingLogLayer(telemetry.log_layer()));
    }
    app.add_plugins(bevy::log::LogPlugin {
        custom_layer: take_log_layer,
        ..default()
    });
    let telemetry = match telemetry {
        Ok(Some(telemetry)) => {
            tracing::info!(
                endpoint = telemetry.endpoint(),
                "Telemetry: exporting over OTLP/HTTP"
            );
            stats::describe();
            Some(telemetry)
        }
        Ok(None) => None,
        Err(e) => {
            tracing::error!("Telemetry disabled: {e}");
            None
        }
    };

    // Game settings from the config file (SERVER_CONFIG, else the official
    // one); deployment settings from env vars. A bad file stops the server.
    let config = config::ServerConfig::from_env().unwrap_or_else(|e| {
        tracing::error!("Invalid configuration: {e}");
        std::process::exit(2);
    });
    let mut rate = config.tick_rate();
    // `CITRONAD_TICK_HZ` (dev loops) overrides the config's `[session] tick_hz`.
    match shared::TickRate::from_env() {
        Ok(Some(hz)) => {
            let (wanted, taken) = rate.or_keep(hz);
            if !taken {
                tracing::warn!(hz, "CITRONAD_TICK_HZ is not a rate; keeping {}", rate.hz());
            }
            rate = wanted;
        }
        Ok(None) => {}
        Err(e) => {
            tracing::error!("Invalid configuration: {e}");
            std::process::exit(2);
        }
    }
    app.insert_resource(rate);
    // A mode that is missing or does not compile stops the start.
    let mode = config.load_mode(rate.hz()).unwrap_or_else(|e| {
        tracing::error!("Invalid configuration: {e}");
        std::process::exit(2);
    });
    // Benchmark mode (`BENCH_MATCHES`, the `perf` tool): x matches, then exit.
    let bench = bench::Bench::from_env().unwrap_or_else(|e| {
        tracing::error!("Invalid configuration: {e}");
        std::process::exit(2);
    });
    let debug_port = debug_http::port_from_env().unwrap_or_else(|e| {
        tracing::error!("Invalid configuration: {e}");
        std::process::exit(2);
    });
    let mut announce_cfg = announce::AnnounceConfig::from_env(&config.server);
    announce_cfg.mode_name = mode.setup.setup().name.clone();
    // Browser players: a WebTransport listener beside the UDP one. A config
    // that cannot work (e.g. WEB_PORT == PORT) stops the server; a failure to
    // load WEB_CERT/WEB_KEY disables only the web side. The room is announced
    // to browsers only once the listener is actually open (see `web`).
    let web_config = web::WebConfig::from_env().unwrap_or_else(|e| {
        tracing::error!("Invalid configuration: {e}");
        std::process::exit(2);
    });
    let web_endpoint = web_config.and_then(|cfg| match web::WebEndpoint::new(&cfg) {
        Ok(endpoint) => {
            announce_cfg.web_port = Some(cfg.advertised_port);
            announce_cfg.cert_hash = endpoint.cert_hash.clone();
            Some(endpoint)
        }
        Err(e) => {
            tracing::error!("WebTransport disabled: {e}");
            None
        }
    });
    let counts = Arc::new(announce::LiveCounts::default());
    let announce_handle = Arc::new(announce::AnnounceHandle::default());

    // Best-effort unregister on SIGINT/SIGTERM/SIGHUP. The manager's 40s
    // eviction (stale-room sweep) is the backstop if we crash before this runs.
    {
        let cfg = announce_cfg.clone();
        let handle = Arc::clone(&announce_handle);
        let telemetry = telemetry.clone();
        let _ = ctrlc::set_handler(move || {
            handle.shutdown(&cfg);
            // `exit` runs no destructor: push the last metrics and logs now.
            if let Some(telemetry) = &telemetry {
                telemetry.shutdown();
            }
            std::process::exit(0);
        });
    }

    // A server with a ranked credential (RANKED_KEY or RANKED_IDENTITY) requires
    // join tickets and reports results.
    let ranked_state = announce_cfg
        .ranked
        .as_ref()
        .map(|_| Arc::new(ranked::RankedState::new()));

    // Detached announcer thread; handle intentionally never joined. A bench
    // server is never listed.
    if bench.is_none() {
        let _announcer = announce::spawn_announcer(
            announce_cfg.clone(),
            Arc::clone(&counts),
            Arc::clone(&announce_handle),
            ranked_state.clone(),
        );
        if config.replay.enabled {
            app.insert_resource(citronad_server::replay::manager_uploader(
                announce_cfg.manager_url.clone(),
                Arc::clone(&announce_handle),
            ));
        }
    }

    if let Some(state) = ranked_state {
        app.insert_resource(ranked::RankedMode(state));
    }
    // The bot debug gate is read once from the environment.
    let debug = bot::debug_from_env();
    let bind = ([0, 0, 0, 0], announce_cfg.port).into();
    add_game(&mut app, &config, mode, bind, debug).unwrap_or_else(|e| {
        tracing::error!("Invalid configuration: {e}");
        std::process::exit(2);
    });
    if let Some(endpoint) = web_endpoint {
        // Self-signed certificates expire within 14 days: exit before that
        // (when idle, else at the hard limit) and let the service supervisor
        // bring the server back with a new one.
        if let Some(policy) = endpoint.restart {
            app.insert_resource(policy);
            app.add_systems(Update, web::exit_after_uptime);
        }
        add_web(&mut app, endpoint);
    }

    // Human/bot counts published for the announcer heartbeat.
    app.insert_resource(announce::PlayerCountProbe(counts));
    app.add_systems(Update, announce::publish_player_count);
    if telemetry.is_some() {
        stats::add_publish(&mut app);
    }
    if let Some(port) = debug_port {
        debug_http::add(&mut app, port);
    }

    // Bot looks run on a pool here; the embedded host never builds one.
    if let Some(threads) = bot::BotThreads::from_env() {
        app.insert_resource(game::bot::BotFan::new(threads));
    }
    // `BOT_VALVE=off` (benchmarks): the bots keep their own detail level.
    match bot::load::valve_from_env() {
        Ok(Some(valve)) => {
            tracing::info!("Bot valve off: the detail level is never capped");
            app.insert_resource(valve);
        }
        Ok(None) => {}
        Err(e) => {
            tracing::error!("Invalid configuration: {e}");
            std::process::exit(2);
        }
    }

    if let Some(bench) = bench {
        tracing::info!(
            matches = bench.matches,
            "Bench mode: playing the config's match, then exiting"
        );
        bench::add(&mut app, bench);
    }

    app.run();

    // Reached on a requested exit (max uptime): leave the lobby cleanly.
    announce_handle.shutdown(&announce_cfg);
    if let Some(telemetry) = &telemetry {
        telemetry.shutdown();
    }
}
