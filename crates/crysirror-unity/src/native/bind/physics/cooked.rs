// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind::mesh, gfx::MeshData};
use glam::{Mat3, Mat4, Quat};
use std::collections::VecDeque;
use std::sync::Arc;

/// Per-session derived geometry. Charge includes vertices, indices and estimated
/// Parry tree/storage. Oversize meshes still query within the shared Shape limits.
const CACHE_BYTES: usize = 32 << 20;
#[derive(Default)]
pub(crate) struct MeshCache {
    entries: VecDeque<(Key, usize, Cooked)>,
    bytes: usize,
}
#[derive(PartialEq)]
struct Key {
    mesh: i32,
    revision: u64,
    convex: bool,
    basis: [f32; 9],
}
impl MeshCache {
    fn lookup(&mut self, key: &Key) -> Option<Cooked> {
        let i = self.entries.iter().position(|(k, _, _)| k == key)?;
        let entry = self.entries.remove(i)?;
        let query = entry.2.clone();
        self.entries.push_back(entry);
        Some(query)
    }
    fn insert(&mut self, key: Key, size: usize, query: Cooked) {
        if size > CACHE_BYTES {
            return;
        }
        while self.bytes > CACHE_BYTES - size || self.entries.len() >= 128 {
            if let Some((_, n, _)) = self.entries.pop_front() {
                self.bytes -= n
            } else {
                break;
            }
        }
        self.bytes += size;
        self.entries.push_back((key, size, query))
    }
}

#[derive(Clone)]
struct Cooked {
    query: ShapeQuery,
    shape: Shape,
}

fn cook(data: &MeshData, basis: Mat3, convex: bool) -> R<(Cooked, usize)> {
    let vertices: Vec<_> = data.positions.iter().map(|v| basis * *v).collect();
    let mut cost = vertices.len().saturating_mul(if convex { 256 } else { 32 });
    let shape = if convex {
        Shape::ConvexHull {
            points: Arc::new(vertices),
        }
    } else {
        let mut faces = Vec::new();
        for sub in &data.submeshes {
            if sub.topology != 0 || sub.indices.len() % 3 != 0 {
                return Err(host("MeshCollider requires triangle topology"));
            }
            for indices in sub.indices.chunks_exact(3) {
                let mut face = [0; 3];
                for (to, src) in face.iter_mut().zip(indices) {
                    *to = src
                        .checked_add(sub.base_vertex)
                        .filter(|i| (*i as usize) < vertices.len())
                        .ok_or_else(|| host("MeshCollider triangle index outside mesh"))?
                }
                faces.push(face);
            }
        }
        cost = cost.saturating_add(faces.len().saturating_mul(192));
        Shape::TriMesh {
            vertices: Arc::new(vertices),
            indices: Arc::new(faces),
        }
    };
    Ok((
        Cooked { query: ShapeQuery::new(&shape, Pose::default()).map_err(anyhow_err)?, shape },
        cost,
    ))
}

pub(super) fn placed(
    e: &Engine,
    id: i32,
    convex: bool,
    matrix: Mat4,
    rotation: Quat,
) -> R<ShapeQuery> {
    let basis = Mat3::from_quat(rotation.inverse()) * Mat3::from_mat4(matrix);
    let pose = Pose {
        translation: matrix.w_axis.truncate(),
        rotation,
    };
    cached(e, id, convex, basis)?.query.at_pose(pose).map_err(anyhow_err)
}

pub(super) fn simulation(e: &Engine, id: i32, convex: bool, basis: Mat3) -> R<Shape> {
    Ok(cached(e, id, convex, basis)?.shape)
}

fn cached(e: &Engine, id: i32, convex: bool, basis: Mat3) -> R<Cooked> {
    if !e.gfx()?.meshes.contains_key(&id) {
        mesh::mesh(e, id)?;
    }
    let graphics = e.gfx()?;
    let data = graphics
        .meshes
        .get(&id)
        .ok_or_else(|| host("MeshCollider mesh unavailable"))?;
    let key = Key {
        mesh: id,
        revision: data.revision,
        basis: basis.to_cols_array(),
        convex,
    };
    let mut cache = e
        .physics_meshes
        .lock()
        .map_err(|_| host("physics mesh cache lock"))?;
    let geometry = if let Some(q) = cache.lookup(&key) {
        q
    } else {
        let (q, n) = cook(data, basis, convex)?;
        cache.insert(key, n, q.clone());
        q
    };
    Ok(geometry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::gfx::SubMesh;
    #[test]
    fn mesh_raycast_obeys_winding_original_triangle_id_and_barycentrics() {
        let data = MeshData {
            positions: vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y,
                Vec3::Z,
                Vec3::Z + Vec3::X,
                Vec3::Z + Vec3::Y,
            ],
            submeshes: vec![
                SubMesh {
                    indices: vec![0, 2, 1],
                    ..Default::default()
                },
                SubMesh {
                    base_vertex: 3,
                    indices: vec![0, 1, 2],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (geometry, _) = cook(&data, Mat3::IDENTITY, false).unwrap();
        let shape = geometry.query;
        let origin = Vec3::new(0.25, 0.25, -1.);
        let hit = shape.ray_from_outside(origin, Vec3::Z, 10., false).unwrap();
        assert_eq!(hit.triangle.unwrap(), (0, [0.5, 0.25, 0.25]));
        assert_eq!(hit.distance, 1.);
        assert_eq!(hit.normal, Vec3::NEG_Z);
        let above = Vec3::new(0.25, 0.25, 0.5);
        assert!(shape.ray_from_outside(above, Vec3::Z, 10., false).is_none());
        let back = shape.ray_from_outside(above, Vec3::Z, 10., true).unwrap();
        assert_eq!(back.triangle.unwrap(), (1, [0.5, 0.25, 0.25]));
        assert_eq!(back.distance, 0.5);
    }
    #[test]
    fn cache_reuses_geometry_only_at_matching_revision_and_basis() {
        let make_key = |rev, scale| Key {
            mesh: 7,
            revision: rev,
            convex: false,
            basis: Mat3::from_diagonal(Vec3::splat(scale)).to_cols_array(),
        };
        let geometry = Shape::Ball { radius: 1. };
        let shape = Cooked {
            query: ShapeQuery::new(&geometry, Pose::default()).unwrap(),
            shape: geometry,
        };
        let mut cache = MeshCache::default();
        cache.insert(make_key(42, 1.), 512, shape.clone());
        assert!(cache.lookup(&make_key(42, 1.)).is_some());
        assert!(cache.lookup(&make_key(43, 1.)).is_none());
        assert!(cache.lookup(&make_key(42, 2.)).is_none());
        cache.insert(make_key(43, 1.), CACHE_BYTES, shape);
        assert!(cache.lookup(&make_key(42, 1.)).is_none());
        assert_eq!(cache.bytes, CACHE_BYTES);
    }
}
