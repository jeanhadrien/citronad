//! A player: a seat of the room (a human or a bot) with its identity, look and
//! standing, and the link to the pawn it plays with.

use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

/// Marker for a player: a participant of the room, human or bot. It outlives
/// its pawn's deaths and holds who it is ([`PlayerId`], [`Profile`]) and how
/// it stands ([`Standing`]); what it plays with is its [`Pawn`] (a
/// [`crate::Rider`]).
#[derive(Component, Default, Serialize, Deserialize, Reflect)]
#[require(PlayerId, Profile)]
pub struct Player;

/// On a pawn (a [`crate::Rider`]): the [`Player`] it belongs to. Set at spawn
/// and never changed; replicated (mapped), so each world links the two
/// entities itself. Its other half, [`Pawn`], is kept by the ECS.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[relationship(relationship_target = Pawn)]
pub struct PawnOf(pub Entity);

/// On a [`Player`]: its pawn, the entity whose [`PawnOf`] names it. Local:
/// every world derives it from the replicated [`PawnOf`]. Despawning the
/// player despawns its pawn.
#[derive(Component, Debug, PartialEq, Eq)]
#[relationship_target(relationship = PawnOf, linked_spawn)]
pub struct Pawn(Entity);

impl Pawn {
    pub fn get(&self) -> Entity {
        self.0
    }
}

/// Stable identity across respawns. Replicated to every client, so it is an
/// opaque label (`human-3`, `bot-1`) and never carries a network address.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize, Reflect)]
pub struct PlayerId(pub String);

/// What a player is called and how its pawn looks. `name` is display-only (identity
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

/// What a human sees of a player's standing: the scoreboard line. Server-decided
/// display data, never read by the sim.
#[derive(
    Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct Standing {
    pub score: crate::Score,
    /// `None` in a room without teams.
    pub team: Option<crate::TeamId>,
    /// Round-trip time of a human's link in milliseconds, as the server
    /// measures it (about once a second); `None` for a player with no link
    /// (bots).
    pub round_trip: Option<u16>,
}
