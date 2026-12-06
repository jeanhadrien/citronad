//! Riders as solid shapes: one mesh per [`RiderShape`], built once.
//!
//! A mesh is in the heading frame at unit radius and unit height: +X is where
//! the rider faces, its base is on `z = 0`. A rider's `Transform` scales it, so
//! a changed radius or height needs no rebuild. Shapes whose outline reads the
//! same both ways (circle, square, hexagon) get a nose; the diamond is a kite.
//! Each rider's body carries a brake light, shown while it brakes.

use bevy::math::primitives::{
    Circle, Extrusion, Primitive2d, Rectangle, RegularPolygon, Triangle2d,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use shared::RiderShape;
use tracing::warn;

use super::player::RiderLookParams;

/// The six shape meshes.
#[derive(Resource)]
pub struct RiderMeshes(HashMap<RiderShape, Handle<Mesh>>);

impl RiderMeshes {
    pub fn get(&self, shape: RiderShape) -> &Handle<Mesh> {
        &self.0[&shape]
    }
}

/// Where a rider's mesh goes: on `head`, turned to the unit `heading`, sized by
/// the look params.
pub fn placed(head: Vec2, heading: Vec2, look: &RiderLookParams) -> Transform {
    Transform {
        translation: head.extend(0.0),
        rotation: Quat::from_rotation_z(heading.to_angle()),
        scale: Vec3::new(look.rider_radius, look.rider_radius, look.rider_height),
    }
}

/// Set a material's color, touching it only when it differs.
pub fn recolor(
    materials: &mut Assets<StandardMaterial>,
    handle: &Handle<StandardMaterial>,
    color: Color,
) {
    if materials.get(handle).is_some_and(|m| m.base_color != color)
        && let Some(mut m) = materials.get_mut(handle)
    {
        m.base_color = color;
    }
}

/// The brake light every rider carries: one cube and one unlit material,
/// shared (`docs/specs/gameplay/brake.md` BRK-25, BRK-26).
#[derive(Resource)]
pub struct BrakeLight {
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
}

/// Where the brake light sits on its rider, in the heading frame: centred on
/// the back edge, at the top, so the trail behind does not hide it.
pub fn brake_light_at(look: &RiderLookParams) -> Transform {
    Transform::from_xyz(-1.0, 0.0, 1.0).with_scale(Vec3::splat(look.brake_size))
}

/// Build the meshes at startup.
pub fn build_meshes(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    look: Res<RiderLookParams>,
) {
    let by_shape = RiderShape::ALL
        .into_iter()
        .map(|shape| (shape, meshes.add(build(shape))))
        .collect();
    commands.insert_resource(RiderMeshes(by_shape));
    commands.insert_resource(BrakeLight {
        mesh: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        material: materials.add(StandardMaterial {
            base_color: look.brake_color(),
            unlit: true,
            ..default()
        }),
    });
}

/// A unit-height prism on `z = 0` over a 2D shape.
fn solid<P: Primitive2d>(base: P) -> Mesh
where
    Extrusion<P>: Into<Mesh>,
{
    let mesh: Mesh = Extrusion::new(base, 1.0).into();
    mesh.translated_by(Vec3::Z * 0.5)
}

fn tri(a: Vec2, b: Vec2, c: Vec2) -> Mesh {
    solid(Triangle2d::new(a, b, c))
}

/// `mesh` plus `other`; extrusions share their attributes, so a merge cannot fail.
fn with(mut mesh: Mesh, other: Mesh) -> Mesh {
    if let Err(e) = mesh.merge(&other) {
        warn!("rider mesh part dropped: {e}");
    }
    mesh
}

/// A small wedge on the front, to tell front from back.
fn nose() -> Mesh {
    tri(
        Vec2::new(1.45, 0.0),
        Vec2::new(0.7, 0.3),
        Vec2::new(0.7, -0.3),
    )
}

fn build(shape: RiderShape) -> Mesh {
    match shape {
        RiderShape::Circle => with(solid(Circle::new(1.0)), nose()),
        RiderShape::Triangle => tri(
            Vec2::new(0.9, 0.0),
            Vec2::new(-0.9, 0.8),
            Vec2::new(-0.9, -0.8),
        ),
        RiderShape::Square => with(solid(Rectangle::new(1.7, 1.7)), nose()),
        // A kite: two triangles split on the short diagonal.
        RiderShape::Diamond => with(
            tri(
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 0.75),
                Vec2::new(0.0, -0.75),
            ),
            tri(
                Vec2::new(0.0, 0.75),
                Vec2::new(-0.8, 0.0),
                Vec2::new(0.0, -0.75),
            ),
        ),
        // `RegularPolygon` starts with a vertex on +Y: turn it onto +X.
        RiderShape::Hexagon => with(
            solid(RegularPolygon::new(1.0, 6))
                .rotated_by(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2)),
            nose(),
        ),
        // An arrowhead with a notch at the back, as two triangles split on the axis.
        RiderShape::Chevron => with(
            tri(
                Vec2::new(0.9, 0.0),
                Vec2::new(-0.9, 0.9),
                Vec2::new(-0.4, 0.0),
            ),
            tri(
                Vec2::new(0.9, 0.0),
                Vec2::new(-0.4, 0.0),
                Vec2::new(-0.9, -0.9),
            ),
        ),
    }
}
