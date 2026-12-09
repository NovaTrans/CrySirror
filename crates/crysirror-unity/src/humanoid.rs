// SPDX-License-Identifier: MPL-2.0
//! The Unity humanoid model: bones, muscles, their degrees of freedom,
//! default muscle limits, required bones, parents and default masses.
//!
//! Recovered from the Windows players of Unity 2017.4, 2018.2 and 2019.4
//! (the `HumanTrait` internal calls and the static tables they read, which
//! are identical in the three players). Bones use the native order: 25 body
//! bones (UpperChest at 9), then 15 left and 15 right finger bones; the
//! managed `HumanBodyBones` order differs and is mapped with `from_mono` /
//! `to_mono`. Muscles: 55 body, then 20 left and 20 right finger muscles.

pub const BONES: usize = 55;
pub const MUSCLES: usize = 95;
pub const REQUIRED_BONES: usize = 15;

const BODY_BONES: [&str; 25] = [
    "Hips", "LeftUpperLeg", "RightUpperLeg", "LeftLowerLeg", "RightLowerLeg", "LeftFoot", "RightFoot", "Spine", "Chest",
    "UpperChest", "Neck", "Head", "LeftShoulder", "RightShoulder", "LeftUpperArm", "RightUpperArm", "LeftLowerArm",
    "RightLowerArm", "LeftHand", "RightHand", "LeftToes", "RightToes", "LeftEye", "RightEye", "Jaw",
];

const BODY_MUSCLES: [&str; 55] = [
    "Spine Front-Back", "Spine Left-Right", "Spine Twist Left-Right", "Chest Front-Back", "Chest Left-Right",
    "Chest Twist Left-Right", "UpperChest Front-Back", "UpperChest Left-Right", "UpperChest Twist Left-Right",
    "Neck Nod Down-Up", "Neck Tilt Left-Right", "Neck Turn Left-Right", "Head Nod Down-Up", "Head Tilt Left-Right",
    "Head Turn Left-Right", "Left Eye Down-Up", "Left Eye In-Out", "Right Eye Down-Up", "Right Eye In-Out", "Jaw Close",
    "Jaw Left-Right", "Left Upper Leg Front-Back", "Left Upper Leg In-Out", "Left Upper Leg Twist In-Out",
    "Left Lower Leg Stretch", "Left Lower Leg Twist In-Out", "Left Foot Up-Down", "Left Foot Twist In-Out",
    "Left Toes Up-Down", "Right Upper Leg Front-Back", "Right Upper Leg In-Out", "Right Upper Leg Twist In-Out",
    "Right Lower Leg Stretch", "Right Lower Leg Twist In-Out", "Right Foot Up-Down", "Right Foot Twist In-Out",
    "Right Toes Up-Down", "Left Shoulder Down-Up", "Left Shoulder Front-Back", "Left Arm Down-Up", "Left Arm Front-Back",
    "Left Arm Twist In-Out", "Left Forearm Stretch", "Left Forearm Twist In-Out", "Left Hand Down-Up", "Left Hand In-Out",
    "Right Shoulder Down-Up", "Right Shoulder Front-Back", "Right Arm Down-Up", "Right Arm Front-Back",
    "Right Arm Twist In-Out", "Right Forearm Stretch", "Right Forearm Twist In-Out", "Right Hand Down-Up",
    "Right Hand In-Out",
];

const FINGERS: [&str; 5] = ["Thumb", "Index", "Middle", "Ring", "Little"];
const PHALANGES: [&str; 3] = ["Proximal", "Intermediate", "Distal"];
const FINGER_DOFS: [&str; 4] = ["1 Stretched", "Spread", "2 Stretched", "3 Stretched"];

/// Body muscle of (bone, dof), stored as `[3 * bone + 2 - dof]`.
#[rustfmt::skip]
const BODY_DOF: [i8; 75] = [
    -1, -1, -1, 21, 22, 23, 29, 30, 31, 24, -1, 25, 32, -1, 33, 26, 27, -1, 34, 35, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
    12, 13, 14, 37, 38, -1, 46, 47, -1, 39, 40, 41, 48, 49, 50, 42, -1, 43, 51, -1, 52, 44, 45, -1, 53, 54, -1, 28, -1, -1,
    36, -1, -1, 15, 16, -1, 17, 18, -1, 19, 20, -1,
];
/// Finger muscle (within one finger) of (phalanx, dof), `[3 * phalanx + 2 - dof]`.
const FINGER_DOF: [i8; 9] = [0, 1, -1, 2, -1, -1, 3, -1, -1];
#[rustfmt::skip]
const BODY_MUSCLE_BONE: [u8; 55] = [
    7, 7, 7, 8, 8, 8, 9, 9, 9, 10, 10, 10, 11, 11, 11, 22, 22, 23, 23, 24, 24, 1, 1, 1, 3, 3, 5, 5, 20, 2, 2, 2, 4, 4, 6, 6, 21,
    12, 12, 14, 14, 14, 16, 16, 18, 18, 13, 13, 15, 15, 15, 17, 17, 19, 19,
];
const FINGER_MUSCLE_BONE: [u8; 20] = [0, 0, 1, 2, 3, 3, 4, 5, 6, 6, 7, 8, 9, 9, 10, 11, 12, 12, 13, 14];
const REQUIRED: [bool; 25] = [
    true, true, true, true, true, true, true, true, false, false, false, true, false, false, true, true, true, true, true, true,
    false, false, false, false, false,
];
#[rustfmt::skip]
const PARENT: [i8; 55] = [
    -1, 0, 0, 1, 2, 3, 4, 0, 7, 8, 9, 10, 9, 9, 12, 13, 14, 15, 16, 17, 5, 6, 11, 11, 11, 18, 25, 26, 18, 28, 29, 18, 31, 32,
    18, 34, 35, 18, 37, 38, 19, 40, 41, 19, 43, 44, 19, 46, 47, 19, 49, 50, 19, 52, 53,
];
/// Default limits in degrees per bone: (min xyz, max xyz).
#[rustfmt::skip]
const BODY_LIMITS: [([f32; 3], [f32; 3]); 25] = [
    ([-40.0, -40.0, -40.0], [40.0, 40.0, 40.0]), ([-60.0, -60.0, -90.0], [60.0, 60.0, 50.0]),
    ([-60.0, -60.0, -90.0], [60.0, 60.0, 50.0]), ([-90.0, 0.0, -80.0], [90.0, 0.0, 80.0]),
    ([-90.0, 0.0, -80.0], [90.0, 0.0, 80.0]), ([0.0, -30.0, -50.0], [0.0, 30.0, 50.0]),
    ([0.0, -30.0, -50.0], [0.0, 30.0, 50.0]), ([-40.0, -40.0, -40.0], [40.0, 40.0, 40.0]),
    ([-40.0, -40.0, -40.0], [40.0, 40.0, 40.0]), ([-20.0, -20.0, -20.0], [20.0, 20.0, 20.0]),
    ([-40.0, -40.0, -40.0], [40.0, 40.0, 40.0]), ([-40.0, -40.0, -40.0], [40.0, 40.0, 40.0]),
    ([0.0, -15.0, -15.0], [0.0, 15.0, 30.0]), ([0.0, -15.0, -15.0], [0.0, 15.0, 30.0]),
    ([-90.0, -100.0, -60.0], [90.0, 100.0, 100.0]), ([-90.0, -100.0, -60.0], [90.0, 100.0, 100.0]),
    ([-90.0, 0.0, -80.0], [90.0, 0.0, 80.0]), ([-90.0, 0.0, -80.0], [90.0, 0.0, 80.0]),
    ([0.0, -40.0, -80.0], [0.0, 40.0, 80.0]), ([0.0, -40.0, -80.0], [0.0, 40.0, 80.0]),
    ([0.0, 0.0, -50.0], [0.0, 0.0, 50.0]), ([0.0, 0.0, -50.0], [0.0, 0.0, 50.0]),
    ([0.0, -20.0, -10.0], [0.0, 20.0, 15.0]), ([0.0, -20.0, -10.0], [0.0, 20.0, 15.0]),
    ([0.0, -10.0, -10.0], [0.0, 10.0, 10.0]),
];
/// Finger bone limits for one hand (finger × 3 + phalanx).
#[rustfmt::skip]
const FINGER_LIMITS: [([f32; 3], [f32; 3]); 15] = [
    ([0.0, -25.0, -20.0], [0.0, 25.0, 20.0]), ([0.0, 0.0, -40.0], [0.0, 0.0, 35.0]), ([0.0, 0.0, -40.0], [0.0, 0.0, 35.0]),
    ([0.0, -20.0, -50.0], [0.0, 20.0, 50.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]),
    ([0.0, -7.5, -50.0], [0.0, 7.5, 50.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]),
    ([0.0, -7.5, -50.0], [0.0, 7.5, 50.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]),
    ([0.0, -20.0, -50.0], [0.0, 20.0, 50.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]), ([0.0, 0.0, -45.0], [0.0, 0.0, 45.0]),
];
/// Own mass per body bone; a bone's default hierarchy mass adds its children.
const BODY_MASS: [f32; 25] = [
    12.0, 10.0, 10.0, 4.0, 4.0, 0.8, 0.8, 2.5, 12.0, 12.0, 1.0, 4.0, 0.5, 0.5, 2.0, 2.0, 1.5, 1.5, 0.5, 0.5, 0.2, 0.2, 0.0, 0.0,
    0.0,
];
/// Mass children per body bone (2019.4 player).
const BODY_CHILDREN: [&[usize]; 25] = [
    &[1, 2, 7], &[3], &[4], &[5], &[6], &[20], &[21], &[8], &[9], &[10, 12, 13], &[11], &[22, 23, 24], &[14], &[15],
    &[16], &[17], &[18], &[19], &[], &[], &[], &[], &[], &[], &[],
];

/// Native bone index of a `HumanBodyBones` value.
pub fn from_mono(bone: i32) -> Option<usize> {
    match bone {
        0..=8 => Some(bone as usize),
        9..=53 => Some(bone as usize + 1),
        54 => Some(9),
        _ => None,
    }
}

/// `HumanBodyBones` value of a native bone index.
pub fn to_mono(bone: usize) -> Option<i32> {
    match bone {
        0..=8 => Some(bone as i32),
        9 => Some(54),
        10..=54 => Some(bone as i32 - 1),
        _ => None,
    }
}

fn hand(bone: usize) -> Option<(&'static str, usize, usize)> {
    match bone {
        25..=39 => Some(("Left", bone - 25, 55)),
        40..=54 => Some(("Right", bone - 40, 75)),
        _ => None,
    }
}

/// Native bone names (`Left Index Proximal` for fingers).
pub fn bone_name(bone: usize) -> Option<String> {
    if bone < 25 {
        return Some(BODY_BONES[bone].to_owned());
    }
    let (side, f, _) = hand(bone)?;
    Some(format!("{side} {} {}", FINGERS[f / 3], PHALANGES[f % 3]))
}

pub fn muscle_name(muscle: usize) -> Option<String> {
    match muscle {
        0..=54 => Some(BODY_MUSCLES[muscle].to_owned()),
        55..=94 => {
            let (side, i) = if muscle < 75 { ("Left", muscle - 55) } else { ("Right", muscle - 75) };
            Some(format!("{side} {} {}", FINGERS[i / 4], FINGER_DOFS[i % 4]))
        }
        _ => None,
    }
}

/// Muscle driving `dof` (0-2) of a native bone.
pub fn muscle_from_bone(bone: usize, dof: usize) -> Option<usize> {
    if dof > 2 {
        return None;
    }
    if bone < 25 {
        let m = BODY_DOF[3 * bone + 2 - dof];
        return (m >= 0).then_some(m as usize);
    }
    let (_, f, base) = hand(bone)?;
    let m = FINGER_DOF[3 * (f % 3) + 2 - dof];
    (m >= 0).then(|| m as usize + 4 * (f / 3) + base)
}

/// Native bone a muscle belongs to.
pub fn bone_from_muscle(muscle: usize) -> Option<usize> {
    match muscle {
        0..=54 => Some(BODY_MUSCLE_BONE[muscle] as usize),
        55..=74 => Some(FINGER_MUSCLE_BONE[muscle - 55] as usize + 25),
        75..=94 => Some(FINGER_MUSCLE_BONE[muscle - 75] as usize + 40),
        _ => None,
    }
}

pub fn required(bone: usize) -> bool {
    REQUIRED.get(bone).copied().unwrap_or(false)
}

pub fn parent(bone: usize) -> Option<usize> {
    PARENT.get(bone).and_then(|&p| (p >= 0).then_some(p as usize))
}

/// Default (min, max) in degrees of a muscle; (0, 0) when unknown.
pub fn muscle_limits(muscle: usize) -> (f32, f32) {
    let Some(bone) = bone_from_muscle(muscle) else { return (0.0, 0.0) };
    let Some(dof) = (0..3).find(|&d| muscle_from_bone(bone, d) == Some(muscle)) else { return (0.0, 0.0) };
    let (min, max) = match hand(bone) {
        Some((_, f, _)) => FINGER_LIMITS[f],
        None => BODY_LIMITS[bone],
    };
    (min[dof], max[dof])
}

/// Default mass of a bone and its body descendants (fingers weigh 0).
pub fn hierarchy_mass(bone: usize) -> f32 {
    if bone >= 25 {
        return 0.0;
    }
    BODY_MASS[bone] + BODY_CHILDREN[bone].iter().map(|&c| hierarchy_mass(c)).sum::<f32>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_round_trip() {
        for m in 0..BONES as i32 {
            assert_eq!(to_mono(from_mono(m).unwrap()), Some(m));
        }
        for m in 0..MUSCLES {
            let b = bone_from_muscle(m).unwrap();
            assert!((0..3).any(|d| muscle_from_bone(b, d) == Some(m)), "muscle {m}");
        }
        assert_eq!(REQUIRED.iter().filter(|r| **r).count(), REQUIRED_BONES);
    }

    #[test]
    fn names_and_limits() {
        assert_eq!(muscle_name(55).unwrap(), "Left Thumb 1 Stretched");
        assert_eq!(muscle_name(94).unwrap(), "Right Little 3 Stretched");
        assert_eq!(bone_name(from_mono(24).unwrap()).unwrap(), "Left Thumb Proximal");
        assert_eq!(bone_name(from_mono(54).unwrap()).unwrap(), "UpperChest");
        // Left Upper Leg Front-Back is the z dof of LeftUpperLeg.
        assert_eq!(muscle_limits(21), (-90.0, 50.0));
        assert_eq!(muscle_limits(42), (-80.0, 80.0));
        assert_eq!(hierarchy_mass(18), 0.5);
        assert!((hierarchy_mass(0) - 82.5).abs() < 1e-4);
    }
}
