//! Player entity components + input type.

use bevy_ecs::entity::{EntityMapper, MapEntities};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use glam::{DVec2, Vec2};
use serde::{Deserialize, Serialize};

use crate::ActionState;
use crate::constants::{BASE_RUBBER, MIN_TURN_INTERVAL_SECS, TICK_HZ};

/// Marker for a player entity (the lightcycle).
#[derive(Component, Default, Serialize, Deserialize, Reflect)]
#[require(
    PlayerId,
    Profile,
    Pose,
    Life,
    Drive,
    SpeedMult,
    Grinding,
    IsColliding,
    Braking,
    ShouldHandleDeath,
    super::trail::Trail,
    ActionState<PlayerInput>
)]
pub struct Player;

/// Shortest gap between two executed turns of any rider, in ticks (at least
/// 1). The room's rule: a component of the Arena, set by whoever runs the game
/// and replicated with it, so a prediction knows it from its first tick.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Reflect)]
pub struct TurnInterval(pub u16);

impl TurnInterval {
    /// `secs` in ticks at `hz` ticks per second, rounded up (a turn never
    /// comes sooner than `secs`), at least one tick.
    pub const fn from_secs(secs: f64, hz: f64) -> Self {
        let exact = secs * hz;
        let whole = if exact > 0.0 { exact as u64 } else { 0 };
        // Rounded up, with slack for `0.1 * 120.0` landing a hair above 12.
        let ticks = if (whole as f64) < exact - 1e-9 {
            whole + 1
        } else {
            whole
        };
        let ticks = if ticks < 1 { 1 } else { ticks };
        Self(if ticks > u16::MAX as u64 {
            u16::MAX
        } else {
            ticks as u16
        })
    }
}

impl Default for TurnInterval {
    fn default() -> Self {
        Self::from_secs(MIN_TURN_INTERVAL_SECS, TICK_HZ)
    }
}

/// Stable identity across respawns. Replicated to every client, so it is an
/// opaque label (`human-3`, `bot-1`) and never carries a network address.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize, Reflect)]
pub struct PlayerId(pub String);

/// What a rider is called and looks like. `name` is display-only (identity
/// stays in `PlayerId`; e.g. `"Player"`, `"trapper-2500 #3"`). `color` and
/// `shape` are chosen by the player and changeable live (see `SetLook`), so
/// the whole component replicates plainly. Cosmetic: never read by the sim.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Profile {
    pub name: String,
    pub color: PlayerColor,
    pub shape: RiderShape,
}

impl Profile {
    /// A profile with the default look.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// Where a rider is and which way it faces.
///
/// `position` is `f64`: the rubber approach closes in on an obstacle for
/// minutes by steps far below `f32`'s resolution (`physics::approach_step`).
/// Readers that only draw or plan take [`Pose::pos_f32`]. `heading` is a unit
/// vector constrained to ±X / ±Y; turns are 90° component swaps. On the wire
/// the heading is one byte (`heading_wire`), the position a full `DVec2`.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Pose {
    pub position: DVec2,
    #[serde(with = "heading_wire")]
    pub heading: Vec2,
}

impl Pose {
    pub const fn new(position: DVec2, heading: Vec2) -> Self {
        Self { position, heading }
    }

    /// The position at drawing precision.
    pub fn pos_f32(self) -> Vec2 {
        self.position.as_vec2()
    }
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            position: DVec2::ZERO,
            heading: Vec2::X,
        }
    }
}

/// A heading is always ±X / ±Y: it travels as the index of one of the four.
mod heading_wire {
    use glam::Vec2;
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    const HEADINGS: [Vec2; 4] = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];

    pub fn serialize<S: Serializer>(heading: &Vec2, serializer: S) -> Result<S::Ok, S::Error> {
        // A heading off the four never comes out of the sim; the dominant axis
        // keeps a stray one deterministic instead of failing a send.
        let code: u8 = if heading.x.abs() >= heading.y.abs() {
            if heading.x >= 0.0 { 0 } else { 2 }
        } else if heading.y >= 0.0 {
            1
        } else {
            3
        };
        code.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec2, D::Error> {
        let code = u8::deserialize(deserializer)?;
        HEADINGS
            .get(usize::from(code))
            .copied()
            .ok_or_else(|| D::Error::custom("heading code out of range"))
    }
}

/// Current speed multiplier (1.0 = base speed): the realized speed after the
/// wall slowdown and the brake. An output of the tick, never read by the next.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct SpeedMult(pub f32);

impl SpeedMult {
    pub const fn base() -> Self {
        Self(1.0)
    }
}

/// Packed RGB `(r<<16)|(g<<8)|b`. Chosen by the player and changeable live
/// (see `SetLook`), so it is replicated, not fixed at spawn.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Reflect)]
pub struct PlayerColor(pub u32);

impl PlayerColor {
    /// Only the low 24 bits are a color; the rest is wire hygiene.
    pub const MASK: u32 = 0x00FF_FFFF;

    /// Color of a rider whose player never chose one. `Default::default()`
    /// is this, not black.
    pub const DEFAULT: Self = Self(0x00FFCC);

    /// `rgb` with everything above the 24 color bits dropped.
    pub const fn masked(rgb: u32) -> Self {
        Self(rgb & Self::MASK)
    }
}

impl Default for PlayerColor {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Outline drawn for a rider. Cosmetic: no hitbox, centered on the head point.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash, Reflect)]
pub enum RiderShape {
    #[default]
    Circle,
    Triangle,
    Square,
    Diamond,
    Hexagon,
    Chevron,
}

impl RiderShape {
    pub const ALL: [Self; 6] = [
        Self::Circle,
        Self::Triangle,
        Self::Square,
        Self::Diamond,
        Self::Hexagon,
        Self::Chevron,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Circle => "Circle",
            Self::Triangle => "Triangle",
            Self::Square => "Square",
            Self::Diamond => "Diamond",
            Self::Hexagon => "Hexagon",
            Self::Chevron => "Chevron",
        }
    }
}

/// Whether a rider lives and which life it is on. The entity persists across
/// deaths for respawn.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Life {
    /// Toggled on death.
    pub alive: bool,
    /// Human life identity. `None` for a rider that never respawns by hand
    /// (bots, scripted riders): its untagged turns are eligible
    /// ([`Turn::eligible_turn`]). Prediction restores it during rollback.
    pub generation: Option<LifeGeneration>,
}

impl Life {
    /// Not alive yet, on `generation`.
    pub const fn unplaced(generation: Option<LifeGeneration>) -> Self {
        Self {
            alive: false,
            generation,
        }
    }

    /// Alive, on `generation`.
    pub const fn living(generation: Option<LifeGeneration>) -> Self {
        Self {
            alive: true,
            generation,
        }
    }
}

/// The motion state the next tick reads besides the [`Pose`]: what the sim
/// writes and a rollback must restore. Mirrors `physics::RiderState` minus the
/// pose and the room's turn interval. Predicted as one component.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Drive {
    /// Inertial cruise speed multiplier: grind from both sides accelerates it
    /// (capped at `MAX_SPEED_MULT`), it fades exponentially toward 1.0 in open
    /// space, and each turn costs `TURN_SPEED_FACTOR` of it. `SpeedMult` is the
    /// realized speed after the wall slowdown.
    pub target_speed: f32,
    /// Rubber meter. Clamped to `[0, BASE_RUBBER]`. Reaching 0 → death.
    pub rubber: f32,
    /// Brake tank: 1 full, 0 empty. Braking drains it, a released brake refills
    /// it; full on placement, empty on death.
    pub brake_tank: f32,
    /// Ticks before this rider may execute its next turn; 0 = ready. A turn
    /// inside it is not executed.
    pub cooldown: u16,
    /// Ticks before rubber may regenerate again after losing distance; 0 = ready.
    pub rubber_regen_cooldown: u16,
}

impl Drive {
    /// A full brake tank.
    pub const FULL_TANK: f32 = 1.0;
    /// An empty brake tank.
    pub const EMPTY_TANK: f32 = 0.0;

    /// A rider that is not riding: stopped, no rubber, empty tank, no cooldown.
    pub const DEAD: Self = Self {
        target_speed: 0.0,
        rubber: 0.0,
        brake_tank: Self::EMPTY_TANK,
        cooldown: 0,
        rubber_regen_cooldown: 0,
    };
}

impl Default for Drive {
    fn default() -> Self {
        Self {
            target_speed: 1.0,
            rubber: BASE_RUBBER,
            brake_tank: Self::FULL_TANK,
            cooldown: 0,
            rubber_regen_cooldown: 0,
        }
    }
}

/// What a human sees of a rider's standing: the scoreboard line. Server-decided
/// display data, never read by the sim.
#[derive(
    Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct Standing {
    pub score: crate::Score,
    /// `None` in a room without teams.
    pub team: Option<crate::TeamId>,
    /// Round-trip time of a human's link in milliseconds, as the server
    /// measures it (about once a second); `None` for a rider with no link
    /// (bots).
    pub round_trip: Option<u16>,
}

/// What a sensor ray touched: an arena wall or the trail of rider `Id`.
/// Pure physics names riders by an opaque `u64` (entity bits in the sim, an
/// index in the bots); components hold the `Entity`, which replication maps
/// to the receiving world's own.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Reflect)]
pub enum Contact<Id = u64> {
    Wall,
    Trail(Id),
}

impl<Id> Contact<Id> {
    pub fn map<To>(self, f: impl FnOnce(Id) -> To) -> Contact<To> {
        match self {
            Self::Wall => Contact::Wall,
            Self::Trail(id) => Contact::Trail(f(id)),
        }
    }
}

impl MapEntities for Contact<Entity> {
    fn map_entities<M: EntityMapper>(&mut self, mapper: &mut M) {
        if let Self::Trail(rider) = self {
            *rider = mapper.get_mapped(*rider);
        }
    }
}

/// What each side sensor grinds (within `GRIND_RANGE`, so it earns speed),
/// whose trail included; `None` on a side that earns nothing. An output of the
/// tick, never read by the next.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Grinding {
    #[entities]
    pub left: Option<Contact<Entity>>,
    #[entities]
    pub right: Option<Contact<Entity>>,
}

impl Grinding {
    /// Grinding anything: the tick earned speed.
    pub fn any(&self) -> bool {
        self.left.is_some() || self.right.is_some()
    }

    /// Grinding `contact` on either side.
    pub fn touches(&self, contact: Contact<Entity>) -> bool {
        self.left == Some(contact) || self.right == Some(contact)
    }
}

/// True while the front sensor ray is inside the rubber zone (at least
/// `SLOW_DOWN_DISTANCE`, wider with speed). Local: every runner that simulates
/// the rider computes it; only the owner's client reads it.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct IsColliding(pub bool);

/// Armed while alive; cleared when death cleanup has run. Local to each
/// runner's sim.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct ShouldHandleDeath(pub bool);

/// Human life identity: a connection nonce in the high 64 bits and a life
/// counter in the low 64 bits. The value of [`Life::generation`].
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Reflect)]
pub struct LifeGeneration(pub u128);

impl LifeGeneration {
    pub fn for_session(nonce: u64) -> Self {
        Self((nonce as u128) << 64)
    }

    pub fn next(self) -> Option<Self> {
        // Never let the life counter overflow into another connection nonce.
        ((self.0 as u64) != u64::MAX).then(|| Self(self.0 + 1))
    }
}

/// True on a tick the brake acted: alive, brake held, tank not empty. Output
/// of the tick; replicated for the brake light every viewer draws.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Braking(pub bool);

/// Client → server input of one tick (lightyear `Input` type). A held state
/// is a field here; a one-shot action is a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct PlayerInput {
    pub turn: Turn,
    /// The brake is held. Acts only on a living rider, whatever its life.
    pub brake: bool,
}

impl From<Turn> for PlayerInput {
    /// The turn, brake released.
    fn from(turn: Turn) -> Self {
        Self { turn, brake: false }
    }
}

/// The turn of one tick. Humans' turns carry the life they were pressed in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum Turn {
    #[default]
    None,
    Left,
    Right,
    LeftFor(u128),
    RightFor(u128),
}

impl Turn {
    /// Untagged turns are for bots only (a rider with no generation); humans
    /// must match the current life.
    pub fn eligible_turn(self, life: Option<LifeGeneration>) -> Self {
        match (self, life) {
            (Self::LeftFor(generation), Some(life)) if generation == life.0 => Self::Left,
            (Self::RightFor(generation), Some(life)) if generation == life.0 => Self::Right,
            (Self::Left | Self::Right, None) => self,
            _ => Self::None,
        }
    }
}

impl bevy_ecs::entity::MapEntities for PlayerInput {
    fn map_entities<M: EntityMapper>(&mut self, _entity_mapper: &mut M) {}
}
