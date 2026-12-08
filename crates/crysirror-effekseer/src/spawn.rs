// SPDX-License-Identifier: MPL-2.0
//! Spawn placement of new instances (Parameter/SpawnMethod.h): point,
//! sphere, model surface, circle and line.
use crate::math::Mat43;
use crate::model::{Emitter, Model};
use crate::reader::Reader;
use crate::value::{Rand, RandF, RandV3};
use crate::version::VERSION_16_ALPHA3;
use anyhow::Result;
use glam::Vec3;

#[derive(Clone, Debug, Default)]
pub enum Placement {
    #[default]
    Origin,
    Point(RandV3),
    Sphere { radius: RandF, rotation_x: RandF, rotation_y: RandF },
    /// `procedural`: a procedural model rather than a model file.
    Model { procedural: bool, index: i32, kind: i32 },
    Circle { division: i32, radius: RandF, start: RandF, end: RandF, kind: i32, axis: i32, noise: RandF },
    Line { division: i32, start: RandV3, end: RandV3, noise: RandF, kind: i32 },
}
#[derive(Clone, Debug, Default)]
pub struct Spawn {
    /// Orient new instances along the spawn frame (`EffectsRotation`).
    pub rotate: bool,
    pub placement: Placement,
}
impl Spawn {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let rotate = r.i32()? != 0;
        let kind = r.i32()?;
        let placement = match kind {
            0 => Placement::Point(RandV3::load(r)?),
            1 => Placement::Sphere { radius: RandF::load(r)?, rotation_x: RandF::load(r)?, rotation_y: RandF::load(r)? },
            2 => {
                let procedural = if version >= VERSION_16_ALPHA3 { r.i32()? == 1 } else { false };
                Placement::Model { procedural, index: r.i32()?, kind: r.i32()? }
            }
            3 => {
                let division = r.i32()?;
                let (radius, start, end) = (RandF::load(r)?, RandF::load(r)?, RandF::load(r)?);
                let kind = r.i32()?;
                let (axis, noise) = if version >= 10 { (r.i32()?, RandF::load(r)?) } else { (2, RandF::default()) };
                Placement::Circle { division, radius, start, end, kind, axis, noise }
            }
            4 => Placement::Line { division: r.i32()?, start: RandV3::load(r)?, end: RandV3::load(r)?, noise: RandF::load(r)?, kind: r.i32()? },
            _ => Placement::Origin,
        };
        Ok(Self { rotate, placement })
    }
    /// The root node's spawn (a point at the origin).
    pub fn root() -> Self {
        Self { rotate: false, placement: Placement::Point(RandV3::default()) }
    }
    pub fn magnify(&mut self, k: f32) {
        match &mut self.placement {
            Placement::Point(p) => p.scale(k),
            Placement::Line { start, end, noise, .. } => {
                start.scale(k);
                end.scale(k);
                noise.max *= k;
                noise.min *= k;
            }
            Placement::Sphere { radius, .. } | Placement::Circle { radius, .. } => {
                radius.max *= k;
                radius.min *= k;
            }
            _ => {}
        }
    }
    /// The spawn matrix of instance `number` (`GenerateGenerationPosition`).
    /// `left_handed`: the manager's system, which flips model emitters' Z.
    pub fn matrix(&self, number: i32, parent_time: i32, magnification: f32, left_handed: bool, model: &dyn Fn(bool, i32) -> Option<std::sync::Arc<Model>>, rand: &mut Rand) -> Mat43 {
        match &self.placement {
            Placement::Origin => Mat43::IDENTITY,
            Placement::Point(p) => Mat43::translation(p.value(rand)),
            Placement::Line { division, start, end, noise, kind } => {
                let mut s = start.value(rand);
                let e = end.value(rand);
                let noise = noise.value(rand);
                let division = (*division).max(1);
                let mut dir = e - s;
                if dir == Vec3::ZERO {
                    return Mat43::translation(Vec3::ZERO);
                }
                let len = dir.length();
                dir /= len;
                let target = if *kind == 1 {
                    number % division
                } else {
                    let t = (division as f32 * rand.next()) as i32;
                    if t == division { t - 1 } else { t }
                };
                let mut d = if division > 1 { len / (division - 1) as f32 * target as f32 } else { 0. };
                d += noise;
                s += dir * d;
                let (x, y, z) = if dir.y.abs() > 0.999 {
                    let z = dir.cross(Vec3::new(-1., 0., 0.)).normalize();
                    (dir, z.cross(dir).normalize(), z)
                } else {
                    let y = Vec3::Z.cross(dir).normalize();
                    (dir, y, dir.cross(y).normalize())
                };
                let mut m = Mat43::IDENTITY;
                if self.rotate {
                    m.set_row(0, x);
                    m.set_row(1, y);
                    m.set_row(2, z);
                }
                m.set_row(3, s);
                m
            }
            Placement::Sphere { radius, rotation_x, rotation_y } => {
                let mx = Mat43::rotation_x(rotation_x.value(rand));
                let my = Mat43::rotation_y(rotation_y.value(rand));
                let r = radius.value(rand);
                Mat43::translation(Vec3::new(0., r, 0.)).mul(&mx).mul(&my)
            }
            Placement::Model { procedural, index, kind } => {
                let Some(m) = model(*procedural, *index) else { return Mat43::IDENTITY };
                let mut e: Emitter = match kind {
                    0 => m.emitter_random(rand, parent_time, magnification),
                    1 => m.emitter_vertex(number, parent_time, magnification),
                    2 => m.emitter_vertex_random(rand, parent_time, magnification),
                    3 => m.emitter_face(number, parent_time, magnification),
                    4 => m.emitter_face_random(rand, parent_time, magnification),
                    _ => Emitter::default(),
                };
                if left_handed {
                    for v in [&mut e.position, &mut e.normal, &mut e.binormal, &mut e.tangent] {
                        v.z = -v.z;
                    }
                }
                let mut out = Mat43::translation(e.position);
                if self.rotate {
                    out.set_row(0, e.binormal);
                    out.set_row(1, e.tangent);
                    out.set_row(2, e.normal);
                }
                out
            }
            Placement::Circle { division, radius, start, end, kind, axis, noise } => {
                let r = radius.value(rand);
                let s = start.value(rand);
                let e = end.value(rand);
                let div = (*division).max(1);
                let target = match kind {
                    1 => number % div,
                    2 => div - 1 - number % div,
                    _ => {
                        let t = (div as f32 * rand.next()) as i32;
                        if t == div { t - 1 } else { t }
                    }
                };
                let mut angle = (e - s) * (target as f32 / div as f32) + s;
                angle += noise.value(rand);
                match axis {
                    0 => Mat43::translation(Vec3::new(0., 0., r)).mul(&Mat43::rotation_x(angle)),
                    1 => Mat43::translation(Vec3::new(r, 0., 0.)).mul(&Mat43::rotation_y(angle)),
                    _ => Mat43::translation(Vec3::new(0., r, 0.)).mul(&Mat43::rotation_z(angle)),
                }
            }
        }
    }
}
