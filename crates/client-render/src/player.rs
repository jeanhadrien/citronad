//! Lightcycle and trail rendering. A trail is a solid mesh (`wall`) in the
//! trail material (`trail`), a rider a solid shape (`rider`). Name tags are UI
//! (`client-ui`'s `nametags`).

use bevy::prelude::*;
use shared::{Braking, Life, Player, Pose, Profile, Standing};

use super::rider::{self, BrakeLight, RiderMeshes};
use super::smooth::Rendered;
use super::trail::{self, TrailMaterial, TrailParams};
use super::wall;
use client_core::team::RiderColors;
use client_core::theme::Theme;

/// Radius of a lightcycle, in world units.
pub(crate) const RIDER_RADIUS: f32 = 9.0;
/// Height of a lightcycle above the plane, in world units.
pub const RIDER_HEIGHT: f32 = 11.0;
/// Height of a trail above the plane, in world units.
pub const TRAIL_HEIGHT: f32 = 10.0;
/// Thickness of a trail, in world units: visible from a steep top view.
pub const TRAIL_THICKNESS: f32 = 0.5;
pub use client_core::play::shown_name;
/// The brake light's colour (sRGB, 0 to 1 per channel): an unlit cube on the
/// back of a braking rider.
const BRAKE_RED: f32 = 1.0;
const BRAKE_GREEN: f32 = 0.1;
const BRAKE_BLUE: f32 = 0.1;
/// The brake light's side, as a fraction of the rider's radius and height.
const BRAKE_SIZE: f32 = 0.6;

/// How a rider looks, as a resource so the workbench can edit it. Name tags
/// are UI: `client-ui`'s `nametags::NameTagParams`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct RiderLookParams {
    #[reflect(@4.0..=60.0)]
    pub rider_radius: f32,
    #[reflect(@1.0..=60.0)]
    pub rider_height: f32,
    /// How far a trail rises above the plane.
    #[reflect(@0.5..=60.0)]
    pub trail_height: f32,
    /// Across a trail; 0 is a flat vertical strip.
    #[reflect(@0.0..=20.0)]
    pub trail_thickness: f32,
    /// Brake light colour, sRGB.
    #[reflect(@0.0..=1.0)]
    pub brake_red: f32,
    #[reflect(@0.0..=1.0)]
    pub brake_green: f32,
    #[reflect(@0.0..=1.0)]
    pub brake_blue: f32,
    /// Brake light side, in rider radii (across) and heights (up).
    #[reflect(@0.0..=2.0)]
    pub brake_size: f32,
}

impl Default for RiderLookParams {
    fn default() -> Self {
        RiderLookParams {
            rider_radius: RIDER_RADIUS,
            rider_height: RIDER_HEIGHT,
            trail_height: TRAIL_HEIGHT,
            trail_thickness: TRAIL_THICKNESS,
            brake_red: BRAKE_RED,
            brake_green: BRAKE_GREEN,
            brake_blue: BRAKE_BLUE,
            brake_size: BRAKE_SIZE,
        }
    }
}

impl RiderLookParams {
    pub fn brake_color(&self) -> Color {
        Color::srgb(self.brake_red, self.brake_green, self.brake_blue)
    }
}

/// Register [`RiderLookParams`] and rider meshes.
pub fn add_rider_look(app: &mut App) {
    app.init_resource::<RiderLookParams>();
    app.add_systems(Startup, rider::build_meshes);
}

/// Local-only entity drawing one rider's trail as a solid mesh.
#[derive(Component)]
pub struct TrailMesh {
    rider: Entity,
}

/// Spawn, rewrite and despawn one trail mesh per rider, from the smoothed
/// render pose. The mesh asset is reused every frame.
pub fn sync_trails(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TrailMaterial>>,
    look: Res<RiderLookParams>,
    style: Res<TrailParams>,
    theme: Res<Theme>,
    colors: RiderColors,
    riders: Query<(Entity, &Rendered, &Profile, &Life, Option<&Standing>), With<Player>>,
    trails: Query<(Entity, &TrailMesh, &Mesh3d, &MeshMaterial3d<TrailMaterial>)>,
) {
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, trail, mesh, material) in &trails {
        by_rider.insert(trail.rider, (entity, mesh.0.clone(), material.0.clone()));
    }

    for (rider, rendered, profile, life, standing) in &riders {
        let color = if life.alive {
            Color::srgb_u32(colors.of(profile, standing))
        } else {
            theme.dead_trail.bevy()
        };
        let (mesh, material) = match by_rider.remove(&rider) {
            Some((_, mesh, material)) => (mesh, material),
            None => {
                let mesh = meshes.add(wall::empty_mesh());
                let material = materials.add(trail::material(color, &style));
                commands.spawn((
                    TrailMesh { rider },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                ));
                (mesh, material)
            }
        };
        trail::restyle(&mut materials, &material, color, &style);
        // A non-finite pose draws nothing: the mesh is written empty.
        let mut boxes = wall::Boxes::default();
        if rendered.is_finite() {
            boxes.polyline(
                rendered.trail.iter().copied(),
                0.0,
                look.trail_height,
                look.trail_thickness,
            );
        }
        if let Some(mut mesh) = meshes.get_mut(&mesh) {
            boxes.write(&mut mesh);
        }
    }

    // Despawn trails whose rider is gone.
    for (_, (leftover, ..)) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// Local-only entity drawing one rider as a solid shape, with its brake light
/// as a child.
#[derive(Component)]
pub struct RiderBody {
    rider: Entity,
    light: Entity,
}

/// A rider body's brake light (`rider::BrakeLight`).
#[derive(Component)]
pub struct BrakeLamp;

/// Spawn, place and despawn one shape mesh per rider, from the smoothed render
/// pose. A dead rider is hidden; a rider that changes look changes mesh and
/// color; a braking rider shows its brake light.
pub fn sync_riders(
    mut commands: Commands,
    shapes: Res<RiderMeshes>,
    brake: Res<BrakeLight>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    look: Res<RiderLookParams>,
    colors: RiderColors,
    riders: Query<
        (
            Entity,
            &Rendered,
            &Pose,
            &Profile,
            &Life,
            &Braking,
            Option<&Standing>,
        ),
        With<Player>,
    >,
    mut bodies: Query<(
        Entity,
        &RiderBody,
        &mut Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        &mut Transform,
        &mut Visibility,
    )>,
    mut lamps: Query<(&mut Transform, &mut Visibility), (With<BrakeLamp>, Without<RiderBody>)>,
) {
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, body, ..) in &bodies {
        by_rider.insert(body.rider, entity);
    }
    rider::recolor(&mut materials, &brake.material, look.brake_color());
    let lamp_at = rider::brake_light_at(&look);

    for (rider, rendered, pose, profile, life, braking, standing) in &riders {
        let lamp = if braking.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if !rendered.is_finite() {
            if let Some(entity) = by_rider.remove(&rider)
                && let Ok((.., mut vis)) = bodies.get_mut(entity)
            {
                *vis = Visibility::Hidden;
            }
            continue;
        }
        let color = Color::srgb_u32(colors.of(profile, standing));
        let mesh = shapes.get(profile.shape);
        let transform = rider::placed(rendered.head, rendered.heading(pose.heading), &look);
        let visibility = if life.alive {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        match by_rider.remove(&rider) {
            Some(entity) => {
                let Ok((_, body, mut current, material, mut at, mut vis)) = bodies.get_mut(entity)
                else {
                    continue;
                };
                if current.0 != *mesh {
                    current.0 = mesh.clone();
                }
                rider::recolor(&mut materials, &material.0, color);
                *at = transform;
                *vis = visibility;
                if let Ok((mut at, mut vis)) = lamps.get_mut(body.light) {
                    *at = lamp_at;
                    *vis = lamp;
                }
            }
            None => {
                let light = commands
                    .spawn((
                        BrakeLamp,
                        Mesh3d(brake.mesh.clone()),
                        MeshMaterial3d(brake.material.clone()),
                        lamp_at,
                        lamp,
                    ))
                    .id();
                commands
                    .spawn((
                        RiderBody { rider, light },
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(materials.add(StandardMaterial {
                            base_color: color,
                            perceptual_roughness: 1.0,
                            reflectance: 0.0,
                            ..default()
                        })),
                        transform,
                        visibility,
                    ))
                    .add_child(light);
            }
        }
    }

    for (_, leftover) in by_rider {
        commands.entity(leftover).despawn();
    }
}
