//! TLiveMapImage.LoadMap (0x12ffb8). IMP uses inclusive corners and GDI
//! WINDING polygons. Hit tests and hover-image clips use the same region bands.
use crate::lsb::Reader;
use anyhow::{Context, Result, ensure};
use crysirror_win32::gdi::region::Region;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Area {
    pub name: String,
    pub rects: Vec<[i32; 4]>,
}

impl Area {
    pub fn contains(&self, [x, y]: [i32; 2]) -> bool {
        let at = self.rects.partition_point(|r| r[3] <= y);
        self.rects[at..]
            .iter()
            .take_while(|r| r[1] <= y)
            .any(|r| x >= r[0] && x < r[2])
    }
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Vec<Area>> {
    let mut r = Reader::new(bytes);
    let count = r.count(65536)?;
    let mut areas = Vec::with_capacity(count);
    let mut bands = 0usize;
    for _ in 0..count {
        let name = r.string()?;
        let kind = r.u8()?;
        let shape = if kind <= 1 {
            let rect = [
                r.i32()?,
                r.i32()?,
                r.i32()?.checked_add(1).context("right bound")?,
                r.i32()?.checked_add(1).context("bottom bound")?,
            ];
            if kind == 0 {
                Region::rect(rect)
            } else {
                ensure!(
                    i64::from(rect[3]).abs_diff(i64::from(rect[1])) <= 16384,
                    "IMP ellipse exceeds canvas height"
                );
                Region::ellipse(rect)
            }
        } else {
            let count = r.count(65536)?;
            let mut points = Vec::with_capacity(count);
            for _ in 0..count {
                points.push([r.i32()?, r.i32()?]);
            }
            let height = points
                .iter()
                .map(|p| p[1])
                .max()
                .zip(points.iter().map(|p| p[1]).min())
                .map_or(0, |(a, b)| a.abs_diff(b));
            ensure!(
                height <= 16384 && u64::from(height) * (count as u64) <= 16_777_216,
                "IMP polygon scan conversion exceeds budget"
            );
            Region::polygons(&[points], 2)
        };
        bands = bands
            .checked_add(shape.rects().len())
            .context("IMP span count")?;
        ensure!(bands <= 1 << 18, "IMP region band limit");
        areas.push(Area {
            name,
            rects: shape.rects().to_vec(),
        });
    }
    ensure!(r.at == bytes.len(), "trailing IMP data");
    Ok(areas)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inclusive_rectangle_ellipse_and_winding_polygon_share_draw_and_hit_bounds() {
        let mut bytes = 3u32.to_le_bytes().to_vec();
        for (kind, coords) in [
            (0, vec![4i32, 5, 9, 15]),
            (1, vec![0, 0, 8, 8]),
            (2, vec![3, 0, 0, 8, 0, 0, 8]),
        ] {
            bytes.extend(1u32.to_le_bytes());
            bytes.push(b'A' + kind);
            bytes.push(kind);
            for c in coords {
                bytes.extend(c.to_le_bytes());
            }
        }
        let areas = parse(&bytes).unwrap();
        assert!(areas[0].contains([9, 15]));
        assert!(!areas[0].contains([10, 15]));
        assert!(areas[1].contains([4, 4]));
        assert!(!areas[1].contains([0, 0]));
        assert!(areas[2].contains([1, 1]));
        assert!(!areas[2].contains([7, 7]));
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
    }
}
