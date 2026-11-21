//! The client's design tokens: one [`Theme`] drives the UI (terminal grid)
//! *and* the world (clear color, grid, walls, line width).
//!
//! Themes are plain data. [`ThemeId`] is what gets saved in the preferences;
//! [`Theme::from_id`] turns it into the full token set. Adding a theme means
//! adding a variant and one constructor here, nothing else.
//!
//! Rider and trail colors are not tokens: each player picks their own
//! (`PlayerColor`, see `look`), and they must stay recognizable whatever the
//! theme, so no theme restyles them.

use bevy::prelude::{Color, Resource};
use serde::{Deserialize, Serialize};

// Inclusive upper bounds of the rubber warning bands (fraction of base).
pub const RUBBER_RED_MAX: f32 = 0.33;
pub const RUBBER_AMBER_MAX: f32 = 0.55;

/// An sRGB color usable by Bevy (world) and ratatui (UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// From packed `0xRRGGBB` (the high byte is ignored).
    pub fn from_u32(packed: u32) -> Self {
        Self((packed >> 16) as u8, (packed >> 8) as u8, packed as u8)
    }

    pub fn bevy(self) -> Color {
        Color::srgb_u8(self.0, self.1, self.2)
    }
}

impl From<Rgb> for ratatui::style::Color {
    fn from(rgb: Rgb) -> Self {
        ratatui::style::Color::Rgb(rgb.0, rgb.1, rgb.2)
    }
}

/// Which built-in theme is selected; this is what the preferences store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeId {
    /// The original look: teal panels on a grey backdrop.
    #[default]
    Classic,
    /// 1982: black void, thin pale-cyan vectors, square corners.
    Grid82,
    /// Purple night, magenta walls, yellow accents.
    Arcade,
}

impl ThemeId {
    pub const ALL: [ThemeId; 3] = [ThemeId::Classic, ThemeId::Grid82, ThemeId::Arcade];

    pub fn label(self) -> &'static str {
        match self {
            ThemeId::Classic => "Classic",
            ThemeId::Grid82 => "Grid '82",
            ThemeId::Arcade => "Arcade",
        }
    }
}

/// Every color and metric the client draws with.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: ThemeId,

    // World.
    pub background: Rgb,
    pub grid: Rgb,
    pub wall: Rgb,
    pub dead_trail: Rgb,
    pub dead_rider: Rgb,
    /// Width in pixels of every gizmo line (trails, riders, walls).
    pub line_width: f32,
    /// How many particles each effect makes (1.0 = baseline).
    pub fx_scale: f32,

    // UI.
    /// Headings, key figures, the player's own name.
    pub accent: Rgb,
    /// Secondary text.
    pub body: Rgb,
    /// Text of menu rows.
    pub text: Rgb,
    pub panel_fill: Rgb,
    pub panel_edge: Rgb,
    /// Empty part of a meter, text-field background.
    pub track: Rgb,
    pub danger: Rgb,
    pub warn: Rgb,
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_id(ThemeId::default())
    }
}

impl Theme {
    pub fn from_id(id: ThemeId) -> Self {
        match id {
            ThemeId::Classic => Self::classic(),
            ThemeId::Grid82 => Self::grid82(),
            ThemeId::Arcade => Self::arcade(),
        }
    }

    fn classic() -> Self {
        Self {
            id: ThemeId::Classic,
            background: Rgb(51, 51, 51),
            grid: Rgb(15, 31, 38),
            wall: Rgb(115, 128, 140),
            dead_trail: Rgb(77, 77, 77),
            dead_rider: Rgb(255, 38, 38),
            line_width: 2.0,
            fx_scale: 1.0,
            accent: Rgb(0, 255, 204),
            body: Rgb(165, 180, 195),
            text: Rgb(180, 190, 200),
            panel_fill: Rgb(8, 15, 23),
            panel_edge: Rgb(20, 60, 66),
            track: Rgb(31, 46, 56),
            danger: Rgb(255, 77, 77),
            warn: Rgb(255, 191, 64),
        }
    }

    fn grid82() -> Self {
        Self {
            id: ThemeId::Grid82,
            background: Rgb(0, 0, 0),
            grid: Rgb(6, 38, 58),
            wall: Rgb(140, 235, 255),
            dead_trail: Rgb(55, 65, 75),
            dead_rider: Rgb(255, 60, 40),
            line_width: 2.5,
            fx_scale: 0.8,
            accent: Rgb(120, 232, 255),
            body: Rgb(140, 180, 200),
            text: Rgb(210, 240, 255),
            panel_fill: Rgb(0, 6, 12),
            panel_edge: Rgb(0, 130, 160),
            track: Rgb(8, 24, 34),
            danger: Rgb(255, 60, 40),
            warn: Rgb(255, 170, 0),
        }
    }

    fn arcade() -> Self {
        Self {
            id: ThemeId::Arcade,
            background: Rgb(14, 6, 28),
            grid: Rgb(44, 20, 80),
            wall: Rgb(255, 64, 200),
            dead_trail: Rgb(80, 60, 100),
            dead_rider: Rgb(255, 60, 80),
            line_width: 3.0,
            fx_scale: 1.6,
            accent: Rgb(255, 230, 0),
            body: Rgb(190, 170, 230),
            text: Rgb(245, 235, 255),
            panel_fill: Rgb(20, 8, 40),
            panel_edge: Rgb(255, 64, 200),
            track: Rgb(36, 16, 60),
            danger: Rgb(255, 60, 80),
            warn: Rgb(255, 160, 0),
        }
    }

    /// Warning color for a rubber fraction in [0, 1]: HUD fill and numbers.
    pub fn rubber_color(&self, fraction: f32, red_max: f32, amber_max: f32) -> Rgb {
        if fraction <= red_max {
            self.danger
        } else if fraction <= amber_max {
            self.warn
        } else {
            self.accent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_id_builds_its_own_theme() {
        for id in ThemeId::ALL {
            assert_eq!(Theme::from_id(id).id, id);
        }
    }

    #[test]
    fn rubber_warning_thresholds_are_inclusive() {
        let theme = Theme::default();
        let color = |f| theme.rubber_color(f, RUBBER_RED_MAX, RUBBER_AMBER_MAX);
        assert_eq!(color(0.56), theme.accent);
        assert_eq!(color(0.55), theme.warn);
        assert_eq!(color(0.34), theme.warn);
        assert_eq!(color(0.33), theme.danger);
        assert_eq!(color(0.0), theme.danger);
    }

    #[test]
    fn theme_id_round_trips_through_json() {
        for id in ThemeId::ALL {
            let text = serde_json::to_string(&id).unwrap();
            assert_eq!(serde_json::from_str::<ThemeId>(&text).unwrap(), id);
        }
    }
}
