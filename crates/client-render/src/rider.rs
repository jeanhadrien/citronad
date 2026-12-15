//! Riders as a lightcycle model, loaded once from `models/lightcycle.glb`.
//!
//! The model is in the heading frame at unit length: +X is where the rider
//! faces, the nose tip is on `x = 0`, the body runs to `x = -1`, the tyres
//! stand on `z = 0` (`just export-model` bakes it so). A rider's `Transform`
//! (`poise::Poise::placed`) scales it uniformly and puts the nose
//! `anchor_offset` lengths ahead of the rendered head, so a changed length
//! needs no reload. Each rider's body carries a brake light on its back,
//! shown while it brakes.

use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;

use super::player::RiderLookParams;

/// The lightcycle model, in the client's `assets/`.
const MODEL: &str = "models/lightcycle.glb";

/// Where the brake light sits on the model, in the heading frame at unit
/// length: on the back of the rear wheel, near its top, so the trail behind
/// does not hide it.
const BRAKE_LIGHT_AT: Vec3 = Vec3::new(-1.0, 0.0, 0.38);

/// The rider body every rider draws (one mesh, a material per rider).
#[derive(Resource)]
pub struct RiderMeshes {
    pub lightcycle: Handle<Mesh>,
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

/// Where the brake light sits on its rider, in the heading frame.
pub fn brake_light_at(look: &RiderLookParams) -> Transform {
    Transform::from_translation(BRAKE_LIGHT_AT).with_scale(Vec3::splat(look.brake_size))
}

/// Load the model and build the brake light at startup. With the workbench
/// (Bevy's file watcher) a re-exported model reloads in place.
pub fn build_meshes(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    look: Res<RiderLookParams>,
) {
    commands.insert_resource(RiderMeshes {
        lightcycle: assets.load(
            GltfAssetLabel::Primitive {
                mesh: 0,
                primitive: 0,
            }
            .from_asset(MODEL),
        ),
    });
    commands.insert_resource(BrakeLight {
        mesh: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        material: materials.add(StandardMaterial {
            base_color: look.brake_color(),
            unlit: true,
            ..default()
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The POSITION bounds of every primitive of the shipped model, read from
    /// the glTF JSON chunk of the .glb (the spec makes them mandatory).
    fn model_bounds() -> (Vec3, Vec3) {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../client/assets/");
        let bytes = std::fs::read(format!("{path}{MODEL}")).expect("the model is shipped");
        assert_eq!(&bytes[0..4], b"glTF");
        let chunk = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + chunk]).unwrap();
        let vec = |v: &serde_json::Value| {
            let at = |i: usize| v[i].as_f64().unwrap() as f32;
            Vec3::new(at(0), at(1), at(2))
        };
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for mesh in json["meshes"].as_array().unwrap() {
            for primitive in mesh["primitives"].as_array().unwrap() {
                let index = primitive["attributes"]["POSITION"].as_u64().unwrap() as usize;
                let accessor = &json["accessors"][index];
                lo = lo.min(vec(&accessor["min"]));
                hi = hi.max(vec(&accessor["max"]));
            }
        }
        (lo, hi)
    }

    #[test]
    fn the_model_has_its_nose_on_the_head_and_its_tyres_on_the_plane() {
        let (lo, hi) = model_bounds();
        let eps = 1e-4;
        assert!(hi.x.abs() < eps, "nose tip at x = {}", hi.x);
        assert!(
            (lo.x + 1.0).abs() < eps,
            "unit length, tail at x = {}",
            lo.x
        );
        assert!(lo.z.abs() < eps, "tyres at z = {}", lo.z);
        assert!((lo.y + hi.y).abs() < eps, "centred across: {lo} {hi}");
        assert!(hi.z > 0.0 && hi.z < 1.0, "Z up: height {}", hi.z);
    }
}
