//! Client telemetry: the figures of `crate::stats` and a few connection
//! events, sent over OTLP by `telemetry::pull` (native and browser alike).
//! Field list and what is never sent: `PRIVACY.md`. Plan: `plans/telemetry.md`.
//!
//! Who decides what:
//! - [`decide`] (once, at launch): whether this build exports at all, and
//!   where to (see its table).
//! - [`TelemetryChoice`] (the Settings toggle, saved in preferences): on by
//!   default; off stops recording and sending at once.
//! - The publish systems here copy figures to the `metrics` facade and
//!   compute nothing; the connection lifecycle calls the event helpers
//!   ([`connect_ended`], [`admitted_after`], [`session_ended`]).
//!
//! Only `main.rs` installs the export ([`start`], [`add_telemetry`]). The
//! event helpers are plain `metrics` macros: without an installed recorder
//! (nettest, tests, the lab) they do nothing.

use std::time::Duration;

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::window::PrimaryWindow;
use lightyear::prelude::Predicted;
use lightyear::prelude::input::native::InputMarker;
use shared::{IsAlive, Player, PlayerInput};
use telemetry::KeyValue;
use telemetry::pull::{ClientExport, PullConfig};

use crate::browser::ManagerConfig;
use crate::connection::{ConnectionPhase, Session};
use crate::settings::PlayerName;
use crate::stats::{FrameStats, NetStats};

/// Where release builds send, unless `OTEL_EXPORTER_OTLP_ENDPOINT` says
/// otherwise. Public and unauthenticated: the collector trusts nothing a
/// client sends (allowlists, size and rate limits; `plans/telemetry.md`).
pub const PUBLIC_ENDPOINT: &str = "https://telemetry.tronzero.dev";
/// `TRON_TELEMETRY=off` (or `0`, `false`, `no`) turns telemetry off for this
/// launch, whatever the build and the toggle say.
pub const SWITCH_ENV: &str = "TRON_TELEMETRY";
/// What is sent and what never is, linked from Settings.
pub const PRIVACY_URL: &str = "https://github.com/jeanhadrien/tron-zero-rust/blob/main/PRIVACY.md";
/// Every exported metric name starts with this; nothing else in the process
/// (a hosted server's `server.*`, Lightyear's `transport/*`) is recorded.
pub const METRIC_PREFIX: &str = "client.";
/// Crates whose WARN/ERROR events are exported. Not the hosted server (its
/// own telemetry), not libraries (network crates log peer addresses).
const LOG_TARGETS: &[&str] = &["tron_zero_client", "tron_zero_shared"];
/// Seconds between two samples of the slow figures (network, screen).
const SAMPLE_SECS: f64 = 1.0;

/// Every client metric name. Fixed; the collector drops any other.
pub mod metric {
    /// Histogram (ms): every frame's time.
    pub const FRAME_TIME: &str = "client.frame.time";
    /// Counter: frames over `stats::HITCH_MS`.
    pub const FRAME_HITCHES: &str = "client.frame.hitch.total";
    /// Gauge: smoothed frames per second.
    pub const FPS: &str = "client.fps";
    /// Histogram (ms), sampled once a second while connected.
    pub const RTT: &str = "client.rtt";
    /// Histogram (ms), sampled once a second while connected.
    pub const JITTER: &str = "client.jitter";
    /// Histogram (ratio 0..=1), sampled once a second while connected.
    pub const LOSS: &str = "client.loss";
    /// Counter: rollbacks (re-simulations of the own rider).
    pub const ROLLBACKS: &str = "client.rollback.total";
    /// Histogram (ticks): mean rollback depth, sampled once a second.
    pub const ROLLBACK_DEPTH: &str = "client.rollback.depth";
    /// Counter by `outcome`: turn verdicts from the server's acks.
    pub const TURNS: &str = "client.turns.total";
    /// Counter by `result`: how each connection attempt ended.
    pub const CONNECTS: &str = "client.connect.total";
    /// Histogram (s): from dialing to the server's admission.
    pub const ADMIT_TIME: &str = "client.connect.admit_time";
    /// Histogram (s): from admission to the end of the session.
    pub const SESSION_DURATION: &str = "client.session.duration";
    /// Counter by `reason`: how admitted sessions ended.
    pub const DISCONNECTS: &str = "client.disconnect.total";
    /// Gauge by `state`: 1 for the current screen, 0 for the others.
    pub const SCREEN: &str = "client.screen";
    /// Gauge by `backend` and `resolution`: 1 for the current display.
    pub const DISPLAY: &str = "client.display";
}

/// Every label key. Values are the fixed vocabularies below, never a player.
pub mod label {
    pub const OUTCOME: &str = "outcome";
    pub const RESULT: &str = "result";
    pub const REASON: &str = "reason";
    pub const STATE: &str = "state";
    pub const BACKEND: &str = "backend";
    pub const RESOLUTION: &str = "resolution";
}

/// Bucket bounds of the histograms (OpenTelemetry's defaults fit neither ms
/// nor ratios).
fn histogram_bounds() -> [(&'static str, &'static [f64]); 7] {
    [
        (
            metric::FRAME_TIME,
            &[
                4.0, 8.0, 12.0, 16.7, 20.0, 25.0, 33.3, 50.0, 66.7, 100.0, 250.0, 1000.0,
            ],
        ),
        (
            metric::RTT,
            &[
                10.0, 20.0, 30.0, 50.0, 75.0, 100.0, 150.0, 200.0, 300.0, 500.0, 1000.0,
            ],
        ),
        (
            metric::JITTER,
            &[1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 250.0],
        ),
        (metric::LOSS, &[0.001, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5]),
        (
            metric::ROLLBACK_DEPTH,
            &[1.0, 2.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 64.0],
        ),
        (metric::ADMIT_TIME, &[0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0]),
        (
            metric::SESSION_DURATION,
            &[
                10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0, 1800.0, 3600.0, 7200.0,
            ],
        ),
    ]
}

/// How a connection attempt ended (`client.connect.total{result}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectResult {
    Admitted,
    Rejected,
    Failed,
    TimedOut,
    Cancelled,
}

impl ConnectResult {
    pub fn label(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
        }
    }
}

/// How an admitted session ended (`client.disconnect.total{reason}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisconnectReason {
    Left,
    Failed,
    TimedOut,
}

impl DisconnectReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
        }
    }
}

/// A connection attempt ended (admitted, or failed before admission).
pub fn connect_ended(result: ConnectResult) {
    metrics::counter!(metric::CONNECTS, label::RESULT => result.label()).increment(1);
}

/// The server admitted this client `secs` after dialing.
pub fn admitted_after(secs: f64) {
    metrics::histogram!(metric::ADMIT_TIME).record(secs);
}

/// An admitted session ended, after `length`.
pub fn session_ended(reason: DisconnectReason, length: Duration) {
    metrics::counter!(metric::DISCONNECTS, label::REASON => reason.label()).increment(1);
    metrics::histogram!(metric::SESSION_DURATION).record(length.as_secs_f64());
}

/// Why this launch exports nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffReason {
    /// `TRON_TELEMETRY=off`.
    Switch,
    /// A debug build without `OTEL_EXPORTER_OTLP_ENDPOINT`.
    DevBuild,
    /// A browser build served from a local dev host, without the endpoint
    /// given as a query parameter.
    LocalPage,
    /// The export could not start (another recorder in the process).
    Failed,
}

impl OffReason {
    /// The Settings note under the disabled toggle.
    pub fn note(self) -> &'static str {
        match self {
            Self::Switch => "Off for this launch (TRON_TELEMETRY=off).",
            Self::DevBuild => "Off in development builds (no OTEL_EXPORTER_OTLP_ENDPOINT).",
            Self::LocalPage => "Off on a local page (no OTEL_EXPORTER_OTLP_ENDPOINT parameter).",
            Self::Failed => "Unavailable in this launch.",
        }
    }
}

/// What [`decide`] looks at.
#[derive(Clone, Copy, Debug, Default)]
pub struct Inputs<'a> {
    /// Built without debug assertions (a release or `wasm-release` build).
    pub release: bool,
    /// A browser build on a local dev host (`platform::served_locally`).
    pub local_page: bool,
    /// `TRON_TELEMETRY`.
    pub switch: Option<&'a str>,
    /// `OTEL_EXPORTER_OTLP_ENDPOINT`.
    pub endpoint: Option<&'a str>,
}

/// Whether and where this launch exports. First match wins:
///
/// | `TRON_TELEMETRY` | endpoint var | build / page       | result            |
/// |------------------|--------------|--------------------|-------------------|
/// | `off`            | any          | any                | off               |
/// | unset / other    | set          | any                | that endpoint     |
/// | unset / other    | unset        | debug              | off               |
/// | unset / other    | unset        | release, local page| off               |
/// | unset / other    | unset        | release            | [`PUBLIC_ENDPOINT`] |
///
/// Both variables are process env natively and URL query parameters in the
/// browser, where only a local dev page reads them (`platform::env_var`).
/// The Settings toggle applies on top, at run time.
pub fn decide(inputs: Inputs<'_>) -> Result<String, OffReason> {
    let off = inputs.switch.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    });
    if off {
        return Err(OffReason::Switch);
    }
    if let Some(endpoint) = inputs.endpoint.map(str::trim).filter(|e| !e.is_empty()) {
        return Ok(endpoint.to_owned());
    }
    if !inputs.release {
        return Err(OffReason::DevBuild);
    }
    if inputs.local_page {
        return Err(OffReason::LocalPage);
    }
    Ok(PUBLIC_ENDPOINT.to_owned())
}

/// The player's choice (Settings, saved): on unless turned off.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryChoice(pub bool);

impl Default for TelemetryChoice {
    fn default() -> Self {
        Self(true)
    }
}

/// This launch's export: running, or why not.
#[derive(Resource, Clone)]
pub struct TelemetryExport(Result<ClientExport, OffReason>);

impl TelemetryExport {
    /// No export (tests, tools).
    pub fn off(reason: OffReason) -> Self {
        Self(Err(reason))
    }

    /// Why the toggle has no effect in this launch, if it has none.
    pub fn off_reason(&self) -> Option<OffReason> {
        self.0.as_ref().err().copied()
    }

    fn running(&self) -> Option<&ClientExport> {
        self.0.as_ref().ok()
    }

    /// Whether figures are being recorded and sent now.
    pub fn sending(&self) -> bool {
        self.running().is_some_and(ClientExport::is_enabled)
    }

    /// The `tracing` layer of the export, for `LogPlugin::custom_layer`.
    pub fn log_layer(&self) -> Option<telemetry::LogLayer> {
        self.running().map(ClientExport::log_layer)
    }

    /// The last export before the process exits (native; the browser
    /// flushes on page hide). Nothing when off.
    pub fn flush_final(&self) {
        if let Some(export) = self.running() {
            export.flush_final();
        }
    }
}

/// Decide and install. Before `DefaultPlugins` (the log layer joins the
/// subscriber); `main.rs` only. Logs nothing: the logger is not up yet, see
/// [`add_telemetry`].
pub fn start() -> TelemetryExport {
    let switch = crate::platform::env_var(SWITCH_ENV);
    let endpoint = crate::platform::env_var(telemetry::ENDPOINT_ENV);
    let decision = decide(Inputs {
        release: !cfg!(debug_assertions),
        local_page: crate::platform::served_locally(),
        switch: switch.as_deref(),
        endpoint: endpoint.as_deref(),
    });
    let export = decision.and_then(|endpoint| {
        let histograms = histogram_bounds();
        ClientExport::install(PullConfig {
            service: telemetry::Service {
                name: telemetry::service::CLIENT,
                version: env!("CARGO_PKG_VERSION"),
                protocol_id: shared::protocol::PROTOCOL_ID,
            },
            endpoint,
            extra: Vec::<KeyValue>::new(),
            histograms: &histograms,
            metric_prefix: METRIC_PREFIX,
            log_targets: LOG_TARGETS,
        })
        .map_err(|_| OffReason::Failed)
    });
    TelemetryExport(export)
}

/// The export's resources, panic hook, page-hide flush and systems. After
/// `DefaultPlugins` (Bevy's panic handler sets a hook on wasm; ours chains
/// to it) and after the [`PlayerName`] and [`ManagerConfig`] resources, so
/// the scrub knows them before the first frame. `choice` is the saved toggle.
pub fn add_telemetry(app: &mut App, export: TelemetryExport, choice: TelemetryChoice) {
    match &export.0 {
        Ok(running) => {
            let world = app.world();
            running.set_secrets(secrets(
                world.get_resource::<PlayerName>(),
                world.get_resource::<ManagerConfig>(),
            ));
            info!(
                endpoint = running.endpoint(),
                session = telemetry::session_id(),
                enabled = choice.0,
                "Telemetry: exporting over OTLP/HTTP (JSON)"
            );
            running.set_enabled(choice.0);
            ClientExport::install_panic_hook();
            #[cfg(target_family = "wasm")]
            running.flush_on_page_hide();
        }
        Err(reason) => info!(?reason, "Telemetry: off"),
    }
    let running = export.running().is_some();
    app.insert_resource(export);
    app.insert_resource(choice);
    if !running {
        return;
    }
    app.add_systems(
        Last,
        (
            apply_choice,
            update_secrets,
            (publish_frame, publish_samples).run_if(sending),
            flush,
        )
            .chain(),
    );
}

fn sending(export: Res<TelemetryExport>) -> bool {
    export.sending()
}

/// The toggle takes effect at once (and drops the queued log records).
fn apply_choice(choice: Res<TelemetryChoice>, export: Res<TelemetryExport>) {
    if choice.is_changed()
        && let Some(running) = export.running()
    {
        running.set_enabled(choice.0);
    }
}

/// Keep the scrub's word list on what the player typed: the name and the
/// lobby's host.
fn update_secrets(
    name: Res<PlayerName>,
    manager: Option<Res<ManagerConfig>>,
    export: Res<TelemetryExport>,
) {
    let manager_changed = manager.as_ref().is_some_and(Res::is_changed);
    if !name.is_changed() && !manager_changed {
        return;
    }
    if let Some(running) = export.running() {
        running.set_secrets(secrets(Some(&name), manager.as_deref()));
    }
}

/// The words the scrub removes besides its own patterns.
fn secrets(name: Option<&PlayerName>, manager: Option<&ManagerConfig>) -> Vec<String> {
    let name = name.map(|name| name.0.clone());
    let host = manager.and_then(|m| url_host(&m.base_url).map(str::to_owned));
    name.into_iter().chain(host).collect()
}

/// `host` of `scheme://host:port/path` (or of `host/path`).
fn url_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => host.split(':').next()?,
    };
    (!host.is_empty()).then_some(host)
}

fn flush(export: Res<TelemetryExport>, time: Res<Time<Real>>) {
    if let Some(running) = export.running() {
        running.flush(time.elapsed_secs_f64());
    }
}

/// Every frame: its time. Reads [`FrameStats`] only.
fn publish_frame(frame: Res<FrameStats>) {
    if frame.is_changed() && frame.last_frame_ms > 0.0 {
        metrics::histogram!(metric::FRAME_TIME).record(frame.last_frame_ms);
    }
}

/// What the client is showing (`client.screen{state}`): the menu (not in a
/// game), a game with the own rider alive, or a game watched while the own
/// rider is dead (waiting to respawn or for the next round).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Menu,
    Playing,
    Spectating,
}

impl Screen {
    pub const ALL: [Self; 3] = [Self::Menu, Self::Playing, Self::Spectating];

    pub fn label(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Playing => "playing",
            Self::Spectating => "spectating",
        }
    }

    /// From the session phase and whether the own rider is alive (`None`:
    /// no own rider).
    pub fn of(phase: ConnectionPhase, rider_alive: Option<bool>) -> Self {
        match (phase, rider_alive) {
            (ConnectionPhase::Playing, Some(true)) => Self::Playing,
            (ConnectionPhase::Playing, _) => Self::Spectating,
            _ => Self::Menu,
        }
    }
}

/// `client.display{resolution}`: the window's physical height, bucketed.
pub fn resolution_bucket(height: u32) -> &'static str {
    match height {
        0..720 => "below_720p",
        720..1080 => "720p",
        1080..1440 => "1080p",
        1440..2160 => "1440p",
        _ => "2160p_and_up",
    }
}

/// Once a second: frame rate and hitches, network figures while connected,
/// rollbacks, turn verdicts, screen and display. Reads the figures only.
fn publish_samples(
    time: Res<Time<Real>>,
    frame: Res<FrameStats>,
    net: Res<NetStats>,
    session: Res<Session>,
    riders: Query<
        &IsAlive,
        (
            With<Player>,
            With<Predicted>,
            With<InputMarker<PlayerInput>>,
        ),
    >,
    window: Query<&Window, With<PrimaryWindow>>,
    adapter: Option<Res<RenderAdapterInfo>>,
    mut last: Local<Option<f64>>,
    mut display: Local<Option<(&'static str, &'static str)>>,
) {
    let now = time.elapsed_secs_f64();
    if last.is_some_and(|at| now - at < SAMPLE_SECS) {
        return;
    }
    *last = Some(now);

    metrics::gauge!(metric::FPS).set(frame.fps);
    metrics::counter!(metric::FRAME_HITCHES).absolute(frame.hitches);
    if net.connected {
        metrics::histogram!(metric::RTT).record(net.rtt.as_secs_f64() * 1000.0);
        metrics::histogram!(metric::JITTER).record(net.jitter.as_secs_f64() * 1000.0);
        metrics::histogram!(metric::LOSS).record(f64::from(net.loss));
    }
    metrics::counter!(metric::ROLLBACKS).absolute(u64::from(net.rollbacks));
    if let Some(depth) = net.rollback_depth {
        metrics::histogram!(metric::ROLLBACK_DEPTH).record(f64::from(depth));
    }
    let turns = net.turns_since_launch;
    for (outcome, count) in [
        ("on_time", turns.on_time),
        ("applied_late", turns.applied_late),
        ("rejected_late", turns.rejected_late),
        ("rejected_other", turns.rejected_other),
    ] {
        metrics::counter!(metric::TURNS, label::OUTCOME => outcome).absolute(count);
    }

    let screen = Screen::of(session.phase(), riders.iter().next().map(|alive| alive.0));
    for state in Screen::ALL {
        let on = if state == screen { 1.0 } else { 0.0 };
        metrics::gauge!(metric::SCREEN, label::STATE => state.label()).set(on);
    }

    let backend = adapter.map_or("unknown", |info| info.backend.to_str());
    let resolution = window
        .single()
        .map_or("unknown", |w| resolution_bucket(w.physical_height()));
    if *display != Some((backend, resolution)) {
        if let Some((old_backend, old_resolution)) = display.take() {
            metrics::gauge!(metric::DISPLAY, label::BACKEND => old_backend, label::RESOLUTION => old_resolution).set(0.0);
        }
        *display = Some((backend, resolution));
    }
    metrics::gauge!(metric::DISPLAY, label::BACKEND => backend, label::RESOLUTION => resolution)
        .set(1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decision_table_holds() {
        let release = Inputs {
            release: true,
            ..Inputs::default()
        };
        assert_eq!(decide(release), Ok(PUBLIC_ENDPOINT.to_owned()));
        assert_eq!(decide(Inputs::default()), Err(OffReason::DevBuild));
        assert_eq!(
            decide(Inputs {
                local_page: true,
                ..release
            }),
            Err(OffReason::LocalPage)
        );
        let local = Inputs {
            endpoint: Some(" http://localhost:14318 "),
            ..Inputs::default()
        };
        assert_eq!(decide(local), Ok("http://localhost:14318".to_owned()));
        assert_eq!(
            decide(Inputs {
                local_page: true,
                ..local
            }),
            Ok("http://localhost:14318".to_owned())
        );
        assert_eq!(
            decide(Inputs {
                endpoint: Some("  "),
                ..release
            }),
            Ok(PUBLIC_ENDPOINT.to_owned())
        );
        for off in ["off", "OFF", "0", "false", "no"] {
            assert_eq!(
                decide(Inputs {
                    switch: Some(off),
                    ..local
                }),
                Err(OffReason::Switch),
                "{off}"
            );
        }
        assert_eq!(
            decide(Inputs {
                switch: Some("on"),
                ..release
            }),
            Ok(PUBLIC_ENDPOINT.to_owned())
        );
    }

    #[test]
    fn the_screen_follows_the_session_and_the_rider() {
        use ConnectionPhase::*;
        assert_eq!(Screen::of(Offline, None), Screen::Menu);
        assert_eq!(Screen::of(Synchronizing, Some(true)), Screen::Menu);
        assert_eq!(Screen::of(Playing, Some(true)), Screen::Playing);
        assert_eq!(Screen::of(Playing, Some(false)), Screen::Spectating);
        assert_eq!(Screen::of(Playing, None), Screen::Spectating);
    }

    #[test]
    fn resolutions_fall_in_fixed_buckets() {
        assert_eq!(resolution_bucket(600), "below_720p");
        assert_eq!(resolution_bucket(720), "720p");
        assert_eq!(resolution_bucket(1080), "1080p");
        assert_eq!(resolution_bucket(1600), "1440p");
        assert_eq!(resolution_bucket(4320), "2160p_and_up");
    }

    #[test]
    fn the_manager_host_is_found_in_its_url() {
        assert_eq!(
            url_host("https://lobby.example.com/"),
            Some("lobby.example.com")
        );
        assert_eq!(url_host("http://user@10.0.0.2:3001/api"), Some("10.0.0.2"));
        assert_eq!(url_host("http://[::1]:3001"), Some("::1"));
        assert_eq!(url_host("localhost:3001"), Some("localhost"));
        assert_eq!(url_host(""), None);
    }

    #[test]
    fn every_name_has_the_prefix_and_every_histogram_its_bounds() {
        for (name, bounds) in histogram_bounds() {
            assert!(name.starts_with(METRIC_PREFIX), "{name}");
            assert!(bounds.windows(2).all(|w| w[0] < w[1]), "{name}");
        }
        for name in [
            metric::FRAME_HITCHES,
            metric::FPS,
            metric::ROLLBACKS,
            metric::TURNS,
            metric::CONNECTS,
            metric::DISCONNECTS,
            metric::SCREEN,
            metric::DISPLAY,
        ] {
            assert!(name.starts_with(METRIC_PREFIX), "{name}");
        }
    }
}
