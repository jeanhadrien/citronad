//! The file's own types: the state of one tick ([`Frame`]) and what happened
//! on it. Mirrors of the game's components, never the components themselves:
//! an old file must stay readable after they change. Changing a type here
//! needs a new `FORMAT_VERSION`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A player of one file, stable while its `PlayerId` label is.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct PlayerKey(pub u16);

/// The state of one tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub arena: Option<ArenaState>,
    pub status: Option<Status>,
    pub announcement: Option<Announced>,
    pub teams: Option<Vec<Team>>,
    pub fog: Option<Fog>,
    pub players: BTreeMap<PlayerKey, PlayerState>,
    pub zones: BTreeMap<u16, ZoneState>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArenaState {
    pub width: f32,
    pub height: f32,
    pub walls: Vec<[f32; 4]>,
    pub sim: Physics,
    pub net: Net,
    pub turn_interval: u16,
}

/// `shared::SimParams`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Physics {
    pub base_speed: f32,
    pub max_speed_mult: f32,
    pub min_speed_mult: f32,
    pub turn_speed_factor: f32,
    pub speed_decay_per_sec: f32,
    pub speed_recover_per_sec: f32,
    pub grind_range: f32,
    pub arena_wall_grind: f32,
    pub grind_accel_per_sec: f32,
    pub own_grind_min_from_head: u32,
    pub base_rubber: f32,
    pub rubber_cost: f32,
    pub rubber_regen_per_sec: f32,
    pub rubber_regen_floor: f32,
    pub rubber_regen_delay_secs: f32,
    pub rubber_approach_per_sec: f32,
    pub slow_down_distance: f32,
    pub trail_max_length: f32,
    pub spawn_clearance: f32,
    pub spawn_forward_secs: f32,
    pub spawn_wall_margin: f32,
    pub brake_decel_per_sec: f32,
    pub brake_drain_per_sec: f32,
    pub brake_refill_per_sec: f32,
    pub on_foot: bool,
    pub raygun: bool,
    pub walk_speed: f32,
    pub reload_duration_secs: f32,
    pub soldier_radius: f32,
    pub rider_radius: f32,
    pub trail_height: f32,
    pub rider_height: f32,
    pub soldier_height: f32,
    pub eye_height: f32,
}

/// `shared::NetParams`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Net {
    pub late_window_ticks: u32,
    pub max_lead_ticks: i32,
    pub queue_cap: u32,
    pub batch_max: u32,
    pub resend_ticks: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Free,
    Break,
    Countdown,
    Playing,
    WindDown,
    MatchOver,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub mode_name: String,
    pub rounds: u32,
    pub round: u32,
    pub phase: Phase,
    pub secs_left: Option<u16>,
    pub winner: Option<String>,
    pub round_end_reason: Option<String>,
    /// In the recorded runner's tick numbering.
    pub unfreeze_tick: Option<u32>,
    pub respawn_now: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Announced {
    pub seq: u32,
    pub text: String,
    pub color: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub kills: u32,
    pub deaths: u32,
    pub wins: u32,
    pub points: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Team {
    pub id: u8,
    pub name: String,
    pub hue: f32,
    pub spread: f32,
    pub score: Tally,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fog {
    pub glow: bool,
    pub sparks: bool,
    pub cone_angle: f32,
    pub cone_range: f32,
    pub proximity_radius: f32,
    pub glow_radius: Option<f32>,
    pub sparks_radius: f32,
    pub sparks_secs: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    #[default]
    Circle,
    Triangle,
    Square,
    Diamond,
    Hexagon,
    Chevron,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerInfo {
    /// The `PlayerId` label (`human-3`, `bot-1`): never an address.
    pub id: String,
    pub name: String,
    pub color: u32,
    pub shape: Shape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub score: Tally,
    pub team: Option<u8>,
    pub round_trip: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerState {
    pub info: PlayerInfo,
    pub standing: Standing,
    pub rider: Option<RiderState>,
    pub soldier: Option<SoldierFrame>,
}

/// What a side sensor grinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Contact {
    Wall,
    Trail(PlayerKey),
}

/// `shared::Drive`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    pub target_speed: f32,
    pub rubber: f32,
    pub brake_tank: f32,
    pub cooldown: u16,
    pub rubber_regen_cooldown: u16,
}

/// `shared::Turn`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Steer {
    #[default]
    None,
    Left,
    Right,
    LeftFor(u128),
    RightFor(u128),
}

/// `shared::PlayerInput`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub turn: Steer,
    pub brake: bool,
    pub walk: (i8, i8),
    pub aim: (u16, i16),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RiderState {
    pub x: f64,
    pub y: f64,
    /// 0 +X, 1 +Y, 2 -X, 3 -Y.
    pub heading: u8,
    pub alive: bool,
    pub generation: Option<u128>,
    /// `None`: the recorder never saw it (an opponent, in a client file).
    pub drive: Option<Drive>,
    pub speed: f32,
    pub grinding: [Option<Contact>; 2],
    pub braking: bool,
    pub colliding: bool,
    /// The trail's corners, oldest first.
    pub trail: Vec<[f64; 2]>,
    /// `None` like `drive`.
    pub input: Option<Input>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoldierFrame {
    pub x: f64,
    pub y: f64,
    pub yaw: u16,
    pub pitch: i16,
    pub alive: bool,
    pub ammo: u8,
    pub reload: u16,
    pub input: Option<Input>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Region {
    Circle { center: [f32; 2], radius: f32 },
    Rect { a: [f32; 2], b: [f32; 2] },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Owner {
    #[default]
    Neutral,
    Team(u8),
    Rider(PlayerKey),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Capturing {
    #[default]
    Idle,
    Active,
    Contested,
    Collapsed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoneState {
    pub region: Region,
    pub owner: Owner,
    pub progress: f32,
    pub state: Capturing,
    pub segments: u8,
    pub spin: f32,
    pub full_spin: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cause {
    Wall,
    OwnTrail,
    Trail { killer: String, color: u32 },
    Shot { killer: String, color: u32 },
    Splat { killer: String, color: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hit {
    Nothing,
    Floor,
    Wall,
    Trail,
    Rider,
    Soldier,
}

/// Something that happens once, on one tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    Kill {
        victim: Option<PlayerKey>,
        killer: Option<PlayerKey>,
        name: String,
        color: u32,
        cause: Cause,
    },
    Shot {
        origin: [f32; 3],
        end: [f32; 3],
        color: u32,
        hit: Hit,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnRefusal {
    StaleLife,
    NotAlive,
    QueueFull,
    TooFarAhead,
    TooLate,
    NotEligible,
    TooSoon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Applied { server_tick: u32 },
    Rejected(TurnRefusal),
}

/// The own rider at one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
    pub alive: bool,
}

/// The own rider at the tick a rollback reached, as predicted before it and
/// as it left it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Correction {
    pub before: Spot,
    pub after: Spot,
}

/// What only an online client's file holds: how its picture and the server's
/// came apart. Ticks are the client's numbering unless said otherwise; the
/// moment is the one of the record that holds the entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NetEntry {
    /// The clocks at this record: the server tick the client estimates now,
    /// and the tick (and fraction) opponents are drawn at.
    Clock {
        server_tick: u32,
        interpolation_tick: u32,
        overstep: f32,
    },
    /// The own rider as a rollback re-simulated `tick`; the first prediction
    /// stays in the record of that tick.
    Replayed {
        tick: u32,
        x: f64,
        y: f64,
        heading: u8,
        alive: bool,
        drive: Option<Drive>,
        input: Input,
    },
    /// A rider as the server sent it, for server tick `tick`.
    Received {
        tick: u32,
        player: PlayerKey,
        x: f64,
        y: f64,
        heading: u8,
        alive: bool,
    },
    /// A correction from the server: ticks `from..=to` were simulated again,
    /// none when `from` is past `to` (the state of `to` was only replaced).
    Rollback {
        from: u32,
        to: u32,
        /// `None`: the client had no rider of its own.
        own: Option<Correction>,
    },
    /// The client renumbered its ticks by `delta`; older entries keep theirs.
    Resync {
        delta: i32,
    },
    /// A turn left for the server, stamped `tick` (input delay included).
    TurnSent {
        seq: u64,
        tick: u32,
        left: bool,
    },
    TurnVerdict {
        seq: u64,
        verdict: Verdict,
    },
    // Postcard numbers variants: add at the end only.
    /// The link's quality at this record: what the server tick estimate of
    /// [`Self::Clock`] is worth.
    Link {
        rtt_ms: u16,
        jitter_ms: u16,
    },
    /// Truth file only: the server decided `player`'s turn `seq`, on the tick
    /// of the record that holds the entry. A client hears only the newest
    /// verdict, so this is the complete list.
    ServerTurn {
        player: PlayerKey,
        seq: u64,
        /// The tick the server received the turn for.
        stamped: u32,
        verdict: Verdict,
    },
}
