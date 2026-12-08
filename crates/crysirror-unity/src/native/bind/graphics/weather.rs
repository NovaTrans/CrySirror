// SPDX-License-Identifier: MPL-2.0
//! The Enviro/WeatherMap D3D11 pass used by the 2018 player. Its pixel program
//! synthesizes two coverage channels from five gradient-noise octaves. It
//! samples no input texture, so a null Graphics.Blit source is valid.
use super::*;

use crate::native::world::Kind;
use crysirror_image::gradient_noise::{Axis, GradientPlane};

const FREQUENCIES: [f32; 5] = [1., 2.02, 4.100_599_8, 8.242_206, 16.566_833];

fn axes(uv: f32, wind: f32, offset: f32, speed: f32, tiling: i32) -> [Axis; 5] {
    let coordinate = ((wind * speed * 10. + uv) + offset) * 2. * tiling as f32;
    FREQUENCIES.map(|frequency| Axis::new(coordinate * frequency))
}

fn paint(pixels: &mut Pixels, m: &crate::native::gfx::MaterialData) {
    let speed = m.floats.get("_AnimSpeedScale").copied().unwrap_or(0.);
    let tiling = m.floats.get("_Tiling").copied().unwrap_or(10.) as i32;
    let coverage = m.floats.get("_Coverage").copied().unwrap_or(0.5);
    let wind = m.colors.get("_WindDir").copied().unwrap_or_default();
    let location = m.colors.get("_Location").copied().unwrap_or_default();
    let plane = GradientPlane::shared();
    let w = pixels.width as usize;
    let h = pixels.height as f32;
    let xs: Vec<_> = (0..w)
        .map(|i| {
            axes(
                (i as f32 + 0.5) / w as f32,
                wind.x,
                location.x,
                speed,
                tiling,
            )
        })
        .collect();
    let encode = |v: f32| (255. * v.clamp(0., 1.)).round() as u8;
    let rows = |first: usize, lines: &mut [u8]| {
        for (i, line) in lines.chunks_exact_mut(w * 4).enumerate() {
            let y = axes(
                1. - ((first + i) as f32 + 0.5) / h,
                wind.y,
                location.y,
                speed,
                tiling,
            );
            for (texel, x) in line.chunks_exact_mut(4).zip(&xs) {
                let n = plane.sample(x[0], y[0]) * 2.2
                    + plane.sample(x[1], y[1]) * 1.1
                    + plane.sample(x[2], y[2]) * 0.55
                    + plane.sample(x[3], y[3]) * 0.275
                    + plane.sample(x[4], y[4]) * 0.1375;
                texel.copy_from_slice(&[encode(n * 2. + coverage), 0, encode(n + coverage), 0]);
            }
        }
    };
    if w == 0 {
        return;
    }
    // Rows are independent; bands run on scoped workers where threads exist.
    let height = pixels.rgba.len() / (w * 4);
    let workers = if cfg!(target_family = "wasm") {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get()).min(16)
    };
    if workers <= 1 || height < 64 {
        rows(0, std::sync::Arc::make_mut(&mut pixels.rgba).as_mut_slice());
        return;
    }
    let band = height.div_ceil(workers);
    std::thread::scope(|scope| {
        for (index, lines) in std::sync::Arc::make_mut(&mut pixels.rgba).chunks_mut(band * w * 4).enumerate() {
            let rows = &rows;
            scope.spawn(move || rows(index * band, lines));
        }
    });
}

/// Match the cooked program as well as its name. A different shader build
/// using the same material properties is not assumed to run the same code.
pub(super) fn try_blit(
    e: &Engine,
    vm: &mut Runtime,
    material: Option<i32>,
    target: Option<i32>,
    pass: i32,
) -> R<bool> {
    let (Some(mat), Some(dst)) = (material, target) else {
        return Ok(false);
    };
    if !matches!(pass, -1 | 0) {
        return Ok(false);
    }
    let m = super::super::material::material(e, vm, mat)?;
    let Some(shader) = m.shader else {
        return Ok(false);
    };
    if e.world()?.obj(shader)?.name != "Enviro/WeatherMap" {
        return Ok(false);
    }
    let known = e.gfx()?.weather_programs.get(&shader).copied();
    let matches = match known {
        Some(known) => known,
        None => {
            let world = e.world()?;
            let known = matches!(&world.obj(shader)?.kind, Kind::Asset(a) if a.fields.as_ref().is_some_and(|f| crate::native::shader_program::matches_pair(f,(420,0x2e2427f5),(12560,0x56c987e3))));
            drop(world);
            e.gfx()?.weather_programs.insert(shader, known);
            known
        }
    };
    if !matches {
        return Ok(false);
    }
    super::super::rendertexture::ensure_pixels(e, dst)?;
    let mut gfx = e.gfx()?;
    let revision = gfx.revision();
    let px = gfx
        .textures
        .get_mut(&dst)
        .ok_or_else(|| crate::native::host("missing weather map target"))?;
    paint(px, &m);
    px.revision = revision;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::gfx::MaterialData;

    #[test]
    fn coverage_pixels_match_the_original_d3d11_program() {
        let mut m = MaterialData::default();
        m.floats.extend([
            ("_AnimSpeedScale".into(), 0.75),
            ("_Tiling".into(), 3.),
            ("_Coverage".into(), 0.4),
        ]);
        m.colors.extend([
            ("_WindDir".into(), Vec4::new(0.06, -0.03, 0., 0.)),
            ("_Location".into(), Vec4::new(-0.25, 0.875, 0., 0.)),
        ]);
        let mut pixels = Pixels {
            width: 4,
            height: 2,
            rgba: vec![255; 32].into(),
            revision: 1,
        };
        paint(&mut pixels, &m);
        // Independent execution of the shipped ps_4_0 instruction stream at
        // the eight pixel centers, including both saturated red values.
        assert_eq!(
            pixels.rgba,
            std::sync::Arc::new([
                255, 0, 186, 0, 189, 0, 146, 0, 205, 0, 154, 0, 24, 0, 63, 0, 25, 0, 63, 0, 252, 0,
                177, 0, 228, 0, 165, 0, 255, 0, 198, 0,
            ].to_vec())
        );
    }
}
