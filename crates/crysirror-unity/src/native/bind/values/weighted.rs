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
    let u = crysirror_vfx::bezier_time_parameter(t, outgoing, 1. - incoming);
    let v = 1. - u;
    let dt = right.time - left.time;
    let p1 = left.value + outgoing * dt * left.out_tangent;
    let p2 = right.value - incoming * dt * right.in_tangent;
    v * v * v * left.value + 3. * v * v * u * p1 + 3. * v * u * u * p2 + u * u * u * right.value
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
    assert!((crysirror_vfx::bezier_time_parameter(0.5, 1., 0.) - 0.5).abs() < 1e-5);
}
