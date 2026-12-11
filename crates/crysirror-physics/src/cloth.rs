// SPDX-License-Identifier: MPL-2.0
//! Position-based cloth over a triangle mesh, in the cloth's local frame.
//! Particles follow skinned targets within per-particle maximum distances
//! (0 pins a particle to its target) and stay in front of a backstop plane
//! behind the target. Stretch and bend distance constraints, tethers to
//! the nearest pinned particle, sphere and tapered-capsule colliders with
//! friction, virtual collision particles on triangles and self-collision
//! between selected particles are solved per substep. Stiffness and
//! damping are per-second rates scaled by the stiffness frequency
//! (`1 - (1 - k)^(h·f)` per substep), as in NvCloth.
use glam::{Mat4, Vec3};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClothParams {
    pub stretching_stiffness: f32,
    pub bending_stiffness: f32,
    pub damping: f32,
    /// Gravity in the cloth frame; zero disables it.
    pub gravity: Vec3,
    pub external_acceleration: Vec3,
    pub random_acceleration: Vec3,
    pub friction: f32,
    /// How much frame motion stays in world space (inertia).
    pub world_velocity_scale: f32,
    pub solver_frequency: f32,
    pub stiffness_frequency: f32,
    pub use_tethers: bool,
    pub sleep_threshold: f32,
    pub self_collision_distance: f32,
    pub self_collision_stiffness: f32,
}

impl Default for ClothParams {
    fn default() -> Self {
        Self {
            stretching_stiffness: 1.0,
            bending_stiffness: 0.0,
            damping: 0.0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            external_acceleration: Vec3::ZERO,
            random_acceleration: Vec3::ZERO,
            friction: 0.5,
            world_velocity_scale: 0.5,
            solver_frequency: 120.0,
            stiffness_frequency: 10.0,
            use_tethers: true,
            sleep_threshold: 0.1,
            self_collision_distance: 0.0,
            self_collision_stiffness: 0.2,
        }
    }
}

/// Per-particle constraint against the skinned target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coefficient {
    /// Maximum distance from the target; 0 pins, huge values free.
    pub max_distance: f32,
    /// Depth of the backstop plane behind the target along its normal;
    /// values of 1e30 or more disable it.
    pub collision_sphere_distance: f32,
}

impl Default for Coefficient {
    fn default() -> Self {
        Self { max_distance: f32::MAX, collision_sphere_distance: f32::MAX }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClothSphere {
    pub center: Vec3,
    pub radius: f32,
}

/// Colliders in the cloth frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClothCollider {
    Sphere(ClothSphere),
    /// A tapered capsule between two spheres.
    Capsule(ClothSphere, ClothSphere),
}

impl ClothCollider {
    /// Push-out vector and surface normal of a point inside the collider
    /// (with `margin`).
    fn penetration(&self, p: Vec3, margin: f32) -> Option<(Vec3, Vec3)> {
        let (c, r) = match *self {
            ClothCollider::Sphere(s) => (s.center, s.radius),
            ClothCollider::Capsule(a, b) => {
                let ab = b.center - a.center;
                let len2 = ab.length_squared();
                let t = if len2 > 0.0 { ((p - a.center).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
                (a.center + ab * t, a.radius + (b.radius - a.radius) * t)
            }
        };
        let d = p - c;
        let dist = d.length();
        let r = r + margin;
        if dist >= r {
            return None;
        }
        let n = if dist > 1e-9 { d / dist } else { Vec3::Y };
        Some((n * (r - dist), n))
    }
}

#[derive(Clone, Debug)]
pub struct Cloth {
    pub positions: Vec<Vec3>,
    previous: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    stretch: Vec<(u32, u32, f32)>,
    bend: Vec<(u32, u32, f32)>,
    /// Nearest pinned particle and rest distance, per particle.
    tethers: Vec<Option<(u32, f32)>>,
    /// Triangle and barycentric weights of extra collision points.
    pub virtual_particles: Vec<([u32; 3], Vec3)>,
    /// Particles taking part in self-collision.
    pub self_collision: Vec<u32>,
    rng: u32,
    asleep: bool,
    last_targets: Vec<Vec3>,
}

fn rate(k: f32, h: f32, f: f32) -> f32 {
    1.0 - (1.0 - k.clamp(0.0, 1.0)).powf(h * f.max(0.0))
}

impl Cloth {
    /// Cloth at its rest pose. Bend constraints join the opposite vertices
    /// of triangles sharing an edge.
    pub fn new(rest: &[Vec3], triangles: &[[u32; 3]], coefficients: &[Coefficient]) -> Self {
        let n = rest.len();
        let valid: Vec<[u32; 3]> = triangles.iter().copied().filter(|t| t.iter().all(|&i| (i as usize) < n) && t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect();
        let mut edges: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for t in &valid {
            for k in 0..3 {
                let (a, b, o) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                edges.entry((a.min(b), a.max(b))).or_default().push(o);
            }
        }
        let dist = |a: u32, b: u32| rest[a as usize].distance(rest[b as usize]);
        let mut stretch: Vec<_> = edges.keys().map(|&(a, b)| (a, b, dist(a, b))).collect();
        stretch.sort_by_key(|&(a, b, _)| (a, b));
        let mut bend = Vec::new();
        for opposite in edges.values() {
            if let [a, b] = opposite[..] {
                if a != b {
                    bend.push((a.min(b), a.max(b), dist(a, b)));
                }
            }
        }
        bend.sort_by_key(|&(a, b, _)| (a, b));
        bend.dedup_by_key(|&mut (a, b, _)| (a, b));
        let mut cloth = Self {
            positions: rest.to_vec(),
            previous: rest.to_vec(),
            triangles: valid,
            stretch,
            bend,
            tethers: vec![None; n],
            virtual_particles: Vec::new(),
            self_collision: Vec::new(),
            rng: 0x2545_f491,
            asleep: false,
            last_targets: rest.to_vec(),
        };
        cloth.set_coefficients(rest, coefficients);
        cloth
    }

    /// Recompute tethers for new coefficients (rest pose `rest`).
    pub fn set_coefficients(&mut self, rest: &[Vec3], coefficients: &[Coefficient]) {
        let pinned: Vec<u32> = (0..rest.len() as u32).filter(|&i| coefficients.get(i as usize).is_some_and(|c| c.max_distance <= 0.0)).collect();
        self.tethers = (0..rest.len())
            .map(|i| {
                if pinned.is_empty() || coefficients.get(i).is_some_and(|c| c.max_distance <= 0.0) {
                    return None;
                }
                pinned.iter().map(|&a| (a, rest[a as usize].distance(rest[i]))).min_by(|x, y| x.1.total_cmp(&y.1))
            })
            .collect();
        self.asleep = false;
    }

    /// Place every particle at its target with no velocity.
    pub fn teleport(&mut self, targets: &[Vec3]) {
        for (i, t) in targets.iter().enumerate().take(self.positions.len()) {
            self.positions[i] = *t;
            self.previous[i] = *t;
        }
        self.last_targets = targets.to_vec();
        self.asleep = false;
    }

    /// Carry the particles through a change of the cloth frame:
    /// `world_delta` maps the old local frame into the new one. A share of
    /// `scale` keeps the particles where they were in the world.
    pub fn move_frame(&mut self, world_delta: Mat4, scale: f32) {
        let s = scale.clamp(0.0, 1.0);
        if s == 0.0 || world_delta == Mat4::IDENTITY {
            return;
        }
        for p in self.positions.iter_mut().chain(self.previous.iter_mut()) {
            *p = p.lerp(world_delta.transform_point3(*p), s);
        }
        self.asleep = false;
    }

    fn random(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }

    /// Advance by `dt` seconds towards `targets` (skinned positions) with
    /// `normals` (skinned normals) and per-particle `coefficients`.
    pub fn step(&mut self, dt: f32, p: &ClothParams, targets: &[Vec3], normals: &[Vec3], coefficients: &[Coefficient], colliders: &[ClothCollider]) {
        let n = self.positions.len();
        if dt <= 0.0 || n == 0 {
            return;
        }
        let target = |i: usize| targets.get(i).copied().unwrap_or(Vec3::ZERO);
        let moved = targets.iter().zip(&self.last_targets).any(|(a, b)| a.distance_squared(*b) > 1e-12) || targets.len() != self.last_targets.len();
        self.last_targets = targets.to_vec();
        if self.asleep && !moved && colliders.is_empty() {
            return;
        }
        let substeps = (dt * p.solver_frequency.max(1.0)).ceil().clamp(1.0, 32.0) as usize;
        let h = dt / substeps as f32;
        let f = p.stiffness_frequency;
        let (k_stretch, k_bend, k_self) = (rate(p.stretching_stiffness, h, f), rate(p.bending_stiffness, h, f), rate(p.self_collision_stiffness, h, f));
        let keep = (1.0 - p.damping.clamp(0.0, 1.0)).powf(h * f.max(0.0));
        let base = p.gravity + p.external_acceleration;
        let mut max_speed = 0.0f32;
        for _ in 0..substeps {
            // Integrate free particles; pinned ones follow their targets.
            for i in 0..n {
                let c = coefficients.get(i).copied().unwrap_or_default();
                if c.max_distance <= 0.0 {
                    self.positions[i] = target(i);
                    self.previous[i] = target(i);
                    continue;
                }
                let r = p.random_acceleration;
                let a = base + if r == Vec3::ZERO { Vec3::ZERO } else { Vec3::new(self.random() * r.x, self.random() * r.y, self.random() * r.z) };
                let v = (self.positions[i] - self.previous[i]) * keep;
                self.previous[i] = self.positions[i];
                self.positions[i] += v + a * h * h;
            }
            let inv = |i: u32| coefficients.get(i as usize).is_none_or(|c| c.max_distance > 0.0);
            let solve = |pos: &mut [Vec3], list: &[(u32, u32, f32)], k: f32| {
                if k <= 0.0 {
                    return;
                }
                for &(a, b, rest) in list {
                    let (wa, wb) = (f32::from(u8::from(inv(a))), f32::from(u8::from(inv(b))));
                    let w = wa + wb;
                    if w == 0.0 {
                        continue;
                    }
                    let d = pos[b as usize] - pos[a as usize];
                    let len = d.length();
                    if len < 1e-9 {
                        continue;
                    }
                    let corr = d * ((len - rest) / len * k / w);
                    pos[a as usize] += corr * wa;
                    pos[b as usize] -= corr * wb;
                }
            };
            solve(&mut self.positions, &self.stretch, k_stretch);
            solve(&mut self.positions, &self.bend, k_bend);
            if p.use_tethers {
                for i in 0..n {
                    if let Some((a, len)) = self.tethers[i] {
                        let d = self.positions[i] - self.positions[a as usize];
                        let l = d.length();
                        if l > len * 1.0 + 1e-6 {
                            self.positions[i] -= d * ((l - len) / l);
                        }
                    }
                }
            }
            if p.self_collision_distance > 0.0 && self.self_collision.len() > 1 {
                self.solve_self_collision(p.self_collision_distance, k_self, coefficients);
            }
            // Colliders, with friction on contact.
            for i in 0..n {
                if !inv(i as u32) {
                    continue;
                }
                for c in colliders {
                    if let Some((push, normal)) = c.penetration(self.positions[i], 0.0) {
                        self.positions[i] += push;
                        let v = self.positions[i] - self.previous[i];
                        let tangent = v - normal * v.dot(normal);
                        self.previous[i] += tangent * p.friction.clamp(0.0, 1.0);
                    }
                }
            }
            for k in 0..self.virtual_particles.len() {
                let (tri, w) = self.virtual_particles[k];
                if tri.iter().any(|&i| i as usize >= n) {
                    continue;
                }
                let point = tri.iter().zip(w.to_array()).map(|(&i, w)| self.positions[i as usize] * w).sum::<Vec3>();
                let norm = w.length_squared();
                if norm <= 0.0 {
                    continue;
                }
                for c in colliders {
                    if let Some((push, _)) = c.penetration(point, 0.0) {
                        for (&i, wk) in tri.iter().zip(w.to_array()) {
                            if inv(i) {
                                self.positions[i as usize] += push * (wk / norm);
                            }
                        }
                    }
                }
            }
            // Maximum distance and backstop against the target.
            for i in 0..n {
                let c = coefficients.get(i).copied().unwrap_or_default();
                if c.max_distance <= 0.0 {
                    continue;
                }
                let t = target(i);
                if c.max_distance < 1e30 {
                    let d = self.positions[i] - t;
                    let l = d.length();
                    if l > c.max_distance {
                        self.positions[i] = t + d * (c.max_distance / l);
                    }
                }
                if c.collision_sphere_distance < 1e30
                    && let Some(nrm) = normals.get(i).map(|v| v.normalize_or_zero()).filter(|v| *v != Vec3::ZERO)
                {
                    let depth = (self.positions[i] - t).dot(nrm) + c.collision_sphere_distance;
                    if depth < 0.0 {
                        self.positions[i] -= nrm * depth;
                    }
                }
            }
        }
        for i in 0..n {
            max_speed = max_speed.max((self.positions[i] - self.previous[i]).length() / h);
        }
        self.asleep = max_speed < p.sleep_threshold && !moved;
    }

    fn solve_self_collision(&mut self, distance: f32, k: f32, coefficients: &[Coefficient]) {
        let cell = distance;
        let key = |p: Vec3| ((p.x / cell).floor() as i32, (p.y / cell).floor() as i32, (p.z / cell).floor() as i32);
        let mut grid: HashMap<(i32, i32, i32), Vec<u32>> = HashMap::new();
        for &i in &self.self_collision {
            if let Some(p) = self.positions.get(i as usize) {
                grid.entry(key(*p)).or_default().push(i);
            }
        }
        let free = |i: u32| coefficients.get(i as usize).is_none_or(|c| c.max_distance > 0.0);
        for &i in &self.self_collision {
            let Some(&pi) = self.positions.get(i as usize) else { continue };
            let (x, y, z) = key(pi);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let Some(list) = grid.get(&(x + dx, y + dy, z + dz)) else { continue };
                        for &j in list {
                            if j <= i {
                                continue;
                            }
                            let d = self.positions[j as usize] - self.positions[i as usize];
                            let l = d.length();
                            if l >= distance || l < 1e-9 {
                                continue;
                            }
                            let (wi, wj) = (f32::from(u8::from(free(i))), f32::from(u8::from(free(j))));
                            if wi + wj == 0.0 {
                                continue;
                            }
                            let corr = d * ((distance - l) / l * k / (wi + wj));
                            self.positions[i as usize] -= corr * wi;
                            self.positions[j as usize] += corr * wj;
                        }
                    }
                }
            }
        }
    }

    /// Area-weighted vertex normals.
    pub fn normals(&self) -> Vec<Vec3> {
        let mut out = vec![Vec3::ZERO; self.positions.len()];
        for t in &self.triangles {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            let n = (b - a).cross(c - a);
            for &i in t {
                out[i as usize] += n;
            }
        }
        out.iter().map(|n| n.normalize_or_zero()).collect()
    }

    /// Nearest triangle hit along a ray in the cloth frame: distance,
    /// triangle index and barycentric coordinates.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<(f32, usize, Vec3)> {
        let dir = dir.normalize_or_zero();
        let mut best: Option<(f32, usize, Vec3)> = None;
        for (k, t) in self.triangles.iter().enumerate() {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            let (e1, e2) = (b - a, c - a);
            let pv = dir.cross(e2);
            let det = e1.dot(pv);
            if det.abs() < 1e-12 {
                continue;
            }
            let inv = 1.0 / det;
            let tv = origin - a;
            let u = tv.dot(pv) * inv;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let qv = tv.cross(e1);
            let v = dir.dot(qv) * inv;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let d = e2.dot(qv) * inv;
            if d >= 0.0 && d <= max && best.is_none_or(|b| d < b.0) {
                best = Some((d, k, Vec3::new(1.0 - u - v, u, v)));
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3×3 grid in the XZ plane, pinned along z = 0.
    fn sheet() -> (Vec<Vec3>, Vec<[u32; 3]>, Vec<Coefficient>) {
        let mut pos = Vec::new();
        for z in 0..3 {
            for x in 0..3 {
                pos.push(Vec3::new(x as f32 * 0.5, 0.0, z as f32 * 0.5));
            }
        }
        let mut tris = Vec::new();
        for z in 0..2u32 {
            for x in 0..2u32 {
                let i = z * 3 + x;
                tris.push([i, i + 1, i + 3]);
                tris.push([i + 1, i + 4, i + 3]);
            }
        }
        let coeff = (0..9).map(|i| Coefficient { max_distance: if i < 3 { 0.0 } else { f32::MAX }, ..Default::default() }).collect();
        (pos, tris, coeff)
    }

    #[test]
    fn hangs_from_pinned_edge_without_stretching() {
        let (rest, tris, coeff) = sheet();
        let mut cloth = Cloth::new(&rest, &tris, &coeff);
        let params = ClothParams { damping: 0.5, ..Default::default() };
        for _ in 0..240 {
            cloth.step(1.0 / 60.0, &params, &rest, &[], &coeff, &[]);
        }
        for i in 0..3 {
            assert_eq!(cloth.positions[i], rest[i]);
        }
        // The free rows fell below the pinned edge, within their tether.
        let tip = cloth.positions[7];
        assert!(tip.y < -0.9, "{tip}");
        assert!(tip.distance(rest[1]) <= 1.0 + 1e-3, "{tip}");
    }

    #[test]
    fn max_distance_and_sphere_collider() {
        let (rest, tris, mut coeff) = sheet();
        for c in &mut coeff[3..] {
            c.max_distance = 0.1;
        }
        let mut cloth = Cloth::new(&rest, &tris, &coeff);
        let params = ClothParams::default();
        for _ in 0..60 {
            cloth.step(1.0 / 60.0, &params, &rest, &[], &coeff, &[]);
        }
        for i in 3..9 {
            assert!(cloth.positions[i].distance(rest[i]) <= 0.1 + 1e-4);
        }
        let ball = ClothCollider::Sphere(ClothSphere { center: Vec3::new(0.5, -0.05, 0.5), radius: 0.2 });
        let coeff_free = sheet().2;
        let mut cloth = Cloth::new(&rest, &tris, &coeff_free);
        for _ in 0..120 {
            cloth.step(1.0 / 60.0, &params, &rest, &[], &coeff_free, &[ball]);
        }
        assert!(cloth.positions[4].distance(Vec3::new(0.5, -0.05, 0.5)) >= 0.2 - 1e-3);
    }

    #[test]
    fn raycast_hits_the_sheet() {
        let (rest, tris, coeff) = sheet();
        let cloth = Cloth::new(&rest, &tris, &coeff);
        let (d, _, bary) = cloth.raycast(Vec3::new(0.3, 1.0, 0.3), Vec3::NEG_Y, 10.0).expect("hit");
        assert!((d - 1.0).abs() < 1e-5);
        assert!((bary.x + bary.y + bary.z - 1.0).abs() < 1e-5);
        assert_eq!(cloth.normals().len(), 9);
    }
}
