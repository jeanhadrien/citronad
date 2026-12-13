//! In-game `bevy_ui` + `bevy_flair` overlays mounted on [`crate::shell::OverlayLayer`]:
//! HUD gauges, round bar/banners, scoreboard, death/spectator card, chat box,
//! projected rider name tags, and tutorial panel.

pub mod chat;
pub mod death;
pub mod hud;
pub mod nametags;
pub mod round;
pub mod scoreboard;
pub mod tutorial;
