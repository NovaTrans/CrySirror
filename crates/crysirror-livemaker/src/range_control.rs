//! TLiveSlider/TLiveScrollBar native sheet geometry, pointer capture and repeat.
//! 0x145230..0x145988, 0x146220..0x146e20, 0x14726c..0x147590.
use crate::{lsb::Kind, props::p, vm::Object};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Thumb,
    Arrow(usize),
    Page(bool),
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hold {
    pub object: u32,
    pub part: Part,
    pub offset: i32,
    pub repeat_at: u64,
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub(crate) struct Sheets {
    pub thumb: [i32; 2],
    pub arrows: [i32; 2],
}
pub(crate) struct Geometry {
    axis: usize,
    reverse: bool,
    slider: bool,
    min: i32,
    max: i32,
    value: i32,
    pub size: [i32; 2],
    pub bar: [i32; 4],
    pub thumb: [i32; 4],
    pub arrows: [[i32; 4]; 2],
    travel: i32,
}
fn inside(r: [i32; 4], p: [i32; 2]) -> bool {
    (0..2).all(|i| p[i] >= r[i] && p[i] < r[i].saturating_add(r[i + 2]))
}
impl Geometry {
    pub fn new(o: &Object) -> Self {
        let axis = usize::from(o.flag(p::ORIENTATION, false));
        let across = 1 - axis;
        let slider = o.kind == Kind::SliderNew;
        let reverse = slider && axis == 1;
        let mut bar = o.image_size.unwrap_or_default();
        bar[0] /= 2;
        if o.int(p::BARSIZE, 0) > 0 {
            bar[axis] = o.int(p::BARSIZE, 0);
        }
        let mut thumb = o.range_sheets.thumb;
        thumb[0] /= 3;
        let mut arrow = o.range_sheets.arrows;
        arrow[0] /= 6;
        let mut size = [0; 2];
        if bar.into_iter().all(|x| x > 0) {
            size[across] = bar[across].max(thumb[across]).max(arrow[across]);
            size[axis] = bar[axis]
                .saturating_add(arrow[axis].saturating_mul(2))
                .saturating_add(if slider { thumb[axis] } else { 0 });
        }
        let travel = if slider {
            bar[axis]
        } else {
            bar[axis].saturating_sub(thumb[axis]).max(0)
        };
        let min = o.int(p::MIN, 0);
        let max = o.int(p::MAX, 0);
        let value = o.range_value();
        let gap = f64::from(max) - f64::from(min);
        let offset = if gap > 0.0 {
            ((f64::from(value) - f64::from(min)) / gap * f64::from(travel)).round_ties_even() as i32
        } else {
            0
        };
        let thumb_start =
            arrow[axis].saturating_add(if reverse { travel - offset } else { offset });
        let rect = |s: [i32; 2], at: i32| {
            let mut r = [0, 0, s[0], s[1]];
            r[axis] = at;
            r[across] = (size[across] - s[across]) / 2;
            r
        };
        Self {
            axis,
            reverse,
            slider,
            min,
            max,
            value,
            size,
            travel,
            bar: rect(
                bar,
                arrow[axis].saturating_add(if slider { thumb[axis] / 2 } else { 0 }),
            ),
            thumb: rect(thumb, thumb_start),
            arrows: [rect(arrow, 0), rect(arrow, size[axis] - arrow[axis])],
        }
    }
    pub fn hit(&self, point: [i32; 2]) -> Option<Part> {
        if self.max <= self.min {
            return None;
        }
        if inside(self.thumb, point) {
            return Some(Part::Thumb);
        }
        for (i, &rect) in self.arrows.iter().enumerate() {
            if inside(rect, point) {
                return Some(Part::Arrow(i));
            }
        }
        inside(self.bar, point).then(|| {
            Part::Page(point[self.axis] >= self.thumb[self.axis] + self.thumb[self.axis + 2] / 2)
        })
    }
    pub fn press(&self, point: [i32; 2], object: u32, now: u64) -> Option<Hold> {
        let mut part = self.hit(point)?;
        let mut offset = point[self.axis] - self.thumb[self.axis];
        if self.slider && matches!(part, Part::Page(_)) {
            part = Part::Thumb;
            offset = self.thumb[self.axis + 2] / 2;
        }
        Some(Hold {
            object,
            part,
            offset,
            repeat_at: now.saturating_add(300),
        })
    }
    pub fn apply(&self, hold: Hold, point: [i32; 2], o: &Object) -> i32 {
        if self.max <= self.min {
            return self.value;
        }
        if hold.part == Part::Thumb {
            if self.travel <= 0 {
                return self.value;
            }
            let pos = (i64::from(point[self.axis])
                - i64::from(hold.offset)
                - i64::from(self.arrows[0][self.axis + 2]))
            .clamp(0, i64::from(self.travel));
            let pos = if self.reverse {
                i64::from(self.travel) - pos
            } else {
                pos
            };
            let delta = ((f64::from(self.max) - f64::from(self.min)) * pos as f64 / f64::from(self.travel)).round_ties_even();
            return (i64::from(self.min) + delta as i64) as i32;
        }
        if self.hit(point) != Some(hold.part) {
            return self.value;
        }
        let (forward, step) = match hold.part {
            Part::Arrow(i) => (i == 1, o.int(p::SMALLCHANGE, 0)),
            Part::Page(right) => (right, o.int(p::LARGECHANGE, 0)),
            Part::Thumb => unreachable!(),
        };
        let delta = if forward != self.reverse {
            i64::from(step)
        } else {
            -i64::from(step)
        };
        (i64::from(self.value) + delta).clamp(i64::from(self.min), i64::from(self.max)) as i32
    }

    // (property, destination rect, UV within full authored sheet).
    pub fn paints(&self, hover: Option<Part>, held: Option<Part>) -> Vec<(u8, [i32; 4], [f64; 4])> {
        let mut out = Vec::new();
        let mut cell = |prop, rect: [i32; 4], idx: usize, n: usize| {
            if rect[2] > 0 && rect[3] > 0 {
                out.push((
                    prop,
                    rect,
                    [idx as f64 / n as f64, 0., (idx + 1) as f64 / n as f64, 1.],
                ));
            }
        };
        if !self.slider {
            let pressed = matches!(held, Some(Part::Page(_))) && hover == held;
            cell(p::SOURCE, self.bar, usize::from(pressed), 2);
        } else {
            cell(p::SOURCE, self.bar, 0, 2);
        }
        cell(
            p::THUMBSOURCE,
            self.thumb,
            if held == Some(Part::Thumb) {
                2
            } else {
                usize::from(hover == Some(Part::Thumb))
            },
            3,
        );
        for (i, r) in self.arrows.iter().copied().enumerate() {
            let hot = hover == Some(Part::Arrow(i));
            cell(
                p::BUTTONSOURCE,
                r,
                3 * i
                    + if hot && held == hover {
                        2
                    } else {
                        usize::from(hot)
                    },
                6,
            );
        }
        if self.slider && self.travel > 0 {
            let index = self.axis;
            let endpoint = (self.thumb[index] + self.thumb[index + 2] / 2 - self.bar[index])
                .clamp(0, self.travel);
            let (start, end) = if self.reverse {
                (endpoint, self.travel)
            } else {
                (0, endpoint)
            };
            if end > start {
                let mut rect = self.bar;
                rect[index] = rect[index].saturating_add(start);
                rect[index + 2] = end - start;
                let mut uv = [0.5, 0., 1., 1.];
                let (scale, base) = if index == 0 { (0.5, 0.5) } else { (1., 0.) };
                uv[index] = base + scale * f64::from(start) / f64::from(self.travel);
                uv[index + 2] = base + scale * f64::from(end) / f64::from(self.travel);
                out.insert(1.min(out.len()), (p::SOURCE, rect, uv));
            }
        }
        out
    }
}
