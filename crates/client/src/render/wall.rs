//! Solid boxes along a polyline: the one mesh builder behind trails and walls.
//!
//! A leg is a box from `z0` to `z1` (`z0 < z1`) with `thickness` across. It has
//! a top and two sides; the two ends of the whole polyline are capped, the
//! joints between legs are not: legs meet on a mitre plane and share no volume,
//! so a see-through trail blends once everywhere. A thickness of 0 is a flat
//! vertical strip: its two sides face opposite ways, so it shows from both.
//!
//! `UV_0` is `(distance along the leg's direction, height)`, the distance read
//! from the world origin: a point of a leg keeps it however the polyline is
//! cut or extended, which lets a shader paint patterns that stay on the trail.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

/// Smallest `1 + cos` between two legs' normals the mitre divides by: a full
/// reversal would divide by zero.
const MITRE_MIN: f32 = 0.1;

/// Vertices of the boxes added so far; [`Boxes::write`] puts them in a mesh.
#[derive(Default)]
pub struct Boxes {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl Boxes {
    /// One box per leg of `points`, joined at the corners. A zero-length leg is
    /// skipped; a short one is kept (a U-turn squeezed against a wall has one).
    pub fn polyline(
        &mut self,
        points: impl IntoIterator<Item = Vec2>,
        z0: f32,
        z1: f32,
        thickness: f32,
    ) {
        let points: Vec<Vec2> = points.into_iter().collect();
        let legs: Vec<(Vec2, Vec2, Vec2)> = points
            .windows(2)
            .filter_map(|w| Some((w[0], w[1], (w[1] - w[0]).try_normalize()?)))
            .collect();
        let h = thickness * 0.5;
        // From the line to the left edge at the joint of two legs.
        let mitre = |d0: Vec2, d1: Vec2| {
            let (n0, n1) = (d0.perp(), d1.perp());
            (n0 + n1) / (1.0 + n0.dot(n1)).max(MITRE_MIN) * h
        };
        for (i, &(a, b, d)) in legs.iter().enumerate() {
            let n = d.perp();
            // A free end is extended by half a thickness and capped.
            let (a, oa) = match i.checked_sub(1) {
                Some(j) => (a, mitre(legs[j].2, d)),
                None => (a - d * h, n * h),
            };
            let (b, ob) = match legs.get(i + 1) {
                Some(next) => (b, mitre(d, next.2)),
                None => (b + d * h, n * h),
            };
            let at = |p: Vec2, off: Vec2, z: f32| (p + off).extend(z);
            let (al0, ar0, bl0, br0) =
                (at(a, oa, z0), at(a, -oa, z0), at(b, ob, z0), at(b, -ob, z0));
            let (al1, ar1, bl1, br1) =
                (at(a, oa, z1), at(a, -oa, z1), at(b, ob, z1), at(b, -ob, z1));
            self.quad([ar1, br1, bl1, al1], Vec3::Z, d);
            self.quad([bl0, al0, al1, bl1], n.extend(0.0), d);
            self.quad([ar0, br0, br1, ar1], -n.extend(0.0), d);
            if i + 1 == legs.len() {
                self.quad([br0, bl0, bl1, br1], d.extend(0.0), d);
            }
            if i == 0 {
                self.quad([al0, ar0, ar1, al1], -d.extend(0.0), d);
            }
        }
    }

    /// One box from `a` to `b`, capped at both ends. A zero-length leg is skipped.
    pub fn leg(&mut self, a: Vec2, b: Vec2, z0: f32, z1: f32, thickness: f32) {
        self.polyline([a, b], z0, z1, thickness);
    }

    /// A quad facing `normal` when its corners run counter-clockwise, on a leg
    /// going along `d`.
    fn quad(&mut self, corners: [Vec3; 4], normal: Vec3, d: Vec2) {
        let first = self.positions.len() as u32;
        self.positions.extend(corners.map(|c| c.to_array()));
        self.normals.extend([normal.to_array(); 4]);
        self.uvs.extend(corners.map(|c| [c.truncate().dot(d), c.z]));
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }

    /// Replace the mesh's geometry with these boxes.
    pub fn write(mut self, mesh: &mut Mesh) {
        // shortcut: Bevy 0.19 logs an error per upload of a mesh with no
        // vertices (bevyengine/bevy#24874), so "nothing" is a zero-area quad;
        // drop once on Bevy 0.20.
        if self.positions.is_empty() {
            self.quad([Vec3::ZERO; 4], Vec3::Z, Vec2::X);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_indices(Indices::U32(self.indices));
    }
}

/// An empty mesh the builder rewrites: it keeps its copy in the main world.
pub fn empty_mesh() -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    Boxes::default().write(&mut mesh);
    mesh
}
