// SPDX-License-Identifier: MPL-2.0
//! Procedural models (`Model/ProceduralModelGenerator.cpp`, 1.70e): a
//! rotated primitive profile (sphere, cone, cylinder, four-point spline)
//! swept into a mesh or into ribbon strands, bent by tilt, wave and curl
//! noise, with averaged normals and tangents, vertex colours from a 3×3
//! colour grid plus noise, an axis change and the UV rectangle.
use crate::effect::{Primitive, ProceduralModel, ProceduralShape};
use crate::math::sin_cos;
use crate::model::{Frame, Model, Vertex};
use crate::noise::Turbulence;
use crate::render::Spline;
use crate::value::{Color, Rand};
use glam::{Vec2, Vec3};
use std::collections::HashMap;

/// `EFK_PI`.
const PI: f32 = 3.141592653589;

#[derive(Clone, Copy, Default)]
struct MeshVertex {
    position: Vec3,
    normal: Vec3,
    tangent: Vec3,
    uv: Vec2,
    color: Color,
}
#[derive(Default)]
struct Mesh {
    vertices: Vec<MeshVertex>,
    faces: Vec<[i32; 3]>,
}
impl Mesh {
    fn combine(mut self, other: Mesh) -> Mesh {
        let offset = self.vertices.len() as i32;
        self.vertices.extend(other.vertices);
        self.faces.extend(other.faces.into_iter().map(|f| f.map(|i| i + offset)));
        self
    }
}

/// `Vec3f::Normalize` (no zero guard).
fn normalize(v: Vec3) -> Vec3 {
    v / v.length()
}
fn sine_wave(x: f32, frequency: f32, offset: f32, power: f32) -> f32 {
    (x * frequency + offset).sin() * power
}

fn tangent_space(v1: &MeshVertex, v2: &MeshVertex, v3: &MeshVertex) -> Vec3 {
    let cp = |v: &MeshVertex, i: usize| Vec3::new(v.position[i], v.uv.x, v.uv.y);
    let mut u = [0f32; 3];
    for i in 0..3 {
        let abc = (cp(v2, i) - cp(v1, i)).cross(cp(v3, i) - cp(v2, i));
        if abc.x == 0. {
            return Vec3::ZERO;
        }
        u[i] = -abc.y / abc.x;
    }
    normalize(Vec3::from_array(u))
}

/// `CalculateNormal`: face normals and tangents averaged over vertices at
/// the same position (rounded to 1/1024).
fn calculate_normal(mesh: &mut Mesh) {
    let mut face_normals = vec![Vec3::ZERO; mesh.faces.len()];
    let mut face_tangents = vec![Vec3::ZERO; mesh.faces.len()];
    for (i, f) in mesh.faces.iter().enumerate() {
        let [v1, v2, v3] = f.map(|k| mesh.vertices[k as usize]);
        let eps = 0.0001;
        if (v1.position - v2.position).length() < eps || (v2.position - v3.position).length() < eps || (v1.position - v3.position).length() < eps {
            continue;
        }
        face_normals[i] = normalize((v3.position - v1.position).cross(v2.position - v1.position));
        face_tangents[i] = tangent_space(&v1, &v2, &v3);
    }
    let key = |p: Vec3| [p.x, p.y, p.z].map(|c| (c * 1024.).round() as i64);
    let mut sums: HashMap<[i64; 3], (Vec3, Vec3, i32)> = HashMap::new();
    for (i, f) in mesh.faces.iter().enumerate() {
        for &k in f {
            let e = sums.entry(key(mesh.vertices[k as usize].position)).or_insert((Vec3::ZERO, Vec3::ZERO, 0));
            if face_normals[i] == Vec3::ZERO {
                continue;
            }
            e.0 += face_normals[i];
            e.1 += face_tangents[i];
            e.2 += 1;
        }
    }
    for v in &mut mesh.vertices {
        let (n, t, c) = sums.get(&key(v.position)).copied().unwrap_or((Vec3::ZERO, Vec3::ZERO, 0));
        v.normal = normalize(n / c as f32);
        v.tangent = normalize(t / c as f32);
    }
}

/// `CalculateVertexColor`.
fn vertex_color(p: &ProceduralModel, u: f32, v: f32) -> Color {
    let [upper, middle, lower] = p.colors;
    let (pos, area) = (p.color_center_position, p.color_center_area);
    let row = if v < pos[1] - area[1] / 2. {
        let l = v / (pos[1] - area[1] / 2.);
        [0, 1, 2].map(|k| Color::lerp(upper[k], middle[k], l))
    } else if v > pos[1] + area[1] / 2. {
        let l = 1. - (v - pos[1] - area[1] / 2.) / (pos[1] - area[1] / 2.);
        [0, 1, 2].map(|k| Color::lerp(lower[k], middle[k], l))
    } else {
        middle
    };
    if u < pos[0] - area[0] / 2. {
        Color::lerp(row[0], row[1], u / (pos[0] - area[0] / 2.))
    } else if u > pos[0] + area[0] / 2. {
        Color::lerp(row[1], row[2], (u - pos[0] - area[0] / 2.) / (pos[0] - area[0] / 2.))
    } else {
        row[1]
    }
}

/// The profile point (radius, axis position) at `value` in 0..1.
enum Rotator {
    Sphere { radius: f32, depth_min: f32, depth_max: f32 },
    Cone { radius: f32, depth: f32 },
    Cylinder { radius1: f32, radius2: f32, depth: f32 },
    Spline { spline: Spline, distances: [f32; 3], sum: f32 },
}
impl Rotator {
    fn new(p: &Primitive) -> Self {
        match *p {
            Primitive::Sphere { radius, depth_min, depth_max } => Rotator::Sphere { radius, depth_min, depth_max },
            Primitive::Cone { radius, depth } => Rotator::Cone { radius, depth },
            Primitive::Cylinder { radius1, radius2, depth } => Rotator::Cylinder { radius1, radius2, depth },
            Primitive::Spline4(points) => {
                let mut spline = Spline::default();
                for q in points {
                    spline.add(Vec3::new(q[0], q[1], 0.));
                }
                spline.calculate();
                let d = |a: [f32; 2], b: [f32; 2]| (Vec2::from_array(b) - Vec2::from_array(a)).length();
                let distances = [d(points[0], points[1]), d(points[1], points[2]), d(points[2], points[3])];
                let sum = distances[0] + distances[1] + distances[2];
                Rotator::Spline { spline, distances, sum }
            }
        }
    }
    fn get(&self, value: f32) -> Vec2 {
        match self {
            Rotator::Sphere { radius, depth_min, depth_max } => {
                let r = *radius;
                let depth_max = depth_max.clamp(-r, r);
                let depth_min = depth_min.clamp(-r, r);
                let angle_max = depth_max.atan2((r * r - depth_max * depth_max).sqrt());
                let angle_min = depth_min.atan2((r * r - depth_min * depth_min).sqrt());
                let mut angle = (angle_max - angle_min) * value + angle_min;
                if value == 1. {
                    angle = angle_max;
                } else if value == 0. {
                    angle = angle_min;
                }
                Vec2::new(angle.cos() * r, angle.sin() * r)
            }
            Rotator::Cone { radius, depth } => {
                let axis = depth * value.clamp(0., 1.);
                Vec2::new(radius / depth * axis, axis)
            }
            Rotator::Cylinder { radius1, radius2, depth } => {
                let value = value.clamp(0., 1.);
                Vec2::new((radius2 - radius1) * value + radius1, depth * value)
            }
            Rotator::Spline { spline, distances, sum } => {
                let mut distance = sum * value.clamp(0., 1.);
                for (i, d) in distances.iter().enumerate() {
                    if distance <= *d {
                        let p = spline.value(i as f32 + distance / d);
                        return Vec2::new(p.x, p.y);
                    }
                    distance -= d;
                }
                let p = spline.value(distances.len() as f32);
                Vec2::new(p.x, p.y)
            }
        }
    }
}

fn sweep(rotator: &Rotator, angle: f32, depth: f32) -> Vec3 {
    let p = rotator.get(depth);
    let (s, c) = sin_cos(angle);
    Vec3::new(p.x * s, p.y, p.x * c)
}

/// The tilt, wave and curl noise of a point.
fn noise(p: &ProceduralModel, curl: &Turbulence, mut v: Vec3) -> Vec3 {
    let [tf, to, tp] = p.tilt_noise;
    let angle_x = sine_wave(v.y, tf[0], to[0], tp[0]);
    let angle_y = sine_wave(v.y, tf[1], to[1], tp[1]);
    let dir_x = Vec3::new(angle_x.cos(), angle_x.sin(), 0.);
    let dir_z = Vec3::new(0., angle_y.sin(), angle_y.cos());
    let dir_y = normalize(dir_z.cross(dir_x));
    let dir_z = normalize(dir_x.cross(dir_y));
    v = Vec3::new(0., v.y, 0.) + dir_x * v.x + dir_z * v.z;
    let [wf, wo, wp] = p.wave_noise;
    v += Vec3::new(sine_wave(v.y, wf[0], wo[0], wp[0]), sine_wave(v.y, wf[1], wo[1], wp[1]), sine_wave(v.y, wf[2], wo[2], wp[2]));
    let [cf, co, cp] = p.curl_noise;
    v + curl.get(v * Vec3::from_array(cf) + Vec3::from_array(co)) * Vec3::from_array(cp)
}

fn mesh(p: &ProceduralModel, rotator: &Rotator, curl: &Turbulence, angle_begin: f32, angle_end: f32, divisions: [i32; 2], rotate: f32) -> Mesh {
    let (au, dv) = (divisions[0].max(2), divisions[1].max(2));
    let (a_min, a_max) = (angle_begin / 180. * PI, angle_end / 180. * PI);
    let connected = (angle_begin - angle_end).abs() % 360. < 0.000001;
    let position = |a: f32, d: f32| {
        let d = d.clamp(0., 1.);
        sweep(rotator, (a_max - a_min) * a + a_min + rotate * PI * 2. * d, d)
    };
    let mut m = Mesh { vertices: vec![MeshVertex::default(); (au * dv) as usize], faces: Vec::new() };
    for v in 0..dv {
        for u in 0..au {
            let vx = &mut m.vertices[(u + v * au) as usize];
            vx.position = position(u as f32 / (au - 1) as f32, v as f32 / (dv - 1) as f32);
            vx.uv = Vec2::new(u as f32 / (au - 1) as f32, 1. - v as f32 / (dv - 1) as f32);
        }
    }
    if connected {
        for v in 0..dv {
            m.vertices[((au - 1) + v * au) as usize].position = m.vertices[(v * au) as usize].position;
        }
    }
    for v in 0..dv - 1 {
        for u in 0..au - 1 {
            let (v00, v10, v01, v11) = (u + v * au, u + 1 + v * au, u + (v + 1) * au, u + 1 + (v + 1) * au);
            m.faces.push([v00, v11, v10]);
            m.faces.push([v00, v01, v11]);
        }
    }
    for vx in &mut m.vertices {
        vx.position = noise(p, curl, vx.position);
    }
    m
}

#[allow(clippy::too_many_arguments)]
fn ribbons(p: &ProceduralModel, rotator: &Rotator, curl: &Turbulence, rand: &mut Rand, cross_section: i32, rotate: f32, vertices: i32, sizes: [f32; 2], angles: [f32; 2], noises: [f32; 2], count: i32) -> Mesh {
    let (poses, edges, edge_uvs): (Vec<Vec3>, Vec<usize>, Vec<f32>) = match cross_section {
        1 => (
            vec![Vec3::new(0.5, 0., 0.), Vec3::ZERO, Vec3::new(-0.5, 0., 0.), Vec3::new(0., 0., -0.5), Vec3::ZERO, Vec3::new(0., 0., 0.5)],
            vec![0, 1, 1, 2, 3, 4, 4, 5],
            vec![0., 0.5, 1., 0., 0.5, 1.],
        ),
        0 => (vec![Vec3::new(0.5, 0., 0.), Vec3::ZERO, Vec3::new(-0.5, 0., 0.)], vec![0, 1, 1, 2], vec![0., 0.5, 1.]),
        _ => (vec![Vec3::ZERO], vec![0], vec![0.]),
    };
    let position = |a: f32, d: f32| sweep(rotator, a, d);
    let mut out = Mesh::default();
    for l in 0..count {
        let mut depth = noises[1] / 2. * rand.next();
        let end = 1. - noises[1] / 2. * rand.next();
        let mut angle = (l as f32 / count as f32 + noises[0] * (rand.next() - 0.5)) * PI * 2.;
        let (mut vs, mut binormals, mut normals) = (Vec::new(), Vec::new(), Vec::new());
        let depth_speed = (end - depth) / vertices as f32;
        let rotate_speed = rotate * (end - depth) * PI * 2. / vertices as f32;
        while depth < end {
            let pos = position(angle, depth);
            let eps = 0.0001;
            let diff = position(angle + eps * rotate_speed, depth + eps * depth_speed);
            let diff_angle = position(angle + eps, depth);
            let diff_axis = position(angle, depth + eps);
            vs.push(pos);
            normals.push(normalize((diff_angle - pos).cross(diff_axis - pos)));
            binormals.push(normalize(diff - pos));
            depth += depth_speed;
            angle += rotate_speed;
        }
        if vs.len() < 2 {
            return Mesh::default();
        }
        let n = poses.len();
        let mut ribbon = Mesh { vertices: vec![MeshVertex::default(); vs.len() * n], faces: Vec::new() };
        for v in 0..vs.len() {
            let tangent = normalize(normals[v].cross(binormals[v]));
            let normal = normals[v];
            let percent = v as f32 / (vs.len() - 1) as f32;
            let scale = (sizes[1] - sizes[0]) * percent + sizes[0];
            let a = ((angles[1] - angles[0]) * percent + angles[0]) / 180. * PI;
            let (c, s) = (a.cos(), a.sin());
            let rtangent = tangent * c + normal * s;
            let rnormal = -tangent * s + normal * c;
            for (i, q) in poses.iter().enumerate() {
                let vx = &mut ribbon.vertices[v * n + i];
                vx.position = vs[v] + (rtangent * q.x + binormals[v] * q.y + rnormal * q.z) * scale;
                vx.uv = Vec2::new(edge_uvs[i], 1. - v as f32 / (vs.len() - 1) as f32);
            }
        }
        // One face slot per edge index; the point section's single index
        // leaves its slot as the zero face, as the original.
        ribbon.faces = vec![[0; 3]; (vs.len() - 1) * edges.len()];
        for v in 0..vs.len() - 1 {
            for (i, e) in edges.chunks_exact(2).enumerate() {
                let at = |k: usize, r: usize| (k + (v + r) * n) as i32;
                let (v00, v10, v01, v11) = (at(e[0], 0), at(e[1], 0), at(e[0], 1), at(e[1], 1));
                ribbon.faces[v * edges.len() + i * 2] = [v00, v11, v10];
                ribbon.faces[v * edges.len() + i * 2 + 1] = [v00, v01, v11];
            }
        }
        for vx in &mut ribbon.vertices {
            vx.position = noise(p, curl, vx.position);
        }
        calculate_normal(&mut ribbon);
        out = out.combine(ribbon);
    }
    out
}

/// `ProceduralModelGenerator::Generate`.
pub fn generate(p: &ProceduralModel) -> Model {
    let mut rand = Rand::new(0);
    let curl = Turbulence::curl(0, 1., 2);
    let rotator = Rotator::new(&p.primitive);
    let mut m = match p.shape {
        ProceduralShape::Mesh { angle_begin, angle_end, divisions, rotate } => mesh(p, &rotator, &curl, angle_begin, angle_end, divisions, rotate),
        ProceduralShape::Ribbon { cross_section, rotate, vertices, sizes, angles, noises, count } => {
            ribbons(p, &rotator, &curl, &mut rand, cross_section, rotate, vertices, sizes, angles, noises, count)
        }
    };
    calculate_normal(&mut m);
    // Vertex colours and their noise.
    let [nf, no, np] = p.vertex_color_noise;
    for v in &mut m.vertices {
        v.color = vertex_color(p, v.uv.x, v.uv.y);
        let shift = curl.get(v.position * Vec3::from_array(nf) + Vec3::from_array(no)) * Vec3::from_array(np);
        for (k, s) in [shift.x, shift.y, shift.z].into_iter().enumerate() {
            v.color.0[k] = (f32::from(v.color.0[k]) + s * 255.).clamp(0., 255.) as u8;
        }
    }
    // Axis change (Y is the profile axis).
    let swap: Option<fn(&mut Vec3)> = match p.axis {
        0 => Some(|v: &mut Vec3| std::mem::swap(&mut v.x, &mut v.y)),
        2 => Some(|v: &mut Vec3| std::mem::swap(&mut v.y, &mut v.z)),
        _ => None,
    };
    if let Some(swap) = swap {
        for v in &mut m.vertices {
            swap(&mut v.position);
            swap(&mut v.normal);
            swap(&mut v.tangent);
        }
        for f in &mut m.faces {
            f.swap(0, 2);
        }
    }
    for v in &mut m.vertices {
        v.uv = Vec2::new(v.uv.x * p.uv_size[0] + p.uv_position[0], v.uv.y * p.uv_size[1] + p.uv_position[1]);
    }
    let vertices = m
        .vertices
        .iter()
        .map(|v| {
            let b = v.normal.cross(v.tangent);
            Vertex { position: v.position, normal: v.normal, binormal: b / b.length(), tangent: v.tangent, uv: v.uv, color: v.color }
        })
        .collect();
    Model { frames: vec![Frame { vertices, faces: m.faces }] }
}
