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
const BODY_MIN: Vec3 = Vec3::new(-1.0, -0.17, 0.0);
const BODY_MAX: Vec3 = Vec3::new(0.0, 0.17, 0.63);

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

/// Share of the leg past the corner kept in frame, so the fold reads.
const FRAMED_TURN: f32 = 0.3;

/// What the camera keeps in frame: the body's box, the trail's corner and the
/// start of the leg past it.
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
    let [end, corner, _] = trail_path(params);
    for at in [corner, corner.lerp(end, FRAMED_TURN)] {
        points.push(at.extend(0.0));
        points.push(at.extend(look.trail_height));
    }
    points
}

/// Times the camera re-aims to centre its subject as perspective draws it.
const RECENTRE_PASSES: usize = 4;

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
    let mut target = right * middle.x + up * middle.y + back * middle.z;
    let half_height = (p.preview_fov_deg.to_radians() * 0.5).tan();
    let half_width = half_height * aspect;
    let fill = p.preview_fill;
    let distance_to = |target: Vec3| {
        points
            .iter()
            .map(|point| {
                let off = *point - target;
                // A point nearer than the target needs the camera further back.
                let across =
                    (off.dot(*right).abs() / half_width).max(off.dot(*up).abs() / half_height);
                off.dot(back) + across / fill
            })
            .fold(0.0_f32, f32::max)
    };
    // Perspective draws the near side bigger than the far one: after placing
    // the camera, aim again at the middle of what it then sees.
    for _ in 0..RECENTRE_PASSES {
        let distance = distance_to(target);
        let (mut low, mut high) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for point in points {
            let off = *point - target;
            let seen = Vec2::new(off.dot(*right), off.dot(*up)) / (distance - off.dot(back));
            low = low.min(seen);
            high = high.max(seen);
        }
        let shift = (low + high) * 0.5 * distance;
        target += right * shift.x + up * shift.y;
    }
    facing.with_translation(target + back * distance_to(target))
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
    // The head bend ends before the corner, or the corner is drawn rounded.
    let look = &RiderLookParams {
        trail_blend_length: look
            .trail_blend_length
            .min(params.preview_trail_straight * 0.8),
        ..*look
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
    app.add_systems(
        PostUpdate,
        look_preview_scene
            .in_set(LookPreviewSet)
            .run_if(preview_wanted),
    );
    app.add_systems(
        Update,
        dress_look_preview.run_if(any_with_component::<LookPreview>),
    );
}

/// The preview has a window to fill, or something left to despawn.
fn preview_wanted(
    viewport: Res<LookPreviewViewport>,
    preview: Query<(), With<LookPreview>>,
) -> bool {
    viewport.0.is_some() || !preview.is_empty()
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    #[test]
    fn the_preview_runs_only_with_a_window_or_something_to_despawn() {
        let mut world = World::new();
        world.init_resource::<LookPreviewViewport>();
        let wanted = |world: &mut World| world.run_system_once(preview_wanted).expect("runs");
        assert!(!wanted(&mut world));
        world.resource_mut::<LookPreviewViewport>().0 = Some((UVec2::ZERO, UVec2::ONE));
        assert!(wanted(&mut world));
        world.resource_mut::<LookPreviewViewport>().0 = None;
        world.spawn(LookPreview);
        assert!(wanted(&mut world), "the leftovers are despawned");
    }

    #[test]
    fn the_bike_is_in_frame_in_any_slot_and_is_its_main_subject() {
        let params = PreviewParams::default();
        let look = RiderLookParams::default();
        let points = subject(&params, &look);
        // The body's box comes first.
        let body = &points[..8];
        let half = (params.preview_fov_deg.to_radians() * 0.5).tan();
        // The trail's points follow: its corner stays in frame too.
        let corner = &points[8..];
        // The player page's slot is between square and twice as wide as high.
        for aspect in [0.6, 1.0, 1.7, 4.0] {
            let to_camera = frame(&points, aspect, &params).compute_affine().inverse();
            let (mut left, mut right) = (f32::MAX, f32::MIN);
            for point in body {
                let seen = to_camera.transform_point3(*point);
                assert!(seen.z < 0.0, "in front of the camera");
                let across = seen.x / (-seen.z * half * aspect);
                let high = seen.y / (-seen.z * half);
                assert!(
                    across.abs() <= 1.0 && high.abs() <= 1.0,
                    "{aspect}: {point}"
                );
                (left, right) = (left.min(across), right.max(across));
            }
            for point in corner {
                let seen = to_camera.transform_point3(*point);
                let across = seen.x / (-seen.z * half * aspect);
                let high = seen.y / (-seen.z * half);
                assert!(
                    across.abs() <= 1.0 && high.abs() <= 1.0,
                    "{aspect}: {point}"
                );
            }
            // The frame is 2 wide.
            let share = (right - left) / 2.0;
            if (1.0..=1.7).contains(&aspect) {
                assert!(share >= 0.45, "aspect {aspect}: bike fills {share}");
            }
        }
    }
}
