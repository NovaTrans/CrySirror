// SPDX-License-Identifier: MPL-2.0
//! BCAS20097 player ground-contact mask: target names mapped to animated rig
//! joints by 0x466314, contact radii and atlas rectangles in 0x687e10.
pub(crate) const JOINTS: [&str; 14] = ["l_ankle","l_knee","r_ankle","r_knee","pelvis","spined","l_elbow","l_shoulder","r_elbow","r_shoulder","l_palm","r_palm","spineb","headb"];
pub(crate) struct Probe {
    pub joints: [usize; 2], pub lerp: f32, pub radius: f32, pub slot: usize,
    pub uv: &'static [[f32; 4]],
}
pub(crate) const PROBES: [Probe;18] = [
    Probe { joints: [0, 1], lerp: 0.1, radius: 0.12, slot: 0, uv: &[[0.48, 0.0, 1.0, 0.1]] },
    Probe { joints: [2, 3], lerp: 0.1, radius: 0.12, slot: 0, uv: &[[0.0, 0.0, 0.5, 0.1]] },
    Probe { joints: [0, 1], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.48, 0.1, 1.0, 0.15]] },
    Probe { joints: [2, 3], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.0, 0.1, 0.5, 0.15]] },
    Probe { joints: [1, 1], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.48, 0.15, 1.0, 0.33]] },
    Probe { joints: [3, 3], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.0, 0.15, 0.5, 0.33]] },
    Probe { joints: [1, 4], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.48, 0.33, 1.0, 0.4]] },
    Probe { joints: [3, 4], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.0, 0.33, 0.5, 0.4]] },
    Probe { joints: [4, 4], lerp: 0.5, radius: 0.15, slot: 0, uv: &[[0.0, 0.4, 1.0, 0.52]] },
    Probe { joints: [6, 6], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.1, 0.8, 0.5, 0.94]] },
    Probe { joints: [8, 8], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.48, 0.8, 0.9, 0.94]] },
    Probe { joints: [7, 7], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.55, 0.72, 0.71, 0.81], [0.75, 0.7, 0.91, 0.82], [0.17, 0.94, 0.4, 1.0]] },
    Probe { joints: [9, 9], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.1, 0.72, 0.23, 0.81], [0.31, 0.7, 0.45, 0.82], [0.62, 0.94, 0.81, 1.0]] },
    Probe { joints: [5, 5], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.25, 0.65, 0.7, 0.82]] },
    Probe { joints: [4, 12], lerp: 0.5, radius: 0.06, slot: 0, uv: &[[0.3, 0.55, 0.65, 0.65]] },
    Probe { joints: [5, 5], lerp: 0.5, radius: 0.2, slot: 0, uv: &[[0.0, 0.65, 0.26, 0.82], [0.7, 0.65, 1.0, 0.82]] },
    Probe { joints: [12, 12], lerp: 0.5, radius: 0.1, slot: 0, uv: &[[0.0, 0.5, 0.26, 0.68], [0.65, 0.5, 1.0, 0.68]] },
    Probe { joints: [13, 13], lerp: 0.5, radius: 0.15, slot: 1, uv: &[[0.0, 0.0, 1.0, 1.0]] },
];
