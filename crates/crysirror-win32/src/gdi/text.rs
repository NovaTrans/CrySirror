// SPDX-License-Identifier: MPL-2.0
//! GDI text over a host font service: TEXTMETRIC records, extents and
//! TextOut composition with alignment, background mode and TA_UPDATECP.
use super::{LogFont, Surface};

type Result<T> = std::result::Result<T, u32>;

#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub height: i32,
    pub ascent: i32,
    pub descent: i32,
    pub internal_leading: i32,
    pub ave_width: i32,
    pub max_width: i32,
}

/// A rendered line: `height` rows of coverage, baseline at `ascent`.
pub struct Coverage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Host font access supplied by the guest runtime.
pub trait Fonts {
    fn metrics(&mut self, font: &LogFont) -> Result<Metrics>;
    fn extent(&mut self, font: &LogFont, text: &str) -> Result<i32>;
    fn render(&mut self, font: &LogFont, text: &str) -> Result<Coverage>;
}

/// TEXTMETRICA (56 bytes) or TEXTMETRICW (60 bytes).
pub fn text_metric(m: &Metrics, font: &LogFont, wide: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(60);
    let weight = if font.weight == 0 { 400 } else { font.weight };
    for v in [m.height, m.ascent, m.descent, m.internal_leading, 0, m.ave_width, m.max_width, weight, 0, 96, 96] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let japanese = font.charset == 128;
    let (first, last, default, brk) = if japanese { (0x20u16, 0xfcfcu16, 0x1f, 0x20) } else { (0x20, 0xff, 0x1f, 0x20) };
    if wide {
        for c in [first, if japanese { 0xffe5 } else { 0xfffc }, default, brk] {
            out.extend_from_slice(&c.to_le_bytes());
        }
    } else {
        out.extend_from_slice(&[first as u8, if japanese { 0xfc } else { last as u8 }, default as u8, brk as u8]);
    }
    // tmPitchAndFamily: TMPF_VECTOR | TMPF_TRUETYPE, and variable pitch unless fixed.
    let fixed = font.pitch_and_family & 3 == 1;
    let pitch = 0x06 | if fixed { 0 } else { 1 } | (font.pitch_and_family & 0xf0);
    out.extend_from_slice(&[font.italic, font.underline, font.strike_out, pitch, font.charset]);
    out.resize(if wide { 60 } else { 56 }, 0);
    out
}

/// Compose text at (x, y) per the DC's alignment. Returns the advance.
#[allow(clippy::too_many_arguments)]
pub fn text_out(
    surface: &mut Surface,
    fonts: &mut dyn Fonts,
    font: &LogFont,
    text: &str,
    at: [i32; 2],
    align: u32,
    color: u32,
    bk: Option<u32>,
) -> Result<i32> {
    let m = fonts.metrics(font)?;
    let width = fonts.extent(font, text)?;
    let x = match align & 6 {
        2 => at[0] - width,
        6 => at[0] - width / 2,
        _ => at[0],
    };
    let y = match align & 24 {
        8 => at[1] - m.height,
        24 => at[1] - m.ascent,
        _ => at[1],
    };
    if let Some(bk) = bk {
        for py in y..y + m.height {
            for px in x..x + width {
                surface.set(px, py, bk);
            }
        }
    }
    if !text.is_empty() {
        let cov = fonts.render(font, text)?;
        let [_, tr, tg, tb] = color.to_be_bytes().map(u32::from);
        for row in 0..cov.height as i32 {
            for col in 0..cov.width as i32 {
                let a = u32::from(cov.data[(row as u32 * cov.width + col as u32) as usize]);
                if a == 0 {
                    continue;
                }
                let (px, py) = (x + col, y + row);
                if let Some(d) = surface.get(px, py) {
                    let [_, dr, dg, db] = d.to_be_bytes().map(u32::from);
                    let mix = |s: u32, d: u32| (s * a + d * (255 - a) + 127) / 255;
                    surface.set(px, py, mix(tr, dr) << 16 | mix(tg, dg) << 8 | mix(tb, db));
                }
            }
        }
        if font.underline != 0 || font.strike_out != 0 {
            let thick = (m.height / 16).max(1);
            for line in [(font.underline != 0).then_some(m.ascent + 1), (font.strike_out != 0).then_some(m.ascent * 2 / 3)]
                .into_iter()
                .flatten()
            {
                for py in y + line..y + line + thick {
                    for px in x..x + width {
                        surface.set(px, py, color);
                    }
                }
            }
        }
    }
    Ok(width)
}
