// SPDX-License-Identifier: MPL-2.0
//! `SphericalHarmonicsL2` operations of the 2019.4 player.
//!
//! Coefficients are stored per channel (r, g, b × 9) already scaled by the
//! SH basis normalisation, so evaluation is the ShadeSH9 form:
//! `(x, y, z, 1)·(c3, c1, c2, c0 - c6) + (xy, yz, z², zx)·(c4, c5, 3c6, c7)
//! + c8 (x² - y²)`. A directional light projects `colour × 16π/17` (the
//! managed wrapper passes `colour × 2·intensity`) with the player's basis
//! constants; ambient light adds the colour to the constant terms.
use super::on;
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::f32_arg;
use crate::native::{R, Shared};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec3;
use std::f32::consts::PI;

const CHANNELS: [&str; 3] = ["shr", "shg", "shb"];

pub(crate) fn read(vm: &Runtime, v: &Value) -> R<[f32; 27]> {
    let mut out = [0f32; 27];
    for (c, prefix) in CHANNELS.iter().enumerate() {
        for i in 0..9 {
            out[c * 9 + i] = f32_arg(&get_field(vm, v, &format!("{prefix}{i}"))?)?;
        }
    }
    Ok(out)
}

fn write(vm: &mut Runtime, out: &Value, sh: &[f32; 27]) -> R<()> {
    let names: Vec<String> = CHANNELS.iter().flat_map(|p| (0..9).map(move |i| format!("{p}{i}"))).collect();
    let values: Vec<(&str, Value)> = names.iter().zip(sh).map(|(n, v)| (n.as_str(), Value::F32(*v))).collect();
    put_fields(vm, out, &values)
}

/// The player's projection of a directional light (direction as given).
pub(crate) fn add_directional(sh: &mut [f32; 27], d: Vec3, color: [f32; 3]) {
    let sqrt_pi = PI.sqrt();
    let c0 = 1.0 / (sqrt_pi + sqrt_pi);
    let c1 = 3f32.sqrt() / (sqrt_pi * 3.0);
    let c4 = 15f32.sqrt() / (sqrt_pi * 8.0);
    let c6 = 5f32.sqrt() / (sqrt_pi * 16.0);
    let (x, y, z) = (d.x, d.y, d.z);
    let basis = [
        0.282_094_8 * c0,
        y * 0.488_602_5 * c1,
        z * 0.488_602_5 * c1,
        x * 0.488_602_5 * c1,
        x * y * 1.092_548_5 * c4,
        y * z * 1.092_548_5 * c4,
        (z * z - 1.0 / 3.0) * 0.946_174_7 * c6,
        x * z * 1.092_548_5 * c4,
        (x * x - y * y) * 0.546_274_24 * (c4 * 0.5),
    ];
    for (ch, value) in color.iter().enumerate() {
        let c = value * (16.0 * PI / 17.0);
        for (i, b) in basis.iter().enumerate() {
            sh[ch * 9 + i] += c * b;
        }
    }
}

/// The seven per-object shader constants (`unity_SHAr/Ag/Ab`,
/// `unity_SHBr/Bg/Bb`, `unity_SHC`) of the ShadeSH9 form above.
pub(crate) fn shader_constants(sh: &[f32; 27]) -> [[f32; 4]; 7] {
    let c = |ch: usize, i: usize| sh[ch * 9 + i];
    let a = |ch| [c(ch, 3), c(ch, 1), c(ch, 2), c(ch, 0) - c(ch, 6)];
    let b = |ch| [c(ch, 4), c(ch, 5), 3.0 * c(ch, 6), c(ch, 7)];
    [a(0), a(1), a(2), b(0), b(1), b(2), [c(0, 8), c(1, 8), c(2, 8), 1.0]]
}

pub(crate) fn evaluate(sh: &[f32; 27], n: Vec3) -> [f32; 3] {
    let mut out = [0f32; 3];
    for (ch, o) in out.iter_mut().enumerate() {
        let c = &sh[ch * 9..ch * 9 + 9];
        let l1 = c[3] * n.x + c[1] * n.y + c[2] * n.z + (c[0] - c[6]);
        let l2 = c[4] * n.x * n.y + c[5] * n.y * n.z + 3.0 * c[6] * n.z * n.z + c[7] * n.z * n.x;
        *o = l1 + l2 + c[8] * (n.x * n.x - n.y * n.y);
    }
    out
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const T: &str = "UnityEngine.Rendering.SphericalHarmonicsL2";
    on(vm, e, T, &["AddAmbientLight_Injected"], 2, true, |e, vm, a| {
        let mut sh = read(vm, &a[0])?;
        let c = e.layouts.color(vm, &a[1])?;
        for ch in 0..3 {
            sh[ch * 9] += c[ch];
        }
        write(vm, &a[0], &sh)?;
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_CALL_AddAmbientLightInternal"], 2, true, |e, vm, a| {
        let mut sh = read(vm, &a[1])?;
        let c = e.layouts.color(vm, &a[0])?;
        for ch in 0..3 {
            sh[ch * 9] += c[ch];
        }
        write(vm, &a[1], &sh)?;
        Ok(None)
    });
    on(vm, e, T, &["AddDirectionalLightInternal_Injected"], 3, true, |e, vm, a| {
        let mut sh = read(vm, &a[0])?;
        let d = e.layouts.vec3(vm, &a[1])?;
        let c = e.layouts.color(vm, &a[2])?;
        add_directional(&mut sh, d, [c[0], c[1], c[2]]);
        write(vm, &a[0], &sh)?;
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_CALL_AddDirectionalLightInternal"], 3, true, |e, vm, a| {
        let mut sh = read(vm, &a[2])?;
        let d = e.layouts.vec3(vm, &a[0])?;
        let c = e.layouts.color(vm, &a[1])?;
        add_directional(&mut sh, d, [c[0], c[1], c[2]]);
        write(vm, &a[2], &sh)?;
        Ok(None)
    });
    on(vm, e, T, &["SetZero_Injected", "INTERNAL_CALL_ClearInternal"], 1, true, |_, vm, a| { write(vm, &a[0], &[0.0; 27])?; Ok(None) });
    on(vm, e, T, &["Evaluate"], 2, false, |e, vm, a| {
        let sh = read(vm, &a[0])?;
        let dirs = vm.array_values(&a[1])?;
        let results = a[2].as_object()?;
        let n = dirs.len().min(vm.array_values(&a[2])?.len());
        for (index, d) in dirs.iter().take(n).enumerate() {
            let v = e.layouts.vec3(vm, d)?;
            let c = evaluate(&sh, v);
            let color = e.layouts.new_color(vm, [c[0], c[1], c[2], 1.0])?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array: results, index }, color)?;
        }
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_only_evaluates_to_the_constant_term() {
        let mut sh = [0f32; 27];
        sh[0] = 0.5;
        assert_eq!(evaluate(&sh, Vec3::Y), [0.5, 0.0, 0.0]);
    }

    #[test]
    fn a_directional_light_is_brightest_along_its_direction() {
        let mut sh = [0f32; 27];
        add_directional(&mut sh, Vec3::Y, [1.0, 1.0, 1.0]);
        let up = evaluate(&sh, Vec3::Y)[0];
        let down = evaluate(&sh, Vec3::NEG_Y)[0];
        assert!(up > down && up > 0.0);
    }
}
