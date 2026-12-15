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
//! A [`Section`] can be drawn away from its true place (a trail's warped head):
//! `UV_0` still reads its true place, so the patterns do not swim.
//!
//! `UV_1` is `(head, 0)`: how close a vertex is to a trail's emitter, 0 to 1
//! (`trail_head`), 0 on anything else. Every mesh carries it.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

/// Smallest `1 + cos` between two legs' normals the mitre divides by: a full
/// reversal would divide by zero.
const MITRE_MIN: f32 = 0.1;

/// One point of a polyline as drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    /// Where it is drawn.
    pub at: Vec2,
    /// Where it truly is, for `UV_0`.
    pub true_at: Vec2,
    /// Height of the top.
    pub top: f32,
    /// How far the top is pushed sideways, in the plane.
    pub shear: Vec2,
    /// Closeness to the emitter, for `UV_1`.
    pub head: f32,
}

impl Section {
    /// A point drawn where it is, `top` high, upright.
    pub fn plain(at: Vec2, top: f32) -> Self {
        Section {
            at,
            true_at: at,
            top,
            shear: Vec2::ZERO,
            head: 0.0,
        }
    }
}

/// Vertices of the boxes added so far; [`Boxes::write`] puts them in a mesh.
#[derive(Default)]
pub struct Boxes {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    heads: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

/// One corner of a quad: its position, and its `UV_0` and `UV_1`.
type Corner = (Vec3, [f32; 2], f32);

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
        let sections: Vec<Section> = points.into_iter().map(|p| Section::plain(p, z1)).collect();
        self.sections(&sections, z0, thickness);
    }

    /// [`Boxes::polyline`] over sections: each has its own top, shear and head,
    /// and a leg goes where its sections are drawn. A leg zero-length where it
    /// is drawn or where it truly is gets skipped.
    pub fn sections(&mut self, sections: &[Section], z0: f32, thickness: f32) {
        // (start, end, drawn direction, true direction)
        let legs: Vec<(Section, Section, Vec2, Vec2)> = sections
            .windows(2)
            .filter_map(|w| {
                let d = (w[1].at - w[0].at).try_normalize()?;
                let t = (w[1].true_at - w[0].true_at).try_normalize()?;
                Some((w[0], w[1], d, t))
            })
            .collect();
        let h = thickness * 0.5;
        // From the line to the left edge at the joint of two legs.
        let mitre = |d0: Vec2, d1: Vec2| {
            let (n0, n1) = (d0.perp(), d1.perp());
            (n0 + n1) / (1.0 + n0.dot(n1)).max(MITRE_MIN) * h
        };
        for (i, &(a, b, d, t)) in legs.iter().enumerate() {
            let n = d.perp();
            // A free end is extended by half a thickness and capped.
            let (pa, oa, ta) = match i.checked_sub(1) {
                Some(j) => (a.at, mitre(legs[j].2, d), a.true_at),
                None => (a.at - d * h, n * h, a.true_at - t * h),
            };
            let (pb, ob, tb) = match legs.get(i + 1) {
                Some(next) => (b.at, mitre(d, next.2), b.true_at),
                None => (b.at + d * h, n * h, b.true_at + t * h),
            };
            // `UV_0` along the true leg, so it holds wherever the leg is drawn.
            let corner = |p: Vec2, off: Vec2, true_p: Vec2, z: f32, s: Section| -> Corner {
                let shear = if z > z0 { s.shear } else { Vec2::ZERO };
                (
                    (p + off + shear).extend(z),
                    [(true_p + off).dot(t), z],
                    s.head,
                )
            };
            let (al0, ar0, bl0, br0) = (
                corner(pa, oa, ta, z0, a),
                corner(pa, -oa, ta, z0, a),
                corner(pb, ob, tb, z0, b),
                corner(pb, -ob, tb, z0, b),
            );
            let (al1, ar1, bl1, br1) = (
                corner(pa, oa, ta, a.top, a),
                corner(pa, -oa, ta, a.top, a),
                corner(pb, ob, tb, b.top, b),
                corner(pb, -ob, tb, b.top, b),
            );
            self.quad([ar1, br1, bl1, al1], Vec3::Z);
            self.quad([bl0, al0, al1, bl1], n.extend(0.0));
            self.quad([ar0, br0, br1, ar1], -n.extend(0.0));
            if i + 1 == legs.len() {
                self.quad([br0, bl0, bl1, br1], d.extend(0.0));
            }
            if i == 0 {
                self.quad([al0, ar0, ar1, al1], -d.extend(0.0));
            }
        }
    }

    /// One box from `a` to `b`, capped at both ends. A zero-length leg is skipped.
    pub fn leg(&mut self, a: Vec2, b: Vec2, z0: f32, z1: f32, thickness: f32) {
        self.polyline([a, b], z0, z1, thickness);
    }

    /// A quad facing `normal` when its corners run counter-clockwise.
    fn quad(&mut self, corners: [Corner; 4], normal: Vec3) {
        let first = self.positions.len() as u32;
        self.positions.extend(corners.map(|c| c.0.to_array()));
        self.normals.extend([normal.to_array(); 4]);
        self.uvs.extend(corners.map(|c| c.1));
        self.heads.extend(corners.map(|c| [c.2, 0.0]));
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }

    /// Replace the mesh's geometry with these boxes.
    pub fn write(mut self, mesh: &mut Mesh) {
        // shortcut: Bevy 0.19 logs an error per upload of a mesh with no
        // vertices (bevyengine/bevy#24874), so "nothing" is a zero-area quad;
        // drop once on Bevy 0.20.
        if self.positions.is_empty() {
            self.quad([(Vec3::ZERO, [0.0; 2], 0.0); 4], Vec3::Z);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.heads);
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
