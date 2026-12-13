//! Client UI: the menu, the in-game overlays (`bevy_ui` + `bevy_flair`) and
//! the egui dev overlays.
//!
//! Target-neutral (desktop + wasm32) with no 3D rendering (`client-render`,
//! `bevy_pbr`), no audio (`client-audio`), and no embedded server (`client-host`).

pub mod chat;
pub mod death;
pub mod debug_panel;
pub mod host_configs;
pub mod hud;
pub mod icons;
pub mod menu;
pub mod nametags;
pub mod notice;
pub mod perf;
pub mod round;
pub mod scoreboard;
pub mod shell;
pub mod tutorial;

pub use chat::add_chat;
pub use death::add_death;
pub use debug_panel::debug_panel_ui;
pub use host_configs::{HostConfigStore, HostRoomsDir};
pub use hud::add_hud;
pub use menu::{add_menu, add_menu_follow};
pub use nametags::add_name_tags;
pub use notice::{
    Alert, AlertButton, AlertButtonStyle, AlertResolved, NoticeLevel, Notices, add_notices,
};
pub use perf::{OverlayLevel, add_perf, cycle_overlay, perf_overlay_ui};
pub use round::add_round;
pub use scoreboard::add_scoreboard;
pub use shell::add_ui_shell;
pub use tutorial::add_tutorial;
