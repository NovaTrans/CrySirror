// SPDX-License-Identifier: MPL-2.0
//! Translation, rotation and scaling parameters of a node
//! (Parameter/Translation.h, Rotation.h/.cpp, Scaling.h): loading,
//! per-instance initialization and evaluation over the instance's life.
use crate::curve::{EasingFloat, EasingVec3, FCurveScalar, FCurveVec3, InstanceEasing, middle_rate, v3};
use crate::math::Mat43;
use crate::reader::Reader;
use crate::value::{Rand, RandF, RandV3, RefMinMax, vec3};
use crate::version::*;
use anyhow::Result;
use glam::Vec3;

/// Dynamic equation evaluation (`ApplyEq`) for the instance being created.
pub trait Equations {
    /// The result of equation `index` for an original value of `count`
    /// components; None when there is no such equation.
    fn eval(&self, index: i32, original: [f32; 4], count: usize, rand: &mut Rand) -> Option<[f32; 4]>;
}
/// No dynamic equations.
pub struct NoEquations;
impl Equations for NoEquations {
    fn eval(&self, _: i32, _: [f32; 4], _: usize, _: &mut Rand) -> Option<[f32; 4]> {
        None
    }
}
pub fn apply_f(eq: &dyn Equations, index: i32, v: f32, rand: &mut Rand) -> f32 {
    if index < 0 {
        return v;
    }
    eq.eval(index, [v, 0., 0., 0.], 1, rand).map_or(v, |r| r[0])
}
pub fn apply_v3(eq: &dyn Equations, index: i32, v: Vec3, scale: [f32; 3], inv: [f32; 3], rand: &mut Rand) -> Vec3 {
    if index < 0 {
        return v;
    }
    let p = v * Vec3::from_array(inv);
    match eq.eval(index, [p.x, p.y, p.z, 0.], 3, rand) {
        Some(r) => Vec3::new(r[0], r[1], r[2]) * Vec3::from_array(scale),
        None => v,
    }
}
pub fn apply_rf(eq: &dyn Equations, r: RefMinMax, mut v: RandF, rand: &mut Rand) -> RandF {
    v.max = apply_f(eq, r.max, v.max, rand);
    v.min = apply_f(eq, r.min, v.min, rand);
    v
}
pub fn apply_ri(eq: &dyn Equations, r: RefMinMax, mut v: crate::value::RandI, rand: &mut Rand) -> crate::value::RandI {
    if r.max >= 0 {
        v.max = apply_f(eq, r.max, v.max as f32, rand) as i32;
    }
    if r.min >= 0 {
        v.min = apply_f(eq, r.min, v.min as f32, rand) as i32;
    }
    v
}
pub fn apply_rv3(eq: &dyn Equations, r: RefMinMax, mut v: RandV3, scale: [f32; 3], inv: [f32; 3], rand: &mut Rand) -> RandV3 {
    v.max = apply_v3(eq, r.max, v.max, scale, inv, rand);
    v.min = apply_v3(eq, r.min, v.min, scale, inv, rand);
    v
}

/// Factors relating stored parameters to dynamic equation values.
#[derive(Clone, Copy, Debug)]
pub struct DynamicFactor {
    pub tra: [f32; 3],
    pub tra_inv: [f32; 3],
    pub rot: [f32; 3],
    pub rot_inv: [f32; 3],
    pub scale: [f32; 3],
    pub scale_inv: [f32; 3],
}
impl Default for DynamicFactor {
    fn default() -> Self {
        Self { tra: [1.; 3], tra_inv: [1.; 3], rot: [1.; 3], rot_inv: [1.; 3], scale: [1.; 3], scale_inv: [1.; 3] }
    }
}

pub fn easing_init_f(e: &EasingFloat, eq: &dyn Equations, rand: &mut Rand) -> InstanceEasing<f32> {
    let s = apply_rf(eq, e.ref_start, e.start, rand);
    let en = apply_rf(eq, e.ref_end, e.end, rand);
    let mut i = InstanceEasing { start: s.value(rand), end: en.value(rand), ..Default::default() };
    if e.middle_enabled {
        i.middle = apply_rf(eq, e.ref_middle, e.middle, rand).value(rand);
        i.rate = middle_rate((i.middle - i.start).abs(), (i.end - i.middle).abs());
    }
    i
}
pub fn easing_init_v3(e: &EasingVec3, eq: &dyn Equations, scale: [f32; 3], inv: [f32; 3], rand: &mut Rand) -> InstanceEasing<Vec3> {
    let s = apply_rv3(eq, e.ref_start, e.start, scale, inv, rand);
    let en = apply_rv3(eq, e.ref_end, e.end, scale, inv, rand);
    let mut i = InstanceEasing {
        start: s.value_channels(e.channels, e.channel_count, rand),
        end: en.value_channels(e.channels, e.channel_count, rand),
        ..Default::default()
    };
    if e.middle_enabled {
        i.middle = apply_rv3(eq, e.ref_middle, e.middle, scale, inv, rand).value_channels(e.channels, e.channel_count, rand);
        i.rate = middle_rate((i.middle - i.start).length(), (i.end - i.middle).length());
    }
    i
}
/// Float easing block of rotation axes and single scaling (`LoadFloatEasing`).
fn load_float_easing(r: &mut Reader, version: i32) -> Result<EasingFloat> {
    if version >= VERSION_16_ALPHA9 {
        let size = r.count(1 << 20)?;
        EasingFloat::load(r, size, version, VERSION_16_ALPHA9, VERSION_16_ALPHA9)
    } else {
        EasingFloat::load(r, 28, version, VERSION_16_ALPHA9, VERSION_16_ALPHA9)
    }
}
fn load_vec3_easing(r: &mut Reader, version: i32) -> Result<EasingVec3> {
    let size = r.count(1 << 20)?;
    EasingVec3::load(r, size, version, 14, VERSION_16_ALPHA1)
}
/// Position/velocity/acceleration ranges with optional equation references.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pva {
    pub refs: [RefMinMax; 3],
    pub p: RandV3,
    pub v: RandV3,
    pub a: RandV3,
}
impl Pva {
    /// A size-prefixed block; before version 14 without the references.
    fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let size = r.count(1 << 20)?;
        let block = r.bytes(size)?;
        let mut b = Reader::new(block);
        let mut out = Pva::default();
        if version >= 14 {
            for rf in &mut out.refs {
                *rf = RefMinMax::load(&mut b)?;
            }
        }
        out.p = RandV3::load(&mut b)?;
        out.v = RandV3::load(&mut b)?;
        out.a = RandV3::load(&mut b)?;
        Ok(out)
    }
    fn scale(&mut self, k: f32) {
        self.p.scale(k);
        self.v.scale(k);
        self.a.scale(k);
    }
}
fn pva_at(p: Vec3, v: Vec3, a: Vec3, t: f32) -> Vec3 {
    p + v * t + a * (t * t * 0.5)
}

/// NURBS curves referenced by index (`.efkcurve`).
pub trait Curves {
    /// (length, point at t scaled by `scale`).
    fn curve(&self, index: i32) -> Option<&crate::nurbs::Curve>;
    /// The effect's coordinate system (`Effect::GetSetting`).
    fn left_handed(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, Default)]
pub enum Translation {
    #[default]
    None,
    Fixed { eq: i32, position: Vec3 },
    Pva(Pva),
    Easing(EasingVec3),
    FCurve(FCurveVec3),
    Nurbs { index: i32, scale: f32, speed: f32, loop_type: i32 },
    ViewOffset { distance: RandF },
}
#[derive(Clone, Copy, Debug, Default)]
pub struct TranslationState {
    pub location: Vec3,
    pub velocity: Vec3,
    pub acceleration: Vec3,
    pub easing: InstanceEasing<Vec3>,
    pub offset: Vec3,
    pub view_distance: f32,
    pub prev: Vec3,
}
impl Translation {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let kind = r.i32()?;
        Ok(match kind {
            0 => {
                let size = r.count(1 << 20)?;
                let mut b = Reader::new(r.bytes(size)?);
                if version >= 14 {
                    let eq = b.i32()?;
                    Translation::Fixed { eq, position: vec3(&mut b)? }
                } else {
                    let position = vec3(&mut b)?;
                    if position == Vec3::ZERO { Translation::None } else { Translation::Fixed { eq: -1, position } }
                }
            }
            1 => Translation::Pva(Pva::load(r, version)?),
            2 => Translation::Easing(load_vec3_easing(r, version)?),
            3 => {
                r.i32()?;
                Translation::FCurve(FCurveVec3::load(r, version, 15, 0.)?)
            }
            4 => Translation::Nurbs { index: r.i32()?, scale: r.f32()?, speed: r.f32()?, loop_type: r.i32()? },
            5 => Translation::ViewOffset { distance: RandF::load(r)? },
            _ => Translation::None,
        })
    }
    pub fn magnify(&mut self, k: f32, df: &mut DynamicFactor) {
        for v in &mut df.tra {
            *v *= k;
        }
        match self {
            Translation::Fixed { position, .. } => *position *= k,
            Translation::Pva(p) => p.scale(k),
            Translation::Easing(e) => {
                e.start.scale(k);
                e.end.scale(k);
            }
            Translation::FCurve(f) => f.magnify(k),
            _ => {}
        }
    }
    fn nurbs_point(&self, curves: &dyn Curves, living: f32, magnification: f32) -> Vec3 {
        let Translation::Nurbs { index, scale, speed, loop_type } = *self else { return Vec3::ZERO };
        let Some(curve) = curves.curve(index) else { return Vec3::ZERO };
        let mut t = 1. / (curve.length() * scale) * living * speed;
        if loop_type == 1 {
            t = t.min(1.);
        } else {
            t %= 1.;
        }
        curve.point(t, scale * magnification)
    }
    /// Initial state and position (`InitializeTranslationState`); returns
    /// (position, steering velocity).
    #[allow(clippy::too_many_arguments)]
    pub fn init(&self, s: &mut TranslationState, eq: &dyn Equations, curves: &dyn Curves, magnification: f32, living: f32, lived: f32, df: &DynamicFactor, rand: &mut Rand) -> (Vec3, Vec3) {
        let mut steering = Vec3::ZERO;
        let position = match self {
            Translation::None => Vec3::ZERO,
            Translation::Fixed { eq: i, position } => {
                s.location = apply_v3(eq, *i, *position, df.tra, df.tra_inv, rand);
                s.location
            }
            Translation::Pva(p) => {
                let l = apply_rv3(eq, p.refs[0], p.p, df.tra, df.tra_inv, rand);
                s.location = l.value(rand);
                let v = apply_rv3(eq, p.refs[1], p.v, df.tra, df.tra_inv, rand);
                s.velocity = v.value(rand);
                let a = apply_rv3(eq, p.refs[2], p.a, df.tra, df.tra_inv, rand);
                s.acceleration = a.value(rand);
                steering = s.velocity;
                s.location
            }
            Translation::Easing(e) => {
                s.easing = easing_init_v3(e, eq, df.tra, df.tra_inv, rand);
                s.easing.start
            }
            Translation::FCurve(f) => {
                s.offset = v3(f.offsets(rand));
                let p = s.offset + v3(f.values(living, lived));
                if curves.left_handed() { p * Vec3::new(1., 1., -1.) } else { p }
            }
            Translation::Nurbs { .. } => self.nurbs_point(curves, living, magnification),
            Translation::ViewOffset { distance } => {
                s.view_distance = distance.value(rand);
                Vec3::ZERO
            }
        };
        s.prev = position;
        (position, steering)
    }
    /// The position change since the last evaluation (`CalculateTranslationState`).
    #[allow(clippy::too_many_arguments)]
    pub fn update(&self, s: &mut TranslationState, eq: &dyn Equations, curves: &dyn Curves, magnification: f32, living: f32, lived: f32, df: &DynamicFactor, rand: &mut Rand) -> Vec3 {
        let position = match self {
            Translation::None => Vec3::ZERO,
            Translation::Fixed { eq: i, position } => {
                if *i >= 0 {
                    s.location = apply_v3(eq, *i, *position, df.tra, df.tra_inv, rand);
                }
                s.location
            }
            Translation::Pva(_) => pva_at(s.location, s.velocity, s.acceleration, living),
            Translation::Easing(e) => e.value(&s.easing, (living / lived).clamp(0., 1.)),
            Translation::FCurve(f) => {
                let p = v3(f.values(living, lived)) + s.offset;
                if curves.left_handed() { p * Vec3::new(1., 1., -1.) } else { p }
            }
            Translation::Nurbs { .. } => self.nurbs_point(curves, living, magnification),
            Translation::ViewOffset { .. } => return Vec3::ZERO,
        };
        let vel = position - s.prev;
        s.prev = position;
        vel
    }
}

#[derive(Clone, Debug, Default)]
pub enum Rotation {
    #[default]
    None,
    Fixed { eq: i32, angle: Vec3 },
    Pva(Pva),
    Easing(EasingVec3),
    AxisPva { axis: RandV3, rotation: RandF, velocity: RandF, acceleration: RandF },
    AxisEasing { axis: RandV3, easing: EasingFloat },
    FCurve(FCurveVec3),
    ToViewpoint,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct RotationState {
    pub angle: Vec3,
    pub velocity: Vec3,
    pub acceleration: Vec3,
    pub easing: InstanceEasing<Vec3>,
    pub axis: Vec3,
    pub axis_rotation: f32,
    pub axis_values: [f32; 3],
    pub axis_easing: InstanceEasing<f32>,
    pub offset: Vec3,
}
impl Rotation {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let kind = r.i32()?;
        Ok(match kind {
            0 => {
                let size = r.count(1 << 20)?;
                let mut b = Reader::new(r.bytes(size)?);
                let (eq, angle) = if version >= 14 { (b.i32()?, vec3(&mut b)?) } else { (-1, vec3(&mut b)?) };
                if eq < 0 && angle == Vec3::ZERO { Rotation::None } else { Rotation::Fixed { eq, angle } }
            }
            1 => Rotation::Pva(Pva::load(r, version)?),
            2 => Rotation::Easing(load_vec3_easing(r, version)?),
            3 => {
                let size = r.count(1 << 20)?;
                let mut b = Reader::new(r.bytes(size)?);
                Rotation::AxisPva { axis: RandV3::load(&mut b)?, rotation: RandF::load(&mut b)?, velocity: RandF::load(&mut b)?, acceleration: RandF::load(&mut b)? }
            }
            4 => {
                r.i32()?;
                let axis = RandV3::load(r)?;
                Rotation::AxisEasing { axis, easing: load_float_easing(r, version)? }
            }
            5 => {
                r.i32()?;
                Rotation::FCurve(FCurveVec3::load(r, version, 15, 0.)?)
            }
            6 => {
                let size = r.count(1 << 20)?;
                r.skip(size)?;
                Rotation::ToViewpoint
            }
            _ => Rotation::None,
        })
    }
    pub fn init(&self, s: &mut RotationState, eq: &dyn Equations, df: &DynamicFactor, rand: &mut Rand) {
        let unit_axis = |a: Vec3| if a.length() < 0.001 { Vec3::Y } else { a.normalize() };
        match self {
            Rotation::Fixed { eq: i, angle } => s.angle = apply_v3(eq, *i, *angle, df.rot, df.rot_inv, rand),
            Rotation::Pva(p) => {
                let l = apply_rv3(eq, p.refs[0], p.p, df.rot, df.rot_inv, rand);
                let v = apply_rv3(eq, p.refs[1], p.v, df.rot, df.rot_inv, rand);
                let a = apply_rv3(eq, p.refs[2], p.a, df.rot, df.rot_inv, rand);
                s.angle = l.value(rand);
                s.velocity = v.value(rand);
                s.acceleration = a.value(rand);
            }
            Rotation::Easing(e) => s.easing = easing_init_v3(e, eq, df.rot, df.rot_inv, rand),
            Rotation::AxisPva { axis, rotation, velocity, acceleration } => {
                s.axis_values = [rotation.value(rand), velocity.value(rand), acceleration.value(rand)];
                s.axis_rotation = s.axis_values[0];
                s.axis = unit_axis(axis.value(rand));
            }
            Rotation::AxisEasing { axis, easing } => {
                s.axis_easing.start = easing.start.value(rand);
                s.axis_easing.end = easing.end.value(rand);
                s.axis_rotation = s.axis_easing.start;
                s.axis = unit_axis(axis.value(rand));
            }
            Rotation::FCurve(f) => s.offset = v3(f.offsets(rand)),
            Rotation::None | Rotation::ToViewpoint => {}
        }
    }
    /// The local rotation matrix (`CalculateRotation`). `to_viewpoint`
    /// computes the RotateToViewpoint case from the parent.
    #[allow(clippy::too_many_arguments)]
    pub fn matrix(&self, s: &mut RotationState, eq: &dyn Equations, living: f32, lived: f32, df: &DynamicFactor, rand: &mut Rand, to_viewpoint: &dyn Fn() -> Mat43) -> Mat43 {
        let t = (living / lived).clamp(0., 1.);
        let angle = match self {
            Rotation::None => return Mat43::IDENTITY,
            Rotation::Fixed { eq: i, angle } => {
                if *i >= 0 {
                    s.angle = apply_v3(eq, *i, *angle, df.rot, df.rot_inv, rand);
                }
                s.angle
            }
            Rotation::Pva(_) => pva_at(s.angle, s.velocity, s.acceleration, living),
            Rotation::Easing(e) => e.value(&s.easing, t),
            Rotation::FCurve(f) => v3(f.values(living, lived)) + s.offset,
            Rotation::AxisPva { .. } => {
                s.axis_rotation = s.axis_values[0] + s.axis_values[1] * living + s.axis_values[2] * (living * living * 0.5);
                return Mat43::rotation_axis(s.axis, s.axis_rotation);
            }
            Rotation::AxisEasing { easing, .. } => {
                s.axis_rotation = easing.value(&s.axis_easing, t);
                return Mat43::rotation_axis(s.axis, s.axis_rotation);
            }
            Rotation::ToViewpoint => return to_viewpoint(),
        };
        Mat43::rotation_zxy(angle.z, angle.x, angle.y)
    }
}

#[derive(Clone, Debug, Default)]
pub enum Scaling {
    #[default]
    None,
    Fixed { eq: i32, scale: Vec3 },
    Pva(Pva),
    Easing(EasingVec3),
    SinglePva { p: RandF, v: RandF, a: RandF },
    SingleEasing(EasingFloat),
    FCurve(FCurveVec3),
    SingleFCurve(FCurveScalar),
}
#[derive(Clone, Copy, Debug, Default)]
pub struct ScalingState {
    pub scale: Vec3,
    pub velocity: Vec3,
    pub acceleration: Vec3,
    pub easing: InstanceEasing<Vec3>,
    pub single: [f32; 3],
    pub single_easing: InstanceEasing<f32>,
    pub offset: Vec3,
    pub single_offset: f32,
}
impl Scaling {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let kind = r.i32()?;
        Ok(match kind {
            0 => {
                let size = r.count(1 << 20)?;
                let mut b = Reader::new(r.bytes(size)?);
                let (eq, scale) = if version >= 14 { (b.i32()?, vec3(&mut b)?) } else { (-1, vec3(&mut b)?) };
                if eq < 0 && scale == Vec3::ONE { Scaling::None } else { Scaling::Fixed { eq, scale } }
            }
            1 => Scaling::Pva(Pva::load(r, version)?),
            2 => Scaling::Easing(load_vec3_easing(r, version)?),
            3 => {
                let size = r.count(1 << 20)?;
                let mut b = Reader::new(r.bytes(size)?);
                Scaling::SinglePva { p: RandF::load(&mut b)?, v: RandF::load(&mut b)?, a: RandF::load(&mut b)? }
            }
            4 => {
                let size = r.count(1 << 20)?;
                Scaling::SingleEasing(EasingFloat::load(r, size, version, VERSION_16_ALPHA9, VERSION_16_ALPHA9)?)
            }
            5 => {
                r.i32()?;
                Scaling::FCurve(FCurveVec3::load(r, version, 15, 1.)?)
            }
            6 => {
                r.i32()?;
                Scaling::SingleFCurve(FCurveScalar::load(r, version, 1600, 1.)?)
            }
            _ => Scaling::None,
        })
    }
    pub fn init(&self, s: &mut ScalingState, eq: &dyn Equations, df: &DynamicFactor, rand: &mut Rand) {
        match self {
            Scaling::Fixed { eq: i, scale } => s.scale = apply_v3(eq, *i, *scale, df.scale, df.scale_inv, rand),
            Scaling::Pva(p) => {
                let l = apply_rv3(eq, p.refs[0], p.p, df.scale, df.scale_inv, rand);
                let v = apply_rv3(eq, p.refs[1], p.v, df.scale, df.scale_inv, rand);
                let a = apply_rv3(eq, p.refs[2], p.a, df.scale, df.scale_inv, rand);
                s.scale = l.value(rand);
                s.velocity = v.value(rand);
                s.acceleration = a.value(rand);
            }
            Scaling::Easing(e) => s.easing = easing_init_v3(e, eq, df.scale, df.scale_inv, rand),
            Scaling::SinglePva { p, v, a } => s.single = [p.value(rand), v.value(rand), a.value(rand)],
            Scaling::SingleEasing(e) => s.single_easing = easing_init_f(e, eq, rand),
            Scaling::FCurve(f) => s.offset = v3(f.offsets(rand)),
            Scaling::SingleFCurve(f) => s.single_offset = f.channels[0].offset(rand),
            Scaling::None => {}
        }
    }
    pub fn value(&self, s: &mut ScalingState, eq: &dyn Equations, living: f32, lived: f32, df: &DynamicFactor, rand: &mut Rand) -> Vec3 {
        let t = (living / lived).clamp(0., 1.);
        match self {
            Scaling::None => Vec3::ONE,
            Scaling::Fixed { eq: i, scale } => {
                if *i >= 0 {
                    s.scale = apply_v3(eq, *i, *scale, df.scale, df.scale_inv, rand);
                }
                s.scale
            }
            Scaling::Pva(_) => pva_at(s.scale, s.velocity, s.acceleration, living),
            Scaling::Easing(e) => e.value(&s.easing, t),
            Scaling::SinglePva { .. } => Vec3::splat(s.single[0] + s.single[1] * living + s.single[2] * living * living * 0.5),
            Scaling::SingleEasing(e) => Vec3::splat(e.value(&s.single_easing, t)),
            Scaling::FCurve(f) => v3(f.values(living, lived)) + s.offset,
            Scaling::SingleFCurve(f) => Vec3::splat(f.values(living, lived)[0] + s.single_offset),
        }
    }
}
