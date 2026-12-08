// SPDX-License-Identifier: MPL-2.0
//! `.efkmodel` meshes (Model/Model.cpp): frames of vertices (position,
//! normal, binormal, tangent, UV, colour) and triangles, and the emitter
//! points spawning samples from them.
use crate::reader::Reader;
use crate::value::{Color, Rand};
use anyhow::{Result, ensure};
use glam::{Vec2, Vec3};

#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub binormal: Vec3,
    pub tangent: Vec3,
    pub uv: Vec2,
    pub color: Color,
}
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub vertices: Vec<Vertex>,
    pub faces: Vec<[i32; 3]>,
}
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub frames: Vec<Frame>,
}
/// A spawn point with its frame (`Model::Emitter`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Emitter {
    pub position: Vec3,
    pub normal: Vec3,
    pub binormal: Vec3,
    pub tangent: Vec3,
}
const LATEST: i32 = 5;

impl Model {
    pub fn load(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let version = r.i32()?;
        if version == 2 || version >= 5 {
            r.i32()?;
        }
        ensure!(version <= LATEST, "model version {version} is newer than {LATEST}");
        let _model_count = r.i32()?;
        let frame_count = if version >= 5 { r.count(1 << 16)? } else { 1 };
        let mut frames = Vec::with_capacity(frame_count);
        for _ in 0..frame_count {
            let n = r.count(1 << 24)?;
            let mut vertices = Vec::with_capacity(n);
            for _ in 0..n {
                let v3 = |r: &mut Reader| -> Result<Vec3> { Ok(Vec3::from_array(r.f32s::<3>()?)) };
                let position = v3(&mut r)?;
                let normal = v3(&mut r)?;
                let binormal = v3(&mut r)?;
                let tangent = v3(&mut r)?;
                let uv = Vec2::from_array(r.f32s::<2>()?);
                let color = if version >= 1 { Color::load(&mut r)? } else { Color([255; 4]) };
                vertices.push(Vertex { position, normal, binormal, tangent, uv, color });
            }
            let faces_n = r.count(1 << 24)?;
            let mut faces = Vec::with_capacity(faces_n);
            for _ in 0..faces_n {
                let f = r.i32s::<3>()?;
                ensure!(f.iter().all(|&i| i >= 0 && (i as usize) < vertices.len()), "model face index outside its vertices");
                faces.push(f);
            }
            frames.push(Frame { vertices, faces });
        }
        if frames.is_empty() {
            frames.push(Frame::default());
        }
        Ok(Self { frames })
    }
    fn frame(&self, time: i32) -> &Frame {
        &self.frames[time.rem_euclid(self.frames.len() as i32) as usize]
    }
    fn mix(f: &Frame, face: [i32; 3], w: [f32; 3], magnification: f32) -> Emitter {
        let v = face.map(|i| f.vertices[i as usize]);
        let sum = |g: &dyn Fn(&Vertex) -> Vec3| g(&v[0]) * w[0] + g(&v[1]) * w[1] + g(&v[2]) * w[2];
        Emitter { position: sum(&|x| x.position) * magnification, normal: sum(&|x| x.normal), binormal: sum(&|x| x.binormal), tangent: sum(&|x| x.tangent) }
    }
    fn at_vertex(f: &Frame, i: usize, magnification: f32) -> Emitter {
        let v = f.vertices[i];
        Emitter { position: v.position * magnification, normal: v.normal, binormal: v.binormal, tangent: v.tangent }
    }
    /// A random point on a random face (`GetEmitter`).
    pub fn emitter_random(&self, g: &mut Rand, time: i32, magnification: f32) -> Emitter {
        let f = self.frame(time);
        if f.faces.is_empty() {
            return self.emitter_vertex_random(g, time, magnification);
        }
        let ind = (((f.faces.len() - 1) as f32 * g.next()) as i32).clamp(0, f.faces.len() as i32 - 1) as usize;
        let (mut p1, mut p2) = (g.next(), g.next());
        if p1 + p2 > 1. {
            p1 = 1. - p1;
            p2 = 1. - p2;
        }
        Self::mix(f, f.faces[ind], [1. - p1 - p2, p1, p2], magnification)
    }
    pub fn emitter_vertex_random(&self, g: &mut Rand, time: i32, magnification: f32) -> Emitter {
        let f = self.frame(time);
        if f.vertices.is_empty() {
            return Emitter::default();
        }
        let ind = (((f.vertices.len() - 1) as f32 * g.next()) as i32).clamp(0, f.vertices.len() as i32 - 1) as usize;
        Self::at_vertex(f, ind, magnification)
    }
    pub fn emitter_vertex(&self, index: i32, time: i32, magnification: f32) -> Emitter {
        let f = self.frame(time);
        if f.vertices.is_empty() {
            return Emitter::default();
        }
        Self::at_vertex(f, index.rem_euclid(f.vertices.len() as i32) as usize, magnification)
    }
    pub fn emitter_face_random(&self, g: &mut Rand, time: i32, magnification: f32) -> Emitter {
        let f = self.frame(time);
        if f.faces.is_empty() {
            return Emitter::default();
        }
        let ind = (((f.faces.len() - 1) as f32 * g.next()) as i32).clamp(0, f.faces.len() as i32 - 1) as usize;
        Self::mix(f, f.faces[ind], [1. / 3.; 3], magnification)
    }
    /// Face `index` modulo (faces - 1), as the original.
    pub fn emitter_face(&self, index: i32, time: i32, magnification: f32) -> Emitter {
        let f = self.frame(time);
        if f.faces.is_empty() {
            return Emitter::default();
        }
        let m = (f.faces.len() as i32 - 1).max(1);
        Self::mix(f, f.faces[index.rem_euclid(m) as usize], [1. / 3.; 3], magnification)
    }
}
