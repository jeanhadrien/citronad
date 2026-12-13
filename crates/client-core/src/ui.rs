//! Shared UI camera, render-layer, scaling, and preview constants/types used
//! across `client-ui`, `client-render`, and `client`.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Render layer of the 3D look preview: its camera, rider and trail, and the
/// world's light (a light only shines on the layers it is on).
pub const LOOK_LAYER: usize = 4;

/// Marks the UI, look preview, and egui cameras: not the world camera.
#[derive(Component)]
pub struct UiCamera;

/// `PostUpdate`: where the look preview's camera follows
/// `play::LookPreviewViewport`. The menu writes the viewport before it, once
/// this frame's UI layout is done.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct LookPreviewSet;

/// The player's interface size (Settings), in eighths: 8 is 100%.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceScale(pub u8);

impl InterfaceScale {
    /// The Settings choices: eighths (75% .. 200%).
    pub const ALL: [InterfaceScale; 9] = [
        InterfaceScale(6),
        InterfaceScale(7),
        InterfaceScale(8),
        InterfaceScale(9),
        InterfaceScale(10),
        InterfaceScale(11),
        InterfaceScale(12),
        InterfaceScale(14),
        InterfaceScale(16),
    ];

    pub fn factor(self) -> f32 {
        f32::from(self.0) / 8.0
    }

    pub fn label(self) -> String {
        format!("{}%", (u32::from(self.0) * 100 + 4) / 8)
    }
}

impl Default for InterfaceScale {
    fn default() -> Self {
        InterfaceScale(8)
    }
}

/// Trail samples behind the preview rider, and the time between them (s).
pub const PREVIEW_TRAIL_POINTS: usize = 56;
pub const PREVIEW_TRAIL_STEP: f32 = 0.035;
/// World units the preview camera sees vertically at the origin.
pub const PREVIEW_VIEW_HEIGHT: f32 = 105.0;

/// Tuning numbers for the 3D look preview, exposed in the workbench.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq)]
pub struct PreviewParams {
    #[reflect(@2.0..=100.0)]
    pub preview_trail_points: usize,
    #[reflect(@0.001..=0.2)]
    pub preview_trail_step: f32,
    #[reflect(@20.0..=300.0)]
    pub preview_view_height: f32,
}

impl Default for PreviewParams {
    fn default() -> Self {
        Self {
            preview_trail_points: PREVIEW_TRAIL_POINTS,
            preview_trail_step: PREVIEW_TRAIL_STEP,
            preview_view_height: PREVIEW_VIEW_HEIGHT,
        }
    }
}
