// SPDX-License-Identifier: MPL-2.0
//! TLiveCGLabel (0x148d94, 0x148f3c, 0x148fec). Unmapped glyphs advance
//! one cell; rows align independently. Pixels come from the authored sheet.
use crate::{props::p, vm::Object};
use std::collections::BTreeMap;

fn line_width(line: &str, cell: i32) -> i32 {
    cell.saturating_mul(line.chars().count() as i32)
}

pub(crate) fn extent(o: &Object) -> [i32; 2] {
    let (cw, ch) = (
        o.int(p::GLYPHWIDTH, 1).max(0),
        o.int(p::GLYPHHEIGHT, 1).max(0),
    );
    let text = o.caption_text();
    if text.is_empty() {
        return [0, 0];
    }
    let mut width = 0;
    let mut count = 0i32;
    for line in text.split('\n') {
        width = width.max(line_width(line, cw));
        count += 1;
    }
    [
        width,
        count
            .saturating_mul(ch)
            .saturating_add((count - 1).max(0).saturating_mul(o.int(p::LINESPACE, 0)))
            .max(0),
    ]
}

pub(crate) fn cells(o: &Object, sheet: [i32; 2]) -> Vec<([i32; 2], [i32; 4])> {
    let cw = o.int(p::GLYPHWIDTH, 1);
    let ch = o.int(p::GLYPHHEIGHT, 1);
    if cw <= 0 || ch <= 0 || sheet[0] < cw || sheet[1] < ch {
        return vec![];
    }
    let cols = sheet[0] / cw;
    let count = cols.saturating_mul(sheet[1] / ch);
    let mut indices = BTreeMap::new();
    for (i, c) in o.str(p::MAPTEXT).chars().enumerate() {
        indices.entry(c).or_insert(i as i32);
    }
    let mut cells = Vec::new();
    let mut y = 0i32;
    let width = o.width();
    for line in o.caption_text().split('\n') {
        let spare = width.saturating_sub(line_width(line, cw));
        let mut x: i32 = match o.int(p::HALIGN, 0) {
            1 => spare / 2,
            2 => spare,
            _ => 0,
        };
        for c in line.chars() {
            if let Some(&i) = indices.get(&c).filter(|&&i| i < count) {
                cells.push(([x, y], [(i % cols) * cw, (i / cols) * ch, cw, ch]));
            }
            x = x.saturating_add(cw);
        }
        y = y.saturating_add(ch.saturating_add(o.int(p::LINESPACE, 0)));
    }
    cells
}
