// SPDX-License-Identifier: MPL-2.0
//! Local force fields of a node (ForceField/ForceFields.cpp): loading and
//! the per-instance velocity integration. Effects use the right-handed
//! coordinate system, so the left-handed Z flips do not apply.
use crate::math::Mat43;
use crate::reader::Reader;
use crate::version::VERSION_16_ALPHA2;
use crate::noise::Turbulence;
use anyhow::{Result, bail, ensure};
use glam::Vec3;

#[derive(Clone, Debug)]
pub enum Field {
    Force { power: f32, gravitation: bool },
    Wind { power: f32 },
    /// `kind` 0 constant angle, 1 constant speed.
    Vortex { power: f32, kind: i32 },
    /// Simple (light curl noise) or complicated (curl noise) turbulence.
    Turbulence { noise: std::sync::Arc<Turbulence>, power: f32 },
    Drag { power: f32 },
    Gravity(Vec3),
    Attractive { force: f32, control: f32, min_range: f32, max_range: f32 },
}
#[derive(Clone, Debug)]
pub enum Falloff {
    Sphere,
    Tube { radius_power: f32, max_radius: f32, min_radius: f32 },
    Cone { angle_power: f32, max_angle: f32, min_angle: f32 },
}
#[derive(Clone, Debug)]
pub struct Element {
    pub field: Field,
    pub position: Vec3,
    /// Field rotation and its inverse when rotated.
    pub rotation: Option<(Mat43, Mat43)>,
    /// (power, max distance, min distance) and shape.
    pub falloff: Option<([f32; 3], Falloff)>,
}
impl Element {
    pub fn is_global(&self) -> bool {
        matches!(self.field, Field::Gravity(_) | Field::Attractive { .. })
    }
}
#[derive(Clone, Debug, Default)]
pub struct LocalForceFields {
    pub elements: Vec<Option<Element>>,
}
impl LocalForceFields {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let count = r.count(4)?;
        let mut elements = Vec::with_capacity(4);
        for _ in 0..count {
            elements.push(load_element(r, version)?);
        }
        elements.resize(4, None);
        Ok(Self { elements })
    }
    pub fn has_value(&self) -> bool {
        self.elements.iter().any(Option::is_some)
    }
    pub fn global_enabled(&self) -> bool {
        self.elements.iter().flatten().any(Element::is_global)
    }
    /// Pre-1.6 gravity/attraction in slot 3 (`Maintain…Compatibility`).
    pub fn set_legacy(&mut self, field: Field) {
        self.elements[3] = Some(Element { field, position: Vec3::ZERO, rotation: None, falloff: None });
    }
}
fn load_element(r: &mut Reader, version: i32) -> Result<Option<Element>> {
    let kind = r.i32()?;
    let mut power = 1f32;
    let mut position = Vec3::ZERO;
    let mut rotation = None;
    if version >= 1600 {
        power = r.f32()?;
        position = Vec3::from_array(r.f32s::<3>()?);
        let rot = Vec3::from_array(r.f32s::<3>()?);
        if rot != Vec3::ZERO {
            let m = Mat43::rotation_zxy(rot.z, rot.x, rot.y);
            // A rotation's inverse is its transpose.
            let mut inv = Mat43::IDENTITY;
            for i in 0..3 {
                for j in 0..3 {
                    inv.m[i][j] = m.m[j][i];
                }
            }
            rotation = Some((m, inv));
        }
    }
    // LocalForceFieldType: 1 turbulence, 2 force, 3 wind, 4 vortex, 7 drag,
    // 8 gravity, 9 attraction.
    let field = match kind {
        2 => {
            let gravitation = r.i32()? > 0;
            Some(Field::Force { power: power / 60., gravitation })
        }
        3 => Some(Field::Wind { power: power / 60. }),
        4 => {
            if version < VERSION_16_ALPHA2 {
                power /= 5.;
            }
            power /= 12.;
            let kind = if version < VERSION_16_ALPHA2 { 1 } else { r.i32()? };
            Some(Field::Vortex { power, kind })
        }
        1 => {
            let kind = if version < VERSION_16_ALPHA2 { 1 } else { r.i32()? };
            let seed = r.i32()?;
            let scale = r.f32()?;
            let mut strength = if version < VERSION_16_ALPHA2 { r.f32()? * 10. } else { power };
            let octave = r.i32()?;
            strength /= 10.;
            let noise = match kind {
                0 => Turbulence::light(seed, 1. / scale, octave),
                1 => Turbulence::curl(seed, 1. / scale, octave),
                _ => bail!("turbulence type {kind} is not defined"),
            };
            Some(Field::Turbulence { noise: std::sync::Arc::new(noise), power: strength })
        }
        7 => Some(Field::Drag { power: power / 60. }),
        8 => Some(Field::Gravity(Vec3::from_array(r.f32s::<3>()?))),
        9 => Some(Field::Attractive { force: power, control: r.f32()?, min_range: r.f32()?, max_range: r.f32()? }),
        _ => None,
    };
    let mut falloff = None;
    if version >= 1600 {
        let ff = r.i32()?;
        if ff != 0 {
            let common = r.f32s::<3>()?;
            let shape = match ff {
                1 => Falloff::Sphere,
                2 => Falloff::Tube { radius_power: r.f32()?, max_radius: r.f32()?, min_radius: r.f32()? },
                3 => Falloff::Cone { angle_power: r.f32()?, max_angle: r.f32()?, min_angle: r.f32()? },
                _ => {
                    ensure!(false, "force field falloff type {ff}");
                    unreachable!()
                }
            };
            falloff = Some((common, shape));
        }
    } else {
        rotation = None;
    }
    Ok(field.map(|field| Element { field, position, rotation, falloff }))
}

/// `ForceFieldCommonParameter`.
struct Common {
    position: Vec3,
    previous_velocity: Vec3,
    previous_sum_velocity: Vec3,
    center: Vec3,
    target: Vec3,
    delta: f32,
}

fn falloff_power(power: f32, c: &Common, common: [f32; 3], shape: &Falloff) -> f32 {
    let [fpower, max_distance, min_distance] = common;
    let local = c.position - c.center;
    let distance = local.length();
    if distance > max_distance || distance < min_distance {
        return 0.;
    }
    let tube = Vec3::new(local.x, 0., local.z).length();
    let deg = match *shape {
        Falloff::Sphere => (distance - min_distance + 1.).powf(fpower),
        Falloff::Tube { radius_power, max_radius, min_radius } => {
            if tube > max_radius || tube < min_radius {
                return 0.;
            }
            (distance + 1.).powf(fpower) * (tube - min_radius + 1.).powf(radius_power)
        }
        Falloff::Cone { angle_power, max_angle, min_angle } => {
            let angle = (std::f32::consts::FRAC_PI_2 - local.y.atan2(tube)).abs();
            if angle > max_angle || angle < min_angle {
                return 0.;
            }
            let deg = (distance + 1.).powf(fpower) * ((angle - min_angle) / (max_angle - min_angle + 0.000001) + 1.).powf(angle_power);
            return power / deg;
        }
    };
    if deg == 0. { power } else { power / deg }
}

fn acceleration(field: &Field, c: &Common) -> Vec3 {
    match field {
        Field::Force { power, gravitation } => {
            let local = c.position - c.center;
            let distance = local.length() + 0.0000001;
            let dir = local / distance;
            if *gravitation { dir * *power / distance } else { dir * *power * c.delta }
        }
        Field::Wind { power } => Vec3::Y * *power * c.delta,
        Field::Vortex { power, kind } => {
            let eps = 0.0000001;
            let mut local = c.position - c.center;
            local.y = 0.;
            let distance = local.length();
            if distance < eps || power.abs() < eps {
                return Vec3::ZERO;
            }
            local /= distance;
            let front = Vec3::Y.cross(local);
            let direction = if *power < 0. { -1. } else { 1. };
            let mut p = *power;
            if *kind == 0 {
                p *= distance;
            }
            let xlen = p / distance * (p / 2.);
            let flen = (p * p - xlen * xlen).sqrt();
            ((front * flen - local * xlen) * direction - c.previous_velocity) * c.delta
        }
        Field::Turbulence { noise, power } => {
            let local = c.position - c.center;
            let vel = match &**noise {
                Turbulence::Curl { .. } => noise.get(local) * *power,
                Turbulence::Light { .. } => noise.get(local) * *power * 4.,
            };
            vel - c.previous_velocity
        }
        Field::Drag { power } => -c.previous_sum_velocity * *power * c.delta,
        Field::Gravity(g) => *g * c.delta,
        Field::Attractive { force, control, min_range, max_range } => {
            let diff = c.target - c.position;
            let distance = diff.length();
            if distance <= 0. || c.delta <= 0. {
                return Vec3::ZERO;
            }
            let dir = diff / distance;
            let mut f = *force;
            if *min_range > 0. || *max_range > 0. {
                if distance >= *max_range {
                    f = 0.;
                } else if distance > *min_range {
                    f *= 1. - (distance - min_range) / (max_range - min_range);
                }
            }
            let mut vel = c.previous_velocity + dir * f * c.delta;
            let speed = vel.length() + 0.0001;
            let current = vel / speed;
            vel = (dir * *control + current * (1. - control)) * speed;
            vel - c.previous_velocity
        }
    }
}

/// `LocalForceFieldInstance`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ForceFieldState {
    pub velocities: [Vec3; 4],
    pub velocity_sum: Vec3,
    pub global_velocity_sum: Vec3,
    pub global_modify_location: Vec3,
    pub external_velocity: Vec3,
}
impl ForceFieldState {
    /// `left_handed`: the effect's system; the field works in its own
    /// right-handed space.
    #[allow(clippy::too_many_arguments)]
    fn step(&mut self, fields: &LocalForceFields, global: bool, location: Vec3, magnification: f32, target: Vec3, delta: f32, left_handed: bool) {
        let flip = |v: Vec3| if left_handed { Vec3::new(v.x, v.y, -v.z) } else { v };
        for (i, e) in fields.elements.iter().enumerate() {
            let Some(e) = e else { continue };
            if e.is_global() != global {
                continue;
            }
            let previous_sum = if global { self.global_velocity_sum } else { self.velocity_sum + self.external_velocity / delta };
            let mut c = Common {
                position: location / magnification,
                previous_velocity: self.velocities[i] / magnification,
                previous_sum_velocity: previous_sum / magnification,
                center: e.position,
                target: target / magnification,
                delta,
            };
            c.position = flip(c.position);
            c.previous_velocity = flip(c.previous_velocity);
            c.previous_sum_velocity = flip(c.previous_sum_velocity);
            if global {
                c.target = flip(c.target);
            }
            if let Some((_, inv)) = &e.rotation {
                c.previous_sum_velocity = inv.transform_vector(c.previous_sum_velocity);
                c.previous_velocity = inv.transform_vector(c.previous_velocity);
                c.position = inv.transform_vector(c.position);
                if global {
                    c.target = inv.transform_vector(c.target);
                }
            }
            let mut acc = acceleration(&e.field, &c) * magnification;
            if let Some((common, shape)) = &e.falloff {
                acc *= falloff_power(1., &c, *common, shape);
            }
            if let Some((rot, _)) = &e.rotation {
                acc = rot.transform_vector(acc);
            }
            self.velocities[i] += flip(acc);
        }
    }
    /// Local fields (`Update`): the position change this frame.
    pub fn update(&mut self, fields: &LocalForceFields, location: Vec3, magnification: f32, delta: f32, left_handed: bool) -> Vec3 {
        if delta == 0. {
            return Vec3::ZERO;
        }
        self.step(fields, false, location, magnification, Vec3::ZERO, delta, left_handed);
        self.velocity_sum = Vec3::ZERO;
        for (i, e) in fields.elements.iter().enumerate() {
            // Slots without a field keep zero velocity.
            if !e.as_ref().is_some_and(Element::is_global) {
                self.velocity_sum += self.velocities[i];
            }
        }
        self.velocity_sum * delta
    }
    /// Global fields (`UpdateGlobal`): accumulates `global_modify_location`.
    pub fn update_global(&mut self, fields: &LocalForceFields, location: Vec3, magnification: f32, target: Vec3, delta: f32, left_handed: bool) {
        if delta == 0. {
            return;
        }
        self.step(fields, true, location, magnification, target, delta, left_handed);
        self.global_velocity_sum = Vec3::ZERO;
        for (i, e) in fields.elements.iter().enumerate() {
            if e.as_ref().is_some_and(Element::is_global) {
                self.global_velocity_sum += self.velocities[i];
            }
        }
        self.global_modify_location += self.global_velocity_sum * delta;
    }
}
