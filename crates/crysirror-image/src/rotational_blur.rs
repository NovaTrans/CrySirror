// SPDX-License-Identifier: MPL-2.0
//! Angular exposure of an RGBA image about its center, with reflected edge strips.
use crate::{ImageSurface, effects::MAX_EFFECT_PIXELS, mip_sampler::bilinear_at};
use anyhow::{Result, ensure};

pub fn apply(
    input: &ImageSurface,
    angle: u16,
    samples: u8,
    check: &dyn Fn() -> Result<()>,
) -> Result<ImageSurface> {
    input.validate()?;
    ensure!(
        angle <= 360 && (2..=100).contains(&samples),
        "rotation blur parameters"
    );
    let pixels = u64::from(input.width) * u64::from(input.height);
    ensure!(
        pixels <= MAX_EFFECT_PIXELS && pixels * u64::from(samples) <= MAX_EFFECT_PIXELS * 32,
        "rotation blur work budget"
    );
    let (w, h) = (input.width as f32, input.height as f32);
    let center = [w / 2., h / 2.];
    let rotations: Vec<_> = (0..samples)
        .map(|i| {
            let degrees = f32::from(angle) * (f32::from(i) / f32::from(samples - 1) - 0.5);
            degrees.to_radians().sin_cos()
        })
        .collect();
    let mut output = ImageSurface::filled(input.width, input.height, [0; 4])?;
    for y in 0..input.height {
        check()?;
        let dy = y as f32 + 0.5 - center[1];
        for x in 0..input.width {
            let dx = x as f32 + 0.5 - center[0];
            let mut sum = [0.; 4];
            for &(sin, cos) in &rotations {
                let u = center[0] + cos * dx + sin * dy;
                let v = center[1] - sin * dx + cos * dy;
                // Outside two edges there is no supporting image quadrant.
                if (!(0.0..w).contains(&u) && !(0.0..h).contains(&v))
                    || u < -w
                    || u >= 2. * w
                    || v < -h
                    || v >= 2. * h
                {
                    continue;
                }
                let u = w - (u.abs() - w).abs();
                let v = h - (v.abs() - h).abs();
                let color = bilinear_at(u - 0.5, v - 0.5, |sx, sy| {
                    let sx = sx.clamp(0, input.width as i32 - 1) as usize;
                    let sy = sy.clamp(0, input.height as i32 - 1) as usize;
                    let at = (sy * input.width as usize + sx) * 4;
                    std::array::from_fn(|n| f32::from(input.rgba[at + n]))
                });
                for n in 0..3 {
                    sum[n] += color[n] * color[3] / 255.;
                }
                sum[3] += color[3];
            }
            let at = ((y * input.width + x) * 4) as usize;
            output.rgba[at..at + 4]
                .copy_from_slice(&sum.map(|c| (c / f32::from(samples)).round() as u8));
        }
    }
    Ok(output)
}
