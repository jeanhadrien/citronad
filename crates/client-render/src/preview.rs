//! The player page's 3D preview: a still lightcycle with a piece of its trail,
//! one corner in it, in its own camera viewport over the hole the menu leaves.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, Viewport};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;

use super::player::RiderLookParams;
use super::poise::Poise;
use super::rider::{self, RiderMeshes};
use super::trail::{self, TrailMaterial, TrailParams};
use super::{trail_head, wall};
use client_core::look::Look;
use client_core::play::LookPreviewViewport;
use client_core::theme::Rgb;
use client_core::ui::{LOOK_LAYER, LookPreviewSet, PreviewParams, UiCamera};

/// The box of the unit-length model in the heading frame (`rider`): nose on
/// x = 0, tyres on z = 0. Framing only.
const BODY_MIN: Vec3 = Vec3::new(-1.0, -0.2, 0.0);
const BODY_MAX: Vec3 = Vec3::new(0.0, 0.2, 0.5);

/// Marks everything of the look preview: its camera, rider and trail. They
/// exist while [`LookPreviewViewport`] carries a non-empty rect.
#[derive(Component)]
struct LookPreview;
#[derive(Component)]
struct PreviewRider;
#[derive(Component)]
struct PreviewTrail;

/// The preview's trail, tail first and head last: straight behind the rider,
/// who sits on the origin facing +X, with one right-angle corner toward the
/// camera's side (so the bike is never in front of it).
fn trail_path(p: &PreviewParams) -> [Vec2; 3] {
    let corner = Vec2::new(-p.preview_trail_straight, 0.0);
    [
        corner - Vec2::new(0.0, p.preview_trail_turned),
        corner,
        Vec2::ZERO,
    ]
}

fn body_at(look: &RiderLookParams) -> Transform {
    let mut poise = Poise::new();
    poise.step(Vec2::ZERO, Vec2::X, 0.0, look);
    poise.placed(Vec2::ZERO, look)
}

/// What the camera keeps in frame: the body's box and the trail.
fn subject(params: &PreviewParams, look: &RiderLookParams) -> Vec<Vec3> {
    let body = body_at(look);
    let mut points: Vec<Vec3> = (0..8)
        .map(|corner| {
            let pick = |bit: u8, min: f32, max: f32| if corner & bit == 0 { min } else { max };
            body.transform_point(Vec3::new(
                pick(1, BODY_MIN.x, BODY_MAX.x),
                pick(2, BODY_MIN.y, BODY_MAX.y),
                pick(4, BODY_MIN.z, BODY_MAX.z),
            ))
        })
        .collect();
    for point in trail_path(params) {
        points.push(point.extend(0.0));
        points.push(point.extend(look.trail_height));
    }
    points
}

/// The camera's place for a slot `aspect` wide per unit of height: on the
/// preview's bearing, as close as keeps all of `points` in the frame.
fn frame(points: &[Vec3], aspect: f32, p: &PreviewParams) -> Transform {
    let (yaw, pitch) = (
        p.preview_camera_yaw_deg.to_radians(),
        p.preview_camera_pitch_deg.to_radians(),
    );
    // From what is looked at toward the camera; its right is the bike's.
    let back = Vec3::new(
        pitch.cos() * yaw.cos(),
        -pitch.cos() * yaw.sin(),
        pitch.sin(),
    );
    let facing = Transform::IDENTITY.looking_to(-back, Vec3::Z);
    let (right, up) = (facing.right(), facing.up());
    // Middle of what is seen, so the subject sits centred.
    let mut min = Vec3::INFINITY;
    let mut max = Vec3::NEG_INFINITY;
    for point in points {
        let seen = Vec3::new(point.dot(*right), point.dot(*up), point.dot(back));
        min = min.min(seen);
        max = max.max(seen);
    }
    let middle = (min + max) * 0.5;
    let target = right * middle.x + up * middle.y + back * middle.z;
    let half_height = (p.preview_fov_deg.to_radians() * 0.5).tan() * p.preview_fill;
    let half_width = half_height * aspect;
    let distance = points
        .iter()
        .map(|point| {
            let off = *point - target;
            // A point nearer than the target needs the camera further back.
            let across = (off.dot(*right).abs() / half_width).max(off.dot(*up).abs() / half_height);
            off.dot(back) + across
        })
        .fold(0.0_f32, f32::max);
    facing.with_translation(target + back * distance)
}

fn lens(p: &PreviewParams) -> Projection {
    Projection::Perspective(PerspectiveProjection {
        fov: p.preview_fov_deg.to_radians(),
        ..default()
    })
}

fn trail_mesh(params: &PreviewParams, look: &RiderLookParams) -> Mesh {
    let head = trail_head::Head {
        at: Vec2::ZERO,
        dir: Vec2::X,
        lean: 0.0,
        amount: 1.0,
    };
    let mut boxes = wall::Boxes::default();
    boxes.sections(
        &trail_head::sections(&trail_path(params), head, look),
        0.0,
        look.trail_thickness,
    );
    let mut mesh = wall::empty_mesh();
    boxes.write(&mut mesh);
    mesh
}

/// Keep the preview on the menu's empty window: spawn the camera, the rider
/// and the trail when the window appears, follow its pixels, and despawn
/// everything when it is gone.
fn look_preview_scene(
    mut commands: Commands,
    viewport_rect: Res<LookPreviewViewport>,
    params: Res<PreviewParams>,
    look: Res<Look>,
    rider_look: Res<RiderLookParams>,
    style: Res<TrailParams>,
    rider_meshes: Res<RiderMeshes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut trails: ResMut<Assets<TrailMaterial>>,
    mut cameras: Query<
        (
            &mut Camera,
            &mut Transform,
            &mut GlobalTransform,
            &mut Projection,
        ),
        With<LookPreview>,
    >,
    preview: Query<Entity, With<LookPreview>>,
) {
    let Some((position, size)) = viewport_rect.0 else {
        for entity in &preview {
            commands.entity(entity).despawn();
        }
        return;
    };
    let viewport = Viewport {
        physical_position: position,
        physical_size: size,
        ..default()
    };
    let aspect = size.x as f32 / size.y as f32;
    let placed = frame(&subject(&params, &rider_look), aspect, &params);
    if let Ok((mut camera, mut at, mut global, mut projection)) = cameras.single_mut() {
        // The rect is this frame's layout (`client_core::ui::LookPreviewSet`).
        let same = camera
            .viewport
            .as_ref()
            .is_some_and(|v| v.physical_position == position && v.physical_size == size);
        if !same {
            camera.viewport = Some(viewport);
        }
        if params.is_changed() {
            *projection = lens(&params);
        }
        if at.set_if_neq(placed) {
            *global = GlobalTransform::from(placed);
        }
        return;
    }
    let layer = RenderLayers::layer(LOOK_LAYER);
    let color = Rgb::from_u32(look.color).bevy();
    commands.spawn((
        LookPreview,
        UiCamera,
        Camera3d::default(),
        lens(&params),
        Camera {
            order: 2,
            // `Msaa::Off` uses a separate `main_texture_a` from the `Msaa::Sample4`
            // world camera and alpha-blends onto the swapchain in `upscaling`.
            // Clearing to transparent prevents stale/uninitialized VRAM pixels
            // from freezing or ghosting over the UI.
            clear_color: ClearColorConfig::Custom(Color::NONE),
            viewport: Some(viewport),
            ..default()
        },
        // Drawn over the menu's UI pass: no MSAA resolve may run over it (the
        // same reason as the egui camera's, `client/src/main.rs`).
        Msaa::Off,
        // Exact rider colors, as in the world.
        Tonemapping::None,
        placed,
        // Spawned after this frame's transform propagation: placed already.
        GlobalTransform::from(placed),
        layer.clone(),
    ));
    let body = body_at(&rider_look);
    commands.spawn((
        LookPreview,
        PreviewRider,
        Mesh3d(rider_meshes.lightcycle.clone()),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: color,
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            ..default()
        })),
        body,
        GlobalTransform::from(body),
        layer.clone(),
    ));
    commands.spawn((
        LookPreview,
        PreviewTrail,
        Mesh3d(meshes.add(trail_mesh(&params, &rider_look))),
        MeshMaterial3d(trails.add(trail::material(color, &style))),
        layer,
    ));
}

/// The look and the workbench's numbers, applied to the preview at once.
fn dress_look_preview(
    look: Res<Look>,
    params: Res<PreviewParams>,
    rider_look: Res<RiderLookParams>,
    style: Res<TrailParams>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut trails: ResMut<Assets<TrailMaterial>>,
    mut rider: Query<(&MeshMaterial3d<StandardMaterial>, &mut Transform), With<PreviewRider>>,
    trail: Query<(&Mesh3d, &MeshMaterial3d<TrailMaterial>), With<PreviewTrail>>,
) {
    let color = Rgb::from_u32(look.color).bevy();
    for (material, mut at) in &mut rider {
        rider::recolor(&mut materials, &material.0, color);
        at.set_if_neq(body_at(&rider_look));
    }
    for (mesh, material) in &trail {
        trail::restyle(&mut trails, &material.0, color, &style);
        if (params.is_changed() || rider_look.is_changed())
            && let Some(mut mesh) = meshes.get_mut(&mesh.0)
        {
            *mesh = trail_mesh(&params, &rider_look);
        }
    }
}

pub fn add_look_preview(app: &mut App) {
    app.init_resource::<LookPreviewViewport>();
    app.init_resource::<PreviewParams>();
    // The camera follows the slot in `PostUpdate`, once the menu has measured
    // it after this frame's UI layout: it never sits where the slot was.
    app.add_systems(PostUpdate, look_preview_scene.in_set(LookPreviewSet));
    app.add_systems(Update, dress_look_preview);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bike_and_its_trail_stay_in_frame_in_any_slot() {
        let params = PreviewParams::default();
        let points = subject(&params, &RiderLookParams::default());
        let half = (params.preview_fov_deg.to_radians() * 0.5).tan();
        for aspect in [0.6, 1.0, 2.0, 4.0] {
            let camera = frame(&points, aspect, &params);
            let mut widest = 0.0_f32;
            for point in &points {
                let seen = camera.compute_affine().inverse().transform_point3(*point);
                assert!(seen.z < 0.0, "in front of the camera");
                let across = seen.x.abs() / (-seen.z * half * aspect);
                let high = seen.y.abs() / (-seen.z * half);
                assert!(across <= 1.0 && high <= 1.0, "aspect {aspect}: {point}");
                widest = widest.max(across).max(high);
            }
            assert!(widest > 0.7, "close up at aspect {aspect}: {widest}");
        }
    }
}
