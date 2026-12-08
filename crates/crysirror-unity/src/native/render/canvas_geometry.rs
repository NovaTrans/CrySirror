// SPDX-License-Identifier: MPL-2.0
use super::{Clip, Corner, Part, Vertex, clip_polygon};
use std::collections::HashMap;

/// Canvas vertices are equivalent only if position, UV and the full interpolated
/// tint match. Retain the original triangle order for blending and stencil draws.
pub(super) struct Geometry<'a> {
    part: &'a mut Part,
    indices: HashMap<[u32; 8], u32>,
    height: f32,
}

impl<'a> Geometry<'a> {
    pub(super) fn new(part: &'a mut Part, height: f32) -> Self {
        Self {
            part,
            height,
            indices: HashMap::new(),
        }
    }

    fn index(&mut self, c: &Corner) -> u32 {
        let key = [
            c.p.x, c.p.y, c.uv.x, c.uv.y, c.color.x, c.color.y, c.color.z, c.color.w,
        ]
        .map(f32::to_bits);
        *self.indices.entry(key).or_insert_with(|| {
            let index = self.part.vertices.len() as u32;
            self.part.vertices.push(Vertex {varyings: Vec::new(),
                position: [c.p.x, self.height - c.p.y, 0.5, 1.0],
                uv: [c.uv.x, 1.0 - c.uv.y],
                color: c.color.to_array(),
            });
            index
        })
    }

    pub(super) fn triangle(&mut self, corners: [Corner; 3], clip: Option<Clip>) {
        if let Some([l, b, r, t]) = clip
            && !corners
                .iter()
                .all(|v| l <= v.p.x && v.p.x <= r && b <= v.p.y && v.p.y <= t)
        {
            let polygon = clip_polygon(corners.to_vec(), [l, b, r, t]);
            if polygon.len() >= 3 {
                let first = self.index(&polygon[0]);
                let mut previous = self.index(&polygon[1]);
                for v in &polygon[2..] {
                    let next = self.index(v);
                    self.part.indices.extend([first, previous, next]);
                    previous = next;
                }
            }
        } else {
            let tri = corners.map(|v| self.index(&v));
            self.part.indices.extend(tri);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec2, Vec4};

    #[test]
    fn indexed_geometry_preserves_clipped_attributes_winding_and_seams() {
        let corner = |x, y| Corner {
            p: Vec2::new(x, y),
            uv: Vec2::new(x / 4., y / 4.),
            color: Vec4::new(x / 4., 0.2, y / 4., 0.8),
        };
        let (a, b, c, d) = (
            corner(0., 0.),
            corner(4., 0.),
            corner(4., 4.),
            corner(0., 4.),
        );
        for clip in [None, Some([0., 0., 4., 4.]), Some([1., 1., 4., 3.])] {
            let mut part = Part {
                program: None,
                depth_test: false,
                depth_write: false,
                vertices: vec![],
                indices: vec![],
                texture: None,
                blend: None,
                add: [0.; 3],
                linear: true,
            };
            let mut out = Geometry::new(&mut part, 12.);
            let mut expected = Vec::new();
            for tri in [
                [a, b, c],
                [a, c, d],
                [
                    Corner {
                        color: Vec4::ZERO,
                        ..a
                    },
                    b,
                    c,
                ],
            ] {
                out.triangle(tri, clip);
                let poly =
                    clip.map_or_else(|| tri.to_vec(), |rect| clip_polygon(tri.to_vec(), rect));
                for i in 1..poly.len().saturating_sub(1) {
                    expected.extend([poly[0], poly[i], poly[i + 1]]);
                }
            }
            assert_eq!(part.indices.len(), expected.len());
            assert!(part.vertices.len() < part.indices.len());
            for (idx, v) in part.indices.iter().zip(expected) {
                let got = &part.vertices[*idx as usize];
                assert_eq!(got.position, [v.p.x, 12. - v.p.y, 0.5, 1.]);
                assert_eq!(got.uv, [v.uv.x, 1. - v.uv.y]);
                assert_eq!(got.color, v.color.to_array());
            }
        }
    }
}
