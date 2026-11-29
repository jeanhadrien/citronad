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
    DisplayName,
    Position,
    Direction,
    SpeedMult,
    TargetSpeedMult,
    IsAlive,
    PlayerColor,
    RiderShape,
    Rubber,
    Grinding,
    IsColliding,
    BrakeTank,
    Braking,
    ShouldHandleDeath,
    TurnInterval,
    TurnCooldown,
    super::trail::Trail,
    ActionState<PlayerInput>
)]
pub struct Player;

/// Shortest gap between two executed turns of this rider, in ticks (at least
/// 1). The room's rule, set by whoever runs the game and replicated with the
/// rider so a prediction knows it from its first tick.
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

/// Ticks before this rider may execute its next turn; 0 = ready. A turn
/// inside it is not executed. Predicted (it rolls back with the turns).
#[derive(
    Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Reflect,
)]
pub struct TurnCooldown(pub u16);

/// Stable identity across respawns.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize, Reflect)]
pub struct PlayerId(pub String);

/// Human-readable label replicated once for client rendering. Identity stays
/// in `PlayerId`; this is display-only (e.g. `"Player"`, `"trapper-2500 #3"`).
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize, Reflect)]
pub struct DisplayName(pub String);

/// Round-trip time of a human's link in milliseconds, as the server measures
/// it. Display-only (scoreboard); bots have none.
#[derive(
    Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct RoundTrip(pub u16);

/// World position, in `f64`: the rubber approach closes in on an obstacle
/// for minutes by steps far below `f32`'s resolution (`physics::approach_step`).
/// Readers that only draw or plan take `Position::pos_f32`.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Position(pub DVec2);

impl Position {
    /// The position at drawing precision.
    pub fn pos_f32(self) -> Vec2 {
        self.0.as_vec2()
    }
}

/// Unit heading. Constrained to ±X / ±Y; turns are 90° component swaps.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Direction(pub Vec2);

impl Default for Direction {
    fn default() -> Self {
        Self(Vec2::new(1.0, 0.0))
    }
}

/// Current speed multiplier (1.0 = base speed).
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct SpeedMult(pub f32);

impl SpeedMult {
    pub const fn base() -> Self {
        Self(1.0)
    }
}

/// Inertial cruise speed multiplier: grind from both sides accelerates it
/// (capped at `MAX_SPEED_MULT`), it fades exponentially toward 1.0 in open
/// space, and each turn costs `TURN_SPEED_FACTOR` of it.
/// `SpeedMult` is the realized speed after the wall slowdown.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Reflect)]
pub struct TargetSpeedMult(pub f32);

impl Default for TargetSpeedMult {
    fn default() -> Self {
        Self(1.0)
    }
}

/// Packed RGB `(r<<16)|(g<<8)|b`. Chosen by the player and changeable live
/// (see `SetLook`), so it is replicated, not fixed at spawn.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Reflect)]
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
#[derive(
    Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash, Reflect,
)]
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

/// Alive flag. Toggled on death, the entity persists for respawn.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct IsAlive(pub bool);

/// Rubber meter. Clamped to `[0, BASE_RUBBER]`. Reaching 0 → death.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Reflect)]
pub struct Rubber(pub f32);

impl Default for Rubber {
    fn default() -> Self {
        Self(BASE_RUBBER)
    }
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
/// whose trail included; `None` on a side that earns nothing.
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
/// `SLOW_DOWN_DISTANCE`, wider with speed).
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct IsColliding(pub bool);

/// Armed while alive; cleared when death cleanup has run.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
pub struct ShouldHandleDeath(pub bool);

/// Human life identity: a connection nonce in the high 64 bits and a life
/// counter in the low 64 bits. Prediction restores both during rollback.
#[derive(Component, Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Reflect)]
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

/// Brake tank: 1 full, 0 empty. Braking drains it, a released brake refills
/// it; full on placement, empty on death.
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Reflect)]
pub struct BrakeTank(pub f32);

impl BrakeTank {
    pub const FULL: Self = Self(1.0);
    pub const EMPTY: Self = Self(0.0);
}

impl Default for BrakeTank {
    fn default() -> Self {
        Self::FULL
    }
}

/// True on a tick the brake acted: alive, brake held, tank not empty.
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
    /// Untagged turns are for bots only; humans must match the current life.
    pub fn eligible_turn(self, life: Option<&LifeGeneration>) -> Self {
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
