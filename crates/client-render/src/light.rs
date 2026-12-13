//! The world's light: overcast. Mostly ambient, plus one weak light straight
//! down so top faces read a bit brighter than sides. No shadows.

use bevy::camera::visibility::RenderLayers;
use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;

use client_core::ui::LOOK_LAYER;

/// Ambient brightness (cd/m^2); what a vertical face receives.
pub const AMBIENT_BRIGHTNESS: f32 = 600.0;
/// Illuminance (lux) of the light straight down; what a top face gains.
pub const TOP_ILLUMINANCE: f32 = 1000.0;

/// The light's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct LightParams {
    #[reflect(@0.0..=2000.0)]
    pub ambient_brightness: f32,
    #[reflect(@0.0..=5000.0)]
    pub top_illuminance: f32,
}

impl Default for LightParams {
    fn default() -> Self {
        LightParams {
            ambient_brightness: AMBIENT_BRIGHTNESS,
            top_illuminance: TOP_ILLUMINANCE,
        }
    }
}

/// Register [`LightParams`] and the lights.
pub fn add_light(app: &mut App) {
    app.init_resource::<LightParams>();
    app.add_systems(Startup, spawn_light);
    app.add_systems(Update, apply_light);
}

/// An unrotated directional light shines along -Z: straight down.
fn spawn_light(mut commands: Commands) {
    commands.spawn((
        DirectionalLight {
            shadow_maps_enabled: false,
            ..default()
        },
        // The look preview's camera is on its own layer.
        RenderLayers::from_layers(&[0, LOOK_LAYER]),
    ));
}

fn apply_light(
    params: Res<LightParams>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut lights: Query<&mut DirectionalLight>,
) {
    if !params.is_changed() {
        return;
    }
    ambient.brightness = params.ambient_brightness;
    for mut light in &mut lights {
        light.illuminance = params.top_illuminance;
    }
}
