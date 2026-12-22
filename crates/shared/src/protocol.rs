//! Lightyear protocol registration — called by both client and server before
//! spawning the link entity.
//!
//! Registers all replicated components, prediction targets, and the input type
//! so the protocol checksums match across peers.

use crate::*;
use bevy_app::App;
use lightyear::prelude::input::native::InputPlugin;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

/// Bumped by hand whenever the wire protocol or the gameplay *logic* changes in
/// a way an old peer cannot follow. Changes to the sim constants listed in
/// [`SIM_CONSTANTS`] need no bump: they change [`PROTOCOL_ID`] by themselves.
///
/// Physics/simulation *logic* changes (grind rules, collision, rubber, turn
/// handling, anything in `simulate_riders`) are NOT captured by the constant
/// fingerprint and REQUIRE a manual bump here: otherwise mixed builds connect
/// fine and then silently mispredict. The lab's golden traces back this up:
/// blessing changed goldens fails unless this was bumped (see
/// `golden_traces_match` and `scenarios/goldens.protocol`).
pub const PROTOCOL_VERSION: u32 = 35;

/// Bits of one sim constant, checked against its declared type: a constant
/// listed under the wrong type does not compile.
macro_rules! sim_bits {
    (f32, $name:ident) => {{
        let value: f32 = $name;
        value.to_bits() as u64
    }};
    (f64, $name:ident) => {{
        let value: f64 = $name;
        value.to_bits()
    }};
    ($int:ident, $name:ident) => {{
        let value: $int = $name;
        value as u64
    }};
}

/// Name and value of every constant the client and server must agree on to
/// simulate identically (`constants.rs` in full, plus the turn timing rules).
/// Each entry is `NAME: type`; the name is both the label and the value read,
/// so the two cannot disagree. Tests fail when a `pub const` in `constants.rs`
/// or a `TURN_*` timing constant is missing, so a retune cannot silently stay
/// wire-compatible.
macro_rules! sim_constants {
    ($($name:ident : $ty:ident),+ $(,)?) => {
        pub const SIM_CONSTANTS: &[(&str, u64)] = &[$((stringify!($name), sim_bits!($ty, $name))),+];
    };
}

sim_constants! {
    TICK_HZ: f64,
    TICK_SECS: f32,
    TICK_MS: f32,
    BASE_SPEED: f32,
    BASE_RUBBER: f32,
    SLOW_DOWN_DISTANCE: f32,
    TRAIL_MAX_LENGTH: f32,
    ROTATION_ANGLE: f32,
    ARENA_WIDTH: f32,
    ARENA_HEIGHT: f32,
    MAX_SPEED_MULT: f32,
    GRIND_RANGE: f32,
    ARENA_WALL_GRIND: f32,
    OWN_GRIND_MIN_FROM_HEAD: usize,
    GRIND_ACCEL_PER_SEC: f32,
    SPEED_DECAY_PER_SEC: f32,
    SPEED_RECOVER_PER_SEC: f32,
    GRIND_ACCEL: f32,
    SPEED_DECAY: f32,
    SPEED_RECOVER: f32,
    TURN_SPEED_FACTOR: f32,
    MIN_SPEED_MULT: f32,
    MIN_TURN_INTERVAL_SECS: f64,
    RUBBER_APPROACH_PER_SEC: f32,
    RUBBER_APPROACH: f32,
    RUBBER_COST: f32,
    RUBBER_REGEN_FLOOR: f32,
    RUBBER_REGEN_DELAY_SECS: f32,
    RUBBER_REGEN_PER_SEC: f32,
    RUBBER_REGEN: f32,
    BRAKE_DECEL_PER_SEC: f32,
    BRAKE_DRAIN_PER_SEC: f32,
    BRAKE_REFILL_PER_SEC: f32,
    WALK_SPEED: f32,
    RELOAD_DURATION_SECS: f32,
    SOLDIER_RADIUS: f32,
    RIDER_RADIUS: f32,
    TRAIL_HEIGHT: f32,
    RIDER_HEIGHT: f32,
    SOLDIER_HEIGHT: f32,
    EYE_HEIGHT: f32,
    TURN_LATE_WINDOW_TICKS: u32,
    TURN_MAX_LEAD_TICKS: i32,
    TURN_QUEUE_CAP: usize,
    TURN_BATCH_MAX: usize,
    TURN_RESEND_TICKS: u32,
}

/// 64-bit FNV-1a over the version and every [`SIM_CONSTANTS`] value, folded to
/// 32 bits. Computed at compile time.
const fn protocol_id() -> u32 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut word = PROTOCOL_VERSION as u64;
    let mut next = 0;
    loop {
        let mut byte = 0;
        while byte < 8 {
            hash = (hash ^ ((word >> (8 * byte)) & 0xff)).wrapping_mul(PRIME);
            byte += 1;
        }
        if next == SIM_CONSTANTS.len() {
            break;
        }
        word = SIM_CONSTANTS[next].1;
        next += 1;
    }
    (hash ^ (hash >> 32)) as u32
}

/// What peers actually compare in [`SessionHello`]: [`PROTOCOL_VERSION`] mixed
/// with the sim constants, so two builds with different physics never play
/// together even if nobody remembered to bump the version.
pub const PROTOCOL_ID: u32 = protocol_id();

/// The rate's part of the hello id: its `f32` bits, so a refused client can
/// read the server's rate back out of the id (`rate_of_session_id`).
fn rate_code(hz: f64) -> u32 {
    (hz as f32).to_bits()
}

/// What peers compare in [`SessionHello`] at a session running at `hz`:
/// [`PROTOCOL_ID`] mixed with the rate. At the compiled rate ([`TICK_HZ`]) it
/// is [`PROTOCOL_ID`] itself, so default peers, probes and the lobby need no
/// change; a peer at another rate never matches (the tick count of every
/// stamp and history means another time there).
pub fn session_protocol_id(hz: f64) -> u32 {
    PROTOCOL_ID ^ rate_code(hz) ^ rate_code(TICK_HZ)
}

/// The whole-Hz rate a server's session id carries, when the id is
/// [`PROTOCOL_ID`] mixed with one: `None` for a different build (whose id is
/// unrelated) and for rates that are not whole numbers of Hz.
pub fn rate_of_session_id(id: u32) -> Option<u32> {
    let hz = f32::from_bits(id ^ PROTOCOL_ID ^ rate_code(TICK_HZ));
    (hz.is_finite() && (1.0..=65_535.0).contains(&hz) && hz.fract() == 0.0).then_some(hz as u32)
}

/// Longest accepted player name, in characters.
pub const MAX_NAME_CHARS: usize = 16;
/// Name used when the requested one is empty or sanitizes to nothing.
pub const DEFAULT_NAME: &str = "Player";

/// First message of every session (client -> server): who is joining, on which
/// protocol. The server only spawns a player after accepting it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHello {
    /// The sender's [`session_protocol_id`]: [`PROTOCOL_ID`] at the default rate.
    pub protocol: u32,
    pub name: String,
}

/// Why the server refused a [`SessionHello`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinRejection {
    VersionMismatch {
        server: u32,
    },
    ServerFull {
        max_players: u32,
    },
    /// The server is ranked and the hello came without a join ticket.
    TicketRequired,
    /// The ticket is forged, expired, for another server or already used.
    InvalidTicket,
    /// The ticket's account already has a live session on this server.
    AlreadyConnected,
}

impl JoinRejection {
    /// The text for a client whose hello carried `own` ([`session_protocol_id`]
    /// of its rate, or whatever a stale build sent). A mismatch between two
    /// well-formed session ids is a tick rate mismatch and names the server's
    /// rate; any other is a version mismatch.
    pub fn describe(&self, own: u32) -> String {
        match self {
            Self::VersionMismatch { server } => {
                match (rate_of_session_id(*server), rate_of_session_id(own)) {
                    (Some(hz), Some(_)) => format!(
                        "Tick rate mismatch: the server runs at {hz} Hz, your client at another rate. Restart the client with CITRONAD_TICK_HZ={hz} or pick another server."
                    ),
                    _ => self.to_string(),
                }
            }
            other => other.to_string(),
        }
    }
}

impl std::fmt::Display for JoinRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VersionMismatch { server } => write!(
                f,
                "Incompatible game version (server build {server:08x}, yours {PROTOCOL_ID:08x}). Update the client or pick another server."
            ),
            Self::ServerFull { max_players } => {
                write!(f, "Server is full ({max_players} players).")
            }
            Self::TicketRequired => write!(f, "This is a ranked server: sign in to play here."),
            Self::InvalidTicket => write!(f, "Your join ticket was not accepted. Try again."),
            Self::AlreadyConnected => write!(f, "This account is already playing on this server."),
        }
    }
}

/// Sent by the client right before its [`SessionHello`] on a ranked server:
/// the manager-signed join ticket. Ordered-reliable like the hello, so the
/// server has it when it reads the hello. A separate message keeps the hello
/// layout stable for old builds, which can then still be told they are
/// outdated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTicket {
    pub ticket: Vec<u8>,
}

/// Server -> client answer to [`SessionHello`]. `Accepted` carries the name
/// the server settled on (sanitized, de-duplicated).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelloReply {
    Accepted { name: String },
    Rejected(JoinRejection),
}

/// Invisible "format" characters (Unicode category Cf) that can reorder or hide
/// text in a name: bidi overrides and isolates, zero-width marks, joiners,
/// soft hyphen, BOM and language tags.
fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Comparison form of a (sanitized) name for de-duplication: case-folded with
/// all whitespace removed, so `Neo`, `neo` and `N e o` count as the same name.
pub fn name_key(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Normalize a player-supplied name: drop control and invisible format
/// characters, turn exotic whitespace into plain spaces and collapse runs of
/// them, trim, cap the length, and fall back to [`DEFAULT_NAME`] when nothing
/// is left.
pub fn sanitize_name(raw: &str) -> String {
    clean_name(raw).unwrap_or_else(|| DEFAULT_NAME.to_owned())
}

/// [`sanitize_name`] without the fallback: `None` when nothing is left.
pub fn clean_name(raw: &str) -> Option<String> {
    let mut cleaned = String::new();
    for c in raw
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
    {
        let c = if c.is_whitespace() { ' ' } else { c };
        if c != ' ' || !cleaned.ends_with(' ') {
            cleaned.push(c);
        }
    }
    let capped: String = cleaned.trim().chars().take(MAX_NAME_CHARS).collect();
    let name = capped.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Longest accepted chat message, in characters.
pub const MAX_CHAT_CHARS: usize = 160;
/// Raw messages longer than this many bytes are rejected before any
/// processing, so a hostile peer cannot make the server scan megabytes.
const MAX_CHAT_RAW_BYTES: usize = MAX_CHAT_CHARS * 8;

/// Whether `c` may appear in a chat message: anything printable, so accents,
/// symbols and other scripts pass, but control and invisible format characters
/// (bidi overrides, zero-width marks) do not.
pub fn is_chat_char(c: char) -> bool {
    !c.is_control() && !is_format_char(c)
}

/// Normalize a chat message: drop the characters [`is_chat_char`] refuses,
/// turn exotic whitespace into plain spaces and collapse runs of them, trim and
/// cap the length. `None` when nothing is left (or the raw text is absurdly
/// long), meaning the message should be dropped.
pub fn sanitize_chat(raw: &str) -> Option<String> {
    if raw.len() > MAX_CHAT_RAW_BYTES {
        return None;
    }
    let mut cleaned = String::new();
    for c in raw.chars().filter(|c| is_chat_char(*c)) {
        let c = if c.is_whitespace() { ' ' } else { c };
        if c != ' ' || !cleaned.ends_with(' ') {
            cleaned.push(c);
        }
    }
    let capped: String = cleaned.trim().chars().take(MAX_CHAT_CHARS).collect();
    let text = capped.trim_end();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Client -> server: a line of chat. Carries no sender; the server derives it
/// from the link, like turns and respawns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSend {
    pub text: String,
}

/// Server -> every admitted client: `name` said `text` (both sanitized).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLine {
    pub name: String,
    pub text: String,
    /// Packed RGB of the sender at send time.
    pub color: u32,
}

/// What a pawn died of, with the killer's name and color (packed RGB) when
/// another player did it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KillCause {
    Wall,
    OwnTrail,
    Trail {
        killer: String,
        color: u32,
    },
    /// A soldier's shot.
    Shot {
        killer: String,
        color: u32,
    },
    /// A soldier under a rider's head.
    Splat {
        killer: String,
        color: u32,
    },
}

impl KillCause {
    /// The killer's name, when another player did it.
    pub fn killer(&self) -> Option<&str> {
        match self {
            Self::Wall | Self::OwnTrail => None,
            Self::Trail { killer, .. } | Self::Shot { killer, .. } | Self::Splat { killer, .. } => {
                Some(killer)
            }
        }
    }
}

/// Server -> every admitted client: `victim` (a display name, with its packed
/// RGB color) died.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KillLine {
    pub victim: String,
    pub victim_color: u32,
    pub cause: KillCause,
}

impl KillLine {
    /// The line for one death: `names` gives a rider's display name and packed
    /// RGB color. `None` when the victim, or the killer of a trail death, has
    /// no name (it left the world). One rule for the server's broadcast and a
    /// local game's feed.
    pub fn of(
        record: &DeathRecord,
        names: impl Fn(bevy_ecs::entity::Entity) -> Option<(String, u32)>,
    ) -> Option<Self> {
        let (victim, victim_color) = names(record.victim)?;
        let cause = match record.cause {
            DeathCause::Wall => KillCause::Wall,
            DeathCause::OwnTrail => KillCause::OwnTrail,
            DeathCause::Trail(killer) => {
                let (killer, color) = names(killer)?;
                KillCause::Trail { killer, color }
            }
            DeathCause::Shot(killer) => {
                let (killer, color) = names(killer)?;
                KillCause::Shot { killer, color }
            }
            DeathCause::Splat(killer) => {
                let (killer, color) = names(killer)?;
                KillCause::Splat { killer, color }
            }
        };
        Some(Self {
            victim,
            victim_color,
            cause,
        })
    }
}

/// Client -> server: the rider look the player chose. Sent on
/// [`SessionChannel`] (ordered), so the newest value always wins. The server
/// stores it per link; it applies to whichever rider the link owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetLook {
    /// Packed RGB; the server masks it to 24 bits.
    pub color: u32,
    pub shape: RiderShape,
}

/// Ordered-reliable channel for [`ChatSend`], [`ChatLine`] and [`KillLine`].
pub struct ChatChannel;

/// Client -> server: the link's soldier fires once, along `aim` (its aim when
/// the player pressed fire). Carries no entity: the server derives the
/// soldier from the link and decides alone what the shot does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FireShot {
    pub aim: Aim,
}

/// What a fired shot met, for drawing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShotHitKind {
    Nothing,
    Floor,
    Wall,
    Trail,
    Rider,
    Soldier,
}

impl<Id> From<crate::soldier::ShotHit<Id>> for ShotHitKind {
    fn from(hit: crate::soldier::ShotHit<Id>) -> Self {
        use crate::soldier::ShotHit;
        match hit {
            ShotHit::Nothing => Self::Nothing,
            ShotHit::Floor => Self::Floor,
            ShotHit::Wall => Self::Wall,
            ShotHit::Trail(_) => Self::Trail,
            ShotHit::Rider(_) => Self::Rider,
            ShotHit::Soldier(_) => Self::Soldier,
        }
    }
}

/// Server -> every admitted client: a shot was fired from `origin` (the
/// shooter's eye) to `end` (where it stopped), in space (Z up), by a player of
/// `color` (packed RGB). Display only: what it did arrives by replication and
/// the kill feed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShotFired {
    pub origin: glam::Vec3,
    pub end: glam::Vec3,
    pub color: u32,
    pub hit: ShotHitKind,
}

/// Ordered-reliable channel for [`FireShot`] and [`ShotFired`]: a press is
/// never lost, and tracers come in the order they were fired.
pub struct ShotChannel;

/// Client -> server: start (`on`) or stop receiving [`ServerFigures`] on this
/// link. Sent on [`SessionChannel`] (ordered), so the newest one wins and a
/// subscription sent right behind the hello is read after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FiguresSubscription {
    pub on: bool,
}

/// Server -> each subscribed link, about once a second, on the unreliable
/// [`FiguresChannel`] (only the newest one matters): how the server is doing,
/// and how this link looks from its side. Integers only, so each field is a
/// short varint on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerFigures {
    /// Work of one fixed tick over the last period, median and 99th
    /// percentile, in microseconds.
    pub tick_p50_us: u32,
    pub tick_p99_us: u32,
    /// Ticks over the tick budget since the server started (saturating).
    pub overruns: u32,
    pub humans: u16,
    pub bots: u16,
    /// Packets the server sent on this link that were never acked, in basis
    /// points (1/100 of a percent) over the transport's rolling window.
    pub loss_bp: u16,
    /// Payload bytes per second on this link, as the server counts them.
    pub bytes_in_per_sec: u32,
    pub bytes_out_per_sec: u32,
    /// Bot planning 99th percentile, in microseconds.
    pub bot_p99_us: u32,
    /// Max wall-clock gap between consecutive main-loop frames, in microseconds.
    pub loop_gap_max_us: u32,
    /// Outbound packets and fragmented packets per second on this link.
    pub packets_out_per_sec: u32,
    pub fragments_out_per_sec: u32,
}

impl ServerFigures {
    /// Basis points in a whole (`loss_bp` of 10 000 is every packet).
    pub const BASIS_POINTS: u16 = 10_000;

    pub fn tick_p50_ms(&self) -> f32 {
        self.tick_p50_us as f32 / 1000.0
    }

    pub fn tick_p99_ms(&self) -> f32 {
        self.tick_p99_us as f32 / 1000.0
    }

    pub fn bot_p99_ms(&self) -> f32 {
        self.bot_p99_us as f32 / 1000.0
    }

    pub fn loop_gap_max_ms(&self) -> f32 {
        self.loop_gap_max_us as f32 / 1000.0
    }

    /// Loss as a fraction (0..=1).
    pub fn loss(&self) -> f32 {
        f32::from(self.loss_bp) / f32::from(Self::BASIS_POINTS)
    }
}

/// Sequenced-unreliable server -> client channel for [`ServerFigures`].
pub struct FiguresChannel;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct RespawnRequest {
    pub generation: u128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RespawnOutcome {
    Accepted,
    NotEligible,
    NoSafeSpace,
    /// The match places no rider now (no respawn in this round, or a break):
    /// the rider comes back when the next round starts.
    WaitForNextRound,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct RespawnReply {
    pub generation: u128,
    pub outcome: RespawnOutcome,
}

pub struct RespawnChannel;

/// Largest packet on a WebTransport link, both ways: Firefox reports a
/// `maxDatagramSize` of 1024 and silently drops larger datagrams.
pub const WEB_MTU: usize = 1024;

pub const SESSION_HEARTBEAT_SECS: f64 = 1.0;
pub const SESSION_TIMEOUT_SECS: f64 = 5.0;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum SessionRequest {
    Heartbeat { nonce: u64 },
    Leave { nonce: u64 },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SessionReply {
    pub nonce: u64,
}

pub struct SessionChannel;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnDirection {
    Left,
    Right,
}

impl TurnDirection {
    /// Tag the turn with the life it was pressed in so the sim's
    /// `eligible_turn` gate only fires it for that life.
    pub fn to_turn(self, generation: u128) -> Turn {
        match self {
            Self::Left => Turn::LeftFor(generation),
            Self::Right => Turn::RightFor(generation),
        }
    }
}

/// One-shot turn delivery: one physical key press = one sequenced command.
///
/// The client stamps `tick` with the tick its *prediction* applies the turn at
/// (`LocalTimeline` + input delay, read in `FixedPreUpdate`). Lightyear drives
/// that timeline from `InputTimeline`, which runs ~RTT/2 + jitter margin AHEAD
/// of the server, so a healthy command arrives before `tick` and the server
/// executes it on exactly that tick. A command that arrives late runs on the
/// first free tick after receipt if it is within [`TURN_LATE_WINDOW_TICKS`] of
/// its intended tick, otherwise it is rejected. Missing input executes
/// nothing; the server never rewrites past ticks.
///
/// Carries NO player/entity id; the server derives ownership from the link,
/// like respawns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCommand {
    /// Monotonic per client; never reset within a connection.
    pub seq: u64,
    pub direction: TurnDirection,
    /// `LifeGeneration` of the rider at press time; mismatches are stale.
    pub generation: u128,
    /// Intended execution tick, as predicted by the client.
    pub tick: u32,
}

/// Client -> server, once per client tick while anything is unacknowledged:
/// every command the server has not yet reported as decided, oldest first, at
/// most [`TURN_BATCH_MAX`]. Sent on the unreliable [`TurnChannel`]; the
/// repetition, not a retransmit timer, is what makes delivery robust.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnBatch {
    pub commands: Vec<TurnCommand>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnRejectReason {
    StaleLife,
    NotAlive,
    QueueFull,
    /// Intended tick is more than [`TURN_MAX_LEAD_TICKS`] ahead of the server.
    TooFarAhead,
    /// Arrived (or waited) more than [`TURN_LATE_WINDOW_TICKS`] after its
    /// intended tick.
    TooLate,
    NotEligible,
    /// Stamped so close after the previous turn of the same life that the
    /// room's `TurnInterval` would push it more than
    /// [`TURN_LATE_WINDOW_TICKS`] past its intended tick.
    TooSoon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnOutcome {
    Applied { server_tick: u32 },
    Rejected { reason: TurnRejectReason },
}

/// What became of one command (diagnostics; see [`TurnAck`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnVerdict {
    pub seq: u64,
    pub outcome: TurnOutcome,
}

/// Server -> client, at most once per frame, on the unreliable
/// [`TurnAckChannel`] (only the newest one matters).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnAck {
    /// Every command with `seq` below this is decided (queued or rejected):
    /// the client stops repeating them. Cumulative, so a lost ack costs nothing.
    pub received_below: u64,
    /// The newest execution or rejection since the previous ack. Diagnostics
    /// only: prediction never waits for it and older verdicts may be skipped.
    pub newest: Option<TurnVerdict>,
}

/// Unreliable client -> server channel for [`TurnBatch`].
pub struct TurnChannel;
/// Unreliable, sequenced server -> client channel for [`TurnAck`].
pub struct TurnAckChannel;

/// Max buffered turns per player; beyond this new commands are rejected with
/// `QueueFull` (accepted commands are never silently dropped).
pub const TURN_QUEUE_CAP: usize = 32;
/// Most commands in one [`TurnBatch`]; also the client's outbox size.
pub const TURN_BATCH_MAX: usize = 16;
/// The client stops repeating a command this many ticks after its stamp
/// (400 ms). A command is useful until the server is [`TURN_LATE_WINDOW_TICKS`]
/// past its intended tick, i.e. until `late window + client lead` ticks after
/// the stamp, so this covers a lead of up to `48 - 12 = 36` ticks (the server
/// accepts up to [`TURN_MAX_LEAD_TICKS`]). A larger lead loses the tail of the
/// redundancy, never correctness: the server decides each seq once.
pub const TURN_RESEND_TICKS: u32 = 48;
const _: () = assert!(TURN_RESEND_TICKS > TURN_LATE_WINDOW_TICKS);
/// How far past its intended tick a turn may still execute (100 ms at 120 Hz).
/// Late execution shifts the corner by `lateness * 3` units and costs the
/// client a correction; beyond the window the turn is rejected instead.
pub const TURN_LATE_WINDOW_TICKS: u32 = 12;
/// How far ahead of the server's tick a command may be scheduled. Mirrors
/// Lightyear's own `MAX_INPUT_LOOKAHEAD_TICKS` for native inputs.
pub const TURN_MAX_LEAD_TICKS: i32 = 64;

/// Server -> client: a piece of the replay file of the match `match_id`,
/// `bytes` of `total` starting at `offset`, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayPiece {
    pub match_id: u64,
    pub total: u32,
    pub offset: u32,
    pub bytes: Vec<u8>,
}

/// Client -> server: it holds `received` bytes of the file of `match_id`. The
/// server keeps at most [`REPLAY_WINDOW_BYTES`] beyond that in flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayAck {
    pub match_id: u64,
    pub received: u32,
}

/// Payload of one [`ReplayPiece`]: under every link's datagram size.
pub const REPLAY_PIECE_BYTES: usize = 800;
/// Most bytes of a file in flight to one client.
pub const REPLAY_WINDOW_BYTES: usize = 64 * 1024;

/// Ordered-reliable, low-priority channel for [`ReplayPiece`] and [`ReplayAck`].
pub struct ReplayChannel;

pub fn register_protocol(app: &mut App) {
    app.add_channel::<SessionChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..Default::default()
    })
    .add_direction(NetworkDirection::Bidirectional);
    // The hello pair is registered first so its wire ids stay stable across
    // builds that add or reorder later messages: a mismatched peer can still
    // decode the handshake and be told why it is refused.
    app.register_message::<SessionHello>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<HelloReply>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<SessionRequest>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<SessionReply>()
        .add_direction(NetworkDirection::ServerToClient);
    app.add_channel::<RespawnChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..Default::default()
    })
    .add_direction(NetworkDirection::Bidirectional);
    app.register_message::<RespawnRequest>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<RespawnReply>()
        .add_direction(NetworkDirection::ServerToClient);
    // --- One-shot turns (phantom-turn fix) ---
    // Turns are repeated by the sender in every packet, so neither direction
    // needs a reliable channel (and the server never buffers for a client that
    // does not acknowledge). `Unordered`: each batch is a superset of the
    // older ones, and the server dedupes by seq.
    app.add_channel::<TurnChannel>(ChannelSettings {
        mode: ChannelMode::UnorderedUnreliable,
        ..Default::default()
    })
    .add_direction(NetworkDirection::ClientToServer);
    app.add_channel::<TurnAckChannel>(ChannelSettings {
        mode: ChannelMode::SequencedUnreliable,
        ..Default::default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<TurnBatch>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<TurnAck>()
        .add_direction(NetworkDirection::ServerToClient);
    // Registered last on purpose: appending keeps every earlier message id
    // stable, so an older peer still decodes the hello pair.
    app.register_message::<SessionTicket>()
        .add_direction(NetworkDirection::ClientToServer);
    app.add_channel::<ChatChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..Default::default()
    })
    .add_direction(NetworkDirection::Bidirectional);
    app.register_message::<ChatSend>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<ChatLine>()
        .add_direction(NetworkDirection::ServerToClient);
    // Registered last on purpose, like the ticket: appending keeps earlier ids stable.
    app.register_message::<SetLook>()
        .add_direction(NetworkDirection::ClientToServer);
    // Appended for the same reason. Figures are a periodic snapshot: a lost
    // one is replaced by the next, so neither reliability nor order is needed
    // beyond dropping an older one that arrives late.
    app.add_channel::<FiguresChannel>(ChannelSettings {
        mode: ChannelMode::SequencedUnreliable,
        ..Default::default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<FiguresSubscription>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<ServerFigures>()
        .add_direction(NetworkDirection::ServerToClient);
    // Appended after the figures, for the same reason.
    app.register_message::<KillLine>()
        .add_direction(NetworkDirection::ServerToClient);
    // --- Input ---
    app.add_plugins(InputPlugin::<PlayerInput>::default());

    // --- Predicted components (client predicts, server corrects) ---
    // Where the rider is: the head of its trail, and the heading it turns
    // from. One component, so a position update is one entry, and the
    // heading is a byte on the wire. Interpolated for the other riders.
    app.component::<Pose>()
        .replicate()
        .predict()
        .add_interpolation_with(step);
    // Whether it lives and which life it is on; the generation tags the
    // human's turns, so a re-simulated turn must see the same life.
    app.component::<Life>()
        .replicate()
        .predict()
        .add_interpolation_with(step);
    // What the next tick reads besides the pose: the rider's target speed,
    // rubber, brake tank and turn cooldown (a re-simulated turn must meet the
    // same minimum interval). Changes with the rubber, nearly every tick. Meant for
    // the owner only: a remote rider's copy is never sent and reads the default.
    app.component::<Drive>().replicate().predict();
    // Corners only: the head is `Pose` and the tail is derived, so this
    // changes on turns and prunes, not every tick. Sent as diffs (`TrailDiff`:
    // a turn is a few bytes, not the whole trail; `simulate_riders` records
    // them), with a snapshot on spawn, death and a long gap. Collision
    // pairs it with `Pose` from the confirmed histories; the renderer
    // slides opponents' heads along it from the same histories.
    app.component::<Trail>()
        .replicate_diff()
        .predict_diff()
        .add_interpolation_diff_with(step);

    // --- Replicated-only (no prediction needed) ---
    // Outputs of a tick: recomputed by the sim every tick and never read by
    // the next, so a rollback has nothing to restore. Remote riders need them
    // (fog and sparks, the brake light, engine audio), so they replicate, to
    // every client but the owner (whose prediction computes them).
    app.component::<SpeedMult>().replicate();
    app.component::<Grinding>().replicate();
    app.component::<Braking>().replicate();
    // `IsColliding` and `ShouldHandleDeath` are local: each runner's sim
    // computes them (only the owner's client reads the first).
    app.component::<BotDebug>().replicate();
    // A player and its rider are two entities: the rider is predicted by its
    // owner and interpolated by the others, the player only replicated. Both
    // markers and the link are fixed at spawn. `PawnOf` is mapped to the
    // receiving world's player; `Pawn`, its other half, is derived there.
    app.component::<Rider>().replicate_once();
    app.component::<PawnOf>().replicate_once();
    app.component::<Player>().replicate_once();
    app.component::<PlayerId>().replicate_once();
    // Name, color and shape: the name is final at spawn (the server admits a
    // player before spawning it), color and shape are player-chosen and
    // change live, so it replicates plainly. Cosmetic: never read by the
    // sim, no prediction.
    app.component::<Profile>().replicate();

    // Match status and scoreboard: server-decided display data, changes about
    // once a second (clock, ping) or on deaths at most, never read by the sim,
    // so no prediction.
    app.component::<MatchStatus>().replicate();
    // Constant for a server's life, shown by clients only: plain replication.
    app.component::<FogRules>().replicate();
    app.component::<Standing>().replicate();

    app.component::<Arena>().replicate_once();
    // Changeable between attempts of a scene (the walls a step sets up) and by
    // the room's tuning (size, physics, turn timing). Not predicted: a
    // director changes them only while every rider is retired, with a hold
    // longer than a rollback, so a re-simulated tick never sees other values
    // than the server did. `TurnInterval` is the room's turn rule, read by
    // the sim like `SimParams`.
    app.component::<ArenaSize>().replicate();
    app.component::<WallSegments>().replicate();
    app.component::<SimParams>().replicate();
    app.component::<NetParams>().replicate();
    app.component::<TurnInterval>().replicate();

    // Appended last. Teams (on the match status entity) and announcements:
    // server-decided display data changing on events only.
    app.component::<Teams>().replicate();
    app.component::<Announcement>().replicate();
    // Zones: decided by the server alone (ZONE-27) and never read by the sim,
    // so no prediction. `ZoneBehavior` and `ZoneMemory` stay local.
    app.component::<Zone>().replicate();
    app.component::<ZoneMeter>().replicate();
    app.component::<ZoneStyle>().replicate();

    // Appended last. Soldiers (`docs/specs/gameplay/soldier.md`): a player's
    // second pawn, its own entity, predicted by its owner like a rider. The
    // marker and the link are fixed at spawn; `SoldierOf` is mapped, `OnFoot`
    // derived. Where it stands and looks is what its walk changes every tick:
    // predicted, interpolated for the others. Alive, ammo and reload are the
    // server's alone (shots and splats are not predicted): plain replication.
    app.component::<Soldier>().replicate_once();
    app.component::<SoldierOf>().replicate_once();
    app.component::<Footing>()
        .replicate()
        .predict()
        .add_interpolation_with(lerp_footing);
    app.component::<SoldierState>().replicate();
    app.add_channel::<ShotChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..Default::default()
    })
    .add_direction(NetworkDirection::Bidirectional);
    app.register_message::<FireShot>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<ShotFired>()
        .add_direction(NetworkDirection::ServerToClient);

    // Appended last. Replays: the match id, and the server's file of a match
    // that ended, sent in small pieces the client acknowledges.
    app.component::<ReplayMatch>().replicate();
    app.add_channel::<ReplayChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        // Behind everything a game needs.
        priority: 0.1,
        ..Default::default()
    })
    .add_direction(NetworkDirection::Bidirectional);
    app.register_message::<ReplayPiece>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<ReplayAck>()
        .add_direction(NetworkDirection::ClientToServer);

    // ActionState is local per-tick state (written by input systems, read by
    // simulate_riders). Not replicated — the lightyear input system handles
    // transmitting the value. Both sides add it manually on their entity.
}

// Discrete snapshots keep cardinal turns on the tick they happened.
fn step<T>(start: T, end: T, t: f32) -> T {
    if t >= 1.0 { end } else { start }
}

/// A walking soldier glides: its position and its yaw (the short way round)
/// in between; the pitch follows the yaw.
fn lerp_footing(start: Footing, end: Footing, t: f32) -> Footing {
    let t64 = f64::from(t.clamp(0.0, 1.0));
    let yaw_delta = end.aim.yaw.wrapping_sub(start.aim.yaw) as i16;
    let pitch_delta = i32::from(end.aim.pitch) - i32::from(start.aim.pitch);
    Footing {
        position: start.position.lerp(end.position, t64),
        aim: Aim {
            yaw: start
                .aim
                .yaw
                .wrapping_add((f64::from(yaw_delta) * t64) as i16 as u16),
            pitch: (i32::from(start.aim.pitch) + (f64::from(pitch_delta) * t64) as i32) as i16,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kill_line_names_the_victim_and_the_killer_and_skips_the_unnamed() {
        use bevy_ecs::entity::Entity;
        let (a, b, gone) = (
            Entity::from_raw_u32(1).unwrap(),
            Entity::from_raw_u32(2).unwrap(),
            Entity::from_raw_u32(3).unwrap(),
        );
        let names = |e: Entity| match e {
            e if e == a => Some(("a".to_owned(), 1)),
            e if e == b => Some(("b".to_owned(), 2)),
            _ => None,
        };
        let record = |victim, cause| DeathRecord {
            tick: None,
            victim,
            cause,
        };
        assert_eq!(
            KillLine::of(&record(a, DeathCause::Trail(b)), names),
            Some(KillLine {
                victim: "a".into(),
                victim_color: 1,
                cause: KillCause::Trail {
                    killer: "b".into(),
                    color: 2
                },
            })
        );
        assert_eq!(
            KillLine::of(&record(b, DeathCause::Wall), names).map(|l| l.cause),
            Some(KillCause::Wall)
        );
        assert_eq!(
            KillLine::of(&record(gone, DeathCause::OwnTrail), names),
            None
        );
        assert_eq!(
            KillLine::of(&record(a, DeathCause::Trail(gone)), names),
            None
        );
    }

    #[test]
    fn sanitize_strips_invisible_and_bidi_characters() {
        // Right-to-left override, zero-width space, BOM, soft hyphen.
        assert_eq!(sanitize_name("\u{202E}Neo\u{200B}\u{FEFF}\u{AD}"), "Neo");
        assert_eq!(sanitize_name("a\u{2066}b\u{2069}"), "ab");
        assert_eq!(sanitize_name("\u{200B}\u{202E}"), DEFAULT_NAME);
        // Exotic spaces become one plain space.
        assert_eq!(sanitize_name("a\u{00A0}\u{3000} b"), "a b");
    }

    #[test]
    fn sanitize_chat_cleans_and_drops_empty() {
        assert_eq!(
            sanitize_chat("  héllo \u{202E}wörld\n"),
            Some("héllo wörld".into())
        );
        assert_eq!(sanitize_chat("\u{200B}\t \u{7}"), None);
        assert_eq!(sanitize_chat(""), None);
        let long = "a".repeat(MAX_CHAT_CHARS + 50);
        assert_eq!(
            sanitize_chat(&long).unwrap().chars().count(),
            MAX_CHAT_CHARS
        );
        assert_eq!(sanitize_chat(&"a".repeat(MAX_CHAT_RAW_BYTES + 1)), None);
    }

    #[test]
    fn set_look_round_trips_through_postcard() {
        for shape in RiderShape::ALL {
            let look = SetLook {
                color: 0x12_34_56,
                shape,
            };
            let mut buffer = [0u8; 16];
            let bytes = postcard::to_slice(&look, &mut buffer).unwrap();
            assert_eq!(postcard::from_bytes::<SetLook>(bytes).unwrap(), look);
        }
    }

    #[test]
    fn a_pose_round_trips_every_heading_and_sends_it_as_one_byte() {
        let position = glam::DVec2::new(-12.5, 1_000.25);
        let mut buffer = [0u8; 32];
        let bare = postcard::to_slice(&position, &mut buffer).unwrap().len();
        for heading in [
            glam::Vec2::X,
            glam::Vec2::Y,
            glam::Vec2::NEG_X,
            glam::Vec2::NEG_Y,
        ] {
            let pose = Pose::new(position, heading);
            let bytes = postcard::to_slice(&pose, &mut buffer).unwrap();
            assert_eq!(bytes.len(), bare + 1);
            assert_eq!(postcard::from_bytes::<Pose>(bytes).unwrap(), pose);
        }
        // A heading code past the four is a corrupt packet, not a heading.
        let mut bytes = postcard::to_slice(&Pose::default(), &mut buffer)
            .unwrap()
            .to_vec();
        *bytes.last_mut().unwrap() = 4;
        assert!(postcard::from_bytes::<Pose>(&bytes).is_err());
    }

    #[test]
    fn server_figures_round_trip_and_stay_small() {
        let figures = ServerFigures {
            tick_p50_us: 420,
            tick_p99_us: 1_250,
            overruns: 3,
            humans: 2,
            bots: 5,
            loss_bp: 150,
            bytes_in_per_sec: 1_800,
            bytes_out_per_sec: 14_000,
            bot_p99_us: 400,
            loop_gap_max_us: 1_200,
            packets_out_per_sec: 60,
            fragments_out_per_sec: 2,
        };
        let mut buffer = [0u8; 64];
        let bytes = postcard::to_slice(&figures, &mut buffer).unwrap();
        assert!(bytes.len() <= 24, "{} bytes", bytes.len());
        assert_eq!(
            postcard::from_bytes::<ServerFigures>(bytes).unwrap(),
            figures
        );
        assert_eq!(figures.tick_p99_ms(), 1.25);
        assert_eq!(figures.bot_p99_ms(), 0.4);
        assert_eq!(figures.loop_gap_max_ms(), 1.2);
        assert_eq!(figures.loss(), 0.015);
        let on = FiguresSubscription { on: true };
        let bytes = postcard::to_slice(&on, &mut buffer).unwrap();
        assert_eq!(
            postcard::from_bytes::<FiguresSubscription>(bytes).unwrap(),
            on
        );
    }

    #[test]
    fn name_key_ignores_case_and_spacing() {
        assert_eq!(name_key("Neo"), name_key("nEo"));
        assert_eq!(name_key("N e o"), name_key("neo"));
        assert_ne!(name_key("Neo 2"), name_key("Neo"));
    }

    #[test]
    fn every_constant_is_part_of_the_protocol_id() {
        let source = include_str!("constants.rs");
        let declared: Vec<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("pub const "))
            .filter_map(|rest| rest.split(':').next())
            .collect();
        assert!(declared.len() > 10, "constants.rs was not parsed");
        for name in declared {
            assert!(
                SIM_CONSTANTS.iter().any(|(listed, _)| *listed == name),
                "{name} is not in SIM_CONSTANTS: add it so a retune changes PROTOCOL_ID"
            );
        }
    }

    #[test]
    fn every_turn_timing_constant_is_part_of_the_protocol_id() {
        let source = include_str!("protocol.rs");
        let declared: Vec<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("pub const TURN_"))
            .filter_map(|rest| rest.split(':').next())
            .collect();
        assert!(declared.len() >= 5, "protocol.rs was not parsed");
        for suffix in declared {
            let name = format!("TURN_{suffix}");
            assert!(
                SIM_CONSTANTS.iter().any(|(listed, _)| *listed == name),
                "{name} is not in SIM_CONSTANTS: add it so a retune changes PROTOCOL_ID"
            );
        }
    }

    #[test]
    fn protocol_id_depends_on_the_sim_constants() {
        assert_ne!(PROTOCOL_ID, PROTOCOL_VERSION);
        assert!(SIM_CONSTANTS.iter().all(|(_, bits)| *bits != 0));
    }

    #[test]
    fn sanitize_strips_controls_trims_and_caps() {
        assert_eq!(sanitize_name("  Neo \u{7}\n"), "Neo");
        assert_eq!(sanitize_name("a\tb"), "ab");
        assert_eq!(sanitize_name(""), DEFAULT_NAME);
        assert_eq!(sanitize_name(" \u{0}  "), DEFAULT_NAME);
        assert_eq!(
            sanitize_name(&"x".repeat(40)).chars().count(),
            MAX_NAME_CHARS
        );
        // Multi-byte characters are counted, never sliced mid-codepoint.
        assert_eq!(
            sanitize_name(&"é".repeat(40)).chars().count(),
            MAX_NAME_CHARS
        );
    }

    /// The hello id is `PROTOCOL_ID` at the compiled rate and another id at
    /// any other; a refused client reads the server's rate back out of it.
    #[test]
    fn the_hello_id_carries_the_session_rate() {
        assert_eq!(session_protocol_id(TICK_HZ), PROTOCOL_ID);
        for hz in [30.0, 60.0, 240.0, 1000.0] {
            let id = session_protocol_id(hz);
            assert_ne!(id, PROTOCOL_ID, "{hz}");
            assert_eq!(rate_of_session_id(id), Some(hz as u32), "{hz}");
        }
        assert_ne!(session_protocol_id(60.0), session_protocol_id(240.0));
        // A different build's id, or a fractional rate, names no rate.
        assert_eq!(rate_of_session_id(PROTOCOL_ID.wrapping_add(1)), None);
        assert_eq!(rate_of_session_id(session_protocol_id(59.94)), None);
    }

    #[test]
    fn a_rate_mismatch_says_what_rate_the_server_runs_at() {
        let refusal = JoinRejection::VersionMismatch {
            server: session_protocol_id(60.0),
        };
        assert!(
            refusal
                .describe(session_protocol_id(120.0))
                .contains("server runs at 60 Hz"),
            "{refusal}"
        );
        let build = JoinRejection::VersionMismatch {
            server: PROTOCOL_ID.wrapping_add(1),
        };
        assert!(
            build.to_string().contains("Incompatible game version"),
            "{build}"
        );
    }
}
