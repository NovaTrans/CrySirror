// SPDX-License-Identifier: MPL-2.0
use super::Key;

// KKS UnityPlayer BezierInterpolate<float> (RVA 0x7514d0) first inverts
// the Bezier time handles. The value handles use the same widths.
pub(super) fn sample(left: Key, right: Key, t: f32) -> f32 {
    let outgoing = if left.mode & 2 != 0 {
        left.out_weight
    } else {
        1. / 3.
    };
    let incoming = if right.mode & 1 != 0 {
        right.in_weight
    } else {
        1. / 3.
    };
    let u = parameter(t, outgoing, 1. - incoming);
    let v = 1. - u;
    let dt = right.time - left.time;
    let p1 = left.value + outgoing * dt * left.out_tangent;
    let p2 = right.value - incoming * dt * right.in_tangent;
    v * v * v * left.value + 3. * v * v * u * p1 + 3. * v * u * u * p2 + u * u * u * right.value
}

fn parameter(t: f32, x1: f32, x2: f32) -> f32 {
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

#[test]
fn weights_change_time_and_value_and_handle_flat_derivative() {
    let left = Key {
        mode: 2,
        out_weight: 1.,
        out_tangent: 3.,
        ..Default::default()
    };
    let right = Key {
        time: 2.,
        value: 4.,
        mode: 1,
        in_weight: 0.,
        ..Default::default()
    };
    // At u=0.5, x=7/8 and (0,6,4,4) evaluates to 4.25.
    assert!((sample(left, right, 0.875) - 4.25).abs() < 1e-5);
    assert!((parameter(0.5, 1., 0.) - 0.5).abs() < 1e-5);
}
