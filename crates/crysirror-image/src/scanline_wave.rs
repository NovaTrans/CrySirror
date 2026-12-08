// SPDX-License-Identifier: MPL-2.0
//! Horizontal displacements for destination-space bands, after a sprite transform.
use anyhow::{Result, ensure};

/// Clip at the visible scanlines but retain phase relative to the unclipped
/// top. Band boundaries are aligned to the output raster.
pub fn bands(
    top: i32,
    first: i32,
    end: i32,
    band_height: i32,
    amplitude: i32,
    wavelength: i32,
    phase: f64,
) -> Result<Vec<[i32; 3]>> {
    ensure!(
        band_height > 0 && wavelength != 0 && phase.is_finite(),
        "scanline wave parameters"
    );
    ensure!(
        i64::from(end) - i64::from(first) <= 16384,
        "scanline wave output height"
    );
    let mut bands = Vec::new();
    let mut y = first.max(top);
    while y < end {
        let boundary = y.saturating_sub(y.rem_euclid(band_height));
        let next = boundary.saturating_add(band_height).min(end);
        ensure!(next > y, "scanline wave row overflow");
        let row = i64::from(boundary.max(top)) - i64::from(top);
        let angle = phase.to_radians() + std::f64::consts::TAU * row as f64 / f64::from(wavelength);
        let dx = (angle.sin() * f64::from(amplitude)).round() as i32;
        bands.push([y, next - y, dx]);
        y = next;
    }
    Ok(bands)
}
