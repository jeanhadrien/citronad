//! Connection lifecycle independent of menu presentation and server discovery.
//!
//! The lifecycle is an explicit state machine ([`State`]): every phase carries
//! only the data that is valid in it, and each teardown system acts in exactly
//! one phase, so no system ordering can skip a step:
//!
//! ```text
//! Dialing -> Handshaking -> Synchronizing <-> Playing
//!    |            \               |              /
//!    |             `----- disconnect() --------'
//!    |                        v
//!    |                    Leaving --send_leave--> Unlinking --unlink_session--> Draining
//!    `---- disconnect() (nothing sent yet) -------^                                |
//!                                                        Offline <--finish_disconnect
//! ```
//!
//! The tick rate is the one room value a client cannot take from the
//! replicated Arena: it must be set before the link. A server at another rate
//! refuses the hello with its rate; the client tears down, switches to that
//! rate (`set_tick_rate`) and dials again (`Session::rejoin`).

use std::net::SocketAddr;
use std::time::Duration;

use bevy::platform::time::Instant;
use bevy::prelude::*;
use lightyear::interpolation::timeline::InterpolationConfig;
use lightyear::prelude::client::{Connect, Disconnect, InputDelayConfig, RawClient};
use lightyear::prelude::input::native::NativeBuffer;
use lightyear::prelude::*;
use shared::protocol::{
    HelloReply, JoinRejection, PROTOCOL_ID, SESSION_HEARTBEAT_SECS, SESSION_TIMEOUT_SECS,
    SessionChannel, SessionHello, SessionReply, SessionRequest, SessionTicket, rate_of_session_id,
    sanitize_name,
};

use crate::input::{InputLifecycle, PendingInput, RespawnUi, TurnAckState, TurnOutbox, TurnSeq};
pub use client_core::play::ConnectionPhase;
use client_core::play::{PlaySet, SessionSnapshot, StopLocalGame};
use client_core::settings::PlayerName;
use tracing::{info, warn};

const CONNECT_TIMEOUT_SECS: f64 = 10.0;
/// Longest a quit waits for the leave to flush before exiting anyway.
const QUIT_GRACE_SECS: f64 = 2.0;
/// Pause between auto-connect attempts, so a server that is still starting
/// up is picked up without hammering it.
const AUTOCONNECT_RETRY_SECS: f64 = 1.5;
/// Multiplier on measured jitter added to Lightyear's input timeline sync margin
/// (3σ for strict TIME-3 compliance).
const INPUT_JITTER_MULTIPLE: u16 = 3;
/// Base fixed margin (in ticks) added to the input timeline sync margin at ≥120 fps.
const INPUT_JITTER_MARGIN: f32 = 0.1;
/// Deadband (in ticks) before Lightyear slews the input timeline.
const INPUT_ERROR_MARGIN: f32 = 0.35;
/// Multiplier on measured jitter added to Lightyear's interpolation timeline sync
/// margin (2σ: an occasional interp clamp costs no rollback).
const INTERP_JITTER_MULTIPLE: u16 = 2;
/// Fixed margin (in ticks) added to the interpolation timeline sync margin.
const INTERP_JITTER_MARGIN: f32 = 0.1;
/// Deadband (in ticks) before Lightyear slews the interpolation timeline.
const INTERP_ERROR_MARGIN: f32 = 0.35;
/// Extra delay (in ticks) of the interpolation timeline on top of `RTT / 2` and
/// the sync jitter margin; together with `INTERP_JITTER_MARGIN` this keeps
/// ~1.1 ticks of static buffer so the next snapshot arrives before clamping.
const INTERPOLATION_MARGIN: f32 = 1.0;
/// Input delay (in ticks) applied whatever the ping.
const MINIMUM_INPUT_DELAY_TICKS: u16 = 0;
/// Ping (in ticks) covered by input delay before any is covered by prediction.
const MAXIMUM_INPUT_DELAY_BEFORE_PREDICTION: u16 = 0;
/// Ping (in ticks) covered by prediction after that; the rest becomes more
/// input delay. Covers ~150 ms RTT even during initial inflated join RTTVAR.
/// 0 is lockstep: no prediction, all of the ping is input delay.
const MAXIMUM_PREDICTED_TICKS: u16 = 32;
/// Cap on extra input jitter margin (ticks) added for frame rates slower than
/// the tick rate.
const MAX_FRAME_SLACK_TICKS: f32 = 2.0;
/// Quantization step (ticks) for frame-batching slack so `InputTimelineConfig`
/// is not re-inserted on minor frame-time noise.
const FRAME_SLACK_STEP: f32 = 0.25;
/// Hysteresis (ticks) required before changing quantized frame-batching slack
/// (`STEP / 2 < HYSTERESIS < STEP`).
const FRAME_SLACK_HYSTERESIS: f32 = 0.15;
/// Per-frame EWMA weight for smoothing frame time when computing input slack.
const FRAME_SLACK_ALPHA: f64 = 0.06;
/// Deepest rollback the client runs (~833 ms at 120 Hz; Lightyear's own
/// default of 20 aborts the corrections of late turns on a high-RTT link).
/// Also the most any of the input delay figures can be.
pub const MAX_ROLLBACK_TICKS: u16 = 100;

/// The client's session timings, as a resource so the workbench can edit them.
/// Read where each is used, so a change applies at its next use.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct SessionParams {
    #[reflect(@1.0..=60.0)]
    pub connect_timeout_secs: f64,
    #[reflect(@0.0..=10.0)]
    pub quit_grace_secs: f64,
    #[reflect(@0.1..=10.0)]
    pub autoconnect_retry_secs: f64,
    #[reflect(@0.0..=10.0)]
    pub input_jitter_multiple: u16,
    #[reflect(@0.0..=5.0)]
    pub input_jitter_margin: f32,
    #[reflect(@0.05..=5.0)]
    pub input_error_margin: f32,
    #[reflect(@0.0..=10.0)]
    pub interp_jitter_multiple: u16,
    #[reflect(@0.0..=5.0)]
    pub interp_jitter_margin: f32,
    #[reflect(@0.05..=5.0)]
    pub interp_error_margin: f32,
    #[reflect(@0.0..=5.0)]
    pub interpolation_margin: f32,
    #[reflect(@0.0..=20.0)]
    pub minimum_input_delay_ticks: u16,
    #[reflect(@0.0..=20.0)]
    pub maximum_input_delay_before_prediction: u16,
    #[reflect(@0.0..=100.0)]
    pub maximum_predicted_ticks: u16,
}

impl Default for SessionParams {
    fn default() -> Self {
        SessionParams {
            connect_timeout_secs: CONNECT_TIMEOUT_SECS,
            quit_grace_secs: QUIT_GRACE_SECS,
            autoconnect_retry_secs: AUTOCONNECT_RETRY_SECS,
            input_jitter_multiple: INPUT_JITTER_MULTIPLE,
            input_jitter_margin: INPUT_JITTER_MARGIN,
            input_error_margin: INPUT_ERROR_MARGIN,
            interp_jitter_multiple: INTERP_JITTER_MULTIPLE,
            interp_jitter_margin: INTERP_JITTER_MARGIN,
            interp_error_margin: INTERP_ERROR_MARGIN,
            interpolation_margin: INTERPOLATION_MARGIN,
            minimum_input_delay_ticks: MINIMUM_INPUT_DELAY_TICKS,
            maximum_input_delay_before_prediction: MAXIMUM_INPUT_DELAY_BEFORE_PREDICTION,
            maximum_predicted_ticks: MAXIMUM_PREDICTED_TICKS,
        }
    }
}

impl SessionParams {
    fn input_sync(&self, extra_jitter_margin: f32) -> SyncConfig {
        sync_config(
            self.input_jitter_multiple,
            self.input_jitter_margin + extra_jitter_margin,
            self.input_error_margin,
        )
    }

    fn interp_sync(&self) -> SyncConfig {
        sync_config(
            self.interp_jitter_multiple,
            self.interp_jitter_margin,
            self.interp_error_margin,
        )
    }

    /// The local clock's config. The workbench does not check typed values:
    /// Lightyear panics on a minimum above the maximum and adds the two
    /// others as `u16`, so both are bounded here.
    fn input_timeline(&self, extra_jitter_margin: f32) -> InputTimelineConfig {
        let bounded = |ticks: u16| ticks.min(MAX_ROLLBACK_TICKS);
        let minimum = bounded(self.minimum_input_delay_ticks);
        InputTimelineConfig::default()
            .with_input_delay(InputDelayConfig {
                minimum_input_delay_ticks: minimum,
                maximum_input_delay_before_prediction: bounded(
                    self.maximum_input_delay_before_prediction,
                )
                .max(minimum),
                maximum_predicted_ticks: bounded(self.maximum_predicted_ticks),
            })
            .with_sync_config(self.input_sync(extra_jitter_margin))
    }
}

fn sync_config(jitter_multiple: u16, jitter_margin: f32, error_margin: f32) -> SyncConfig {
    let non_neg = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    SyncConfig {
        jitter_multiple: jitter_multiple.min(u16::from(u8::MAX)) as u8,
        jitter_margin: non_neg(jitter_margin),
        error_margin: non_neg(error_margin),
        ..SyncConfig::default()
    }
}

/// Smoothed, quantized extra input jitter margin (in ticks) compensating for
/// frame rates slower than the simulation tick rate (e.g. 60 fps at 120 Hz
/// batches two ticks into one send, adding ~1 tick of send delay).
#[derive(Debug, Default)]
struct FrameSlack {
    smoothed_secs: Option<f64>,
    applied: f32,
}

impl FrameSlack {
    /// Feed one frame-time sample (seconds) at `tick_secs`, returning `true`
    /// only when the quantized slack changed.
    fn observe(&mut self, sample_secs: f64, tick_secs: f64) -> bool {
        if !sample_secs.is_finite() || sample_secs <= 0.0 || tick_secs <= 0.0 {
            return false;
        }
        // Any frame longer than `(1 + MAX_FRAME_SLACK_TICKS) * tick_secs` already
        // saturates the cap; clamping before smoothing prevents a single hitch
        // from pulling a fast client into a higher slack bucket.
        let clamped = sample_secs.min(tick_secs * (1.0 + f64::from(MAX_FRAME_SLACK_TICKS)));
        let smoothed = match self.smoothed_secs {
            Some(prev) => prev + FRAME_SLACK_ALPHA * (clamped - prev),
            None => clamped,
        };
        self.smoothed_secs = Some(smoothed);
        let raw = (((smoothed - tick_secs).max(0.0) / tick_secs) as f32).min(MAX_FRAME_SLACK_TICKS);
        if (raw - self.applied).abs() < FRAME_SLACK_HYSTERESIS {
            return false;
        }
        let next =
            ((raw / FRAME_SLACK_STEP).round() * FRAME_SLACK_STEP).clamp(0.0, MAX_FRAME_SLACK_TICKS);
        if (next - self.applied).abs() <= f32::EPSILON {
            return false;
        }
        self.applied = next;
        true
    }
}

pub const IDLE_STATUS: &str = "Not connected. Browse servers or start a local one.";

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

/// Triggered when a connection attempt ends (admitted, or failed before admission).
#[derive(Event, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectEnded {
    pub result: ConnectResult,
}

/// Triggered when the server admits this client, carrying seconds since dialing.
#[derive(Event, Clone, Copy, Debug, PartialEq)]
pub struct SessionAdmitted {
    pub secs: f64,
}

/// Triggered when an admitted session ends, carrying the reason and duration.
#[derive(Event, Clone, Copy, Debug, PartialEq)]
pub struct SessionEnded {
    pub reason: DisconnectReason,
    pub length: Duration,
}

/// Queued lifecycle events emitted by [`flush_session_events`] so callers of
/// `Session::disconnect` / `request_quit` do not need `&mut Commands`.
#[derive(Clone, Copy, Debug)]
enum PendingEvent {
    ConnectEnded(ConnectEnded),
    SessionAdmitted(SessionAdmitted),
    SessionEnded(SessionEnded),
}

/// The live transport link to one server.
#[derive(Debug)]
struct Link {
    client: Entity,
    address: SocketAddr,
    /// When the last heartbeat went out.
    last_send: Option<f64>,
    /// The name the server admitted us under. Admission can arrive before or
    /// after the first heartbeat reply, so it lives on the link, not a phase.
    admitted_name: Option<String>,
    /// When the server admitted us (the session length counts from here).
    admitted_at: Option<Instant>,
}

/// Why a session (or an attempt at one) ended, for the connect and
/// disconnect counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    /// The player left, cancelled or quit (or the app stopped its server).
    Left,
    /// The transport failed or the link entity vanished.
    Failed,
    /// No answer in time (connect deadline or lost contact).
    TimedOut,
    /// The server refused the hello.
    Rejected,
}

impl Ending {
    /// The connect outcome of an attempt that ended before admission.
    fn connect_result(self) -> ConnectResult {
        match self {
            Self::Left => ConnectResult::Cancelled,
            Self::Failed => ConnectResult::Failed,
            Self::TimedOut => ConnectResult::TimedOut,
            Self::Rejected => ConnectResult::Rejected,
        }
    }

    /// The reason of an admitted session's end.
    fn disconnect_reason(self) -> DisconnectReason {
        match self {
            Self::Left => DisconnectReason::Left,
            Self::TimedOut => DisconnectReason::TimedOut,
            Self::Failed | Self::Rejected => DisconnectReason::Failed,
        }
    }
}

/// The connection state machine. `since` is the start of the connect deadline.
#[derive(Debug)]
enum State {
    Offline {
        /// Why the server refused the last join, kept until the next connect
        /// so automatic reconnecting can tell a refusal from a dropped link.
        refusal: Option<JoinRejection>,
    },
    /// Link requested, hello not sent yet. The only phase that sends a join
    /// ticket (`Session::redial` keeps a copy until the hello is answered).
    Dialing {
        link: Link,
        since: f64,
        ticket: Option<Vec<u8>>,
    },
    /// Hello sent, no heartbeat reply yet.
    Handshaking {
        link: Link,
        since: f64,
    },
    /// The server answers; waiting for admission, clock, arena and rider.
    Synchronizing {
        link: Link,
        since: f64,
        last_reply: f64,
    },
    Playing {
        link: Link,
        last_reply: f64,
    },
    /// Disconnect requested: [`send_leave`] queues the Leave.
    Leaving {
        link: Link,
        refusal: Option<JoinRejection>,
    },
    /// Leave queued (or nothing to leave): [`unlink_session`] closes the link.
    Unlinking {
        entity: Entity,
        refusal: Option<JoinRejection>,
    },
    /// Link closing: [`finish_disconnect`] waits for it and the replicas to go.
    Draining {
        entity: Entity,
        refusal: Option<JoinRejection>,
    },
}

impl Default for State {
    fn default() -> Self {
        Self::Offline { refusal: None }
    }
}

impl State {
    fn link(&self) -> Option<&Link> {
        match self {
            Self::Dialing { link, .. }
            | Self::Handshaking { link, .. }
            | Self::Synchronizing { link, .. }
            | Self::Playing { link, .. }
            | Self::Leaving { link, .. } => Some(link),
            _ => None,
        }
    }

    fn link_mut(&mut self) -> Option<&mut Link> {
        match self {
            Self::Dialing { link, .. }
            | Self::Handshaking { link, .. }
            | Self::Synchronizing { link, .. }
            | Self::Playing { link, .. }
            | Self::Leaving { link, .. } => Some(link),
            _ => None,
        }
    }

    fn refusal(&self) -> Option<JoinRejection> {
        match self {
            Self::Offline { refusal }
            | Self::Leaving { refusal, .. }
            | Self::Unlinking { refusal, .. }
            | Self::Draining { refusal, .. } => *refusal,
            _ => None,
        }
    }
}

#[derive(Resource)]
pub struct Session {
    pub status: String,
    /// Protocol advertised in the hello (a field so tests can fake a stale build).
    pub protocol: u32,
    /// Name requested in the hello; see [`Session::name`] for the admitted one.
    name: String,
    /// Set by Quit: exit once the session is torn down (or the grace expires).
    /// Survives `connect`, and once set no new connection may start.
    quit_requested_at: Option<f64>,
    /// An admitted session ended for a reason other than the player's (audio's "lost" cue).
    lost: bool,
    state: State,
    /// How to dial the current join again, until its hello is answered.
    redial: Option<Redial>,
    /// The server refused the hello for its tick rate alone: once offline,
    /// switch to that rate and dial again.
    rejoin: Option<(f64, Redial)>,
    /// Lifecycle events waiting to be triggered for observers (telemetry).
    pending_events: Vec<PendingEvent>,
}

/// What a join needs to be dialed again.
#[derive(Debug)]
struct Redial {
    endpoint: Endpoint,
    name: String,
    /// Still valid: a server checks the build and the rate before the ticket.
    ticket: Option<Vec<u8>>,
}

impl Session {
    pub fn lost(&self) -> bool {
        self.lost
    }

    /// Advertise the session id of a client running at `hz` in the hello.
    pub fn set_rate(&mut self, hz: f64) {
        self.protocol = shared::protocol::session_protocol_id(hz);
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            status: IDLE_STATUS.into(),
            protocol: PROTOCOL_ID,
            name: shared::protocol::DEFAULT_NAME.into(),
            quit_requested_at: None,
            lost: false,
            state: State::default(),
            redial: None,
            rejoin: None,
            pending_events: Vec::new(),
        }
    }
}

/// Where to dial a server: its address plus, for WebTransport, the SHA-256
/// digest (lowercase hex) of the self-signed certificate the browser pins.
/// Native UDP ignores the digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub addr: SocketAddr,
    pub cert_digest: Option<String>,
}

impl From<SocketAddr> for Endpoint {
    fn from(addr: SocketAddr) -> Self {
        Self {
            addr,
            cert_digest: None,
        }
    }
}

/// The link's IO component: raw UDP natively, WebTransport in the browser.
#[cfg(not(target_family = "wasm"))]
fn transport_io(_cert_digest: Option<String>) -> impl Bundle {
    (
        UdpIo::default(),
        LocalAddr(SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0))),
    )
}

/// The browser trusts the server's self-signed certificate by its SHA-256
/// digest (hex); an empty digest falls back to CA validation.
#[cfg(target_family = "wasm")]
fn transport_io(cert_digest: Option<String>) -> impl Bundle {
    (
        lightyear::webtransport::client::WebTransportClientIo {
            certificate_digest: cert_digest.unwrap_or_default(),
            target: None,
        },
        lightyear::prelude::Link::default()
            .with_mtu(lightyear::prelude::LinkMtu::new(shared::protocol::WEB_MTU)),
        // RawClient reads LocalAddr when the link comes up; WebTransport only
        // sets it later, so a placeholder must exist from the start.
        LocalAddr(SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0))),
    )
}

impl Session {
    /// Start connecting to `endpoint` (a bare `SocketAddr` works too) over the
    /// build's transport: UDP natively, WebTransport in the browser. Joins as
    /// `name` (the server has the final say on it). Does nothing while a
    /// session exists or a quit is pending.
    pub fn connect(
        &mut self,
        endpoint: impl Into<Endpoint>,
        name: &str,
        now: f64,
        commands: &mut Commands,
    ) {
        self.dial(endpoint.into(), name, None, now, commands);
    }

    /// [`Session::connect`] to a ranked server: `ticket` goes out right before
    /// the hello. Tickets are single-use, so a reconnect needs a fresh one.
    pub fn connect_with_ticket(
        &mut self,
        endpoint: impl Into<Endpoint>,
        name: &str,
        ticket: Vec<u8>,
        now: f64,
        commands: &mut Commands,
    ) {
        self.dial(endpoint.into(), name, Some(ticket), now, commands);
    }

    fn dial(
        &mut self,
        endpoint: Endpoint,
        name: &str,
        ticket: Option<Vec<u8>>,
        now: f64,
        commands: &mut Commands,
    ) {
        if !self.can_start() {
            return;
        }
        let redial = Redial {
            endpoint: endpoint.clone(),
            name: name.to_owned(),
            ticket: ticket.clone(),
        };
        let Endpoint {
            addr: address,
            cert_digest,
        } = endpoint;
        self.start(
            address,
            (transport_io(cert_digest), PeerAddr(address)),
            name,
            ticket,
            now,
            commands,
        );
        self.redial = Some(redial);
    }

    /// [`Session::connect`] over another transport: `io` is the link's IO
    /// bundle (it must include `PeerAddr(address)`), e.g. WebTransport.
    pub fn connect_with(
        &mut self,
        address: SocketAddr,
        io: impl Bundle,
        name: &str,
        now: f64,
        commands: &mut Commands,
    ) {
        self.start(address, io, name, None, now, commands);
    }

    /// Whether a new connection may start: fully offline and no quit pending.
    fn can_start(&self) -> bool {
        matches!(self.state, State::Offline { .. }) && self.quit_requested_at.is_none()
    }

    /// Spawn the link and enter `Dialing`. The ticket is only kept if this
    /// call really starts a connection.
    fn start(
        &mut self,
        address: SocketAddr,
        io: impl Bundle,
        name: &str,
        ticket: Option<Vec<u8>>,
        now: f64,
        commands: &mut Commands,
    ) {
        if !self.can_start() {
            return;
        }
        // The live values follow in `apply_sync_params`.
        let params = SessionParams::default();
        commands.insert_resource(PredictionManager {
            rollback_policy: lightyear::prediction::manager::RollbackPolicy {
                max_rollback_ticks: MAX_ROLLBACK_TICKS,
                ..Default::default()
            },
            ..PredictionManager::default()
        });
        commands.insert_resource(params.input_timeline(0.0));
        commands.insert_resource(InterpolationConfig {
            sync: params.interp_sync(),
            ..InterpolationConfig::default()
        });
        let client = commands.spawn((RawClient, ReplicationReceiver, io)).id();
        self.status = format!("Connecting to {address}...");
        self.name = name.to_owned();
        self.lost = false;
        self.redial = None;
        self.state = State::Dialing {
            link: Link {
                client,
                address,
                last_send: None,
                admitted_name: None,
                admitted_at: None,
            },
            since: now,
            ticket,
        };
        // One game at a time: a local game ends before the session's rider
        // arrives. A practice played while queued for ranked ends here
        // (menu spec MAIN-23).
        commands.trigger(StopLocalGame);
        info!(?client, %address, "Connecting to server");
        // Connect already triggers LinkStart in Lightyear.
        commands.trigger(Connect { entity: client });
    }

    pub fn phase(&self) -> ConnectionPhase {
        match self.state {
            State::Offline { .. } => ConnectionPhase::Offline,
            State::Dialing { .. } | State::Handshaking { .. } => ConnectionPhase::Connecting,
            State::Synchronizing { .. } => ConnectionPhase::Synchronizing,
            State::Playing { .. } => ConnectionPhase::Playing,
            State::Leaving { .. } | State::Unlinking { .. } | State::Draining { .. } => {
                ConnectionPhase::Disconnecting
            }
        }
    }

    /// The player's name: the server's final choice while a link exists and has
    /// been admitted, else the one requested. Once teardown starts
    /// (`Unlinking`, `Draining`, `Offline`) the link data is gone, so this falls
    /// back to the requested name.
    pub fn name(&self) -> &str {
        self.state
            .link()
            .and_then(|link| link.admitted_name.as_deref())
            .unwrap_or(&self.name)
    }

    /// Begin tearing the session down. A session that never sent its hello
    /// has nothing to leave and goes straight to unlinking; any later one
    /// goes through `Leaving`, so the server is always told, whatever order
    /// the teardown systems run in.
    pub fn disconnect(&mut self, status: impl Into<String>) {
        self.leave(status.into(), None, Ending::Left);
    }

    /// [`Session::disconnect`] because the server refused the hello; the
    /// refusal outlives the teardown (see [`Session::join_rejected`]). A
    /// server at another tick rate is joined again at its rate instead, once:
    /// the next refusal finds this client at that rate already.
    fn disconnect_refused(&mut self, reason: JoinRejection) {
        if let JoinRejection::VersionMismatch { server } = reason
            && let Some(hz) = rate_of_session_id(server)
            && rate_of_session_id(self.protocol).is_some_and(|own| own != hz)
            && let Some(redial) = self.redial.take()
        {
            info!(
                hz,
                "The server runs at another tick rate; joining again at it"
            );
            let status = format!("Connecting to {}...", redial.endpoint.addr);
            self.rejoin = Some((f64::from(hz), redial));
            self.leave(status, None, Ending::Left);
            return;
        }
        let text = reason.describe(self.protocol);
        self.leave(text, Some(reason), Ending::Rejected);
    }

    /// [`Session::disconnect`] for a reason other than the player's.
    fn disconnect_because(&mut self, status: impl Into<String>, ending: Ending) {
        self.leave(status.into(), None, ending);
    }

    fn leave(&mut self, status: String, refusal: Option<JoinRejection>, ending: Ending) {
        self.redial = None;
        // An automatic tick-rate rejoin is transparent: emit no connect-ended
        // event (no UI refusal alert, no false telemetry refusal).
        if let Some(link) = self.state.link()
            && !matches!(self.state, State::Leaving { .. })
            && self.rejoin.is_none()
        {
            match link.admitted_at {
                Some(at) => {
                    self.lost = ending != Ending::Left;
                    self.pending_events
                        .push(PendingEvent::SessionEnded(SessionEnded {
                            reason: ending.disconnect_reason(),
                            length: at.elapsed(),
                        }));
                }
                None => {
                    self.pending_events
                        .push(PendingEvent::ConnectEnded(ConnectEnded {
                            result: ending.connect_result(),
                        }));
                }
            }
        }
        self.state = match std::mem::take(&mut self.state) {
            State::Dialing { link, .. } => State::Unlinking {
                entity: link.client,
                refusal,
            },
            State::Handshaking { link, .. }
            | State::Synchronizing { link, .. }
            | State::Playing { link, .. } => State::Leaving { link, refusal },
            // Offline or already tearing down: keep the teardown going, but
            // do not lose a refusal that arrives late (it stops auto-connect).
            mut other => {
                if let State::Leaving { refusal: slot, .. }
                | State::Unlinking { refusal: slot, .. }
                | State::Draining { refusal: slot, .. } = &mut other
                {
                    *slot = slot.or(refusal);
                }
                self.state = other;
                return;
            }
        };
        self.status = status;
        info!(reason = %self.status, "Disconnecting session");
    }

    /// Leave the server (if connected) and exit the app once cleanup is done.
    pub fn request_quit(&mut self, now: f64) {
        self.quit_requested_at.get_or_insert(now);
        self.disconnect("Quitting...");
    }

    pub fn quit_requested(&self) -> bool {
        self.quit_requested_at.is_some()
    }

    /// Whether the server refused this session's hello (version, capacity).
    pub fn join_rejected(&self) -> bool {
        self.state.refusal().is_some()
    }

    /// The client entity while the link is live (the phases `monitor_connection` watches).
    fn live_client(&self) -> Option<Entity> {
        self.state
            .link()
            .filter(|_| !matches!(self.state, State::Leaving { .. }))
            .map(|link| link.client)
    }

    /// The client entity once the hello has been queued on it (any phase from
    /// `Handshaking` to `Playing`); what `send_look` keys on.
    pub(crate) fn hello_link(&self) -> Option<Entity> {
        match &self.state {
            State::Handshaking { link, .. }
            | State::Synchronizing { link, .. }
            | State::Playing { link, .. } => Some(link.client),
            _ => None,
        }
    }

    fn is_dialing(&self) -> bool {
        matches!(self.state, State::Dialing { .. })
    }

    /// Whether a heartbeat should go out at `now`: one per interval, and never
    /// while dialing, since a heartbeat ahead of the hello would bind the
    /// server's nonce for a link that then has no Leave to send (see
    /// [`Session::leave`]).
    fn heartbeat_due(&self, now: f64) -> bool {
        !self.is_dialing()
            && self.state.link().is_some_and(|link| {
                link.last_send
                    .is_none_or(|last| now - last >= SESSION_HEARTBEAT_SECS)
            })
    }

    fn heartbeat_sent(&mut self, now: f64) {
        if let Some(link) = self.state.link_mut() {
            link.last_send = Some(now);
        }
    }

    /// Whether the session is past the handshake but not yet (or no longer)
    /// proven ready, so readiness must be re-checked every frame.
    fn awaits_readiness(&self) -> bool {
        matches!(
            self.phase(),
            ConnectionPhase::Synchronizing | ConnectionPhase::Playing
        )
    }

    /// Dialing -> Handshaking once the hello is queued; hands out the join
    /// ticket, which goes out right before the hello and is never kept after.
    fn hello_sent(&mut self) -> Option<Vec<u8>> {
        match std::mem::take(&mut self.state) {
            State::Dialing {
                link,
                since,
                ticket,
            } => {
                self.state = State::Handshaking { link, since };
                ticket
            }
            other => {
                self.state = other;
                None
            }
        }
    }

    /// The server accepted the hello and chose `name` (at `now`).
    fn admit(&mut self, name: String, now: f64) {
        self.redial = None;
        let since = match &self.state {
            State::Dialing { since, .. }
            | State::Handshaking { since, .. }
            | State::Synchronizing { since, .. } => Some(*since),
            _ => None,
        };
        let mut emitted = Vec::new();
        if let Some(link) = self.state.link_mut() {
            if link.admitted_at.is_none() {
                emitted.push(PendingEvent::ConnectEnded(ConnectEnded {
                    result: ConnectResult::Admitted,
                }));
                if let Some(since) = since {
                    emitted.push(PendingEvent::SessionAdmitted(SessionAdmitted {
                        secs: now - since,
                    }));
                }
                link.admitted_at = Some(Instant::now());
            }
            link.admitted_name = Some(name);
        }
        self.pending_events.extend(emitted);
    }

    fn admitted(&self) -> bool {
        self.state
            .link()
            .is_some_and(|link| link.admitted_name.is_some())
    }

    /// A heartbeat reply arrived: the first one leaves `Handshaking`.
    fn note_reply(&mut self, now: f64) {
        self.state = match std::mem::take(&mut self.state) {
            State::Handshaking { link, since } => {
                info!(entity = ?link.client, "Server heartbeat confirmed");
                State::Synchronizing {
                    link,
                    since,
                    last_reply: now,
                }
            }
            State::Synchronizing { link, since, .. } => State::Synchronizing {
                link,
                since,
                last_reply: now,
            },
            State::Playing { link, .. } => State::Playing {
                link,
                last_reply: now,
            },
            other => other,
        };
    }

    /// Synchronizing -> Playing. Returns whether the phase changed.
    fn enter_playing(&mut self) -> bool {
        match std::mem::take(&mut self.state) {
            State::Synchronizing {
                link, last_reply, ..
            } => {
                self.state = State::Playing { link, last_reply };
                true
            }
            other => {
                self.state = other;
                false
            }
        }
    }

    /// Playing -> Synchronizing after a hiccup, with a fresh connect deadline
    /// (the old one started long ago and would expire at once).
    fn lose_sync(&mut self, now: f64) {
        self.state = match std::mem::take(&mut self.state) {
            State::Playing { link, last_reply } => State::Synchronizing {
                link,
                since: now,
                last_reply,
            },
            other => other,
        };
    }

    /// Why the session should be given up on at `now`, if it should.
    fn timed_out(&self, now: f64, connect_timeout_secs: f64) -> Option<String> {
        let (link, since, last_reply) = match &self.state {
            State::Dialing { link, since, .. } | State::Handshaking { link, since } => {
                (link, Some(*since), None)
            }
            State::Synchronizing {
                link,
                since,
                last_reply,
            } => (link, Some(*since), Some(*last_reply)),
            State::Playing { link, last_reply } => (link, None, Some(*last_reply)),
            _ => return None,
        };
        let target = link.address;
        if last_reply.is_some_and(|last| now - last >= SESSION_TIMEOUT_SECS) {
            Some(format!(
                "Lost contact with {target}. Check the server and retry."
            ))
        } else if since.is_some_and(|since| now - since >= connect_timeout_secs) {
            Some(format!(
                "No response from {target} (timed out). Is the server running and reachable?"
            ))
        } else {
            None
        }
    }

    /// Test fixture: jump straight to `phase` with a placeholder link.
    pub fn force_phase(&mut self, phase: ConnectionPhase) {
        let link = || Link {
            client: Entity::PLACEHOLDER,
            address: SocketAddr::from(([127, 0, 0, 1], 5000)),
            last_send: None,
            admitted_name: None,
            admitted_at: None,
        };
        self.state = match phase {
            ConnectionPhase::Offline => State::default(),
            ConnectionPhase::Connecting => State::Dialing {
                link: link(),
                since: 0.0,
                ticket: None,
            },
            ConnectionPhase::Synchronizing => State::Synchronizing {
                link: link(),
                since: 0.0,
                last_reply: 0.0,
            },
            ConnectionPhase::Playing => State::Playing {
                link: link(),
                last_reply: 0.0,
            },
            ConnectionPhase::Disconnecting => State::Unlinking {
                entity: Entity::PLACEHOLDER,
                refusal: None,
            },
        };
    }

    /// Test fixture: the join ticket held while dialing.
    #[cfg(test)]
    fn ticket(&self) -> Option<&[u8]> {
        match &self.state {
            State::Dialing { ticket, .. } => ticket.as_deref(),
            _ => None,
        }
    }
}

/// Registers the connection lifecycle systems and their ordering. The real
/// client and the nettest client both call this, so the ordering constraints
/// live (and are tested) in one place. Each caller adds its own UI pass
/// (`menu_controls`, `chat_controls`) `.after(monitor_connection)` and
/// `.before(input::buffer_keyboard_input)`.
pub fn add_lifecycle_systems(app: &mut App) {
    // `Look` keeps a value inserted earlier (the configured one).
    app.init_resource::<crate::look::Look>();
    app.init_resource::<crate::look::LookSync>();
    app.init_resource::<crate::look::LookParams>();
    app.init_resource::<SessionParams>();
    app.init_resource::<SessionSnapshot>();
    // The hello carries the session's rate; the app's `TickRate` was set by
    // `add_network` (absent in a few unit tests: the compiled rate).
    let hz = app
        .world()
        .get_resource::<shared::TickRate>()
        .map_or(shared::TICK_HZ, |rate| rate.hz());
    app.init_resource::<Session>();
    app.world_mut().resource_mut::<Session>().set_rate(hz);
    crate::stats::add_server_figures(app);
    // Frame start: raw input is read, the monitor then sees this frame's
    // network messages and replicated entities.
    app.add_systems(
        PreUpdate,
        (
            client_core::play::begin_input_frame,
            crate::attach_local_input,
            monitor_connection,
            sync_session_snapshot,
            flush_session_events,
            // Right after the hello is queued: SetLook and the figures
            // subscription follow it on the same ordered channel.
            crate::look::send_look,
            crate::stats::sync_figures_subscription,
        )
            .chain()
            .in_set(PlaySet::Session)
            .after(bevy::input::InputSystems)
            .after(MessageSystems::Receive)
            .after(ReplicationSystems::Receive)
            .before(crate::input::buffer_keyboard_input),
    );
    app.add_systems(
        Update,
        (
            apply_sync_params,
            follow_interpolation_delay,
            send_leave,
            finish_disconnect,
        ),
    );
    // Mirror late-frame mutations (menu disconnect, window close, host stop)
    // before `Last` (telemetry) runs.
    app.add_systems(
        PostUpdate,
        (sync_session_snapshot, flush_session_events).chain(),
    );
    // The UDP client flushes `Link::send` in PreUpdate (not PostUpdate), so the
    // Leave queued in Update only reaches the socket on the next frame: close
    // the link after that flush, or the Leave is lost.
    app.add_systems(PreUpdate, unlink_session.after(LinkSystems::Send));
}

/// Keep the live timeline sync margins and input delay in step with
/// [`SessionParams`] (and slow-frame input batching slack) so edits in the
/// workbench and frame-rate changes apply to the active connection as well as
/// new ones.
fn apply_sync_params(
    params: Res<SessionParams>,
    clients: Query<Ref<Client>, With<Client>>,
    frame_stats: Option<Res<crate::stats::FrameStats>>,
    time: Option<Res<Time<Real>>>,
    rate: Option<Res<shared::TickRate>>,
    input: Option<Res<InputTimelineConfig>>,
    interp: Option<ResMut<InterpolationConfig>>,
    mut slack: Local<FrameSlack>,
    mut commands: Commands,
) {
    let tick_secs = rate
        .as_deref()
        .copied()
        .unwrap_or_default()
        .duration()
        .as_secs_f64();
    let sample_secs = frame_stats
        .as_deref()
        .filter(|stats| stats.frame_ms > 0.0)
        .map(|stats| stats.frame_ms / 1000.0)
        .or_else(|| {
            time.as_deref()
                .map(Time::delta_secs_f64)
                .filter(|&dt| dt > 0.0)
        });
    let slack_changed = sample_secs.is_some_and(|secs| slack.observe(secs, tick_secs));
    let client_added = clients.iter().any(|client| client.is_added());
    let params_changed = params.is_changed();
    let has_client = !clients.is_empty();
    if input.is_some() && (params_changed || client_added || (slack_changed && has_client)) {
        // Inserted, not written in place: Lightyear recomputes the input
        // delay when the resource is inserted.
        commands.insert_resource(params.input_timeline(slack.applied));
    }
    if (params_changed || client_added)
        && let Some(mut interp) = interp
    {
        interp.sync = params.interp_sync();
    }
}

/// Draw interpolated entities late enough that the next snapshot has arrived.
/// Lightyear counts the delay from its estimate of the server's present, but
/// the newest snapshot is already half a round trip old when it lands.
fn follow_interpolation_delay(
    params: Res<SessionParams>,
    rate: Option<Res<shared::TickRate>>,
    links: Query<&lightyear::prelude::Link, With<Client>>,
    config: Option<ResMut<InterpolationConfig>>,
) {
    let (Some(rate), Ok(link), Some(mut config)) = (rate, links.single(), config) else {
        return;
    };
    let margin = f64::from(params.interpolation_margin.max(0.0)) / rate.hz();
    let delay = link.stats.rtt / 2 + Duration::from_secs_f64(margin);
    if config.min_delay != delay {
        config.min_delay = delay;
    }
}

/// Mirror `Session`'s read-only view into [`SessionSnapshot`].
pub fn sync_session_snapshot(session: Res<Session>, mut snapshot: ResMut<SessionSnapshot>) {
    let next = SessionSnapshot {
        phase: session.phase(),
        lost: session.lost(),
        hello_link: session.hello_link(),
    };
    if *snapshot != next {
        *snapshot = next;
    }
}

/// Trigger queued lifecycle events for observers (telemetry).
pub fn flush_session_events(mut session: ResMut<Session>, mut commands: Commands) {
    if session.pending_events.is_empty() {
        return;
    }
    for event in session.pending_events.drain(..) {
        match event {
            PendingEvent::ConnectEnded(e) => commands.trigger(e),
            PendingEvent::SessionAdmitted(e) => commands.trigger(e),
            PendingEvent::SessionEnded(e) => commands.trigger(e),
        }
    }
}

pub fn monitor_connection(
    mut session: ResMut<Session>,
    time: Res<Time<Real>>,
    params: Res<SessionParams>,
    local_sync: Option<Res<LocalTimelineSync>>,
    mut clients: Query<
        (
            Has<Connected>,
            Option<&Disconnected>,
            Option<&mut MessageReceiver<SessionReply>>,
            Option<&mut MessageSender<SessionRequest>>,
            Option<&mut MessageReceiver<HelloReply>>,
            Option<&mut MessageSender<SessionHello>>,
            Option<&mut MessageSender<SessionTicket>>,
        ),
        With<Client>,
    >,
    players: Query<
        (Option<&ControlledBy>, &shared::Life),
        (
            With<shared::Rider>,
            // Mine: `attach_local_input` (controlled, owned by this client, with its
            // input marker) ran just before this system.
            With<client_core::play::LocalRider>,
            With<Predicted>,
            With<NativeBuffer<shared::PlayerInput>>,
        ),
    >,
    arenas: Query<(), (With<shared::Arena>, With<shared::WallSegments>)>,
) {
    let Some(entity) = session.live_client() else {
        return;
    };
    let now = time.elapsed_secs_f64();
    let synced = local_sync.is_some_and(|sync| sync.is_synced());
    let Ok((
        connected,
        disconnected,
        receiver,
        sender,
        hello_receiver,
        hello_sender,
        ticket_sender,
    )) = clients.get_mut(entity)
    else {
        session.disconnect_because("Connection entity was lost. Please retry.", Ending::Failed);
        return;
    };
    if let Some(reason) = disconnected
        .map(|state| &state.reason)
        .filter(|reason| !matches!(reason, DisconnectedReason::Unknown))
    {
        warn!(%reason, "Connection failed");
        session.disconnect_because(format!("Connection failed: {reason}"), Ending::Failed);
        return;
    }
    if connected
        && session.is_dialing()
        && let Some(mut hello_sender) = hello_sender
    {
        // Same ordered channel as the heartbeat below, so the server sees the
        // hello first, and the ticket (if any) before the hello.
        match (session.hello_sent(), ticket_sender) {
            (Some(ticket), Some(mut ticket_sender)) => {
                ticket_sender.send::<SessionChannel>(SessionTicket { ticket });
            }
            (Some(_), None) => warn!("No ticket sender on the link; joining without a ticket"),
            (None, _) => {}
        }
        hello_sender.send::<SessionChannel>(SessionHello {
            protocol: session.protocol,
            name: session.name.clone(),
        });
    }
    if let Some(mut hello_receiver) = hello_receiver {
        for reply in hello_receiver.receive() {
            match reply {
                HelloReply::Accepted { name } => {
                    info!(%name, "Join accepted");
                    session.admit(name, now);
                }
                HelloReply::Rejected(reason) => {
                    warn!(%reason, "Join rejected");
                    session.disconnect_refused(reason);
                    return;
                }
            }
        }
    }
    if let Some(mut receiver) = receiver {
        for reply in receiver.receive() {
            if reply.nonce == entity.to_bits() {
                session.note_reply(now);
            }
        }
    }
    if let Some(reason) = session.timed_out(now, params.connect_timeout_secs) {
        warn!(%reason);
        session.disconnect_because(reason, Ending::TimedOut);
        return;
    }
    if connected
        && session.heartbeat_due(now)
        && let Some(mut sender) = sender
    {
        sender.send::<SessionChannel>(SessionRequest::Heartbeat {
            nonce: entity.to_bits(),
        });
        session.heartbeat_sent(now);
    }
    if session.awaits_readiness() {
        // Controlled is replicated; ControlledBy is normally sender-side only.
        // Its life came with it: a human rider carries a generation, which a
        // rider still holding the default `Life` does not.
        let rider = players.iter().any(|(owner, life)| {
            life.generation.is_some() && owns_rider(owner.map(|c| c.owner), entity)
        });
        let readiness = Readiness {
            connected,
            synced,
            admitted: session.admitted(),
            arena: !arenas.is_empty(),
            rider,
        };
        match readiness.pending_status() {
            None => {
                if session.enter_playing() {
                    info!(
                        ?entity,
                        "Session ready: clock, arena and controlled rider received"
                    );
                    session.status = format!("Connected as {}.", session.name());
                }
            }
            Some(status) => {
                session.lose_sync(now);
                if session.status != status {
                    info!(?entity, %status, "Session readiness pending");
                    session.status = status.into();
                }
            }
        }
    }
}

/// Everything that must hold before gameplay starts, gathered from the world.
#[derive(Clone, Copy, Debug)]
struct Readiness {
    connected: bool,
    /// The input clock is synchronized.
    synced: bool,
    /// The server accepted the hello.
    admitted: bool,
    /// The arena and its walls have replicated.
    arena: bool,
    /// The controlled rider (with input buffer) is present.
    rider: bool,
}

impl Readiness {
    /// What we are still waiting for, or `None` when ready to play. The first
    /// missing piece wins, in the order the server delivers them.
    fn pending_status(&self) -> Option<&'static str> {
        Some(if !self.connected {
            "Server answered. Waiting for connection..."
        } else if !self.admitted {
            "Server answered. Waiting for the join to be accepted..."
        } else if !self.synced {
            "Server answered. Synchronizing clock..."
        } else if !self.arena {
            "Clock synchronized. Waiting for arena..."
        } else if !self.rider {
            "Clock synchronized. Waiting for controlled rider and input buffer..."
        } else {
            return None;
        })
    }
}

/// Whether a rider belongs to `me`. `ControlledBy` is normally sender-side
/// only, so a replicated rider without it counts as ours.
fn owns_rider(owner: Option<Entity>, me: Entity) -> bool {
    owner.is_none_or(|owner| owner == me)
}

/// `Leaving`: queue the Leave before the transport sends. Always moves on to
/// `Unlinking`, even if the sender is gone, so a teardown can never hang.
pub fn send_leave(
    mut session: ResMut<Session>,
    mut senders: Query<&mut MessageSender<SessionRequest>>,
) {
    let State::Leaving { link, refusal } = &session.state else {
        return;
    };
    let (entity, refusal) = (link.client, *refusal);
    if let Ok(mut sender) = senders.get_mut(entity) {
        sender.send::<SessionChannel>(SessionRequest::Leave {
            nonce: entity.to_bits(),
        });
    } else {
        warn!(?entity, "No sender to queue the leave on");
    }
    session.state = State::Unlinking { entity, refusal };
}

/// `Unlinking`: close the socket once the Leave has been sent. Schedule it in
/// PreUpdate after `LinkSystems::Send`: the UDP client only flushes its link
/// buffer there, one frame after `send_leave` queued the Leave.
pub fn unlink_session(mut session: ResMut<Session>, mut commands: Commands) {
    let State::Unlinking { entity, refusal } = session.state else {
        return;
    };
    // The entity can be gone (it was lost, or never spawned); triggering on it would panic.
    if commands.get_entity(entity).is_ok() {
        commands.trigger(Disconnect { entity });
    }
    session.state = State::Draining { entity, refusal };
}

/// Dev convenience (`CITRONAD_AUTOCONNECT=host:port`): keep trying to join a
/// server from startup until it works or the player takes over.
#[derive(Resource, Debug)]
pub struct AutoConnect {
    endpoint: Endpoint,
    armed: bool,
    next_attempt: f64,
}

impl AutoConnect {
    /// Read `CITRONAD_AUTOCONNECT`; an unparsable value is logged and ignored.
    pub fn from_env() -> Option<Self> {
        let raw = client_core::platform::env_var("CITRONAD_AUTOCONNECT")?;
        match raw.trim().parse::<SocketAddr>() {
            Ok(addr) => {
                info!(%addr, "CITRONAD_AUTOCONNECT set: joining automatically");
                // Browsers pin the dev server's certificate by digest.
                let cert_digest = client_core::platform::env_var("CITRONAD_CERT_DIGEST")
                    .map(|digest| digest.trim().to_ascii_lowercase())
                    .filter(|digest| !digest.is_empty());
                Some(Self {
                    endpoint: Endpoint { addr, cert_digest },
                    armed: true,
                    next_attempt: 0.0,
                })
            }
            Err(err) => {
                warn!(%raw, %err, "Ignoring invalid CITRONAD_AUTOCONNECT (expected host:port)");
                None
            }
        }
    }

    /// Stop auto-connecting (the player cancelled, disconnected or quit).
    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

/// Join the autoconnect target while armed and idle. Disarms itself once a
/// session reaches Playing (so a later disconnect stays disconnected), when the
/// server refuses the join (retrying cannot help and would wipe the reason from
/// the menu), and as soon as a quit is requested.
pub fn auto_connect(
    auto: Option<ResMut<AutoConnect>>,
    mut session: ResMut<Session>,
    name: Res<PlayerName>,
    time: Res<Time<Real>>,
    params: Res<SessionParams>,
    mut commands: Commands,
) {
    let Some(mut auto) = auto.filter(|auto| auto.armed) else {
        return;
    };
    let now = time.elapsed_secs_f64();
    if session.phase() == ConnectionPhase::Playing
        || session.join_rejected()
        || session.quit_requested()
    {
        auto.disarm();
    } else if session.phase() == ConnectionPhase::Offline && now >= auto.next_attempt {
        auto.next_attempt = now + params.autoconnect_retry_secs;
        session.connect(
            auto.endpoint.clone(),
            &sanitize_name(&name.0),
            now,
            &mut commands,
        );
    }
}

/// Exit the app once a requested quit has finished tearing the session down
/// (so the server gets the leave), or after a short grace if it cannot.
pub fn quit_when_ready(
    session: Res<Session>,
    time: Res<Time<Real>>,
    params: Res<SessionParams>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(requested_at) = session.quit_requested_at else {
        return;
    };
    if session.phase() == ConnectionPhase::Offline
        || time.elapsed_secs_f64() - requested_at >= params.quit_grace_secs
    {
        exit.write(AppExit::Success);
    }
}

/// `Draining`: wait for the Lightyear state-transition cleanup before allowing
/// another link. That includes replicon leaving `ClientState::Connected`: a
/// link dialled before it does keeps the last link's mutate ticks (Lightyear
/// moves the state only while no receiver is connected).
///
/// Going `Offline` also forgets the rollback watermark (the last server tick
/// the rollback check consumed). Lightyear keeps it in a global resource and
/// resets it only when it notices the topology change; the next server may
/// count its ticks from a lower start, and a stale watermark would skip its
/// rollback checks until it caught up.
pub fn finish_disconnect(
    mut session: ResMut<Session>,
    clients: Query<Has<Disconnected>, With<Client>>,
    replicated: Query<(), With<Replicated>>,
    replicon: Option<Res<bevy::state::state::State<bevy_replicon::prelude::ClientState>>>,
    rollback: Option<ResMut<StateRollbackMetadata>>,
    mut pending: ResMut<PendingInput>,
    mut lifecycle: ResMut<InputLifecycle>,
    mut respawn: ResMut<RespawnUi>,
    mut turn_seq: ResMut<TurnSeq>,
    mut turn_acks: ResMut<TurnAckState>,
    mut outbox: ResMut<TurnOutbox>,
    mut commands: Commands,
) {
    let State::Draining { entity, refusal } = session.state else {
        return;
    };
    let disconnected = clients.get(entity).unwrap_or(true);
    let replicon_reset = replicon
        .is_none_or(|state| *state.get() == bevy_replicon::prelude::ClientState::Disconnected);
    if !disconnected || !replicated.is_empty() || !replicon_reset {
        return;
    }
    if let Ok(mut client) = commands.get_entity(entity) {
        client.despawn();
    }
    pending.0.clear();
    *lifecycle = InputLifecycle::default();
    *respawn = RespawnUi::default();
    *turn_seq = TurnSeq::default();
    *turn_acks = TurnAckState::default();
    *outbox = TurnOutbox::default();
    if let Some(mut rollback) = rollback {
        *rollback = StateRollbackMetadata::default();
    }
    session.state = State::Offline { refusal };
    if let Some((hz, redial)) = session.rejoin.take() {
        commands.queue(move |world: &mut World| rejoin(world, hz, redial));
    }
}

/// Switch this client to `hz` and dial the refused join again.
fn rejoin(world: &mut World, hz: f64, redial: Redial) {
    crate::set_tick_rate(world, hz);
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    world.resource_scope(|world, mut session: Mut<Session>| {
        let Redial {
            endpoint,
            name,
            ticket,
        } = redial;
        session.dial(endpoint, &name, ticket, now, &mut world.commands());
    });
    world.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keyboard::PendingPress;
    use bevy::ecs::system::RunSystemOnce;
    use lightyear::prelude::input::native::InputMarker;

    const ADDRESS: SocketAddr =
        SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 9);

    pub(super) fn link(client: Entity) -> Link {
        Link {
            client,
            address: ADDRESS,
            last_send: None,
            admitted_name: None,
            admitted_at: None,
        }
    }

    fn session_in(state: State) -> Session {
        Session {
            state,
            ..Default::default()
        }
    }

    fn playing(client: Entity) -> State {
        State::Playing {
            link: link(client),
            last_reply: 0.0,
        }
    }

    /// A world with everything the teardown systems touch.
    fn teardown_world(session: Session) -> World {
        let mut world = World::new();
        world.insert_resource(session);
        world.init_resource::<PendingInput>();
        world.init_resource::<InputLifecycle>();
        world.init_resource::<RespawnUi>();
        world.init_resource::<TurnSeq>();
        world.init_resource::<TurnAckState>();
        world.init_resource::<TurnOutbox>();
        world
    }

    #[test]
    fn timeout_distinguishes_no_server_from_lost_session() {
        let mut session = session_in(State::Dialing {
            link: link(Entity::PLACEHOLDER),
            since: 0.0,
            ticket: None,
        });
        assert!(session.timed_out(9.99, CONNECT_TIMEOUT_SECS).is_none());
        assert!(
            session
                .timed_out(10.0, CONNECT_TIMEOUT_SECS)
                .unwrap()
                .contains("timed out")
        );
        session.state = State::Playing {
            link: link(Entity::PLACEHOLDER),
            last_reply: 20.0,
        };
        assert!(session.timed_out(24.99, CONNECT_TIMEOUT_SECS).is_none());
        assert!(
            session
                .timed_out(25.0, CONNECT_TIMEOUT_SECS)
                .unwrap()
                .contains("Lost contact")
        );
        session.state = State::default();
        assert!(
            session.timed_out(1000.0, CONNECT_TIMEOUT_SECS).is_none(),
            "nothing to time out"
        );
    }

    #[test]
    fn readiness_reports_the_first_missing_piece() {
        let ready = Readiness {
            connected: true,
            synced: true,
            admitted: true,
            arena: true,
            rider: true,
        };
        assert_eq!(ready.pending_status(), None);
        let cases = [
            (
                Readiness {
                    connected: false,
                    ..ready
                },
                "Waiting for connection",
            ),
            (
                Readiness {
                    admitted: false,
                    ..ready
                },
                "Waiting for the join to be accepted",
            ),
            (
                Readiness {
                    synced: false,
                    ..ready
                },
                "Synchronizing clock",
            ),
            (
                Readiness {
                    arena: false,
                    ..ready
                },
                "Waiting for arena",
            ),
            (
                Readiness {
                    rider: false,
                    ..ready
                },
                "Waiting for controlled rider",
            ),
        ];
        for (readiness, expected) in cases {
            let status = readiness.pending_status().unwrap();
            assert!(status.contains(expected), "{status:?} vs {expected:?}");
        }
        // Several missing pieces: the earliest in delivery order is reported.
        let nothing = Readiness {
            connected: true,
            synced: false,
            admitted: false,
            arena: false,
            rider: false,
        };
        assert!(nothing.pending_status().unwrap().contains("join"));
    }

    #[test]
    fn a_rider_without_an_owner_component_counts_as_ours() {
        let (me, other) = (
            Entity::from_raw_u32(1).unwrap(),
            Entity::from_raw_u32(2).unwrap(),
        );
        assert!(owns_rider(None, me));
        assert!(owns_rider(Some(me), me));
        assert!(!owns_rider(Some(other), me));
    }

    #[test]
    fn heartbeats_are_paced_and_never_precede_the_hello() {
        let handshaking = |last_send| {
            let mut link = link(Entity::PLACEHOLDER);
            link.last_send = last_send;
            session_in(State::Handshaking { link, since: 0.0 })
        };
        assert!(
            handshaking(None).heartbeat_due(0.0),
            "the first is due at once"
        );
        assert!(!handshaking(Some(1.0)).heartbeat_due(1.0 + SESSION_HEARTBEAT_SECS - 0.01));
        assert!(handshaking(Some(1.0)).heartbeat_due(1.0 + SESSION_HEARTBEAT_SECS));
        // Dialing: never, even with nothing sent yet.
        let dialing = session_in(State::Dialing {
            link: link(Entity::PLACEHOLDER),
            since: 0.0,
            ticket: None,
        });
        assert!(!dialing.heartbeat_due(1000.0));
        // No link at all: nothing to send.
        assert!(!session_in(State::default()).heartbeat_due(1000.0));
        // Recording a send restarts the interval.
        let mut session = handshaking(None);
        session.heartbeat_sent(5.0);
        assert!(!session.heartbeat_due(5.0));
        assert!(session.heartbeat_due(5.0 + SESSION_HEARTBEAT_SECS));
    }

    #[test]
    fn readiness_is_only_checked_after_the_handshake() {
        assert!(!session_in(State::default()).awaits_readiness());
        for phase in [ConnectionPhase::Connecting, ConnectionPhase::Disconnecting] {
            let mut session = Session::default();
            session.force_phase(phase);
            assert!(!session.awaits_readiness());
        }
        for phase in [ConnectionPhase::Synchronizing, ConnectionPhase::Playing] {
            let mut session = Session::default();
            session.force_phase(phase);
            assert!(session.awaits_readiness());
        }
    }

    fn auto_world(session: Session) -> World {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<SessionParams>();
        world.insert_resource(PlayerName::default());
        world.insert_resource(session);
        world.insert_resource(AutoConnect {
            endpoint: ADDRESS.into(),
            armed: true,
            next_attempt: 0.0,
        });
        world
    }

    #[test]
    fn autoconnect_stops_on_refusal_and_on_quit() {
        for session in [
            Session {
                state: State::Offline {
                    refusal: Some(JoinRejection::ServerFull { max_players: 1 }),
                },
                status: "Server is full".into(),
                ..Default::default()
            },
            Session {
                quit_requested_at: Some(1.0),
                ..Default::default()
            },
        ] {
            let status = session.status.clone();
            let mut world = auto_world(session);
            world.run_system_once(auto_connect).unwrap();
            assert!(!world.resource::<AutoConnect>().armed);
            let session = world.resource::<Session>();
            assert_eq!(session.phase(), ConnectionPhase::Offline);
            assert!(session.live_client().is_none());
            assert_eq!(session.status, status, "the refusal stays visible");
        }
        // Otherwise an idle session does start connecting.
        let mut world = auto_world(Session::default());
        world.run_system_once(auto_connect).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Connecting
        );
    }

    #[test]
    fn connect_never_starts_or_forgets_a_pending_quit() {
        let mut world = World::new();
        world.insert_resource(Session::default());
        world.resource_mut::<Session>().request_quit(3.0);
        world
            .run_system_once(
                move |mut session: ResMut<Session>, mut commands: Commands| {
                    session.connect(ADDRESS, "x", 4.0, &mut commands);
                },
            )
            .unwrap();
        let session = world.resource::<Session>();
        assert_eq!(session.phase(), ConnectionPhase::Offline);
        assert!(session.live_client().is_none());
        assert_eq!(session.quit_requested_at, Some(3.0));
        // A quit requested right after a connect started is not wiped by it.
        let mut session = Session::default();
        let mut world = World::new();
        world
            .run_system_once(move |mut commands: Commands| {
                session.connect(ADDRESS, "x", 1.0, &mut commands);
                session.request_quit(2.0);
                assert_eq!(session.quit_requested_at, Some(2.0));
                assert_eq!(session.phase(), ConnectionPhase::Disconnecting);
            })
            .unwrap();
    }

    #[test]
    fn a_ticket_is_only_held_while_dialing() {
        let mut world = World::new();
        world.insert_resource(Session::default());
        world
            .run_system_once(move |mut s: ResMut<Session>, mut commands: Commands| {
                s.connect_with_ticket(ADDRESS, "x", vec![1, 2, 3], 0.0, &mut commands);
                assert_eq!(s.ticket(), Some(&[1, 2, 3][..]));
                // Sending the hello hands the ticket out exactly once.
                assert_eq!(s.hello_sent(), Some(vec![1, 2, 3]));
                assert!(s.ticket().is_none());
                assert_eq!(s.hello_sent(), None);
            })
            .unwrap();
        // A dial that never reached `Connected` and is torn down drops it too.
        world.insert_resource(Session::default());
        world
            .run_system_once(move |mut s: ResMut<Session>, mut commands: Commands| {
                s.connect_with_ticket(ADDRESS, "x", vec![1], 0.0, &mut commands);
                s.disconnect("timed out");
                assert!(s.ticket().is_none());
                // The next, plain connect must not carry it to another server.
                s.state = State::default();
                s.connect(ADDRESS, "x", 1.0, &mut commands);
                assert!(s.ticket().is_none());
            })
            .unwrap();
    }

    #[test]
    fn a_ticket_is_not_stored_while_a_session_exists() {
        let mut world = World::new();
        world.insert_resource(session_in(State::Handshaking {
            link: link(Entity::PLACEHOLDER),
            since: 0.0,
        }));
        world
            .run_system_once(move |mut s: ResMut<Session>, mut commands: Commands| {
                s.connect_with_ticket(ADDRESS, "x", vec![1], 0.0, &mut commands);
                assert!(s.ticket().is_none());
                assert_eq!(s.phase(), ConnectionPhase::Connecting);
            })
            .unwrap();
    }

    #[test]
    fn no_heartbeat_goes_out_before_the_hello() {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<SessionParams>();
        // Connected, but with no hello sender yet: the hello cannot go out.
        let entity = world
            .spawn((
                Client,
                RemoteId(PeerId::Server),
                Connected,
                MessageSender::<SessionRequest>::default(),
            ))
            .id();
        world.insert_resource(session_in(State::Dialing {
            link: link(entity),
            since: 0.0,
            ticket: None,
        }));
        world.run_system_once(monitor_connection).unwrap();
        let session = world.resource::<Session>();
        assert!(session.is_dialing());
        assert!(session.state.link().unwrap().last_send.is_none());
        // Once the hello is queued the heartbeat follows it in the same pass.
        world
            .entity_mut(entity)
            .insert(MessageSender::<SessionHello>::default());
        world.run_system_once(monitor_connection).unwrap();
        let session = world.resource::<Session>();
        assert!(!session.is_dialing());
        assert!(session.state.link().unwrap().last_send.is_some());
    }

    #[test]
    fn the_hello_link_exists_from_the_handshake_on() {
        let client = Entity::from_raw_u32(7).unwrap();
        for (state, expected) in [
            (State::default(), None),
            (
                State::Dialing {
                    link: link(client),
                    since: 0.0,
                    ticket: None,
                },
                None,
            ),
            (
                State::Handshaking {
                    link: link(client),
                    since: 0.0,
                },
                Some(client),
            ),
            (playing(client), Some(client)),
            (
                State::Leaving {
                    link: link(client),
                    refusal: None,
                },
                None,
            ),
        ] {
            assert_eq!(session_in(state).hello_link(), expected);
        }
    }

    #[test]
    fn a_hiccup_while_playing_restarts_the_deadline_instead_of_timing_out() {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<SessionParams>();
        let entity = world
            .spawn((Client, RemoteId(PeerId::Server), Connected))
            .id();
        let mut session = session_in(State::Playing {
            link: link(entity),
            last_reply: 100.0,
        });
        session.admit("x".into(), 0.0);
        world.insert_resource(session);
        world
            .resource_mut::<Time<Real>>()
            .advance_by(std::time::Duration::from_secs(100));
        // Not synced, no arena: not ready, 100 s after the connect clock began.
        world.run_system_once(monitor_connection).unwrap();
        let session = world.resource::<Session>();
        assert_eq!(session.phase(), ConnectionPhase::Synchronizing);
        assert!(matches!(
            session.state,
            State::Synchronizing { since, .. } if since == 100.0
        ));
        assert!(session.timed_out(100.0, CONNECT_TIMEOUT_SECS).is_none());
        // The usual connect deadline now counts from the hiccup.
        assert!(session.timed_out(104.9, CONNECT_TIMEOUT_SECS).is_none());
        assert!(session.timed_out(110.0, CONNECT_TIMEOUT_SECS).is_some());
    }

    #[test]
    fn local_socket_is_not_enough_to_enter_gameplay() {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<SessionParams>();
        let mut sync = LocalTimelineSync::default();
        sync.set_synced(true);
        world.insert_resource(sync);
        let entity = world
            .spawn((Client, RemoteId(PeerId::Server), Connected))
            .id();
        world.insert_resource(session_in(State::Handshaking {
            link: link(entity),
            since: 0.0,
        }));
        world.run_system_once(monitor_connection).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Connecting
        );
        // The first heartbeat reply moves on to synchronizing.
        world.resource_mut::<Session>().note_reply(0.0);
        world.run_system_once(monitor_connection).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Synchronizing
        );
        // Everything else being ready, an unaccepted join still holds play back.
        world.spawn((shared::Arena, shared::WallSegments::default()));
        world.spawn((
            shared::Rider,
            shared::Life::living(Some(shared::LifeGeneration(1))),
            Controlled,
            Predicted,
            client_core::play::LocalRider,
            InputMarker::<shared::PlayerInput>::default(),
            NativeBuffer::<shared::PlayerInput>::default(),
        ));
        world.run_system_once(monitor_connection).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Synchronizing
        );
        world.resource_mut::<Session>().admit("Final".into(), 0.0);
        world.run_system_once(monitor_connection).unwrap();
        let session = world.resource::<Session>();
        assert_eq!(session.phase(), ConnectionPhase::Playing);
        assert_eq!(session.name(), "Final", "the admitted name wins");
    }

    #[test]
    fn cleanup_waits_for_replicas_before_enabling_reconnect() {
        let mut world = teardown_world(session_in(State::Draining {
            entity: Entity::PLACEHOLDER,
            refusal: None,
        }));
        // No remaining link, but replicated entities may await StateTransition.
        let replica = world.spawn(Replicated).id();
        world.run_system_once(finish_disconnect).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Disconnecting
        );
        world.despawn(replica);
        world
            .resource_mut::<PendingInput>()
            .0
            .push_back(PendingPress {
                direction: shared::protocol::TurnDirection::Left,
                generation: 0,
            });
        world.resource_mut::<RespawnUi>().pending_generation = Some(3);
        world.run_system_once(finish_disconnect).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Offline
        );
        assert!(world.resource::<PendingInput>().0.is_empty());
        assert!(world.resource::<RespawnUi>().pending_generation.is_none());
    }

    #[test]
    fn send_leave_acts_only_in_leaving_and_always_moves_on() {
        let mut world = World::new();
        let entity = world.spawn(MessageSender::<SessionRequest>::default()).id();
        world.insert_resource(session_in(playing(entity)));
        world.run_system_once(send_leave).unwrap();
        assert_eq!(
            world.resource::<Session>().phase(),
            ConnectionPhase::Playing
        );

        world.resource_mut::<Session>().disconnect("bye");
        assert!(matches!(
            world.resource::<Session>().state,
            State::Leaving { .. }
        ));
        world.run_system_once(send_leave).unwrap();
        assert!(matches!(
            world.resource::<Session>().state,
            State::Unlinking { entity: e, .. } if e == entity
        ));
        // Further runs do nothing.
        world.run_system_once(send_leave).unwrap();
        assert!(matches!(
            world.resource::<Session>().state,
            State::Unlinking { .. }
        ));

        // A lost sender must not leave the teardown hanging in Leaving.
        world.insert_resource(session_in(State::Leaving {
            link: link(Entity::PLACEHOLDER),
            refusal: None,
        }));
        world.run_system_once(send_leave).unwrap();
        assert!(matches!(
            world.resource::<Session>().state,
            State::Unlinking { .. }
        ));
    }

    #[derive(Resource, Default)]
    struct Unlinks(u32);

    #[test]
    fn unlink_acts_only_in_unlinking_and_survives_a_lost_entity() {
        let mut world = World::new();
        world.init_resource::<Unlinks>();
        world.add_observer(|_: On<Disconnect>, mut hits: ResMut<Unlinks>| hits.0 += 1);
        let entity = world.spawn_empty().id();
        for state in [
            playing(entity),
            State::Leaving {
                link: link(entity),
                refusal: None,
            },
        ] {
            world.insert_resource(session_in(state));
            world.run_system_once(unlink_session).unwrap();
            assert_eq!(world.resource::<Unlinks>().0, 0);
        }

        world.insert_resource(session_in(State::Unlinking {
            entity,
            refusal: None,
        }));
        world.run_system_once(unlink_session).unwrap();
        assert_eq!(world.resource::<Unlinks>().0, 1);
        assert!(matches!(
            world.resource::<Session>().state,
            State::Draining { .. }
        ));

        // The entity is gone: no trigger, no panic, still moves on.
        world.despawn(entity);
        world.insert_resource(session_in(State::Unlinking {
            entity,
            refusal: None,
        }));
        world.run_system_once(unlink_session).unwrap();
        assert_eq!(world.resource::<Unlinks>().0, 1);
        assert!(matches!(
            world.resource::<Session>().state,
            State::Draining { .. }
        ));
    }

    #[test]
    fn disconnect_skips_the_leave_only_before_the_hello() {
        let mut session = session_in(State::Dialing {
            link: link(Entity::PLACEHOLDER),
            since: 0.0,
            ticket: None,
        });
        session.disconnect("cancelled");
        assert!(matches!(session.state, State::Unlinking { .. }));

        for state in [
            State::Handshaking {
                link: link(Entity::PLACEHOLDER),
                since: 0.0,
            },
            State::Synchronizing {
                link: link(Entity::PLACEHOLDER),
                since: 0.0,
                last_reply: 0.0,
            },
            playing(Entity::PLACEHOLDER),
        ] {
            let mut session = session_in(state);
            session.disconnect("bye");
            assert!(matches!(session.state, State::Leaving { .. }));
            assert_eq!(session.status, "bye");
        }
        // Disconnecting while offline changes nothing.
        let mut session = session_in(State::default());
        session.disconnect("ignored");
        assert_eq!(session.status, IDLE_STATUS);
    }

    #[test]
    fn a_refusal_survives_the_teardown_until_the_next_connect() {
        let reason = JoinRejection::TicketRequired;
        let mut world = teardown_world(session_in(State::Handshaking {
            link: link(Entity::PLACEHOLDER),
            since: 0.0,
        }));
        world.resource_mut::<Session>().disconnect_refused(reason);
        assert!(world.resource::<Session>().join_rejected());
        world.run_system_once(send_leave).unwrap();
        world.run_system_once(unlink_session).unwrap();
        assert!(world.resource::<Session>().join_rejected());
        world.run_system_once(finish_disconnect).unwrap();
        let session = world.resource::<Session>();
        assert_eq!(session.phase(), ConnectionPhase::Offline);
        assert!(session.join_rejected());
        assert_eq!(session.status, reason.to_string());

        world
            .run_system_once(move |mut s: ResMut<Session>, mut commands: Commands| {
                s.connect(ADDRESS, "x", 1.0, &mut commands);
                assert!(!s.join_rejected());
            })
            .unwrap();
    }

    #[test]
    fn tick_rate_rejoin_emits_no_connect_ended_event() {
        let mut session = session_in(State::Handshaking {
            link: link(Entity::PLACEHOLDER),
            since: 0.0,
        });
        session.redial = Some(Redial {
            endpoint: Endpoint::from(ADDRESS),
            name: "Player".into(),
            ticket: None,
        });
        session.disconnect_refused(JoinRejection::VersionMismatch {
            server: shared::protocol::session_protocol_id(60.0),
        });
        assert!(session.rejoin.is_some());
        assert!(!session.join_rejected());
        assert!(
            session.pending_events.is_empty(),
            "transparent tick-rate rejoin must not emit ConnectEnded"
        );
    }

    #[test]
    fn frame_slack_adds_batching_margin_at_60fps_without_chatter() {
        let tick = 1.0 / 120.0;
        let mut slack = FrameSlack::default();
        // Fast clients (>=120 fps) get zero extra slack, even after a single hitch.
        assert!(!slack.observe(1.0 / 144.0, tick));
        assert_eq!(slack.applied, 0.0);
        assert!(!slack.observe(0.5, tick));
        assert_eq!(slack.applied, 0.0);

        // 60 fps at 120 Hz gets ~1.0 tick slack and stays quiet under ±1 ms jitter.
        let mut slow = FrameSlack::default();
        assert!(slow.observe(1.0 / 60.0, tick));
        assert_eq!(slow.applied, 1.0);
        for ms in [15.8, 17.4, 16.2, 17.1, 16.67] {
            assert!(!slow.observe(ms / 1000.0, tick), "no re-insert at {ms} ms");
        }
        assert_eq!(slow.applied, 1.0);

        // Very slow frame rates cap at MAX_FRAME_SLACK_TICKS.
        let mut cap = FrameSlack::default();
        assert!(cap.observe(1.0 / 20.0, tick));
        assert_eq!(cap.applied, MAX_FRAME_SLACK_TICKS);

        // Switching to a 60 Hz server drops 60 fps slack back to 0.
        assert!(slow.observe(1.0 / 60.0, 1.0 / 60.0));
        assert_eq!(slow.applied, 0.0);
    }

    #[test]
    fn apply_sync_params_re_inserts_input_config_only_on_quantized_change() {
        #[derive(Resource, Default)]
        struct InsertCount(u32);

        let mut world = World::new();
        world.init_resource::<SessionParams>();
        world.init_resource::<Time<Real>>();
        world.init_resource::<shared::TickRate>();
        world.init_resource::<InputTimelineConfig>();
        world.init_resource::<InterpolationConfig>();
        world.init_resource::<InsertCount>();
        world.add_observer(
            |_: On<Insert<InputTimelineConfig>>, mut count: ResMut<InsertCount>| {
                count.0 += 1;
            },
        );
        world.spawn(Client);

        let mut schedule = Schedule::default();
        schedule.add_systems(apply_sync_params);

        // First frame (zero real delta): applies defaults once on client add.
        schedule.run(&mut world);
        assert_eq!(world.resource::<InsertCount>().0, 1);
        assert_eq!(
            world.resource::<InterpolationConfig>().sync.jitter_multiple,
            INTERP_JITTER_MULTIPLE as u8
        );
        assert_eq!(
            world.resource::<InterpolationConfig>().sync.error_margin,
            INTERP_ERROR_MARGIN
        );

        // Steady 144 fps frames: no re-insert.
        for _ in 0..5 {
            world
                .resource_mut::<Time<Real>>()
                .advance_by(Duration::from_secs_f64(1.0 / 144.0));
            schedule.run(&mut world);
        }
        assert_eq!(world.resource::<InsertCount>().0, 1);

        // Switching to 60 fps (via FrameStats, as in the full client) re-inserts
        // only when crossing quantized steps, never on steady frames.
        world.insert_resource(crate::stats::FrameStats {
            frame_ms: 1000.0 / 60.0,
            ..Default::default()
        });
        for _ in 0..60 {
            schedule.run(&mut world);
        }
        let after_converge = world.resource::<InsertCount>().0;
        assert!(
            after_converge > 1 && after_converge <= 6,
            "{after_converge}"
        );
        for _ in 0..20 {
            schedule.run(&mut world);
        }
        assert_eq!(
            world.resource::<InsertCount>().0,
            after_converge,
            "steady 60 fps must not re-insert InputTimelineConfig"
        );
    }
}
