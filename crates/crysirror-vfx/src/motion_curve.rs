// SPDX-License-Identifier: MPL-2.0
//! Keyed velocity and force fields evaluated at each particle's age.
use anyhow::{Result, ensure};
use glam::{Mat3, Vec3};
use serde::{Deserialize, Serialize};

/// A scalar key. Slopes are derivatives with respect to time. A missing slope
/// makes that segment a step. Weights are fractions of the segment duration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionKey {
    pub time: f32,
    pub value: f32,
    pub incoming: Option<f32>,
    pub outgoing: Option<f32>,
    pub in_weight: f32,
    pub out_weight: f32,
}

/// A constant or a spline clamped to its first and last authored key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MotionTrack {
    Constant(f32),
    Keys(Vec<MotionKey>),
}

fn cubic(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let s = 1. - t;
    s * s * s * a + 3. * s * s * t * b + 3. * s * t * t * c + t * t * t * d
}

impl MotionTrack {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Constant(x) => ensure!(x.is_finite(), "nonfinite motion constant"),
            Self::Keys(keys) => {
                ensure!((1..=256).contains(&keys.len()), "motion track key budget");
                ensure!(
                    keys.iter().all(|k| k.time.is_finite()
                        && k.value.is_finite()
                        && k.incoming.is_none_or(f32::is_finite)
                        && k.outgoing.is_none_or(f32::is_finite)
                        && k.in_weight.is_finite()
                        && k.out_weight.is_finite()),
                    "invalid motion key"
                );
                ensure!(
                    keys.windows(2).all(|k| k[0].time < k[1].time),
                    "unordered motion keys"
                );
            }
        }
        Ok(())
    }

    pub fn sample(&self, t: f32) -> f32 {
        let keys = match self {
            Self::Constant(c) => return *c,
            Self::Keys(k) => k,
        };
        let i = keys.partition_point(|k| k.time <= t);
        let Some(a) = i.checked_sub(1).and_then(|i| keys.get(i)) else {
            return keys.first().map_or(0., |k| k.value);
        };
        let Some(b) = keys.get(i) else { return a.value };
        let (Some(outgoing), Some(incoming)) = (a.outgoing, b.incoming) else {
            return a.value;
        };
        let dt = b.time - a.time;
        let x = (t - a.time) / dt;
        let u = if a.out_weight == 1. / 3. && b.in_weight == 1. / 3. {
            x
        } else {
            bezier_time_parameter(x, a.out_weight, 1. - b.in_weight)
        };
        cubic(
            a.value,
            a.value + outgoing * dt * a.out_weight,
            b.value - incoming * dt * b.in_weight,
            b.value,
            u,
        )
    }
}

/// Optional second track. The same particle random sample selects a value
/// between the two tracks as it ages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionRange {
    pub first: MotionTrack,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<MotionTrack>,
}

impl MotionRange {
    pub(crate) fn validate(&self) -> Result<()> {
        self.first.validate()?;
        if let Some(other) = &self.second {
            other.validate()?;
        }
        Ok(())
    }

    pub fn sample(&self, t: f32, seed: u32, particle: u64, stream: u32) -> f32 {
        let a = self.first.sample(t);
        self.second.as_ref().map_or(a, |other| {
            let r = crate::random_f32(seed, particle, stream);
            a + (other.sample(t) - a) * r
        })
    }
}

/// Three independent source-axis tracks and their basis in simulation space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionField {
    pub space: crate::SimulationSpace,
    pub axes: [MotionRange; 3],
    pub basis: [[f32; 3]; 3],
    #[serde(default)]
    pub randomize_each_tick: bool,
}

impl MotionField {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.basis.iter().flatten().all(|x| x.is_finite()),
            "nonfinite motion basis"
        );
        for range in &self.axes {
            range.validate()?;
        }
        Ok(())
    }

    pub fn sample(&self, t: f32, seed: u32, particle: u64, tick_time: f32) -> Vec3 {
        let seed = if self.randomize_each_tick {
            seed ^ tick_time.to_bits()
        } else {
            seed
        };
        let components =
            std::array::from_fn(|axis| self.axes[axis].sample(t, seed, particle, 40 + axis as u32));
        Mat3::from_cols_array_2d(&self.basis) * Vec3::from_array(components)
    }
}

/// Invert cubic Bezier time handles, including a folded time curve.
pub fn bezier_time_parameter(t: f32, x1: f32, x2: f32) -> f32 {
    if t == 0. || t == 1. {
        return t;
    }
    let (t, x1, x2) = (t as f64, x1 as f64, x2 as f64);
    // Split at derivative roots when authored weights fold the time curve.
    // Unity's first cubic candidate is the largest root within [0,1].
    let a = 1. + 3. * (x1 - x2);
    let b = 3. * (x2 - 2. * x1);
    let c = 3. * x1;
    let x = |u: f64| ((a * u + b) * u + c) * u;
    let mut cuts = [0., 1., 1., 1.];
    let disc = b * b - 3. * a * c;
    if a.abs() <= 1e-12 {
        if b.abs() > 1e-12 {
            cuts[1] = (-c / (2. * b)).clamp(0., 1.);
        }
    } else if disc > 0. {
        cuts[1] = ((-b - disc.sqrt()) / (3. * a)).clamp(0., 1.);
        cuts[2] = ((-b + disc.sqrt()) / (3. * a)).clamp(0., 1.);
    }
    cuts.sort_by(f64::total_cmp);
    for segment in cuts.windows(2).rev() {
        let (mut lo, mut hi) = (segment[0], segment[1]);
        let (start, end) = (x(lo), x(hi));
        if lo == hi || t < start.min(end) || t > start.max(end) {
            continue;
        }
        for _ in 0..30 {
            let mid = (hi + lo) * 0.5;
            if (x(mid) < t) == (end > start) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return ((lo + hi) * 0.5) as f32;
    }
    if t < 0.5 { 0. } else { 1. }
}
