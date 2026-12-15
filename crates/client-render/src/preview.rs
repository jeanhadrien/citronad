//! Look screen 3D preview: a lightcycle and short trail riding a figure eight
//! in its own camera viewport over the hole left by the Look menu screen.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, Viewport};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;

use super::camera::{CameraParams, projection};
use super::player::RiderLookParams;
use super::poise::Poise;
use super::rider::{self, RiderMeshes};
use super::trail::{self, TrailMaterial, TrailParams};
use super::{trail_head, wall};
use client_core::look::Look;
use client_core::play::LookPreviewViewport;
use client_core::theme::Rgb;
use client_core::ui::{LOOK_LAYER, LookPreviewSet, PreviewParams, UiCamera};

/// Marks everything of the look preview: its camera, rider and trail. They
/// exist while [`LookPreviewViewport`] carries a non-empty rect.
#[derive(Component)]
struct LookPreview;
/// The preview's body, sitting as a rider's does (`poise`).
#[derive(Component)]
struct PreviewRider(Poise);
#[derive(Component)]
struct PreviewTrail;

/// Position and unit heading of the preview rider at time `t` (seconds) in a
/// y-up frame centred on the preview window: a figure eight of half-width and
/// half-height `r`, so it turns both ways. Client render only, hence the trig.
fn preview_pose(t: f32, r: Vec2) -> (Vec2, Vec2) {
    let position = Vec2::new(r.x * t.sin(), r.y * (2.0 * t).sin());
    // Derivative of the path; never zero (cos t and cos 2t share no root).
    let heading = Vec2::new(r.x * t.cos(), 2.0 * r.y * (2.0 * t).cos()).normalize();
    (position, heading)
}

/// Keep the preview's camera on the Look screen's empty window: spawn it (with
/// the rider and the trail) when the window appears, follow its pixels, and
/// despawn everything when it is gone.
fn look_preview_scene(
    mut commands: Commands,
    viewport_rect: Res<LookPreviewViewport>,
    params: Res<PreviewParams>,
    camera_params: Res<CameraParams>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut trails: ResMut<Assets<TrailMaterial>>,
    style: Res<TrailParams>,
    rider_meshes: Res<RiderMeshes>,
    mut cameras: Query<(&mut Camera, &mut Transform, &mut Projection), With<LookPreview>>,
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
    // The game's camera, seen from the preview's height.
    let view = CameraParams {
        view_height: params.preview_view_height,
        ..camera_params.clone()
    };
    if let Ok((mut camera, mut at, mut lens)) = cameras.single_mut() {
        if params.is_changed() || camera_params.is_changed() {
            *at = view.place(Vec2::ZERO, 0.0);
            *lens = projection(&view);
        }
        // The rect is this frame's layout (`client_core::ui::LookPreviewSet`).
        let same = camera
            .viewport
            .as_ref()
            .is_some_and(|v| v.physical_position == position && v.physical_size == size);
        if !same {
            camera.viewport = Some(viewport);
        }
        return;
    }
    let layer = RenderLayers::layer(LOOK_LAYER);
    let placed = view.place(Vec2::ZERO, 0.0);
    commands.spawn((
        LookPreview,
        UiCamera,
        Camera3d::default(),
        projection(&view),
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
    commands.spawn((
        LookPreview,
        PreviewRider(Poise::new()),
        Mesh3d(rider_meshes.lightcycle.clone()),
        MeshMaterial3d(materials.add(StandardMaterial {
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            ..default()
        })),
        layer.clone(),
    ));
    commands.spawn((
        LookPreview,
        PreviewTrail,
        Mesh3d(meshes.add(wall::empty_mesh())),
        MeshMaterial3d(trails.add(trail::material(Color::BLACK, &style))),
        layer,
    ));
}

/// The moving preview: a lightcycle in the chosen colour leaning through its
/// curves on a short trail bending into it, as in a game, in the preview's own
/// frame (origin at the window centre, world units).
fn animate_look_preview(
    look: Res<Look>,
    params: Res<PreviewParams>,
    rider_look: Res<RiderLookParams>,
    time: Res<Time<Real>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut trails: ResMut<Assets<TrailMaterial>>,
    style: Res<TrailParams>,
    cameras: Query<&Camera, With<LookPreview>>,
    mut rider: Query<
        (
            &mut PreviewRider,
            &MeshMaterial3d<StandardMaterial>,
            &mut Transform,
        ),
        Without<PreviewTrail>,
    >,
    trail: Query<
        (&Mesh3d, &MeshMaterial3d<TrailMaterial>),
        (With<PreviewTrail>, Without<PreviewRider>),
    >,
) {
    let (Ok(camera), Ok((mut body, material, mut at)), Ok((trail_mesh, trail_material))) =
        (cameras.single(), rider.single_mut(), trail.single())
    else {
        return;
    };
    let Some(size) = camera.physical_viewport_size() else {
        return;
    };
    let aspect = size.x as f32 / size.y as f32;
    let r = Vec2::new(0.4 * aspect, 0.3) * params.preview_view_height;
    let color = Rgb::from_u32(look.color).bevy();
    let t = time.elapsed_secs();

    rider::recolor(&mut materials, &material.0, color);
    let (position, heading) = preview_pose(t, r);
    let poise = &mut body.0;
    poise.step(position, heading, time.delta_secs(), &rider_look);
    *at = poise.placed(position, &rider_look);

    trail::restyle(&mut trails, &trail_material.0, color, &style);
    let mut boxes = wall::Boxes::default();
    // Tail first, head last, as a rider's trail.
    let points: Vec<Vec2> = (0..params.preview_trail_points)
        .rev()
        .map(|k| preview_pose(t - k as f32 * params.preview_trail_step, r).0)
        .collect();
    let head = trail_head::Head {
        at: position,
        dir: poise.dir(),
        lean: poise.lean,
        amount: 1.0,
    };
    boxes.sections(
        &trail_head::sections(&points, head, &rider_look),
        0.0,
        rider_look.trail_thickness,
    );
    if let Some(mut mesh) = meshes.get_mut(&trail_mesh.0) {
        boxes.write(&mut mesh);
    }
}

pub fn add_look_preview(app: &mut App) {
    app.init_resource::<LookPreviewViewport>();
    app.init_resource::<PreviewParams>();
    // The camera follows the slot in `PostUpdate`, once the menu has measured
    // it after this frame's UI layout: it never sits where the slot was.
    app.add_systems(PostUpdate, look_preview_scene.in_set(LookPreviewSet));
    app.add_systems(Update, animate_look_preview);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_rider_stays_in_bounds_facing_its_direction_of_travel() {
        let r = Vec2::new(140.0, 45.0);
        let mut previous = preview_pose(0.0, r).0;
        for i in 1..400 {
            let t = i as f32 * 0.02;
            let (position, heading) = preview_pose(t, r);
            assert!((heading.length() - 1.0).abs() < 1e-4);
            assert!(position.x.abs() <= r.x && position.y.abs() <= r.y);
            assert!((position - previous).dot(heading) > 0.0, "t = {t}");
            previous = position;
        }
    }
}
