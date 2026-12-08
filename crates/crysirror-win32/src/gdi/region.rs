// SPDX-License-Identifier: MPL-2.0
//! GDI regions as Y-X banded rectangle lists, the representation RGNDATA
//! exposes: rectangles sorted by top then left, rectangles in one band
//! share top and bottom, never overlap or touch horizontally, and adjacent
//! bands with identical spans are merged. Shapes (ellipses, round
//! rectangles, polygons) are rasterised by pixel rows with GDI's
//! inclusive-left, exclusive-right sampling at pixel centres.

/// CombineRgn result kinds.
pub const ERROR: u32 = 0;
pub const NULLREGION: u32 = 1;
pub const SIMPLEREGION: u32 = 2;
pub const COMPLEXREGION: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    And,
    Or,
    Xor,
    Diff,
    Copy,
}

impl Op {
    /// RGN_AND 1 .. RGN_COPY 5.
    pub fn from_mode(mode: u32) -> Option<Self> {
        Some(match mode {
            1 => Self::And,
            2 => Self::Or,
            3 => Self::Xor,
            4 => Self::Diff,
            5 => Self::Copy,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    rects: Vec<[i32; 4]>,
}

type Spans = Vec<(i32, i32)>;

fn merge_spans(mut s: Spans) -> Spans {
    s.retain(|&(a, b)| a < b);
    s.sort_unstable();
    let mut out: Spans = Vec::with_capacity(s.len());
    for (a, b) in s {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn combine_spans(a: &Spans, b: &Spans, op: Op) -> Spans {
    let mut xs: Vec<i32> = a.iter().chain(b).flat_map(|&(l, r)| [l, r]).collect();
    xs.sort_unstable();
    xs.dedup();
    let inside = |s: &Spans, x: i32| s.iter().any(|&(l, r)| l <= x && x < r);
    let mut out = Vec::new();
    for w in xs.windows(2) {
        let (ia, ib) = (inside(a, w[0]), inside(b, w[0]));
        let keep = match op {
            Op::And => ia && ib,
            Op::Or => ia || ib,
            Op::Xor => ia != ib,
            Op::Diff => ia && !ib,
            Op::Copy => ia,
        };
        if keep {
            out.push((w[0], w[1]));
        }
    }
    merge_spans(out)
}

impl Region {
    pub fn empty() -> Self {
        Self::default()
    }
    /// A rectangle; inverted coordinates are normalised as CreateRectRgn does.
    pub fn rect(r: [i32; 4]) -> Self {
        let (l, rr) = (r[0].min(r[2]), r[0].max(r[2]));
        let (t, b) = (r[1].min(r[3]), r[1].max(r[3]));
        if l == rr || t == b { Self::empty() } else { Self { rects: vec![[l, t, rr, b]] } }
    }
    pub fn rects(&self) -> &[[i32; 4]] {
        &self.rects
    }
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
    pub fn kind(&self) -> u32 {
        match self.rects.len() {
            0 => NULLREGION,
            1 => SIMPLEREGION,
            _ => COMPLEXREGION,
        }
    }
    pub fn bounds(&self) -> [i32; 4] {
        if self.rects.is_empty() {
            return [0; 4];
        }
        self.rects.iter().fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |a, r| [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[2]), a[3].max(r[3])])
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.rects.iter().any(|r| r[0] <= x && x < r[2] && r[1] <= y && y < r[3])
    }
    pub fn intersects(&self, r: [i32; 4]) -> bool {
        let r = Self::rect(r);
        !self.combine(&r, Op::And).is_empty()
    }
    pub fn offset(&mut self, dx: i32, dy: i32) {
        for r in &mut self.rects {
            *r = [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy];
        }
    }

    /// Build from rows of spans: `rows` is (top, bottom, spans).
    fn from_bands(bands: impl IntoIterator<Item = (i32, i32, Spans)>) -> Self {
        let mut merged: Vec<(i32, i32, Spans)> = Vec::new();
        for (t, b, s) in bands {
            if t >= b || s.is_empty() {
                continue;
            }
            match merged.last_mut() {
                Some(last) if last.1 == t && last.2 == s => last.1 = b,
                _ => merged.push((t, b, s)),
            }
        }
        let rects = merged.into_iter().flat_map(|(t, b, s)| s.into_iter().map(move |(l, r)| [l, t, r, b])).collect();
        Self { rects }
    }

    fn band_edges(&self) -> Vec<i32> {
        self.rects.iter().flat_map(|r| [r[1], r[3]]).collect()
    }
    fn spans_at(&self, y: i32) -> Spans {
        self.rects.iter().filter(|r| r[1] <= y && y < r[3]).map(|r| (r[0], r[2])).collect()
    }

    pub fn combine(&self, other: &Self, op: Op) -> Self {
        if op == Op::Copy {
            return self.clone();
        }
        let mut ys = self.band_edges();
        ys.extend(other.band_edges());
        ys.sort_unstable();
        ys.dedup();
        Self::from_bands(ys.windows(2).map(|w| (w[0], w[1], combine_spans(&self.spans_at(w[0]), &other.spans_at(w[0]), op))).collect::<Vec<_>>())
    }

    /// CreateEllipticRgn over the bounding box (right/bottom exclusive).
    pub fn ellipse(r: [i32; 4]) -> Self {
        Self::round_rect(r, r[2] - r[0], r[3] - r[1])
    }

    /// CreateRoundRectRgn: corner ellipses of `cw` x `ch`.
    pub fn round_rect(r: [i32; 4], cw: i32, ch: i32) -> Self {
        let (l, t, rr, b) = (r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3]));
        let (w, h) = (rr - l, b - t);
        if w <= 0 || h <= 0 {
            return Self::empty();
        }
        let (cw, ch) = (cw.abs().min(w).max(0), ch.abs().min(h).max(0));
        if cw < 2 || ch < 2 {
            return Self::rect([l, t, rr, b]);
        }
        let (a, bb) = (f64::from(cw) / 2.0, f64::from(ch) / 2.0);
        let rows = (0..h).map(|y| {
            // distance of the row centre from the nearer corner-ellipse centre
            let yc = f64::from(y) + 0.5;
            let dy = if yc < bb { bb - yc } else if yc > f64::from(h) - bb { yc - (f64::from(h) - bb) } else { 0.0 };
            let inset = if dy > 0.0 { a - a * (1.0 - (dy / bb).powi(2)).max(0.0).sqrt() } else { 0.0 };
            let inset = inset.round() as i32;
            (t + y, t + y + 1, merge_spans(vec![(l + inset, rr - inset)]))
        });
        Self::from_bands(rows.collect::<Vec<_>>())
    }

    /// CreatePolyPolygonRgn: `fill` ALTERNATE (1) or WINDING (2).
    pub fn polygons(polys: &[Vec<[i32; 2]>], fill: u32) -> Self {
        let edges: Vec<([f64; 2], [f64; 2])> = polys
            .iter()
            .filter(|p| p.len() >= 2)
            .flat_map(|p| (0..p.len()).map(move |i| (p[i], p[(i + 1) % p.len()])))
            .filter(|(a, b)| a[1] != b[1])
            .map(|(a, b)| ([f64::from(a[0]), f64::from(a[1])], [f64::from(b[0]), f64::from(b[1])]))
            .collect();
        if edges.is_empty() {
            return Self::empty();
        }
        let top = edges.iter().map(|(a, b)| a[1].min(b[1])).fold(f64::MAX, f64::min) as i32;
        let bottom = edges.iter().map(|(a, b)| a[1].max(b[1])).fold(f64::MIN, f64::max) as i32;
        let mut rows = Vec::new();
        for y in top..bottom {
            let yc = f64::from(y) + 0.5;
            let mut xs: Vec<(f64, i32)> = edges
                .iter()
                .filter(|(a, b)| (a[1] <= yc) != (b[1] <= yc))
                .map(|(a, b)| (a[0] + (yc - a[1]) * (b[0] - a[0]) / (b[1] - a[1]), if b[1] > a[1] { 1 } else { -1 }))
                .collect();
            xs.sort_by(|p, q| p.0.total_cmp(&q.0));
            let mut spans = Vec::new();
            let mut winding = 0;
            for (i, &(x, dir)) in xs.iter().enumerate() {
                let before = winding;
                winding += dir;
                let inside_after = if fill == 2 { winding != 0 } else { (i + 1) % 2 == 1 };
                let inside_before = if fill == 2 { before != 0 } else { i % 2 == 1 };
                if !inside_before && inside_after {
                    spans.push((x.ceil() as i32, x.ceil() as i32));
                } else if inside_before && !inside_after
                    && let Some(last) = spans.last_mut()
                {
                    last.1 = x.ceil() as i32;
                }
            }
            rows.push((y, y + 1, merge_spans(spans)));
        }
        Self::from_bands(rows)
    }

    /// The rectangle list from RGNDATA (or ExtCreateRegion input).
    pub fn from_rects(rects: &[[i32; 4]]) -> Self {
        rects.iter().fold(Self::empty(), |acc, &r| acc.combine(&Self::rect(r), Op::Or))
    }

    /// RGNDATA: RGNDATAHEADER (32 bytes) then the rectangles.
    pub fn to_data(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(32 + self.rects.len() * 16);
        let bounds = self.bounds();
        for v in [32u32, 1, self.rects.len() as u32, (self.rects.len() * 16) as u32] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in bounds {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for r in &self.rects {
            for v in r {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        b
    }
    pub fn from_data(data: &[u8]) -> Option<Self> {
        let w = |i: usize| data.get(i..i + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()));
        let (size, kind, count) = (w(0)?, w(4)?, w(8)? as usize);
        if size != 32 || kind != 1 || count > 1 << 20 {
            return None;
        }
        let rects: Option<Vec<[i32; 4]>> = (0..count)
            .map(|i| {
                let o = 32 + i * 16;
                Some([w(o)? as i32, w(o + 4)? as i32, w(o + 8)? as i32, w(o + 12)? as i32])
            })
            .collect();
        Some(Self::from_rects(&rects?))
    }

    /// Apply an XFORM (eM11, eM12, eM21, eM22, eDx, eDy) to each rectangle's
    /// corners; non-axis-aligned results use the transformed polygon.
    pub fn transform(&self, m: [f32; 6]) -> Self {
        let p = |x: i32, y: i32| {
            let (x, y) = (x as f32, y as f32);
            [(x * m[0] + y * m[2] + m[4]).round() as i32, (x * m[1] + y * m[3] + m[5]).round() as i32]
        };
        let polys: Vec<Vec<[i32; 2]>> = self.rects.iter().map(|r| vec![p(r[0], r[1]), p(r[2], r[1]), p(r[2], r[3]), p(r[0], r[3])]).collect();
        polys.iter().fold(Self::empty(), |acc, poly| acc.combine(&Self::polygons(std::slice::from_ref(poly), 1), Op::Or))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_and_banding() {
        let a = Region::rect([0, 0, 10, 10]);
        let b = Region::rect([5, 5, 15, 15]);
        let or = a.combine(&b, Op::Or);
        assert_eq!(or.rects(), &[[0, 0, 10, 5], [0, 5, 15, 10], [5, 10, 15, 15]]);
        assert_eq!(a.combine(&b, Op::And).rects(), &[[5, 5, 10, 10]]);
        let diff = a.combine(&b, Op::Diff);
        assert_eq!(diff.rects(), &[[0, 0, 10, 5], [0, 5, 5, 10]]);
        assert_eq!(a.combine(&b, Op::Xor).kind(), COMPLEXREGION);
        assert!(a.combine(&a, Op::Diff).is_empty());
        assert_eq!(Region::from_data(&or.to_data()).unwrap(), or);
    }

    #[test]
    fn shapes() {
        let e = Region::ellipse([0, 0, 20, 10]);
        assert_eq!(e.bounds(), [0, 0, 20, 10]);
        assert!(e.contains(10, 5) && !e.contains(0, 0) && !e.contains(19, 9));
        let tri = Region::polygons(&[vec![[0, 0], [10, 0], [0, 10]]], 1);
        assert!(tri.contains(1, 1) && !tri.contains(9, 9));
        // a self-overlapping pair of squares: ALTERNATE leaves the overlap out
        let two = vec![vec![[0, 0], [10, 0], [10, 10], [0, 10]], vec![[5, 5], [15, 5], [15, 15], [5, 15]]];
        assert!(!Region::polygons(&two, 1).contains(7, 7));
        assert!(Region::polygons(&two, 2).contains(7, 7));
    }
}
