// SPDX-License-Identifier: MPL-2.0
//! Screen controls use the same button order as a mobile controller sample.
use serde::Serialize;

pub const DEVICE_ID: u32 = u32::MAX;

#[derive(Serialize)]
pub struct Key {
    pub label: &'static str,
    pub bit: u32,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

/// Centers and hit radii in the host's logical points, relative to its game view.
/// Leave the space between the two thumb clusters available to the game.
pub fn layout(width: f32, height: f32) -> Vec<Key> {
    let unit = (width / 7.0).min(height / 4.5).min(64.0);
    let mut keys = Vec::with_capacity(14);
    let mut add = |label, index: u32, x, y| {
        keys.push(Key {
            label,
            bit: 1u32 << index,
            x,
            y,
            radius: unit * 0.49,
        });
    };
    let row = height - unit * 1.56;
    let offset = unit * 0.83;
    for (center, controls) in [
        (unit * 1.56, [("↑", 13), ("←", 15), ("→", 16), ("↓", 14)]),
        (
            width - unit * 1.56,
            [("Y", 3), ("X", 2), ("B", 1), ("A", 0)],
        ),
    ] {
        for ((label, index), (dx, dy)) in
            controls
                .into_iter()
                .zip([(0., -1.), (-1., 0.), (1., 0.), (0., 1.)])
        {
            add(label, index, center + dx * offset, row + dy * offset);
        }
    }
    let top = unit * 0.65;
    add("L1", 4, unit * 0.72, top);
    add("L2", 6, unit * 1.82, top);
    add("R1", 5, width - unit * 0.72, top);
    add("R2", 7, width - unit * 1.82, top);
    add("Select", 8, width * 0.5 - unit * 0.55, top);
    add("Start", 9, width * 0.5 + unit * 0.55, top);
    keys
}

/// One snapshot of all captured fingers, including trigger and hat axes.
pub fn sample(mask: u32) -> Option<[f32; 25]> {
    if mask & !0x1e3ff != 0 {
        return None;
    }
    let mut values = [0.; 25];
    for (i, value) in values[..17].iter_mut().enumerate() {
        *value = ((mask >> i) & 1) as f32;
    }
    values[21] = values[6];
    values[22] = values[7];
    values[23] = values[16] - values[15];
    values[24] = values[13] - values[14];
    Some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_phone_and_tablet_keys_fit_without_overlapping() {
        for (width, height) in [(320., 480.), (640., 252.), (1024., 768.)] {
            let keys = layout(width, height);
            let mut mask = 0;
            for (i, key) in keys.iter().enumerate() {
                assert!(key.x >= key.radius && key.x + key.radius <= width);
                assert!(key.y >= key.radius && key.y + key.radius <= height);
                assert_eq!(mask & key.bit, 0);
                mask |= key.bit;
                for other in &keys[..i] {
                    assert!((key.x - other.x).hypot(key.y - other.y) >= key.radius + other.radius);
                }
            }
            assert_eq!(mask.count_ones(), 14);
            assert!(sample(mask).is_some());
        }
    }
}
