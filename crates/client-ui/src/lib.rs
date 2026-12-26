//! Client UI: shared shell & widgets, the Arena Command menu, in-game
//! overlays (`bevy_ui` + `bevy_flair`), global notices, and egui dev overlays.
//!
//! Target-neutral (desktop + wasm32) with no 3D rendering (`client-render`,
//! `bevy_pbr`), no audio (`client-audio`), and no embedded server (`client-host`).

pub mod dev;
pub mod icons;
pub mod menu;
pub mod notice;
pub mod overlay;
pub mod shell;
pub mod tooltip;
pub mod widgets;

// Module aliases preserving flat paths used by `client`.
pub use dev::{debug_panel, netdebug, perf};
pub use menu::host_configs;
pub use overlay::{chat, death, hud, nametags, replay, round, scoreboard, sight, tutorial};

pub use dev::debug_panel::debug_panel_ui;
pub use dev::netdebug::netdebug_ui;
pub use dev::perf::{OverlayLevel, add_perf, cycle_overlay, perf_overlay_ui};
pub use menu::host_configs::{HostConfigStore, HostRoomsDir};
pub use menu::{add_menu, add_menu_follow};
pub use notice::{
    Alert, AlertButton, AlertButtonStyle, AlertResolved, NoticeLevel, Notices, add_notices,
};
pub use overlay::chat::add_chat;
pub use overlay::death::add_death;
pub use overlay::hud::add_hud;
pub use overlay::nametags::add_name_tags;
pub use overlay::replay::add_replay_hud;
pub use overlay::round::add_round;
pub use overlay::scoreboard::add_scoreboard;
pub use overlay::sight::add_sight;
pub use overlay::tutorial::add_tutorial;
pub use shell::add_ui_shell;
