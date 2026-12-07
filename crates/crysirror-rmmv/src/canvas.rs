// SPDX-License-Identifier: MPL-2.0
//! Canvas 2D surfaces for the browser layer: the subset RPG Maker MV/MZ and
//! common plugins use (fills, gradients, image draws with scaling and alpha,
//! composite modes, arcs, pixel access). Raster work uses the shared image
//! surfaces; text is drawn by the host font service in `host.rs`.
use crysirror_image::{
    ImageSurface,
    bitmap::{BitmapRect, BlitOptions, PixelMath},
};

pub struct Canvas {
    pub surface: ImageSurface,
    pub version: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Composite {
    SourceOver,
    Copy,
    Lighter,
    DestinationIn,
    DestinationOut,
    SourceAtop,
    Multiply,
    Difference,
    Other,
}
impl Composite {
    pub fn parse(s: &str) -> Self {
        match s {
            "copy" => Self::Copy,
            "lighter" => Self::Lighter,
            "destination-in" => Self::DestinationIn,
            "destination-out" => Self::DestinationOut,
            "source-atop" => Self::SourceAtop,
            "multiply" => Self::Multiply,
            "difference" => Self::Difference,
            "source-over" => Self::SourceOver,
            _ => Self::Other,
        }
    }
}

/// CSS colour strings used by the engine: #rgb, #rrggbb, rgb(), rgba(), names.
pub fn parse_color(s: &str) -> [u8; 4] {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let v = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).unwrap_or(0);
        return match h.len() {
            3 => [v(0, 1) * 17, v(1, 1) * 17, v(2, 1) * 17, 255],
            4 => [v(0, 1) * 17, v(1, 1) * 17, v(2, 1) * 17, v(3, 1) * 17],
            6 => [v(0, 2), v(2, 2), v(4, 2), 255],
            8 => [v(0, 2), v(2, 2), v(4, 2), v(6, 2)],
            _ => [0, 0, 0, 255],
        };
    }
    if let Some(inner) = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb(")).and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<f32> = inner.split(',').map(|p| p.trim().trim_end_matches('%').parse::<f32>().unwrap_or(0.)).collect();
        let c = |i: usize| parts.get(i).copied().unwrap_or(0.).clamp(0., 255.) as u8;
        let a = parts.get(3).map_or(255, |a| (a.clamp(0., 1.) * 255.).round() as u8);
        return [c(0), c(1), c(2), a];
    }
    match s.to_ascii_lowercase().as_str() {
        "white" => [255, 255, 255, 255],
        "black" => [0, 0, 0, 255],
        "red" => [255, 0, 0, 255],
        "green" => [0, 128, 0, 255],
        "blue" => [0, 0, 255, 255],
        "yellow" => [255, 255, 0, 255],
        "gray" | "grey" => [128, 128, 128, 255],
        "transparent" => [0, 0, 0, 0],
        _ => [0, 0, 0, 255],
    }
}

fn blend_px(d: &mut [u8], s: [u8; 4], a: u32, op: Composite) {
    let sa = u32::from(s[3]) * a / 255;
    match op {
        Composite::Copy => {
            d.copy_from_slice(&[s[0], s[1], s[2], sa as u8]);
        }
        Composite::Lighter => {
            for k in 0..3 {
                d[k] = (u32::from(d[k]) * u32::from(d[3]) / 255 + u32::from(s[k]) * sa / 255).min(255) as u8;
            }
            d[3] = (u32::from(d[3]) + sa).min(255) as u8;
        }
        Composite::DestinationIn => {
            d[3] = (u32::from(d[3]) * sa / 255) as u8;
        }
        Composite::DestinationOut => {
            d[3] = (u32::from(d[3]) * (255 - sa) / 255) as u8;
        }
        Composite::Difference => {
            for k in 0..3 {
                let v = (i32::from(d[k]) - i32::from(s[k])).unsigned_abs();
                d[k] = (u32::from(d[k]) * (255 - sa) / 255 + v * sa / 255) as u8;
            }
        }
        Composite::Multiply => {
            for k in 0..3 {
                let v = u32::from(d[k]) * u32::from(s[k]) / 255;
                d[k] = (u32::from(d[k]) * (255 - sa) / 255 + v * sa / 255) as u8;
            }
            d[3] = (u32::from(d[3]) + sa * (255 - u32::from(d[3])) / 255) as u8;
        }
        Composite::SourceAtop => {
            for k in 0..3 {
                d[k] = (u32::from(d[k]) * (255 - sa) / 255 + u32::from(s[k]) * sa / 255) as u8;
            }
        }
        Composite::SourceOver | Composite::Other => {
            if sa == 0 {
                return;
            }
            let da = u32::from(d[3]);
            let oa = sa + da * (255 - sa) / 255;
            if oa == 0 {
                return;
            }
            for k in 0..3 {
                d[k] = ((u32::from(s[k]) * sa + u32::from(d[k]) * da * (255 - sa) / 255) / oa) as u8;
            }
            d[3] = oa as u8;
        }
    }
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Self {
        Self { surface: ImageSurface { width: w, height: h, rgba: vec![0; (w as usize) * (h as usize) * 4] }, version: 1 }
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        let (w, h) = (w.min(8192), h.min(8192));
        self.surface = ImageSurface { width: w, height: h, rgba: vec![0; (w as usize) * (h as usize) * 4] };
        self.version += 1;
    }
    fn clip_rect(&self, x: f64, y: f64, w: f64, h: f64, clip: Option<[f64; 4]>) -> Option<(usize, usize, usize, usize)> {
        let (mut x0, mut y0, mut x1, mut y1) = (x.round(), y.round(), (x + w).round(), (y + h).round());
        if w < 0. {
            std::mem::swap(&mut x0, &mut x1);
        }
        if h < 0. {
            std::mem::swap(&mut y0, &mut y1);
        }
        if let Some([cx, cy, cw, ch]) = clip {
            x0 = x0.max(cx);
            y0 = y0.max(cy);
            x1 = x1.min(cx + cw);
            y1 = y1.min(cy + ch);
        }
        let (x0, y0) = (x0.max(0.) as usize, y0.max(0.) as usize);
        let (x1, y1) = ((x1.max(0.) as usize).min(self.surface.width as usize), (y1.max(0.) as usize).min(self.surface.height as usize));
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
    }
    pub fn clear(&mut self, x: f64, y: f64, w: f64, h: f64) {
        if let Some((x0, y0, x1, y1)) = self.clip_rect(x, y, w, h, None) {
            let sw = self.surface.width as usize;
            for yy in y0..y1 {
                self.surface.rgba[(yy * sw + x0) * 4..(yy * sw + x1) * 4].fill(0);
            }
            self.version += 1;
        }
    }
    /// Solid or gradient fill. `gradient` is (x0, y0, x1, y1, stops).
    pub fn fill_rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: [u8; 4], gradient: Option<&(f64, f64, f64, f64, Vec<(f64, [u8; 4])>)>, alpha: f64, op: Composite, clip: Option<[f64; 4]>) {
        let Some((x0, y0, x1, y1)) = self.clip_rect(x, y, w, h, clip) else { return };
        let sw = self.surface.width as usize;
        let a = (alpha.clamp(0., 1.) * 255.) as u32;
        for yy in y0..y1 {
            for xx in x0..x1 {
                let c = match gradient {
                    Some(g) => gradient_at(g, xx as f64 + 0.5, yy as f64 + 0.5),
                    None => color,
                };
                let i = (yy * sw + xx) * 4;
                blend_px(&mut self.surface.rgba[i..i + 4], c, a, op);
            }
        }
        self.version += 1;
    }
    /// Filled circle (path arc + fill).
    pub fn fill_circle(&mut self, cx: f64, cy: f64, r: f64, color: [u8; 4], alpha: f64) {
        let Some((x0, y0, x1, y1)) = self.clip_rect(cx - r, cy - r, r * 2., r * 2., None) else { return };
        let sw = self.surface.width as usize;
        let a = (alpha.clamp(0., 1.) * 255.) as u32;
        for yy in y0..y1 {
            for xx in x0..x1 {
                let (dx, dy) = (xx as f64 + 0.5 - cx, yy as f64 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (r - d + 0.5).clamp(0., 1.);
                if cov > 0. {
                    let i = (yy * sw + xx) * 4;
                    blend_px(&mut self.surface.rgba[i..i + 4], color, (a as f64 * cov) as u32, Composite::SourceOver);
                }
            }
        }
        self.version += 1;
    }
    /// drawImage with source rect, destination rect (scaled, nearest for
    /// enlargements and box filter for reductions), alpha and composite.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_image(&mut self, src: &ImageSurface, s: [f64; 4], d: [f64; 4], alpha: f64, op: Composite, clip: Option<[f64; 4]>, smooth: bool) {
        let [sx, sy, sw, sh] = s;
        let [dx, dy, dw, dh] = d;
        if sw <= 0. || sh <= 0. || dw == 0. || dh == 0. {
            return;
        }
        let a = (alpha.clamp(0., 1.) * 255.) as u32;
        if op == Composite::SourceOver && (sw - dw).abs() < 1e-9 && (sh - dh).abs() < 1e-9 && clip.is_none() && a == 255 && sx.fract() == 0. && sy.fract() == 0. && dx.fract() == 0. && dy.fract() == 0. {
            let _ = self.surface.blit(src, BlitOptions { source_rect: BitmapRect::new(sx as i32, sy as i32, sw as u32, sh as u32), destination: [dx as i32, dy as i32], opacity: 255, mode: PixelMath::SourceOver, color_key: None });
            self.version += 1;
            return;
        }
        let Some((x0, y0, x1, y1)) = self.clip_rect(dx, dy, dw, dh, clip) else { return };
        let (srcw, srch) = (src.width as usize, src.height as usize);
        let sw_ = self.surface.width as usize;
        let (kx, ky) = (sw / dw, sh / dh);
        let reduce = smooth && (kx.abs() > 1.5 || ky.abs() > 1.5);
        for yy in y0..y1 {
            for xx in x0..x1 {
                let fx = sx + (xx as f64 + 0.5 - dx) * kx;
                let fy = sy + (yy as f64 + 0.5 - dy) * ky;
                let c = if reduce {
                    let (ax, bx) = ((fx - kx.abs() / 2.).max(0.) as usize, ((fx + kx.abs() / 2.) as usize).min(srcw));
                    let (ay, by) = ((fy - ky.abs() / 2.).max(0.) as usize, ((fy + ky.abs() / 2.) as usize).min(srch));
                    let mut acc = [0u32; 4];
                    let mut n = 0;
                    for py in ay..by.max(ay + 1).min(srch) {
                        for px in ax..bx.max(ax + 1).min(srcw) {
                            let i = (py * srcw + px) * 4;
                            let p = &src.rgba[i..i + 4];
                            let pa = u32::from(p[3]);
                            for k in 0..3 {
                                acc[k] += u32::from(p[k]) * pa;
                            }
                            acc[3] += pa;
                            n += 1;
                        }
                    }
                    if n == 0 || acc[3] == 0 {
                        continue;
                    }
                    [(acc[0] / acc[3]) as u8, (acc[1] / acc[3]) as u8, (acc[2] / acc[3]) as u8, (acc[3] / n) as u8]
                } else {
                    let (px, py) = (fx.floor(), fy.floor());
                    if px < 0. || py < 0. || px >= srcw as f64 || py >= srch as f64 || px < sx.floor() || py < sy.floor() || px >= (sx + sw).ceil() || py >= (sy + sh).ceil() {
                        continue;
                    }
                    let i = (py as usize * srcw + px as usize) * 4;
                    [src.rgba[i], src.rgba[i + 1], src.rgba[i + 2], src.rgba[i + 3]]
                };
                let i = (yy * sw_ + xx) * 4;
                blend_px(&mut self.surface.rgba[i..i + 4], c, a, op);
            }
        }
        self.version += 1;
    }
    /// Blends a coverage mask (text) in `color` at (x, y).
    pub fn blend_mask(&mut self, mask: &[u8], mw: usize, mh: usize, x: i32, y: i32, color: [u8; 4], alpha: f64, clip: Option<[f64; 4]>) {
        let sw = self.surface.width as i32;
        let sh = self.surface.height as i32;
        let a = (alpha.clamp(0., 1.) * f64::from(color[3])) as u32;
        let (cx0, cy0, cx1, cy1) = clip.map_or((0, 0, sw, sh), |c| (c[0] as i32, c[1] as i32, (c[0] + c[2]) as i32, (c[1] + c[3]) as i32));
        for my in 0..mh as i32 {
            let yy = y + my;
            if yy < 0.max(cy0) || yy >= sh.min(cy1) {
                continue;
            }
            for mx in 0..mw as i32 {
                let xx = x + mx;
                if xx < 0.max(cx0) || xx >= sw.min(cx1) {
                    continue;
                }
                let cov = u32::from(mask[(my as usize) * mw + mx as usize]);
                if cov == 0 {
                    continue;
                }
                let i = ((yy * sw + xx) * 4) as usize;
                blend_px(&mut self.surface.rgba[i..i + 4], [color[0], color[1], color[2], 255], a * cov / 255, Composite::SourceOver);
            }
        }
        self.version += 1;
    }
    pub fn get_pixels(&self, x: i32, y: i32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        let (sw, sh) = (self.surface.width as i32, self.surface.height as i32);
        for yy in 0..h as i32 {
            for xx in 0..w as i32 {
                let (px, py) = (x + xx, y + yy);
                if px < 0 || py < 0 || px >= sw || py >= sh {
                    continue;
                }
                let s = ((py * sw + px) * 4) as usize;
                let d = ((yy * w as i32 + xx) * 4) as usize;
                out[d..d + 4].copy_from_slice(&self.surface.rgba[s..s + 4]);
            }
        }
        out
    }
    pub fn put_pixels(&mut self, x: i32, y: i32, w: u32, h: u32, data: &[u8]) {
        let (sw, sh) = (self.surface.width as i32, self.surface.height as i32);
        for yy in 0..h as i32 {
            for xx in 0..w as i32 {
                let (px, py) = (x + xx, y + yy);
                if px < 0 || py < 0 || px >= sw || py >= sh {
                    continue;
                }
                let d = ((py * sw + px) * 4) as usize;
                let s = ((yy * w as i32 + xx) * 4) as usize;
                if s + 4 <= data.len() {
                    self.surface.rgba[d..d + 4].copy_from_slice(&data[s..s + 4]);
                }
            }
        }
        self.version += 1;
    }
}

fn gradient_at(g: &(f64, f64, f64, f64, Vec<(f64, [u8; 4])>), x: f64, y: f64) -> [u8; 4] {
    let (x0, y0, x1, y1, stops) = g;
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = dx * dx + dy * dy;
    let t = if len > 0. { (((x - x0) * dx + (y - y0) * dy) / len).clamp(0., 1.) } else { 0. };
    if stops.is_empty() {
        return [0; 4];
    }
    let mut prev = stops[0];
    if t <= prev.0 {
        return prev.1;
    }
    for &s in stops.iter().skip(1) {
        if t <= s.0 {
            let k = if s.0 > prev.0 { (t - prev.0) / (s.0 - prev.0) } else { 1. };
            let mut out = [0u8; 4];
            for i in 0..4 {
                out[i] = (f64::from(prev.1[i]) + (f64::from(s.1[i]) - f64::from(prev.1[i])) * k).round() as u8;
            }
            return out;
        }
        prev = s;
    }
    prev.1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colors_fills_gradients_and_scaled_draws() {
        assert_eq!(parse_color("#ff8000"), [255, 128, 0, 255]);
        assert_eq!(parse_color("rgba(0, 0, 0, 0.5)"), [0, 0, 0, 128]);
        assert_eq!(parse_color("#fff"), [255, 255, 255, 255]);
        let mut c = Canvas::new(4, 2);
        c.fill_rect(0., 0., 4., 2., [255, 0, 0, 255], None, 1., Composite::SourceOver, None);
        c.fill_rect(0., 0., 4., 1., [0; 4], Some(&(0., 0., 4., 0., vec![(0., [0, 0, 0, 255]), (1., [255, 255, 255, 255])])), 1., Composite::SourceOver, None);
        assert!(c.surface.rgba[0] < c.surface.rgba[12]);
        let src = c.surface.clone();
        let mut d = Canvas::new(8, 4);
        d.draw_image(&src, [0., 0., 4., 2.], [0., 0., 8., 4.], 1., Composite::SourceOver, None, true);
        assert_eq!(&d.surface.rgba[(3 * 8) * 4..(3 * 8) * 4 + 4], &[255, 0, 0, 255]);
        d.clear(0., 0., 8., 4.);
        assert!(d.surface.rgba.iter().all(|&b| b == 0));
    }
}
