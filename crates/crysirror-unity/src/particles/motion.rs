// SPDX-License-Identifier: MPL-2.0
//! Convert the serialized lifetime-axis curves without averaging the curve or
//! the interval between two authored curves.
use super::*;
use anyhow::{Context, ensure};
use crysirror_vfx::{MotionField, MotionKey, MotionRange, MotionTrack};

fn track(curve: Option<&Fields>, scale: f32) -> Result<MotionTrack> {
    let Some(keys) = curve.and_then(|c| c.array("m_Curve")) else {
        return Ok(MotionTrack::Constant(scale));
    };
    if keys.is_empty() {
        return Ok(MotionTrack::Constant(scale));
    }
    ensure!(
        keys.len() <= 256,
        "particle lifetime curve exceeds 256 keys"
    );
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let Value::Struct(key) = key else {
            anyhow::bail!("invalid particle motion key");
        };
        let flags = key.int("weightedMode").unwrap_or(0);
        let tangent = |name| {
            let slope = f(key, name);
            slope.is_finite().then_some(slope * scale)
        };
        out.push(MotionKey {
            time: key.float("time").context("particle motion key time")? as f32,
            value: f(key, "value") * scale,
            incoming: tangent("inSlope"),
            outgoing: tangent("outSlope"),
            in_weight: if flags & 1 != 0 {
                f(key, "inWeight")
            } else {
                1. / 3.
            },
            out_weight: if flags & 2 != 0 {
                f(key, "outWeight")
            } else {
                1. / 3.
            },
        });
    }
    Ok(MotionTrack::Keys(out))
}

pub(super) fn axis(fields: &Fields, key: &str) -> Result<MotionRange> {
    let Some(m) = minmax(fields, key) else {
        return Ok(MotionRange {
            first: MotionTrack::Constant(0.),
            second: None,
        });
    };
    let scale = f(m.0, "scalar");
    let (first, second) = match m.state() {
        0 => (MotionTrack::Constant(scale), None),
        1 => (track(m.0.fields("maxCurve"), scale)?, None),
        2 => (
            track(m.0.fields("minCurve"), scale)?,
            Some(track(m.0.fields("maxCurve"), scale)?),
        ),
        3 => (
            MotionTrack::Constant(f(m.0, "minScalar")),
            Some(MotionTrack::Constant(scale)),
        ),
        state => anyhow::bail!("unsupported particle motion curve mode {state}"),
    };
    Ok(MotionRange { first, second })
}

pub(super) fn convert(
    fields: &Fields,
    shape_rotation: Quat,
    force: bool,
) -> Result<Option<Module>> {
    let axes = [axis(fields, "x")?, axis(fields, "y")?, axis(fields, "z")?];
    if axes
        .iter()
        .all(|a| a.first == MotionTrack::Constant(0.) && a.second.is_none())
    {
        return Ok(None);
    }
    let world = fields.int("inWorldSpace").unwrap_or(0) != 0;
    // The authored module's local axes are the GameObject axes. The VFX
    // emitter has the additional shape rotation and points along its local Y.
    let to_emitter =
        (shape_rotation * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)).inverse();
    let basis = [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| {
        let p = if world { axis } else { to_emitter * axis };
        [-p.x, p.y, p.z]
    });
    let field = std::sync::Arc::new(MotionField {
        space: if world {
            SimulationSpace::World
        } else {
            SimulationSpace::Local
        },
        axes,
        basis,
        randomize_each_tick: force && fields.bool("randomizePerFrame").unwrap_or(false),
    });
    Ok(Some(if force {
        Module::AccelerationOverLife { field }
    } else {
        Module::VelocityOverLife { field }
    }))
}
