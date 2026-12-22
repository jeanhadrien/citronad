//! Pure 3D world rendering, smoothing, camera, fog and bot-debug gizmos.
//!
//! Target-neutral (desktop + wasm32) with no `bevy_egui`, no `ratatui`, no
//! audio and no local-game/server dependencies.

pub mod arena;
pub mod camera;
pub mod debug;
pub mod fog;
pub mod fx;
pub mod ghosts;
pub mod light;
pub mod player;
pub mod poise;
pub mod preview;
pub mod rider;
pub mod smooth;
pub mod soldier;
pub mod spectate;
pub mod trail;
pub(crate) mod trail_head;
pub(crate) mod wall;
pub mod zone;

pub use arena::apply_world_theme;
pub use camera::{CameraSettings, follow_player, setup_camera};
pub use debug::{DebugOverlay, draw_bot_debug};
pub use fog::add_fog;
pub use fx::{FxSettings, add_fx};
pub use ghosts::add_ghosts;
pub use player::{sync_riders, sync_trails};
pub use preview::add_look_preview;
pub use smooth::{RenderSet, add_smoothing};
pub use soldier::add_soldiers;
pub use spectate::add_spectate;
