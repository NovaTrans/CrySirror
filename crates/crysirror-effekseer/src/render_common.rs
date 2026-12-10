// SPDX-License-Identifier: MPL-2.0
//! Rendering parameters shared by all node kinds (ParameterRendererCommon
//! in Effekseer.EffectNode.h, Parameter/UV.h, CustomData.h, AlphaCutoff.h,
//! Effekseer.Parameters.cpp): material and textures, blending, sampling,
//! fades, UV animation, custom data, alpha cutoff and falloff.
use crate::curve::{EasingFloat, FCurveColor, FCurveScalar, FCurveVec2};
use crate::reader::Reader;
use crate::value::{Color, EasingV2, Rand, RandF, RandI, RandV2};
use crate::version::*;
use anyhow::{Result, bail};
use glam::Vec2;

/// `RendererMaterialType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Material {
    #[default]
    Default,
    BackDistortion,
    Lighting,
    File,
}
/// `AlphaBlendType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlphaBlend {
    #[default]
    Opacity,
    Blend,
    Add,
    Sub,
    Mul,
}
impl AlphaBlend {
    fn from(v: i32) -> Self {
        match v {
            1 => Self::Blend,
            2 => Self::Add,
            3 => Self::Sub,
            4 => Self::Mul,
            _ => Self::Opacity,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn load(r: &mut Reader) -> Result<Self> {
        let [x, y, w, h] = r.f32s::<4>()?;
        Ok(Self { x, y, w, h })
    }
}
#[derive(Clone, Debug, Default)]
pub enum Uv {
    #[default]
    Default,
    Fixed(Rect),
    /// Flipbook: frame rectangle, frames per cell, grid, loop type
    /// (0 once, 1 loop, 2 reverse loop), start frame, interpolation.
    Animation { rect: Rect, frame_length: i32, count_x: i32, count_y: i32, loop_type: i32, start: RandI, interpolate: bool },
    Scroll { position: RandV2, size: RandV2, speed: RandV2 },
    FCurve { position: FCurveVec2, size: FCurveVec2 },
}
/// Per-instance UV state (`InstanceUVState`).
#[derive(Clone, Copy, Debug, Default)]
pub struct UvState {
    pub time_offset: i32,
    pub area: Rect,
    pub speed: Vec2,
}
fn infinite(v: i32) -> bool {
    i32::MAX / 1000 < v
}
impl Uv {
    fn load(r: &mut Reader, version: i32, index: usize) -> Result<Self> {
        Ok(match r.i32()? {
            1 => Uv::Fixed(Rect::load(r)?),
            2 => {
                let rect = Rect::load(r)?;
                let (frame_length, count_x, count_y, loop_type) = (r.i32()?, r.i32()?, r.i32()?, r.i32()?);
                let start = RandI::load(r)?;
                let interpolate = if version >= 1600 && index == 0 { r.i32()? == 1 } else { false };
                Uv::Animation { rect, frame_length, count_x, count_y, loop_type, start, interpolate }
            }
            3 => Uv::Scroll { position: RandV2::load(r)?, size: RandV2::load(r)?, speed: RandV2::load(r)? },
            4 => Uv::FCurve { position: FCurveVec2::load(r, version, 15, 0.)?, size: FCurveVec2::load(r, version, 15, 0.)? },
            _ => Uv::Default,
        })
    }
    pub fn init(&self, s: &mut UvState, rand: &mut Rand) {
        match self {
            Uv::Animation { frame_length, start, .. } => {
                s.time_offset = start.value(rand) as i32;
                if !infinite(*frame_length) {
                    s.time_offset = s.time_offset.wrapping_mul(*frame_length);
                }
            }
            Uv::Scroll { position, size, speed } => {
                let xy = position.value(rand);
                let zw = size.value(rand);
                s.area = Rect { x: xy.x, y: xy.y, w: zw.x, h: zw.y };
                s.speed = speed.value(rand);
            }
            Uv::FCurve { position, size } => {
                s.area = Rect { x: position.channels[0].offset(rand), y: position.channels[1].offset(rand), w: size.channels[0].offset(rand), h: size.channels[1].offset(rand) };
            }
            _ => {}
        }
    }
    /// The UV rectangle at a point of the life (`GetUV`).
    pub fn rect(&self, s: &UvState, living: f32, lived: f32) -> Rect {
        let mut uv = match self {
            Uv::Default => return Rect { x: 0., y: 0., w: 1., h: 1. },
            Uv::Fixed(r) => *r,
            Uv::Animation { rect, frame_length, count_x, count_y, loop_type, .. } => {
                let (time, length) = if infinite(*frame_length) { (s.time_offset as f32, 1) } else { (living + s.time_offset as f32, *frame_length) };
                let mut n = (time / length.max(1) as f32) as i32;
                let count = (count_x * count_y).max(1);
                match loop_type {
                    0 => n = n.min(count - 1),
                    1 => n %= count,
                    2 => {
                        let rev = (n / count) % 2 == 1;
                        n %= count;
                        if rev {
                            n = count - 1 - n;
                        }
                    }
                    _ => {}
                }
                let cx = (*count_x).max(1);
                Rect { x: rect.x + rect.w * (n % cx) as f32, y: rect.y + rect.h * (n / cx) as f32, w: rect.w, h: rect.h }
            }
            Uv::Scroll { .. } => {
                let t = living as i32 as f32;
                Rect { x: s.area.x + s.speed.x * t, y: s.area.y + s.speed.y * t, w: s.area.w, h: s.area.h }
            }
            Uv::FCurve { position, size } => {
                let p = position.values(living, lived);
                let z = size.values(living, lived);
                Rect { x: s.area.x + p[0], y: s.area.y + p[1], w: s.area.w + z[0], h: s.area.h + z[1] }
            }
        };
        const LOOP: f32 = 4.;
        if uv.x < -LOOP && uv.x + uv.w < -LOOP {
            uv.x += -(uv.x as i32 as f32) - LOOP;
        }
        if uv.x > LOOP && uv.x + uv.w > LOOP {
            uv.x -= uv.x as i32 as f32 - LOOP;
        }
        if uv.y < -LOOP && uv.y + uv.h < -LOOP {
            uv.y += -(uv.y as i32 as f32) - LOOP;
        }
        if uv.y > LOOP && uv.y + uv.h > LOOP {
            uv.y -= uv.y as i32 as f32 - LOOP;
        }
        uv
    }
}

#[derive(Clone, Debug, Default)]
pub enum CustomData {
    #[default]
    None,
    Fixed2D(Vec2),
    Random2D(RandV2),
    Easing2D(EasingV2),
    FCurve2D(FCurveVec2),
    Fixed4D([f32; 4]),
    FCurveColor(FCurveColor),
    DynamicInput,
}
impl CustomData {
    fn load(r: &mut Reader, version: i32) -> Result<Self> {
        Ok(match r.i32()? {
            0 => CustomData::None,
            20 => CustomData::Fixed2D(Vec2::from_array(r.f32s::<2>()?)),
            21 => CustomData::Random2D(RandV2::load(r)?),
            22 => CustomData::Easing2D(EasingV2::load(r)?),
            23 => CustomData::FCurve2D(FCurveVec2::load(r, version, 15, 0.)?),
            40 => CustomData::Fixed4D(r.f32s()?),
            53 => CustomData::FCurveColor(FCurveColor::load(r, version, 15, 255.)?),
            60 => CustomData::DynamicInput,
            t => bail!("custom data type {t}"),
        })
    }
}

/// A gradient of a material (`Gradient`).
#[derive(Clone, Debug, Default)]
pub struct Gradient {
    /// (position, rgb, intensity)
    pub colors: Vec<(f32, [f32; 3], f32)>,
    /// (position, alpha)
    pub alphas: Vec<(f32, f32)>,
}
impl Gradient {
    fn load(r: &mut Reader) -> Result<Self> {
        let n = r.count(8)?;
        let mut colors = Vec::with_capacity(n);
        for _ in 0..n {
            let p = r.f32()?;
            let c = r.f32s::<3>()?;
            colors.push((p, c, r.f32()?));
        }
        let n = r.count(8)?;
        let mut alphas = Vec::with_capacity(n);
        for _ in 0..n {
            alphas.push((r.f32()?, r.f32()?));
        }
        Ok(Self { colors, alphas })
    }
}

#[derive(Clone, Debug, Default)]
pub enum AlphaCutoff {
    #[default]
    None,
    Fixed { eq: i32, threshold: f32 },
    FourPoint { begin: RandF, transition: RandI, second: RandF, third: RandF, transition2: RandI, end: RandF },
    Easing(EasingFloat),
    FCurve(FCurveScalar),
}
#[derive(Clone, Debug, Default)]
pub struct Cutoff {
    pub kind: AlphaCutoff,
    pub edge_threshold: f32,
    pub edge_color: Color,
    pub edge_color_scaling: f32,
}
impl Cutoff {
    fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let kind = r.i32()?;
        let size = r.count(1 << 20)?;
        let mut b = Reader::new(r.bytes(size)?);
        let kind = match kind {
            0 => AlphaCutoff::Fixed { eq: b.i32()?, threshold: b.f32()? },
            1 => AlphaCutoff::FourPoint { begin: RandF::load(&mut b)?, transition: RandI::load(&mut b)?, second: RandF::load(&mut b)?, third: RandF::load(&mut b)?, transition2: RandI::load(&mut b)?, end: RandF::load(&mut b)? },
            2 => AlphaCutoff::Easing(EasingFloat::load(&mut b, size, version, VERSION_16_ALPHA1, VERSION_16_ALPHA1)?),
            3 => AlphaCutoff::FCurve(FCurveScalar::load(&mut b, version, 1600, 0.)?),
            _ => AlphaCutoff::None,
        };
        let edge_threshold = r.f32()?;
        let edge_color = Color::load(r)?;
        let edge_color_scaling = if version >= VERSION_16_ALPHA7 { r.f32()? } else { r.i32()? as f32 };
        Ok(Self { kind, edge_threshold, edge_color, edge_color_scaling })
    }
}

/// `FalloffParameter`: rim colouring by view angle.
#[derive(Clone, Copy, Debug, Default)]
pub struct Falloff {
    /// 0 add, 1 subtract, 2 multiply.
    pub blend: i32,
    pub begin: Color,
    pub end: Color,
    pub pow: f32,
}

/// Fade in/out over the life: frames and an easing without randomness.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fade {
    pub frames: f32,
    pub abc: [f32; 3],
}

#[derive(Clone, Debug, Default)]
pub struct RendererCommon {
    pub material: Material,
    pub emissive_scaling: f32,
    /// Colour, second, alpha, UV distortion, blend, blend alpha and blend
    /// UV distortion texture indexes (-1 none).
    pub textures: [i32; 7],
    pub material_index: i32,
    /// (type 0 colour / 1 value, index) of a material file.
    pub material_textures: Vec<(i32, i32)>,
    pub material_uniforms: Vec<[f32; 4]>,
    pub material_gradients: Vec<Gradient>,
    pub blend: AlphaBlend,
    /// Linear sampling per texture slot.
    pub linear: [bool; 7],
    /// Clamped addressing per texture slot.
    pub clamp: [bool; 7],
    pub z_write: bool,
    pub z_test: bool,
    pub fade_in: Option<Fade>,
    /// (1 within the life, 2 after removal, fade).
    pub fade_out: Option<(i32, Fade)>,
    pub uvs: [Uv; 6],
    pub uv_distortion_intensity: f32,
    pub texture_blend: i32,
    pub blend_uv_distortion_intensity: f32,
    /// `BindType` of the colour to the parent (0 not bound, 1 at creation, 2 always).
    pub color_bind: i32,
    pub distortion: bool,
    pub distortion_intensity: f32,
    pub custom1: CustomData,
    pub custom2: CustomData,
    pub cutoff: Option<Cutoff>,
    pub falloff: Option<Falloff>,
    pub soft_particle: [f32; 3],
}
fn load_fade(r: &mut Reader) -> Result<Fade> {
    Ok(Fade { frames: r.f32()?, abc: r.f32s()? })
}
impl RendererCommon {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let mut c = RendererCommon { emissive_scaling: 1., textures: [-1; 7], uv_distortion_intensity: 1., texture_blend: -1, blend_uv_distortion_intensity: 1., z_test: true, ..Default::default() };
        if version < 3 {
            c.z_test = false;
            return Ok(c);
        }
        if version >= 15 {
            c.material = match r.i32()? {
                6 => Material::BackDistortion,
                7 => Material::Lighting,
                128 => Material::File,
                _ => Material::Default,
            };
            c.distortion = c.material == Material::BackDistortion;
            if matches!(c.material, Material::Default | Material::Lighting) {
                c.emissive_scaling = if version >= 1600 { r.f32()? } else { 1. };
            }
            if c.material != Material::File {
                c.textures[0] = r.i32()?;
                c.textures[1] = r.i32()?;
                if version >= 1600 {
                    for i in 2..7 {
                        c.textures[i] = r.i32()?;
                    }
                }
            } else {
                c.material_index = r.i32()?;
                let n = r.count(1 << 12)?;
                for _ in 0..n {
                    c.material_textures.push((r.i32()?, r.i32()?));
                }
                let n = r.count(1 << 12)?;
                for _ in 0..n {
                    c.material_uniforms.push(r.f32s()?);
                }
                if version >= VERSION_17_ALPHA4 {
                    let n = r.count(1 << 12)?;
                    for _ in 0..n {
                        c.material_gradients.push(Gradient::load(r)?);
                    }
                }
            }
        } else {
            c.textures[0] = r.i32()?;
        }
        c.blend = AlphaBlend::from(r.i32()?);
        c.linear[0] = r.i32()? == 1;
        c.clamp[0] = r.i32()? == 1;
        if version >= 15 {
            c.linear[1] = r.i32()? == 1;
            c.clamp[1] = r.i32()? == 1;
        } else {
            c.linear[1] = c.linear[0];
            c.clamp[1] = c.clamp[0];
        }
        for i in 2..7 {
            if version >= 1600 {
                c.linear[i] = r.i32()? == 1;
                c.clamp[i] = r.i32()? == 1;
            } else {
                c.linear[i] = c.linear[0];
                c.clamp[i] = c.clamp[0];
            }
        }
        if version >= 5 {
            c.z_test = r.i32()? != 0;
            c.z_write = r.i32()? != 0;
        }
        if r.i32()? != 0 {
            c.fade_in = Some(load_fade(r)?);
        }
        let fade_out = r.i32()?;
        if fade_out != 0 {
            c.fade_out = Some((fade_out, load_fade(r)?));
        }
        c.uvs[0] = Uv::load(r, version, 0)?;
        if version >= 1600 {
            c.uvs[1] = Uv::load(r, version, 1)?;
            c.uvs[2] = Uv::load(r, version, 2)?;
            c.uv_distortion_intensity = r.f32()?;
            c.uvs[3] = Uv::load(r, version, 3)?;
            c.texture_blend = r.i32()?;
            c.uvs[4] = Uv::load(r, version, 4)?;
            c.uvs[5] = Uv::load(r, version, 5)?;
            c.blend_uv_distortion_intensity = r.f32()?;
        }
        if version >= 10 {
            c.color_bind = r.i32()?;
        }
        if version >= 9 {
            if version < 15 {
                c.distortion = r.i32()? > 0;
                if c.distortion {
                    c.material = Material::BackDistortion;
                }
            }
            c.distortion_intensity = r.f32()?;
        }
        if version >= 15 {
            c.custom1 = CustomData::load(r, version)?;
            c.custom2 = CustomData::load(r, version)?;
        }
        Ok(c)
    }
    /// The per-node fields after the common block in EffectNode::LoadParameter:
    /// alpha cutoff, falloff and soft particle distances.
    pub fn load_tail(&mut self, r: &mut Reader, version: i32) -> Result<()> {
        if version >= VERSION_16_ALPHA1 {
            let enabled = if version >= VERSION_16_ALPHA6 { r.i32()? == 1 } else { true };
            if enabled {
                let cutoff = Cutoff::load(r, version)?;
                let active = !matches!(cutoff.kind, AlphaCutoff::Fixed { threshold, .. } if threshold == 0.) && !matches!(cutoff.kind, AlphaCutoff::None);
                self.cutoff = if active { Some(cutoff) } else { None };
            }
        }
        if version >= VERSION_16_ALPHA3 && r.i32()? == 1 {
            self.falloff = Some(Falloff { blend: r.i32()?, begin: Color::load(r)?, end: Color::load(r)?, pow: r.f32()? });
        }
        if version >= VERSION_16_ALPHA4 {
            self.soft_particle[0] = r.f32()?;
        }
        if version >= VERSION_16_ALPHA5 {
            self.soft_particle[1] = r.f32()?;
            self.soft_particle[2] = r.f32()?;
        }
        Ok(())
    }
}
