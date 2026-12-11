//! TLiveTile draws the source in row-major order, with native scroll phase
//! and spacing (0x12eda0). Contiguous runs use shared repeated image sampling.
use anyhow::{Result, ensure};

#[derive(Clone, Copy)]
struct Band {
    at: i32,
    len: i32,
    uv: [f64; 2],
}

fn bands(extent: i32, image: i32, distance: i32, scroll: i32, flip: bool) -> Vec<Band> {
    let step = if distance <= 0 || distance < image / 2 {
        image
    } else {
        distance
    };
    let mut at = -scroll.rem_euclid(step);
    let mut bands = Vec::new();
    while at < extent {
        // Whole repeat runs avoid one submission per pixel on a 1px border.
        let span = if step == image {
            image.saturating_mul(1024)
        } else {
            image
        };
        let lo = at.max(0);
        let hi = at.saturating_add(span).min(extent);
        if hi > lo {
            let uv = [
                f64::from(lo - at) / f64::from(image),
                f64::from(hi - at) / f64::from(image),
            ];
            bands.push(Band {
                at: lo,
                len: hi - lo,
                uv: if flip { [1. - uv[0], 1. - uv[1]] } else { uv },
            });
        }
        let delta = if step == image { span } else { step };
        at = at.saturating_add(delta);
    }
    bands
}

pub fn cells(
    extent: [i32; 2],
    image: [i32; 2],
    distance: [i32; 2],
    scroll: [i32; 2],
    flip: [bool; 2],
) -> Result<Vec<([i32; 4], [f64; 4])>> {
    if image.into_iter().chain(extent).any(|n| n <= 0) {
        return Ok(Vec::new());
    }
    ensure!(
        extent.into_iter().chain(image).all(|n| n <= 16384),
        "tile image extent exceeds scene dimensions"
    );
    let x = bands(extent[0], image[0], distance[0], scroll[0], flip[0]);
    let y = bands(extent[1], image[1], distance[1], scroll[1], flip[1]);
    let n = x.len().saturating_mul(y.len());
    ensure!(
        n < 16384,
        "spaced tiles exceed the shared scene layer limit"
    );
    let mut out = Vec::with_capacity(n);
    for row in y {
        for col in &x {
            out.push((
                [col.at, row.at, col.len, row.len],
                [col.uv[0], row.uv[0], col.uv[1], row.uv[1]],
            ));
        }
    }
    Ok(out)
}

#[test]
fn repeated_uv_scroll_gaps_overlap_and_one_pixel_borders() {
    let edge = cells([3000, 2], [1, 2], [0, 0], [0, 0], [false, false]).unwrap();
    assert_eq!(edge.len(), 3);
    assert_eq!(edge.last().unwrap().0, [2048, 0, 952, 2]);
    let gap = cells([12, 4], [4, 4], [6, 4], [-1, 0], [false, false]).unwrap();
    assert_eq!(
        gap,
        vec![
            ([1, 0, 4, 4], [0., 0., 1., 1.]),
            ([7, 0, 4, 4], [0., 0., 1., 1.])
        ]
    );
    let overlap = cells([6, 4], [4, 4], [2, 0], [0, 0], [true, false]).unwrap();
    assert_eq!(overlap[0], ([0, 0, 4, 4], [1., 0., 0., 1.]));
    assert_eq!(overlap[1].0, [2, 0, 4, 4]);
    assert!(cells([16384; 2], [2; 2], [3; 2], [0; 2], [false; 2]).is_err());
}
