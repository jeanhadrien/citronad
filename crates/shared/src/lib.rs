//! Citronad — shared simulation core.
//!
//! Pure bevy_ecs components + systems. No networking, no rendering.
//! Both client and server depend on this crate so the simulation stays
//! identical across peers.

pub mod components;
pub mod constants;
pub mod drawn;
pub mod elimination;
pub mod hud;
pub mod match_rules;
pub mod math;
pub mod mode;
pub mod params;
pub mod physics;
pub mod polyline;
pub mod probe;
pub mod protocol;
pub mod soldier;
pub mod spawn;
pub mod systems;
pub mod tick_rate;
pub mod visibility;

pub use components::arena::*;
pub use components::debug::*;
pub use components::player::*;
pub use components::rider::*;
pub use components::round::*;
pub use components::soldier::*;
pub use components::teams::*;
pub use components::trail::*;
pub use components::zone::*;
pub use constants::*;
pub use drawn::interpolated_points;
pub use elimination::*;
pub use hud::*;
pub use lightyear::prelude::input::native::ActionState;
pub use match_rules::{
    EndRules, MatchFlow, MatchRules, MatchStep, Respawn, Roster, RoundCall, RoundEnd, match_winner,
    round_winner, top_scorer,
};
pub use math::*;
pub use mode::*;
pub use params::*;
pub use physics::*;
pub use systems::rider::*;
pub use systems::soldier::{ShotLog, ShotOrders, ShotRecord, simulate_soldiers};
pub use tick_rate::TickRate;
