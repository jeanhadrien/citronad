//! Player-facing settings: the player name, camera, overlay, audio, on-foot aim
//! and display. Persisted by `crate::config`. Key bindings are in
//! [`crate::keys`], re-exported here.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use shared::protocol::clean_name;

pub use crate::keys::*;

/// The name typed in the menu, as the player wrote it. Sanitized when sent;
/// the server may still adjust it (see `Session::name` for the final one).
/// Never left blank: a blank name is replaced by a random one.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct PlayerName(pub String);

impl Default for PlayerName {
    fn default() -> Self {
        Self(random_name())
    }
}

impl PlayerName {
    /// Nothing would be left of it once sanitized.
    pub fn is_blank(&self) -> bool {
        clean_name(&self.0).is_none()
    }
}

const NAME_ADJECTIVES: [&str; 36] = [
    // Fruity.
    "Mango", "Citrus", "Lime", "Kiwi", "Peach", "Cherry", "Melon", "Papaya", "Guava", "Lychee",
    "Yuzu", "Plum", // Retro.
    "Neon", "Pixel", "Turbo", "Laser", "Chrome", "Disco", "Synth", "Vector", "Arcade", "Retro",
    "Cyber", "Cobalt", // Aero.
    "Aero", "Aqua", "Glassy", "Bubble", "Frost", "Sky", "Crystal", "Glossy", "Breezy", "Azure",
    "Lagoon", "Vapor",
];
const NAME_NOUNS: [&str; 7] = [
    "Rider", "User", "Human", "Player", "Pilot", "Racer", "Biker",
];

/// A random name: adjective, noun and one digit (`NeonRider7`).
pub fn random_name() -> String {
    let adjective = NAME_ADJECTIVES[rand::random_range(0..NAME_ADJECTIVES.len())];
    let noun = NAME_NOUNS[rand::random_range(0..NAME_NOUNS.len())];
    format!("{adjective}{noun}{}", rand::random_range(0..10))
}

/// The player's camera choice (Settings, saved).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraSettings {
    /// The view turns so the followed rider's heading points up.
    pub rotate: bool,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self { rotate: true }
    }
}

/// The range of the player's mouse sensitivity, a factor over the tuning value.
pub const MIN_SENSITIVITY: f32 = 0.2;
pub const MAX_SENSITIVITY: f32 = 3.0;

/// The player's mouse aim on foot, saved with the preferences.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AimSettings {
    /// Multiplies the tuning's radians per pixel (`AimParams`).
    pub sensitivity: f32,
    pub invert_y: bool,
}

impl Default for AimSettings {
    fn default() -> Self {
        Self {
            sensitivity: 1.0,
            invert_y: false,
        }
    }
}

impl AimSettings {
    /// In range (the file is a trust boundary).
    pub fn clamped(mut self) -> Self {
        self.sensitivity = if self.sensitivity.is_finite() {
            self.sensitivity.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
        } else {
            Self::default().sensitivity
        };
        self
    }
}

/// The frame caps Settings offers, `None` for no cap.
pub const FPS_CAPS: [Option<u32>; 8] = [
    None,
    Some(30),
    Some(60),
    Some(90),
    Some(120),
    Some(144),
    Some(165),
    Some(240),
];

/// A monitor, recognised across launches by its name and place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorId {
    pub name: Option<String>,
    pub x: i32,
    pub y: i32,
}

/// The desktop window's settings, saved with the preferences.
#[derive(Resource, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    /// Borderless fullscreen; else a window.
    pub fullscreen: bool,
    /// `None`: wherever the system puts the window.
    pub monitor: Option<MonitorId>,
    pub vsync: bool,
    /// Frames per second, `None` for no cap.
    pub fps_cap: Option<u32>,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            fullscreen: false,
            monitor: None,
            vsync: true,
            fps_cap: None,
        }
    }
}

impl DisplaySettings {
    /// A cap Settings offers, or none (the file is a trust boundary).
    pub fn clamped(mut self) -> Self {
        if !FPS_CAPS.contains(&self.fps_cap) {
            self.fps_cap = None;
        }
        self
    }
}

/// The monitors connected now, filled by the desktop client.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct Monitors(pub Vec<MonitorId>);

impl Monitors {
    /// Where the saved monitor is now: the same name and place, else the same
    /// name. `None` when it is gone.
    pub fn find(&self, saved: &MonitorId) -> Option<usize> {
        self.0.iter().position(|m| m == saved).or_else(|| {
            self.0
                .iter()
                .position(|m| saved.name.is_some() && m.name == saved.name)
        })
    }
}

/// How much the performance overlay shows. Ordered from least to most; the
/// overlay key walks [`Self::ALL`] in order. A richer level goes at the end of
/// `ALL`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayLevel {
    #[default]
    Off,
    /// One number: frames per second.
    Fps,
    /// Frame and network figures.
    Net,
    /// `Net`, plus the server's figures and a frame-time and ping graph.
    Full,
}

impl OverlayLevel {
    pub const ALL: [Self; 4] = [Self::Off, Self::Fps, Self::Net, Self::Full];

    /// The next level, wrapping back to `Off`.
    pub fn next(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|&level| level == self)
            .unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fps => "FPS",
            Self::Net => "Network",
            Self::Full => "Full",
        }
    }
}

/// Default player volumes, 0 to 1 on the sliders.
const MASTER_VOLUME: f32 = 0.8;
const MUSIC_VOLUME: f32 = 0.6;
const EFFECTS_VOLUME: f32 = 0.8;
const ENGINES_VOLUME: f32 = 0.7;
const INTERFACE_VOLUME: f32 = 0.6;

/// The player's volumes and mute, saved with the preferences.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub master: f32,
    pub music: f32,
    pub effects: f32,
    pub engines: f32,
    pub interface: f32,
    pub muted: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master: MASTER_VOLUME,
            music: MUSIC_VOLUME,
            effects: EFFECTS_VOLUME,
            engines: ENGINES_VOLUME,
            interface: INTERFACE_VOLUME,
            muted: false,
        }
    }
}

/// One volume slider of the Audio screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fader {
    Master,
    Music,
    Effects,
    Engines,
    Interface,
}

impl Fader {
    pub const ALL: [Self; 5] = [
        Self::Master,
        Self::Music,
        Self::Effects,
        Self::Engines,
        Self::Interface,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Master => "Master volume",
            Self::Music => "Music",
            Self::Effects => "Effects",
            Self::Engines => "Engines",
            Self::Interface => "Interface",
        }
    }
}

impl AudioSettings {
    pub fn level(&self, fader: Fader) -> f32 {
        match fader {
            Fader::Master => self.master,
            Fader::Music => self.music,
            Fader::Effects => self.effects,
            Fader::Engines => self.engines,
            Fader::Interface => self.interface,
        }
    }

    pub fn set_level(&mut self, fader: Fader, level: f32) {
        match fader {
            Fader::Master => self.master = level,
            Fader::Music => self.music = level,
            Fader::Effects => self.effects = level,
            Fader::Engines => self.engines = level,
            Fader::Interface => self.interface = level,
        }
    }

    /// Every level in 0..=1; one that is not a number takes its default (the
    /// file is a trust boundary).
    pub fn clamped(mut self) -> Self {
        let default = Self::default();
        for fader in Fader::ALL {
            let level = self.level(fader);
            let level = if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                default.level(fader)
            };
            self.set_level(fader, level);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_random_name_is_sent_as_is() {
        for adjective in NAME_ADJECTIVES {
            for noun in NAME_NOUNS {
                let longest = format!("{adjective}{noun}9");
                assert_eq!(shared::protocol::sanitize_name(&longest), longest);
            }
        }
    }

    #[test]
    fn a_saved_monitor_is_found_by_place_then_name_or_is_gone() {
        let id = |name: &str, x| MonitorId {
            name: Some(name.into()),
            x,
            y: 0,
        };
        let monitors = Monitors(vec![id("a", 0), id("b", 1920)]);
        assert_eq!(monitors.find(&id("b", 1920)), Some(1));
        assert_eq!(monitors.find(&id("b", -1920)), Some(1), "moved");
        assert_eq!(monitors.find(&id("c", 0)), None);
    }
}
