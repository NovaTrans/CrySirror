// SPDX-License-Identifier: MPL-2.0
//! The left-handed coordinate system (`Setting::SetCoordinateSystem(LH)`):
//! the load-time conversion of effect parameters (`EffectNodeImplemented::
//! LoadParameter`, `TranslationParameter::MakeLeftCoordinate`,
//! `RotationParameter::MakeCoordinateSystemLH`, `ParameterGenerationLocation::
//! MakeCoordinateSystemLH`, `KillRulesParameter::MakeCoordinateSystemLH`,
//! `EffectNodeRing` locations). The runtime branches live beside the code
//! they change (translation F-curves, force fields, model emitters, the
//! viewpoint rotation and the renderers).
use crate::effect::Effect;
use crate::node::{Kill, Kind, RingLocation};
use crate::spawn::Placement;
use crate::transform::{Rotation, Translation};
use crate::value::{RandF, RandV3};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CoordinateSystem {
    /// Right-handed, the effects' own system.
    #[default]
    Rh,
    Lh,
}

fn neg(r: &mut RandF) {
    r.max = -r.max;
    r.min = -r.min;
}
fn neg_z(r: &mut RandV3) {
    r.max.z = -r.max.z;
    r.min.z = -r.min.z;
}
fn neg_xy(r: &mut RandV3) {
    r.max.x = -r.max.x;
    r.min.x = -r.min.x;
    r.max.y = -r.max.y;
    r.min.y = -r.min.y;
}

impl Effect {
    /// Converts the loaded parameters to the left-handed system as the
    /// original does while loading. Easing middles and translation F-curves
    /// are left as the original leaves them (F-curve translation is negated
    /// at run time instead).
    pub fn make_left_handed(&mut self) {
        for n in self.nodes.iter_mut().filter(|n| !matches!(n.kind, Kind::Root)) {
            let df = &mut n.dynamic;
            df.tra[2] = -df.tra[2];
            df.rot[0] = -df.rot[0];
            df.rot[1] = -df.rot[1];
            for i in 0..3 {
                df.tra_inv[i] = 1. / df.tra[i];
                df.rot_inv[i] = 1. / df.rot[i];
            }
            match &mut n.translation {
                Translation::Fixed { position, .. } => position.z = -position.z,
                Translation::Pva(p) => {
                    neg_z(&mut p.p);
                    neg_z(&mut p.v);
                    neg_z(&mut p.a);
                }
                Translation::Easing(e) => {
                    neg_z(&mut e.start);
                    neg_z(&mut e.end);
                }
                _ => {}
            }
            match &mut n.rotation {
                Rotation::Fixed { angle, .. } => {
                    angle.x = -angle.x;
                    angle.y = -angle.y;
                }
                Rotation::Pva(p) => {
                    neg_xy(&mut p.p);
                    neg_xy(&mut p.v);
                    neg_xy(&mut p.a);
                }
                Rotation::Easing(e) => {
                    neg_xy(&mut e.start);
                    neg_xy(&mut e.end);
                }
                Rotation::AxisPva { axis, .. } => neg_z(axis),
                Rotation::AxisEasing { axis, .. } => neg_z(axis),
                Rotation::FCurve(f) => {
                    for c in &mut f.channels[..2] {
                        c.negate();
                    }
                }
                _ => {}
            }
            match &mut n.spawn.placement {
                Placement::Point(p) => neg_z(p),
                Placement::Line { start, end, .. } => {
                    neg_z(start);
                    neg_z(end);
                }
                // `AxisType` X = 0, Y = 1.
                Placement::Circle { axis, start, end, noise, radius, .. } if *axis <= 1 => {
                    neg(start);
                    neg(end);
                    neg(noise);
                    if *axis == 0 {
                        neg(radius);
                    }
                }
                Placement::Sphere { rotation_x, rotation_y, .. } => {
                    neg(rotation_x);
                    neg(rotation_y);
                }
                _ => {}
            }
            match &mut n.kill {
                Kill::Box { center, .. } | Kill::Sphere { center, .. } => center.z = -center.z,
                Kill::Plane { axis, .. } => axis.z = -axis.z,
                Kill::None => {}
            }
            if let Kind::Ring { outer, inner, .. } = &mut n.kind {
                for l in [outer, inner] {
                    match l {
                        RingLocation::Fixed(v) => v.y = -v.y,
                        RingLocation::Pva { p, v, a } => {
                            for r in [p, v, a] {
                                r.max.y = -r.max.y;
                                r.min.y = -r.min.y;
                            }
                        }
                        RingLocation::Easing(e) => {
                            for r in [&mut e.start, &mut e.end] {
                                r.max.y = -r.max.y;
                                r.min.y = -r.min.y;
                            }
                        }
                    }
                }
            }
        }
    }
}
