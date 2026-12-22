//! Soldiers (`docs/specs/gameplay/soldier.md`): where each is drawn, its
//! placeholder body, and the raygun's tracers. Drawing only: nothing here
//! feeds the sim.
//!
//! * Where: a soldier this world steps (the own predicted one online, every
//!   one in a local game) is drawn between its last two ticks, like the own
//!   rider; another client's soldier is interpolated by Lightyear
//!   (`Footing` is registered with an interpolation) and drawn as is.
//! * Body: a capsule in its player's color with a visor showing where it
//!   looks. The own soldier is never drawn while the view is first-person, so
//!   it never clips the camera; a fallen soldier is hidden after a burst.
//! * Tracers: every `ShotSeen` is a beam from the shooter's eye to where the
//!   shot stopped, in space as the sim cast it (its aim's yaw and pitch),
//!   fading out.

use bevy::color::Mix;
use bevy::gizmos::config::{GizmoConfigGroup, GizmoConfigStore};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use shared::protocol::ShotHitKind;
use shared::{Arena, Footing, SimParams, Soldier, SoldierState};

use super::fx::{Fx, FxSettings, WorldFxParams};
use super::smooth::{RenderSet, TickLerp};
use client_core::play::{
    FirstPerson, LocalSoldier, RenderedSoldier, ReplayView, RiderPlayers, ShotSeen,
};
use client_core::team::RiderColors;
use client_core::theme::Theme;

/// Height of a soldier's body, in world units: drawn as high as a shot hits it
/// (`shared::SOLDIER_HEIGHT`), under a trail's top.
const BODY_HEIGHT: f32 = 8.0;
/// Body radius as a share of the room's soldier radius (its collision disc).
const BODY_RADIUS_SHARE: f32 = 0.6;
/// How long a beam stays on screen, in seconds.
const TRACER_SECS: f32 = 0.35;
/// Width of a beam's bright core and of its glow, in pixels.
const TRACER_CORE_WIDTH: f32 = 2.5;
const TRACER_GLOW_WIDTH: f32 = 9.0;
/// Radius of the flash where a beam hit a rider or a soldier, in world units.
const IMPACT_RADIUS: f32 = 3.0;
/// Most beams on screen at once.
const MAX_TRACERS: usize = 64;

/// How soldiers and their shots look, as a resource so the workbench can
/// edit it.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct SoldierLookParams {
    #[reflect(@1.0..=30.0)]
    pub body_height: f32,
    #[reflect(@0.1..=1.5)]
    pub body_radius_share: f32,
    #[reflect(@0.05..=2.0)]
    pub tracer_secs: f32,
    #[reflect(@0.5..=20.0)]
    pub tracer_core_width: f32,
    #[reflect(@0.5..=40.0)]
    pub tracer_glow_width: f32,
    #[reflect(@0.0..=20.0)]
    pub impact_radius: f32,
    #[reflect(@0.0..=500.0)]
    pub max_tracers: usize,
}

impl Default for SoldierLookParams {
    fn default() -> Self {
        Self {
            body_height: BODY_HEIGHT,
            body_radius_share: BODY_RADIUS_SHARE,
            tracer_secs: TRACER_SECS,
            tracer_core_width: TRACER_CORE_WIDTH,
            tracer_glow_width: TRACER_GLOW_WIDTH,
            impact_radius: IMPACT_RADIUS,
            max_tracers: MAX_TRACERS,
        }
    }
}

/// Register the soldiers' drawing: where they are, their bodies, the beams.
pub fn add_soldiers(app: &mut App) {
    app.init_resource::<SoldierLookParams>();
    app.init_resource::<FirstPerson>();
    app.init_resource::<Tracers>();
    app.init_resource::<Fx>();
    app.init_resource::<FxSettings>();
    app.init_resource::<WorldFxParams>();
    app.add_message::<ShotSeen>();
    app.init_gizmo_group::<TracerGizmos>();
    app.init_gizmo_group::<TracerGlowGizmos>();
    app.add_systems(Startup, build_meshes);
    app.add_systems(FixedPreUpdate, remember_tick_start);
    app.add_systems(FixedPostUpdate, record_tick);
    app.add_systems(
        Update,
        // A replay writes `RenderedSoldier` itself.
        update_soldiers
            .in_set(RenderSet::State)
            .run_if(not(resource_exists::<ReplayView>)),
    );
    app.add_systems(
        Update,
        (
            sync_soldiers,
            (collect_tracers, sync_tracer_gizmos, draw_tracers).chain(),
        )
            .in_set(RenderSet::Draw),
    );
}

/// The drawn place of a soldier this world steps, between its ticks.
#[derive(Component)]
pub struct SoldierLerp(TickLerp);

fn remember_tick_start(mut soldiers: Query<(&Footing, &mut SoldierLerp)>) {
    for (footing, mut lerp) in &mut soldiers {
        lerp.0.begin_tick(footing.position.as_vec2());
    }
}

fn record_tick(mut soldiers: Query<(&Footing, &mut SoldierLerp)>) {
    for (footing, mut lerp) in &mut soldiers {
        lerp.0.end_tick(footing.position.as_vec2());
    }
}

/// Where every soldier is drawn this frame ([`RenderedSoldier`]).
fn update_soldiers(
    mut commands: Commands,
    fixed: Res<Time<Fixed>>,
    mut soldiers: Query<
        (
            Entity,
            &Footing,
            Has<Interpolated>,
            Option<&SoldierLerp>,
            Option<&mut RenderedSoldier>,
        ),
        With<Soldier>,
    >,
) {
    for (entity, footing, interpolated, lerp, rendered) in &mut soldiers {
        let position = match (interpolated, lerp) {
            (false, Some(lerp)) => lerp.0.head(fixed.overstep_fraction()),
            _ => footing.position.as_vec2(),
        };
        let drawn = RenderedSoldier {
            position,
            yaw: footing.aim.yaw_radians() as f32,
        };
        match rendered {
            Some(mut rendered) => {
                rendered.set_if_neq(drawn);
            }
            None => {
                let mut soldier = commands.entity(entity);
                soldier.insert(drawn);
                if !interpolated {
                    soldier.insert(SoldierLerp(TickLerp::at(position)));
                }
            }
        }
    }
}

/// The shared parts of every soldier body.
#[derive(Resource)]
pub struct SoldierMeshes {
    /// A capsule along +Y, one unit across and two tall (scaled per body).
    body: Handle<Mesh>,
    /// A unit cube.
    visor: Handle<Mesh>,
    visor_material: Handle<StandardMaterial>,
}

fn build_meshes(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.insert_resource(SoldierMeshes {
        body: meshes.add(Capsule3d::new(0.5, 1.0)),
        visor: meshes.add(Cuboid::from_length(1.0)),
        visor_material: materials.add(StandardMaterial {
            base_color: Color::WHITE,
            unlit: true,
            ..default()
        }),
    });
}

/// Local-only entity drawing one soldier: unscaled, on the floor, turned to
/// its yaw; its parts are children.
#[derive(Component)]
pub struct SoldierBody {
    soldier: Entity,
    material: Handle<StandardMaterial>,
}

/// One part of a soldier body, placed from [`SoldierLookParams`].
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Part {
    Body,
    Visor,
}

impl Part {
    /// Where the part sits in its body's frame (+X is where it looks, Z up).
    fn placed(self, look: &SoldierLookParams, radius: f32) -> Transform {
        let height = look.body_height.max(0.0);
        let r = (radius * look.body_radius_share).max(0.01);
        match self {
            // The capsule stands up: its Y becomes Z.
            Part::Body => Transform {
                translation: Vec3::Z * height * 0.5,
                rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                scale: Vec3::new(2.0 * r, (height * 0.5).max(0.01), 2.0 * r),
            },
            Part::Visor => Transform {
                translation: Vec3::new(r * 0.85, 0.0, height * 0.8),
                rotation: Quat::IDENTITY,
                scale: Vec3::new(r * 0.5, r * 1.3, (height * 0.12).max(0.01)),
            },
        }
    }
}

/// The room's soldier radius, the default before the arena arrives.
fn soldier_radius(arena: &Query<&SimParams, With<Arena>>) -> f32 {
    arena
        .single()
        .map_or(SimParams::DEFAULT.soldier_radius, |p| p.soldier_radius)
}

/// Spawn, place, recolor and despawn one body per soldier, from where it is
/// drawn. Hidden while fallen, and for the own soldier while the view is
/// first-person (SOL-2: the camera stands inside it). A soldier that falls
/// bursts in its color.
#[allow(clippy::too_many_arguments)]
fn sync_soldiers(
    mut commands: Commands,
    meshes: Option<Res<SoldierMeshes>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    (look, view, theme): (Res<SoldierLookParams>, Res<FirstPerson>, Res<Theme>),
    (colors, players): (RiderColors, RiderPlayers),
    arena: Query<&SimParams, With<Arena>>,
    soldiers: Query<(Entity, &RenderedSoldier, &SoldierState, Has<LocalSoldier>), With<Soldier>>,
    mut bodies: Query<(Entity, &SoldierBody, &mut Transform, &mut Visibility)>,
    mut parts: Query<(&Part, &mut Transform), Without<SoldierBody>>,
    (mut fx, fx_settings, fx_params): (ResMut<Fx>, Res<FxSettings>, Res<WorldFxParams>),
    mut seen: Local<HashMap<Entity, bool>>,
    replay: Option<Res<ReplayView>>,
) {
    let hushed = ReplayView::hushed(replay.as_deref());
    let Some(meshes) = meshes else {
        return;
    };
    let radius = soldier_radius(&arena);
    let mut by_soldier: HashMap<Entity, Entity> = bodies
        .iter()
        .map(|(entity, body, ..)| (body.soldier, entity))
        .collect();
    for (soldier, rendered, state, mine) in &soldiers {
        let color = Color::srgb_u32(players.soldier_color(&colors, soldier));
        let was_alive = seen.insert(soldier, state.alive);
        if was_alive == Some(true) && !state.alive && fx_settings.enabled && !hushed {
            fx.derez(rendered.position, color, theme.fx_scale, &fx_params, radius);
        }
        let shown = state.alive && !(mine && view.active()) && rendered.position.is_finite();
        let visibility = if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        let at = Transform::from_translation(rendered.position.extend(0.0))
            .with_rotation(Quat::from_rotation_z(rendered.yaw));
        match by_soldier.remove(&soldier) {
            Some(entity) => {
                let Ok((_, body, mut transform, mut vis)) = bodies.get_mut(entity) else {
                    continue;
                };
                super::rider::recolor(&mut materials, &body.material, color);
                transform.set_if_neq(at);
                vis.set_if_neq(visibility);
            }
            None => {
                let material = materials.add(StandardMaterial {
                    base_color: color,
                    perceptual_roughness: 1.0,
                    reflectance: 0.0,
                    ..default()
                });
                commands
                    .spawn((
                        SoldierBody {
                            soldier,
                            material: material.clone(),
                        },
                        at,
                        visibility,
                    ))
                    .with_children(|body| {
                        body.spawn((
                            Part::Body,
                            Mesh3d(meshes.body.clone()),
                            MeshMaterial3d(material),
                            Part::Body.placed(&look, radius),
                        ));
                        body.spawn((
                            Part::Visor,
                            Mesh3d(meshes.visor.clone()),
                            MeshMaterial3d(meshes.visor_material.clone()),
                            Part::Visor.placed(&look, radius),
                        ));
                    });
            }
        }
    }
    // A retuned look or room reshapes every body.
    for (part, mut transform) in &mut parts {
        transform.set_if_neq(part.placed(&look, radius));
    }
    for (_, leftover) in by_soldier {
        commands.entity(leftover).despawn();
    }
    seen.retain(|soldier, _| soldiers.contains(*soldier));
}

/// The beams' core: thin and bright.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct TracerGizmos;

/// The beams' glow: wide and faint, under the core.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct TracerGlowGizmos;

/// One beam on screen.
#[derive(Clone, Copy, Debug)]
struct Tracer {
    origin: Vec3,
    end: Vec3,
    color: Color,
    hit: ShotHitKind,
    age: f32,
}

/// The beams on screen, newest last.
#[derive(Resource, Default, Debug)]
pub struct Tracers(Vec<Tracer>);

impl Tracers {
    /// Add a beam, dropping the oldest past `max`.
    fn push(&mut self, tracer: Tracer, max: usize) {
        self.0.push(tracer);
        let extra = self.0.len().saturating_sub(max);
        self.0.drain(..extra);
    }

    /// Age every beam by `dt` and drop the ones older than `secs`.
    fn age(&mut self, dt: f32, secs: f32) {
        for tracer in &mut self.0 {
            tracer.age += dt;
        }
        self.0.retain(|tracer| tracer.age < secs);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn collect_tracers(
    look: Res<SoldierLookParams>,
    mut shots: MessageReader<ShotSeen>,
    mut tracers: ResMut<Tracers>,
    replay: Option<Res<ReplayView>>,
) {
    if replay.is_some_and(|replay| replay.jumped) {
        tracers.0.clear();
    }
    for ShotSeen(shot) in shots.read() {
        tracers.push(
            Tracer {
                origin: shot.origin,
                end: shot.end,
                color: Color::srgb_u32(shot.color),
                hit: shot.hit,
                age: 0.0,
            },
            look.max_tracers,
        );
    }
}

fn sync_tracer_gizmos(look: Res<SoldierLookParams>, mut config: ResMut<GizmoConfigStore>) {
    if !look.is_changed() {
        return;
    }
    let (core, _) = config.config_mut::<TracerGizmos>();
    core.line.width = look.tracer_core_width;
    core.line.perspective = false;
    let (glow, _) = config.config_mut::<TracerGlowGizmos>();
    glow.line.width = look.tracer_glow_width;
    glow.line.perspective = false;
}

/// Fade every beam out over `tracer_secs`: a white-hot core over a glow in
/// the shooter's color, and a flash where it hit a body.
fn draw_tracers(
    time: Res<Time<Real>>,
    look: Res<SoldierLookParams>,
    mut tracers: ResMut<Tracers>,
    mut core: Gizmos<TracerGizmos>,
    mut glow: Gizmos<TracerGlowGizmos>,
) {
    tracers.age(time.delta_secs(), look.tracer_secs);
    for tracer in &tracers.0 {
        let left = 1.0 - (tracer.age / look.tracer_secs.max(f32::EPSILON)).clamp(0.0, 1.0);
        let fade = left * left;
        let (from, to) = (tracer.origin, tracer.end);
        let hot = tracer.color.mix(&Color::WHITE, 0.6);
        glow.line(from, to, tracer.color.with_alpha(0.45 * fade));
        core.line(from, to, hot.with_alpha(fade));
        if matches!(tracer.hit, ShotHitKind::Rider | ShotHitKind::Soldier) {
            let radius = look.impact_radius * (1.0 + 2.0 * (1.0 - left));
            glow.sphere(
                Isometry3d::from_translation(to),
                radius,
                tracer.color.with_alpha(fade),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracer(age: f32) -> Tracer {
        Tracer {
            origin: Vec3::ZERO,
            end: Vec3::X,
            color: Color::WHITE,
            hit: ShotHitKind::Wall,
            age,
        }
    }

    #[test]
    fn beams_fade_out_and_the_oldest_give_way() {
        let mut tracers = Tracers::default();
        for _ in 0..5 {
            tracers.push(tracer(0.0), 3);
        }
        assert_eq!(tracers.len(), 3);
        tracers.0[0].age = 0.3;
        tracers.age(0.1, 0.35);
        assert_eq!(tracers.len(), 2, "the oldest outlived its time");
        tracers.age(1.0, 0.35);
        assert!(tracers.is_empty());
    }

    #[test]
    fn a_body_stands_on_the_floor_with_its_visor_ahead_and_up() {
        let look = SoldierLookParams::default();
        let radius = SimParams::DEFAULT.soldier_radius;
        let body = Part::Body.placed(&look, radius);
        // The capsule is two units tall before scaling: its feet on z = 0.
        let feet = body.transform_point(Vec3::new(0.0, -1.0, 0.0));
        let head = body.transform_point(Vec3::new(0.0, 1.0, 0.0));
        assert!(feet.z.abs() < 1e-4 && (head.z - look.body_height).abs() < 1e-4);
        let visor = Part::Visor.placed(&look, radius);
        assert!(visor.translation.x > 0.0 && visor.translation.z > look.body_height * 0.5);
    }
}
