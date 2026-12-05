// SPDX-License-Identifier: MPL-2.0
//! Unity 2018.2 built-in custom sky geometry. Each direction is both POSITION
//! and TEXCOORD0.xyz; vertex color is opaque white. The native draw is an
//! unindexed triangle list, so the array order below is also the draw order.
use glam::Vec3;
use std::sync::OnceLock;

pub(crate) fn triangles() -> &'static [[Vec3; 3]] {
    static MESH: OnceLock<Vec<[Vec3; 3]>> = OnceLock::new();
    MESH.get_or_init(build)
}

fn midpoint(a: Vec3, b: Vec3) -> Vec3 {
    let v = a * 0.5 + b * 0.5;
    v / (v.x * v.x + v.y * v.y + v.z * v.z).sqrt()
}

fn build() -> Vec<[Vec3; 3]> {
    // UnityPlayer 2018.2.21f1 RVA 0x35f810. The cap faces have opposite
    // windings as seen from above. Keep the start corner on each face.
    let ring = [Vec3::NEG_Z, Vec3::X, Vec3::Z, Vec3::NEG_X];
    let mut faces = Vec::with_capacity(8);
    for top in [true, false] {
        for i in 0..4 {
            let a = ring[i];
            let b = ring[(i + 1) % 4];
            faces.push(if top {
                [Vec3::Y, a, b]
            } else {
                [Vec3::NEG_Y, b, a]
            });
        }
    }
    for _ in 0..3 {
        let mut next = Vec::with_capacity(faces.len() * 4);
        for [a, b, c] in faces {
            let ab = midpoint(a, b);
            let bc = midpoint(b, c);
            let ca = midpoint(c, a);
            next.extend([[a, ab, ca], [ab, b, bc], [bc, ca, ab], [c, ca, bc]]);
        }
        faces = next;
    }
    // Two refinement passes increase vertical resolution around the horizon.
    // Native helper RVA 0x358180 preserves the most horizontal edge and
    // chooses the shorter remaining diagonal. Equal lengths take the else arm.
    for limit in [0.5, 0.25] {
        let mut next = Vec::with_capacity(faces.len() * 3);
        for [a, b, c] in faces {
            if a.y.abs().max(b.y.abs()).max(c.y.abs()) > limit {
                next.push([a, b, c]);
                continue;
            }
            let ab = (a.y - b.y).abs();
            let bc = (b.y - c.y).abs();
            let ca = (c.y - a.y).abs();
            let (top, left, right) = if bc > ab && ca > ab {
                (c, a, b)
            } else if ab > bc && ca > bc {
                (a, b, c)
            } else {
                (b, c, a)
            };
            let l = midpoint(top, left);
            let r = midpoint(top, right);
            next.push([top, l, r]);
            if r.distance_squared(left) > l.distance_squared(right) {
                next.extend([[l, left, right], [r, l, right]]);
            } else {
                next.extend([[r, l, left], [r, left, right]]);
            }
        }
        faces = next;
    }
    faces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_horizon_refinements_preserve_the_sphere_and_native_face_order() {
        let mesh = triangles();
        assert_eq!(mesh.len(), 1680);
        for &[a, b, c] in mesh {
            assert!((b - a).cross(c - a).dot(a) < 0.);
            for dir in [a, b, c] {
                assert!((dir.length_squared() - 1.).abs() < 2e-6);
            }
        }
        assert_eq!(mesh[0][0], Vec3::Y);
        assert_eq!(mesh[840][0], Vec3::NEG_Y);
        assert!(mesh[0][1].abs_diff_eq(Vec3::new(0., 0.9807853, -0.19509032), 1e-6));
        assert!(mesh[1679][0].abs_diff_eq(Vec3::new(-0.858274, -0.310307, -0.408749), 2e-6));
    }
}
