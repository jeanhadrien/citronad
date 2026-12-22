//! Lightcycle and trail rendering. A trail is a solid mesh (`wall`) in the
//! trail material (`trail`), a rider the lightcycle model (`rider`). Name tags
//! are UI (`client-ui`'s `nametags`).

use bevy::prelude::*;
use shared::{Braking, Life, Pose, Rider};

use super::poise::Poise;
use super::rider::{self, BrakeLight, RiderMeshes};
use super::smooth::Rendered;
use super::trail::{self, TrailMaterial, TrailParams};
use super::{trail_head, wall};
use client_core::play::{ReplayView, RiderPlayers};
use client_core::team::RiderColors;
use client_core::theme::Theme;

/// Length of a lightcycle, nose to tail, in world units. The model is about
/// half as tall, so its top sits near a trail's.
pub(crate) const RIDER_LENGTH: f32 = 16.0;
/// How far the nose sits ahead of the rendered head, in rider lengths: the
/// body turns about the head, about a quarter of the way back from the nose.
const ANCHOR_OFFSET: f32 = 0.26;
/// The most the drawn yaw trails the sim heading, in degrees: a 90° turn
/// jumps 37° at once and sweeps the rest (`poise`).
const TURN_MAX_LAG_DEG: f32 = 53.0;
/// How fast the drawn yaw closes on the sim heading: the share of the lag
/// left after a world unit of travel is `exp(-rate)`.
const TURN_YAW_RATE: f32 = 0.2;
/// The most a body leans into a turn, in degrees.
const LEAN_MAX_DEG: f32 = 27.0;
/// Lean speed (rad/s) a turn of one radian kicks in.
const LEAN_KICK: f32 = 2.7;
/// The lean spring's stiffness (1/s²) and damping (1/s).
const LEAN_STIFFNESS: f32 = 60.0;
const LEAN_DAMPING: f32 = 10.0;
/// A drawn head that moves further than this in a frame (world units) is a
/// teleport: the body snaps straight and upright.
const SNAP_DISTANCE: f32 = 50.0;
/// Arc length of a trail behind the head that bends into the body
/// (`trail_head`), in world units.
const TRAIL_BLEND_LENGTH: f32 = 30.0;
/// How far behind the head the bent trail aims, in world units.
const TRAIL_TAIL_OFFSET: f32 = 20.0;
/// How strongly the trail head bends toward that aim (1 = as designed).
const TRAIL_WARP_STRENGTH: f32 = 1.0;
/// How much lower a trail is at the head, as a share of its height.
const TRAIL_HEAD_HEIGHT_DROP: f32 = 0.5;
/// How much of the body's lean the trail head's top follows.
const TRAIL_LEAN_SHEAR: f32 = 1.0;
/// How long a dead rider's trail head takes to settle into a plain trail, in
/// seconds.
const TRAIL_DEATH_SETTLE_SECS: f32 = 0.3;
/// Height of a trail above the plane, in world units: drawn as high as a shot
/// meets it (`shared::TRAIL_HEIGHT`).
pub const TRAIL_HEIGHT: f32 = 10.0;
/// Thickness of a trail, in world units: visible from a steep top view.
pub const TRAIL_THICKNESS: f32 = 0.5;
pub use client_core::play::shown_name;
/// The brake light's colour (sRGB, 0 to 1 per channel): an unlit cube on the
/// back of a braking rider.
const BRAKE_RED: f32 = 1.0;
const BRAKE_GREEN: f32 = 0.1;
const BRAKE_BLUE: f32 = 0.1;
/// The brake light's side, as a fraction of the rider's length.
const BRAKE_SIZE: f32 = 0.12;

/// How a rider looks, as a resource so the workbench can edit it. Name tags
/// are UI: `client-ui`'s `nametags::NameTagParams`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct RiderLookParams {
    /// Nose to tail; the model scales uniformly.
    #[reflect(@5.0..=80.0)]
    pub rider_length: f32,
    /// Nose ahead of the head, in rider lengths (0: nose on the sim point).
    #[reflect(@0.0..=1.0)]
    pub anchor_offset: f32,
    /// Drawn yaw: the most it trails the sim heading, and its catch-up rate
    /// per world unit travelled.
    #[reflect(@0.0..=180.0)]
    pub turn_max_lag_deg: f32,
    #[reflect(@0.0..=2.0)]
    pub turn_yaw_rate: f32,
    /// Lean into turns: cap, kick per radian turned, spring.
    #[reflect(@0.0..=90.0)]
    pub lean_max_deg: f32,
    #[reflect(@0.0..=20.0)]
    pub lean_kick: f32,
    #[reflect(@0.0..=400.0)]
    pub lean_stiffness: f32,
    #[reflect(@0.0..=60.0)]
    pub lean_damping: f32,
    /// A frame's head jump past this snaps the body (teleport, respawn).
    #[reflect(@1.0..=500.0)]
    pub snap_distance: f32,
    /// The trail head bending into the body (`trail_head`). Drawing only:
    /// the sim's trail and hits are untouched.
    #[reflect(@0.0..=200.0)]
    pub trail_blend_length: f32,
    #[reflect(@0.0..=80.0)]
    pub trail_tail_offset: f32,
    #[reflect(@0.0..=2.0)]
    pub trail_warp_strength: f32,
    #[reflect(@0.0..=1.0)]
    pub trail_head_height_drop: f32,
    #[reflect(@0.0..=3.0)]
    pub trail_lean_shear: f32,
    #[reflect(@0.0..=2.0)]
    pub trail_death_settle_secs: f32,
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
    /// Brake light side, in rider lengths.
    #[reflect(@0.0..=0.5)]
    pub brake_size: f32,
}

impl Default for RiderLookParams {
    fn default() -> Self {
        RiderLookParams {
            rider_length: RIDER_LENGTH,
            anchor_offset: ANCHOR_OFFSET,
            turn_max_lag_deg: TURN_MAX_LAG_DEG,
            turn_yaw_rate: TURN_YAW_RATE,
            lean_max_deg: LEAN_MAX_DEG,
            lean_kick: LEAN_KICK,
            lean_stiffness: LEAN_STIFFNESS,
            lean_damping: LEAN_DAMPING,
            snap_distance: SNAP_DISTANCE,
            trail_blend_length: TRAIL_BLEND_LENGTH,
            trail_tail_offset: TRAIL_TAIL_OFFSET,
            trail_warp_strength: TRAIL_WARP_STRENGTH,
            trail_head_height_drop: TRAIL_HEAD_HEIGHT_DROP,
            trail_lean_shear: TRAIL_LEAN_SHEAR,
            trail_death_settle_secs: TRAIL_DEATH_SETTLE_SECS,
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

    /// Half a rider's length: the size effects and the fog give a rider.
    pub fn reach(&self) -> f32 {
        self.rider_length * 0.5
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
    /// How much of the head bend applies: 1 while the rider lives, settling
    /// to 0 once it is dead (`trail_head::Head::amount`).
    amount: f32,
}

/// How much of a trail head's bend is left after `dt` seconds: all of it for
/// a living rider; a dead one's goes in `settle_secs`.
fn settled(amount: f32, alive: bool, dt: f32, settle_secs: f32) -> f32 {
    if alive {
        1.0
    } else if settle_secs > 0.0 {
        (amount - dt / settle_secs).max(0.0)
    } else {
        0.0
    }
}

/// Spawn, rewrite and despawn one trail mesh per rider, from the smoothed
/// render pose and its body's poise (run after [`sync_riders`]). The mesh
/// asset is reused every frame.
pub fn sync_trails(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TrailMaterial>>,
    (look, style, theme, time): (
        Res<RiderLookParams>,
        Res<TrailParams>,
        Res<Theme>,
        Res<Time>,
    ),
    (colors, players): (RiderColors, RiderPlayers),
    riders: Query<(Entity, &Rendered, &Pose, &Life), With<Rider>>,
    bodies: Query<&RiderBody>,
    mut trails: Query<(
        Entity,
        &mut TrailMesh,
        &Mesh3d,
        &MeshMaterial3d<TrailMaterial>,
    )>,
    replay: Option<Res<ReplayView>>,
) {
    let jumped = replay.is_some_and(|replay| replay.jumped);
    let poises: bevy::platform::collections::HashMap<Entity, Poise> =
        bodies.iter().map(|b| (b.rider, b.poise)).collect();
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, trail, mesh, material) in &trails {
        by_rider.insert(trail.rider, (entity, mesh.0.clone(), material.0.clone()));
    }

    for (rider, rendered, pose, life) in &riders {
        let color = if life.alive {
            Color::srgb_u32(players.color(&colors, rider))
        } else {
            theme.dead_trail.bevy()
        };
        let (mesh, material, amount) = match by_rider.remove(&rider) {
            Some((entity, mesh, material)) => {
                let amount = trails.get_mut(entity).map_or(0.0, |(_, mut trail, ..)| {
                    // A jump shows the state: nothing settles into it.
                    let secs = if jumped {
                        0.0
                    } else {
                        look.trail_death_settle_secs
                    };
                    trail.amount = settled(trail.amount, life.alive, time.delta_secs(), secs);
                    trail.amount
                });
                (mesh, material, amount)
            }
            None => {
                let mesh = meshes.add(wall::empty_mesh());
                let material = materials.add(trail::material(color, &style));
                let amount = if life.alive { 1.0 } else { 0.0 };
                commands.spawn((
                    TrailMesh { rider, amount },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                ));
                (mesh, material, amount)
            }
        };
        trail::restyle(&mut materials, &material, color, &style);
        // A non-finite pose draws nothing: the mesh is written empty. The head
        // bends into the body as it is drawn this frame.
        let mut boxes = wall::Boxes::default();
        if rendered.is_finite() {
            let (dir, lean) = poises.get(&rider).map_or_else(
                || (rendered.heading(pose.heading), 0.0),
                |p| (p.dir(), p.lean),
            );
            let head = trail_head::Head {
                at: rendered.head,
                dir,
                lean,
                amount,
            };
            boxes.sections(
                &trail_head::sections(&rendered.trail, head, &look),
                0.0,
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

/// Local-only entity drawing one rider as the lightcycle model, with its brake
/// light as a child, and how it sits (yaw lag and lean, drawing only).
#[derive(Component)]
pub struct RiderBody {
    rider: Entity,
    light: Entity,
    poise: Poise,
}

/// A rider body's brake light (`rider::BrakeLight`).
#[derive(Component)]
pub struct BrakeLamp;

/// Spawn, place and despawn one lightcycle per rider, from the smoothed render
/// pose: its yaw sweeps after the sim heading and it leans into turns
/// (`poise`). A dead rider is hidden and starts upright when it comes back; a
/// rider that changes look changes color; a braking rider shows its brake
/// light. Every rider shares the one model, its `RiderShape` included.
pub fn sync_riders(
    mut commands: Commands,
    meshes: Res<RiderMeshes>,
    brake: Res<BrakeLight>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    (look, time): (Res<RiderLookParams>, Res<Time>),
    (colors, players): (RiderColors, RiderPlayers),
    riders: Query<(Entity, &Rendered, &Pose, &Life, &Braking), With<Rider>>,
    mut bodies: Query<(
        Entity,
        &mut RiderBody,
        &MeshMaterial3d<StandardMaterial>,
        &mut Transform,
        &mut Visibility,
    )>,
    mut lamps: Query<(&mut Transform, &mut Visibility), (With<BrakeLamp>, Without<RiderBody>)>,
    replay: Option<Res<ReplayView>>,
) {
    let jumped = replay.is_some_and(|replay| replay.jumped);
    let mut by_rider = bevy::platform::collections::HashMap::new();
    for (entity, body, ..) in &bodies {
        by_rider.insert(body.rider, entity);
    }
    rider::recolor(&mut materials, &brake.material, look.brake_color());
    let lamp_at = rider::brake_light_at(&look);

    for (rider, rendered, pose, life, braking) in &riders {
        let lamp = if braking.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if !rendered.is_finite() {
            if let Some(entity) = by_rider.remove(&rider)
                && let Ok((_, mut body, _, _, mut vis)) = bodies.get_mut(entity)
            {
                body.poise.reset();
                *vis = Visibility::Hidden;
            }
            continue;
        }
        let color = Color::srgb_u32(players.color(&colors, rider));
        let heading = rendered.heading(pose.heading);
        // Dead, the body keeps its last poise and starts over when it is back.
        let pose_of = |poise: &mut Poise| {
            if life.alive {
                // Placed and not moved yet (a countdown): no turn to sweep or lean into.
                if jumped || rendered.trail.iter().all(|&p| p == rendered.head) {
                    poise.reset();
                }
                poise.step(rendered.head, heading, time.delta_secs(), &look);
            } else {
                poise.reset();
            }
            poise.placed(rendered.head, &look)
        };
        let visibility = if life.alive {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        match by_rider.remove(&rider) {
            Some(entity) => {
                let Ok((_, mut body, material, mut at, mut vis)) = bodies.get_mut(entity) else {
                    continue;
                };
                rider::recolor(&mut materials, &material.0, color);
                *at = pose_of(&mut body.poise);
                *vis = visibility;
                if let Ok((mut at, mut vis)) = lamps.get_mut(body.light) {
                    *at = lamp_at;
                    *vis = lamp;
                }
            }
            None => {
                let mut poise = Poise::new();
                let transform = pose_of(&mut poise);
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
                        RiderBody {
                            rider,
                            light,
                            poise,
                        },
                        Mesh3d(meshes.lightcycle.clone()),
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
