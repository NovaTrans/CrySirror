// SPDX-License-Identifier: MPL-2.0
//! Message box layout: the visible items of a page as positioned runs.
//!
//! Characters advance by their measured width and wrap at the box width;
//! `<BR>` starts a new line one FONTHEIGHT + LINESPACE below; a style marker
//! (`Item::Style`) starts a run with its colour and font, and its ruby text
//! is centred above the characters of that run, at half the font height
//! (layout inferred). `<DIV>` aligns the lines from its own onward (left,
//! centre, right); indent makes later lines start at the indent point.
//! Kinsoku is not applied.
//! Inline images sit on the line at the current position.
use crate::vm::{Item, Style};

#[derive(Clone, Debug, PartialEq)]
pub enum Run {
    Text { x: i32, y: i32, text: String, color: Option<i32>, font: String, size: i32 },
    Image { x: i32, y: i32, source: String, size: [i32; 2] },
}

pub fn layout(
    items: &[&Item],
    width: i32,
    size: i32,
    pitch: i32,
    measure: &mut dyn FnMut(&str, char, i32) -> i32,
    image_size: &mut dyn FnMut(&str) -> Option<[i32; 2]>,
) -> Vec<Run> {
    let mut out = Vec::new();
    let (mut x, mut y) = (0, 0);
    let mut style = Style::default();
    let mut run = String::new();
    let mut run_x = 0;
    // Ruby span: start x on the current line.
    let mut ruby_x: Option<i32> = None;
    let ruby_size = (size / 2).max(1);
    let mut indent = 0;
    // Alignment in force from a line onward: (line y, align).
    let mut aligns: Vec<(i32, u8)> = Vec::new();

    fn flush(out: &mut Vec<Run>, run: &mut String, run_x: i32, y: i32, style: &Style, size: i32) {
        if !run.is_empty() {
            out.push(Run::Text { x: run_x, y, text: std::mem::take(run), color: style.color, font: style.font.clone(), size });
        }
    }
    let ruby = |out: &mut Vec<Run>, from: Option<i32>, to: i32, y: i32, style: &Style, measure: &mut dyn FnMut(&str, char, i32) -> i32| {
        let Some(from) = from else { return };
        if style.ruby.is_empty() || to <= from {
            return;
        }
        let w: i32 = style.ruby.chars().map(|c| measure(&style.font, c, ruby_size)).sum();
        out.push(Run::Text {
            x: from + (to - from - w) / 2,
            y: y - ruby_size,
            text: style.ruby.clone(),
            color: style.color,
            font: style.font.clone(),
            size: ruby_size,
        });
    };

    for item in items {
        match item {
            Item::Style(s) => {
                flush(&mut out, &mut run, run_x, y, &style, size);
                ruby(&mut out, ruby_x.take(), x, y, &style, measure);
                style = s.clone();
                run_x = x;
                ruby_x = (!style.ruby.is_empty()).then_some(x);
            }
            Item::Char(c) => {
                let w = measure(&style.font, *c, size);
                if x > 0 && width > 0 && x + w > width {
                    flush(&mut out, &mut run, run_x, y, &style, size);
                    ruby(&mut out, ruby_x.map(|_| ruby_x.unwrap()), x, y, &style, measure);
                    x = indent;
                    y += pitch;
                    run_x = indent;
                    ruby_x = ruby_x.map(|_| indent);
                }
                if run.is_empty() {
                    run_x = x;
                }
                run.push(*c);
                x += w;
            }
            Item::Break => {
                flush(&mut out, &mut run, run_x, y, &style, size);
                ruby(&mut out, ruby_x, x, y, &style, measure);
                x = indent;
                y += pitch;
                run_x = indent;
                ruby_x = ruby_x.map(|_| indent);
            }
            Item::Image(source) => {
                flush(&mut out, &mut run, run_x, y, &style, size);
                if let Some(s) = image_size(source) {
                    if x > 0 && width > 0 && x + s[0] > width {
                        x = 0;
                        y += pitch;
                    }
                    out.push(Run::Image { x, y, source: source.clone(), size: s });
                    x += s[0];
                }
                run_x = x;
            }
            Item::Event(_) | Item::Speed(_) => {}
            Item::Align(a) => {
                flush(&mut out, &mut run, run_x, y, &style, size);
                aligns.push((y, *a));
            }
            Item::Indent(on) => {
                indent = if *on { x } else { 0 };
            }
        }
    }
    flush(&mut out, &mut run, run_x, y, &style, size);
    ruby(&mut out, ruby_x, x, y, &style, measure);
    if !aligns.is_empty() && width > 0 {
        // Shift each line by its free width (centre: half; right: all).
        let mut lines: std::collections::BTreeMap<i32, i32> = std::collections::BTreeMap::new();
        for r in &out {
            let (ry, right) = match r {
                Run::Text { x, y, text, font, size, .. } => (*y, *x + text.chars().map(|c| measure(font, c, *size)).sum::<i32>()),
                Run::Image { x, y, size, .. } => (*y, *x + size[0]),
            };
            let e = lines.entry(ry).or_insert(0);
            *e = (*e).max(right);
        }
        let mode_at = |ly: i32| aligns.iter().rev().find(|(y, _)| *y <= ly).map_or(0, |(_, a)| *a);
        for r in &mut out {
            let (rx, ry) = match r {
                Run::Text { x, y, .. } | Run::Image { x, y, .. } => (x, *y),
            };
            // Ruby sits above its line; it follows the line below it.
            let line = if lines.contains_key(&ry) { ry } else { ry + ruby_size };
            let free = width - lines.get(&line).copied().unwrap_or(0);
            match mode_at(line) {
                1 => *rx += free.max(0) / 2,
                2 => *rx += free.max(0),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_colours_ruby_and_images() {
        let red = Item::Style(Style { color: Some(0xFF), font: String::new(), ruby: "かんじ".into() });
        let plain = Item::Style(Style::default());
        let items = [Item::Char('a'), red, Item::Char('漢'), Item::Char('字'), plain, Item::Char('b'), Item::Break, Item::Image("i".into()), Item::Char('c')];
        let refs: Vec<&Item> = items.iter().collect();
        let mut m = |_: &str, c: char, s: i32| if c.is_ascii() { s / 2 } else { s };
        let mut img = |_: &str| Some([30, 20]);
        let runs = layout(&refs, 1000, 20, 26, &mut m, &mut img);
        assert_eq!(runs[0], Run::Text { x: 0, y: 0, text: "a".into(), color: None, font: String::new(), size: 20 });
        assert_eq!(runs[1], Run::Text { x: 10, y: 0, text: "漢字".into(), color: Some(0xFF), font: String::new(), size: 20 });
        // Ruby (3 × 10 px) centred over the 40 px run.
        assert_eq!(runs[2], Run::Text { x: 15, y: -10, text: "かんじ".into(), color: Some(0xFF), font: String::new(), size: 10 });
        assert!(runs.contains(&Run::Image { x: 0, y: 26, source: "i".into(), size: [30, 20] }));
        assert!(runs.contains(&Run::Text { x: 30, y: 26, text: "c".into(), color: None, font: String::new(), size: 20 }));
        // Wrapping at 25 px.
        let runs = layout(&refs[..1].iter().copied().chain(std::iter::repeat_n(&items[0], 5)).collect::<Vec<_>>(), 25, 20, 26, &mut m, &mut img);
        assert!(runs.iter().any(|r| matches!(r, Run::Text { y: 26, .. })));
    }

    #[test]
    fn div_centres_and_indent_continues() {
        let items = [Item::Align(1), Item::Char('a'), Item::Char('b'), Item::Break, Item::Align(0), Item::Char('c'), Item::Indent(true), Item::Char('d'), Item::Break, Item::Char('e')];
        let refs: Vec<&Item> = items.iter().collect();
        let mut m = |_: &str, _: char, _: i32| 10;
        let mut img = |_: &str| None;
        let runs = layout(&refs, 100, 20, 26, &mut m, &mut img);
        assert!(matches!(&runs[0], Run::Text { x: 40, y: 0, .. }));
        assert!(runs.iter().any(|r| matches!(r, Run::Text { x: 0, y: 26, text, .. } if text == "cd")));
        assert!(runs.iter().any(|r| matches!(r, Run::Text { x: 10, y: 52, text, .. } if text == "e")));
    }
}
