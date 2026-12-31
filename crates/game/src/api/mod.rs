//! The Engine API: the plain-Rust vocabulary a mode is written against. A mode
//! builds a [`ModeSetup`], then reads a [`ModeView`] of each tick and queues
//! [`ModeCommand`]s through [`ModeApi`]; the runner ([`crate::mode`]) applies
//! them. Riders and zones are named by handles, never by entity.

mod command;
mod setup;
mod view;

use std::collections::BTreeMap;

use bevy_math::Vec2;
use serde::{Deserialize, Serialize};
use shared::Turn;

/// The `roster` value that names the builtin one.
pub use scene::room::BUILTIN as BUILTIN_ROSTER;
/// Whether a path a mode or a room names stays inside its folder.
pub use scene::room::is_inside;
/// A scripted move and a start heading, as a [`SpawnRiderSpec`] takes them, and
/// the reader of written scripts.
pub use scene::{
    Action, Heading, MAX_SCRIPT_ENTRIES, MAX_TRAIL_CORNERS, MAX_WALLS, Time, parse_script,
};

pub use shared::{BannerKind, HudBanner, HudBar, HudCounter, HudRect, ModeCue, ModeHud};

pub use bots::zones::ZoneRole;
pub use command::{ModeApi, ModeCommand, RoundWinner};
pub use setup::{ATTACK_RATE, DEFEND_RATE, IDLE_REGEN_RATE};
pub use setup::{
    ArenaOverrides, ArenaSetup, BotSetup, BotsOverrides, MAX_ZONES, MatchOverrides, MatchSetup,
    ModeOverrides, ModeSetup, PhysicsOverrides, RoundOverrides, TEAM_SPREAD, ValidatedSetup,
    ZoneSpec,
};
pub(crate) use setup::{check_walls, physics_is_sane};
pub use view::{MatchPhaseView, ModeView, ZoneEventKind, ZoneEventView};

/// Most commands one tick may queue; the rest are dropped.
pub const MAX_COMMANDS_PER_TICK: usize = 256;

/// A rider, for the whole mode. Never reused.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct RiderHandle(pub u32);

impl RiderHandle {
    /// The human of a solo mode.
    pub const PLAYER: Self = Self(0);
}

/// A zone, by its place in the mode's list.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ZoneHandle(pub u32);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RiderView {
    pub handle: RiderHandle,
    pub name: String,
    pub is_human: bool,
    pub alive: bool,
    pub position: Vec2,
    pub heading: Vec2,
    /// Realized speed, world units per second (walls slow it).
    pub speed: f32,
    /// Cruise multiplier.
    pub speed_mult: f32,
    pub rubber: f32,
    pub rubber_ratio: f32,
    pub colliding: bool,
    pub braking: bool,
    /// A turn pressed now would be executed.
    pub may_turn: bool,
    pub team: Option<u8>,
    pub score: i32,
    pub kills: u32,
    pub deaths: u32,
}

/// The first human's input on this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HumanInputView {
    pub turn: Turn,
    pub brake: bool,
    /// Pressed on this tick, not held on the last one.
    pub brake_pressed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeathView {
    pub victim: RiderHandle,
    pub victim_name: String,
    /// Whose trail the victim hit; `None` for a wall.
    pub killer: Option<RiderHandle>,
    pub killer_name: Option<String>,
    pub is_wall: bool,
    pub is_self: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ZoneView {
    pub handle: ZoneHandle,
    pub name: String,
    pub center: Vec2,
    /// Half the diagonal for a rectangle.
    pub radius: f32,
    pub team: Option<u8>,
    pub progress: f32,
    pub captured: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpawnRiderSpec {
    /// Also seeds a safe spawn and a bot's brain.
    pub name: String,
    pub kind: SpawnKind,
    /// A fixed start; `None` asks for a safe spawn.
    pub at: Option<(Vec2, Heading)>,
    /// Starting cruise multiplier, 1 by default.
    pub speed: Option<f32>,
    /// Starting rubber, the arena's full rubber by default.
    pub rubber: Option<f32>,
    /// Corners laid already, oldest first; needs `at`.
    pub trail: Vec<Vec2>,
}

impl SpawnRiderSpec {
    /// A safe spawn with the default speed and rubber.
    pub fn new(name: impl Into<String>, kind: SpawnKind) -> Self {
        Self {
            name: name.into(),
            kind,
            at: None,
            speed: None,
            rubber: None,
            trail: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpawnKind {
    /// Places a human's rider in a new life; `None` is the first human.
    Human { target: Option<RiderHandle> },
    /// Moves by tick from its placement.
    Scripted { script: BTreeMap<u32, Action> },
    /// `build` is a personality name (`bots::spec::BuildSpec`).
    Bot {
        build: String,
        difficulty: Option<u32>,
    },
}
