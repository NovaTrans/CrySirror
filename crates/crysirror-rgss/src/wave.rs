// SPDX-License-Identifier: MPL-2.0
use super::display::Draw;
use anyhow::{Context, Result, ensure};
use serde_json::json;

pub(super) struct Wave {
    pub amplitude: i32,
    pub wavelength: i32,
    pub phase: f64,
    pub canvas_height: i32,
    pub full_height: i32,
    pub part_y: i32,
    pub source_width: i32,
    pub anchor: [i32; 2],
    pub pivot: [i32; 2],
    pub scale: [f64; 2],
    pub degrees: f64,
    pub clip: [i32; 4],
}

impl Wave {
    pub fn emit(self, mut draw: Draw, output: &mut Vec<Draw>) -> Result<()> {
        let (s, c) = (-self.degrees.to_radians()).sin_cos();
        let [sx, sy] = self.scale;
        let [px, py] = self.pivot.map(f64::from);
        let [_, ay] = self.anchor;
        let width = f64::from(self.source_width);
        if self.amplitude < 0 {
            // Negative amplitude squeezes toward the center with no phase
            // oscillation; a completely squeezed image draws no pixels.
            let span = width * sx.abs();
            let visible = span + 2. * f64::from(self.amplitude);
            if visible <= 0. {
                return Ok(());
            }
            let new_scale = sx * visible / span;
            let shift = (sx - new_scale) * (width * 0.5 - px);
            draw.rect[0] = draw.rect[0].saturating_add((shift * c).round() as i32);
            draw.rect[1] = draw.rect[1].saturating_add((shift * s).round() as i32);
            draw.style.as_mut().context("wave transform")?["transform"]["scale_x"] =
                json!(new_scale);
            output.push(draw);
            return Ok(());
        }
        let y = |x: f64, row: f64| f64::from(ay) + (x - px) * sx * s + (row - py) * sy * c;
        let bounds = |a: f64, b: f64| {
            let ys = [y(0., a), y(width, a), y(0., b), y(width, b)];
            (
                ys.iter().copied().fold(f64::INFINITY, f64::min).floor() as i32,
                ys.iter().copied().fold(f64::NEG_INFINITY, f64::max).ceil() as i32,
            )
        };
        let (top, _) = bounds(0., f64::from(self.full_height));
        let row = f64::from(self.part_y);
        let (start, end) = bounds(row, row + f64::from(draw.rect[3]));
        let [x, cy, w, h] = self.clip;
        let bands = crysirror_image::scanline_wave::bands(
            top,
            start.max(cy).max(0),
            end.min(cy.saturating_add(h)).min(self.canvas_height),
            8,
            self.amplitude,
            self.wavelength,
            self.phase,
        )?;
        ensure!(
            output.len() + bands.len() <= 4096,
            "RGSS sprite wave layer budget"
        );
        for [y, height, dx] in bands {
            let mut strip = draw.clone();
            strip.rect[0] = strip.rect[0].saturating_add(dx);
            strip.style.as_mut().context("wave strip transform")?["viewport_clip"] =
                json!([x, y, w, height]);
            output.push(strip);
        }
        Ok(())
    }
}
