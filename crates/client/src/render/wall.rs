//! Solid boxes along a polyline: the one mesh builder behind trails and walls.
//!
//! A leg is a box from `z0` to `z1` (`z0 < z1`) with `thickness` across. It has
//! a top, two sides and two end caps, no bottom. A thickness of 0 is a flat
//! vertical strip: its two sides face opposite ways, so it shows from both.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

/// Vertices of the boxes added so far; [`Boxes::write`] puts them in a mesh.
#[derive(Default)]
pub struct Boxes {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    indices: Vec<u32>,
}

impl Boxes {
    /// One box per leg of `points`.
    pub fn polyline(
        &mut self,
        points: impl IntoIterator<Item = Vec2>,
        z0: f32,
        z1: f32,
        thickness: f32,
    ) {
        let mut last = None;
        for point in points {
            if let Some(from) = last.replace(point) {
                self.leg(from, point, z0, z1, thickness);
            }
        }
    }

    /// One box from `a` to `b`, each end extended by half a thickness so legs
    /// that meet at a corner leave no gap. A zero-length leg is skipped; a
    /// short one is kept (a U-turn squeezed against a wall has one).
    pub fn leg(&mut self, a: Vec2, b: Vec2, z0: f32, z1: f32, thickness: f32) {
        let Some(d) = (b - a).try_normalize() else {
            return;
        };
        let h = thickness * 0.5;
        let n = d.perp();
        let (a, b) = (a - d * h, b + d * h);
        let corner = |p: Vec2, side: f32, z: f32| (p + n * (h * side)).extend(z);
        let (al0, ar0, bl0, br0) = (
            corner(a, 1.0, z0),
            corner(a, -1.0, z0),
            corner(b, 1.0, z0),
            corner(b, -1.0, z0),
        );
        let (al1, ar1, bl1, br1) = (
            corner(a, 1.0, z1),
            corner(a, -1.0, z1),
            corner(b, 1.0, z1),
            corner(b, -1.0, z1),
        );
        self.quad([ar1, br1, bl1, al1], Vec3::Z);
        self.quad([bl0, al0, al1, bl1], n.extend(0.0));
        self.quad([ar0, br0, br1, ar1], -n.extend(0.0));
        self.quad([br0, bl0, bl1, br1], d.extend(0.0));
        self.quad([al0, ar0, ar1, al1], -d.extend(0.0));
    }

    /// A quad facing `normal` when its corners run counter-clockwise.
    fn quad(&mut self, corners: [Vec3; 4], normal: Vec3) {
        let first = self.positions.len() as u32;
        self.positions.extend(corners.map(|c| c.to_array()));
        self.normals.extend([normal.to_array(); 4]);
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }

    /// Replace the mesh's geometry with these boxes.
    pub fn write(self, mesh: &mut Mesh) {
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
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
