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

/// Where the preview camera stands around the bike: degrees from its nose
/// toward its right side.
pub const PREVIEW_CAMERA_YAW_DEG: f32 = 55.0;
/// The preview camera's height, in degrees above the plane.
pub const PREVIEW_CAMERA_PITCH_DEG: f32 = 24.0;
/// The preview camera's vertical field of view, in degrees.
pub const PREVIEW_FOV_DEG: f32 = 30.0;
/// Share of the slot the bike and its trail fill, on the tighter axis.
pub const PREVIEW_FILL: f32 = 0.88;
/// Trail from the bike's head back to the corner, in world units. Longer than
/// the head bend (`trail_blend_length`), or the corner is drawn rounded.
pub const PREVIEW_TRAIL_STRAIGHT: f32 = 34.0;
/// Trail past the corner, in world units.
pub const PREVIEW_TRAIL_TURNED: f32 = 24.0;

/// Tuning numbers for the 3D look preview, exposed in the workbench.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq)]
pub struct PreviewParams {
    #[reflect(@-180.0..=180.0)]
    pub preview_camera_yaw_deg: f32,
    #[reflect(@0.0..=80.0)]
    pub preview_camera_pitch_deg: f32,
    #[reflect(@10.0..=90.0)]
    pub preview_fov_deg: f32,
    #[reflect(@0.3..=1.0)]
    pub preview_fill: f32,
    #[reflect(@0.0..=100.0)]
    pub preview_trail_straight: f32,
    #[reflect(@0.0..=100.0)]
    pub preview_trail_turned: f32,
}

impl Default for PreviewParams {
    fn default() -> Self {
        Self {
            preview_camera_yaw_deg: PREVIEW_CAMERA_YAW_DEG,
            preview_camera_pitch_deg: PREVIEW_CAMERA_PITCH_DEG,
            preview_fov_deg: PREVIEW_FOV_DEG,
            preview_fill: PREVIEW_FILL,
            preview_trail_straight: PREVIEW_TRAIL_STRAIGHT,
            preview_trail_turned: PREVIEW_TRAIL_TURNED,
        }
    }
}
