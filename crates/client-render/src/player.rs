//! Lightcycle, trail and name tag rendering. A trail is a solid mesh (`wall`)
//! in the trail material (`trail`), a
//! rider a solid shape (`rider`), a name tag a textured quad turned to the camera.

use bevy::asset::embedded_asset;
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;
use shared::{Braking, Life, Player, Pose, Profile, Standing};

use super::rider::{self, BrakeLight, RiderMeshes};
use super::smooth::Rendered;
use super::trail::{self, TrailMaterial, TrailParams};
use super::wall;
use client_core::team::RiderColors;
use client_core::theme::{Rgb, Theme};
use client_tui::UiCamera;
use client_tui::atlas::{Atlases, face_at_most};
use client_tui::material::GridUniform;
use client_tui::panel::{Panel, TAG_CELL_H};
use client_tui::raster::RasterParams;

/// A world-space name tag (`grid_3d.wgsl`), an unlit 3D quad sharing the TUI's
/// glyph atlas and `grid.wgsl` library.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct GridMaterial {
    #[uniform(0)]
    pub uniform: GridUniform,
    #[texture(1, sample_type = "u_int")]
    pub cells: Handle<Image>,
    #[texture(2)]
    #[sampler(3)]
    pub atlas: Handle<Image>,
}

impl Material for GridMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://citronad_client_render/grid_3d.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
}

fn panel_material(panel: &Panel, params: &RasterParams) -> GridMaterial {
    GridMaterial {
        uniform: panel.uniform(params),
        cells: panel.cells_image(),
        atlas: panel.atlas_image(),
    }
}

/// Copy a workbench edit of [`RasterParams`] into the 3D name-tag materials.
fn apply_tag_params(params: Res<RasterParams>, mut tags: ResMut<Assets<GridMaterial>>) {
    if !params.is_changed() {
        return;
    }
    for (_, m) in tags.iter_mut() {
        m.uniform.restyle(&params);
    }
}

/// Radius of a lightcycle, in world units.
pub(crate) const RIDER_RADIUS: f32 = 9.0;
/// Height of a lightcycle above the plane, in world units.
pub const RIDER_HEIGHT: f32 = 11.0;
/// Height of a trail above the plane, in world units.
pub const TRAIL_HEIGHT: f32 = 10.0;
/// Thickness of a trail, in world units: visible from a steep top view.
pub const TRAIL_THICKNESS: f32 = 0.5;
/// How far a name label floats above the rider's head, in world units.
const NAME_Y_OFFSET: f32 = 27.0;
/// World height of a name tag's cell (its width follows the face); small
/// relative to the 9-unit rider radius.
const NAME_CELL_H: f32 = 13.0;
pub use client_core::play::shown_name;
/// The brake light's colour (sRGB, 0 to 1 per channel): an unlit cube on the
/// back of a braking rider.
const BRAKE_RED: f32 = 1.0;
const BRAKE_GREEN: f32 = 0.1;
const BRAKE_BLUE: f32 = 0.1;
/// The brake light's side, as a fraction of the rider's radius and height.
const BRAKE_SIZE: f32 = 0.6;

/// How a rider and its name tag look, as a resource so the workbench can edit
/// it. A new `tag_cell_h` rebuilds the tags' images.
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
    #[reflect(@0.0..=100.0)]
    pub name_y_offset: f32,
    #[reflect(@8.0..=60.0)]
    pub name_cell_h: f32,
    /// Cell height of a name tag's image, in pixels (`tui::panel::TAG_CELL_H`).
    #[reflect(@12.0..=128.0)]
    pub tag_cell_h: u32,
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
            name_y_offset: NAME_Y_OFFSET,
            name_cell_h: NAME_CELL_H,
            tag_cell_h: TAG_CELL_H,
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

/// Register [`RiderLookParams`], rider meshes and the 3D name-tag material.
pub fn add_rider_look(app: &mut App) {
    app.init_resource::<RiderLookParams>();
    embedded_asset!(app, "grid_3d.wgsl");
    app.add_plugins(MaterialPlugin::<GridMaterial>::default());
    app.add_systems(Startup, rider::build_meshes);
    app.add_systems(Update, apply_tag_params);
}

/// Local-only name tag entity tracking its rider.
#[derive(Component)]
pub struct NameLabel {
    rider: Entity,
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

/// Spawn/update one world-space name tag per rider: a floating [`Panel`] drawn on
/// an unlit quad ([`GridMaterial`]), turned every frame to the world camera.
///
/// Local-only: tags are never replicated. Text comes from the replicated
/// `Profile::name` (server-set; the chosen name for humans, the build's name for
/// bots) with a hardcoded `"Player"` fallback while it is missing. A tag is
/// repainted only when its cells change; a new name of another width gets a
/// new panel.
pub fn sync_name_labels(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GridMaterial>>,
    mut atlases: ResMut<Atlases>,
    look: Res<RiderLookParams>,
    raster: Res<RasterParams>,
    camera: Query<&Transform, (With<Camera3d>, Without<UiCamera>, Without<NameLabel>)>,
    colors: RiderColors,
    riders: Query<(Entity, &Profile, &Rendered, &Life, Option<&Standing>), With<Player>>,
    mut labels: Query<(
        Entity,
        &NameLabel,
        &mut Transform,
        &mut Panel,
        &MeshMaterial3d<GridMaterial>,
        &mut Visibility,
    )>,
) {
    // Index existing labels by rider.
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, label, ..) in &labels {
        by_rider.insert(label.rider, entity);
    }
    // Parallel to the screen: upright on it, whatever the camera's roll.
    let facing = camera.single().map_or(Quat::IDENTITY, |at| at.rotation);
    let face = face_at_most(look.tag_cell_h);

    for (rider, profile, rendered, life, standing) in &riders {
        let text = shown_name(profile);
        if !rendered.is_finite() {
            if let Some(entity) = by_rider.remove(&rider)
                && let Ok((.., mut vis)) = labels.get_mut(entity)
            {
                *vis = Visibility::Hidden;
            }
            continue;
        }
        let tint = Rgb::from_u32(colors.of(profile, standing));
        // Up on the screen, whatever the pitch: a world-Z lift vanishes at pitch 0.
        let translation = rendered.head.extend(0.0) + facing * Vec3::Y * look.name_y_offset;
        let visibility = if life.alive {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        let cols = Panel::text_cols(text);
        let size = tag_size(cols, look.name_cell_h, face.cell()).extend(1.0);

        if let Some(label_entity) = by_rider.remove(&rider) {
            let Ok((_, _, mut transform, mut panel, material, mut vis)) =
                labels.get_mut(label_entity)
            else {
                continue;
            };
            if panel.cols() != cols || panel.face() != face {
                *panel = Panel::new(cols, 1, face, &mut images, &mut atlases);
                if let Some(mut m) = materials.get_mut(&material.0) {
                    *m = panel_material(&panel, &raster);
                }
            }
            panel.set_text(text, tint);
            panel.flush(&mut images, &mut atlases, &raster);
            *transform = Transform {
                translation,
                rotation: facing,
                scale: size,
            };
            *vis = visibility;
        } else {
            let mut panel = Panel::new(cols, 1, face, &mut images, &mut atlases);
            panel.set_text(text, tint);
            panel.flush(&mut images, &mut atlases, &raster);
            commands.spawn((
                NameLabel { rider },
                Mesh3d(meshes.add(Rectangle::new(1.0, 1.0))),
                MeshMaterial3d(materials.add(panel_material(&panel, &raster))),
                panel,
                Transform {
                    translation,
                    rotation: facing,
                    scale: size,
                },
                visibility,
            ));
        }
    }

    // Despawn labels whose rider is gone (disconnect / bot cycle).
    for (_, leftover) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// World size of a tag `cols` cells wide.
fn tag_size(cols: u16, cell_h: f32, (w, h): (u32, u32)) -> Vec2 {
    Vec2::new(f32::from(cols) * cell_h * w as f32 / h as f32, cell_h)
}
