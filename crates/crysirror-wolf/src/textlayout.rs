// SPDX-License-Identifier: MPL-2.0
//! Display codes of messages and text pictures (manual `06specialword`,
//! "文字の性質変化" and "文字表示の制御"), after variable substitution.
//!
//! [`layout`] turns text into positioned items (glyphs, ruby, icons and
//! images) and timed events (`\!` wait for a key, `\.` a quarter second,
//! `\^` close without a key, `\>`/`\<` instant display on/off, `\sp`
//! speed, `\se` a sound) indexed by the number of items shown before them.
//! Glyph advances follow the half/full-width rule of the renderer (half
//! width for ASCII and half-width kana).
//!
//! | code | effect |
//! | --- | --- |
//! | `\f[n]` `\f+[n]` `\fR[n]` `\m[n]` | font size, size step, ruby size, line height |
//! | `\c[n]` `\cE[n]` `\cS[n]` `\cR[n]` | text / edge / shadow / ruby colour (system database type 12) |
//! | `\E` `\wE[n]` `\N` | edge on (width 1 / n), off |
//! | `\-[n]` | narrower (or wider) advance |
//! | `\font[n]` | sub font n (0 the main font) |
//! | `\A+` `\A-` | antialiasing on / off |
//! | `\mx` `\my` `\ax` `\ay` `\bx` | move / place the next character, line start |
//! | `\space[n]` | line spacing |
//! | `\r[base,ruby]` | ruby |
//! | `\i[n]` `\iS[n]` `\img[f]` `\imgS[f]` `\isize[n]` | icons (`BasicData/iconNNN.png`), images (with `<DIV/..>`, `<CUT/..>`, `<ANIME/..>`), image scale |
//! | `<L>` `<C>` `<R>` | line alignment |

/// One drawn element.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Glyph(Glyph),
    Image(Picture),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub c: char,
    pub size: u32,
    pub x: i32,
    pub y: i32,
    pub color: i32,
    /// Edge width and colour index.
    pub edge: Option<(u8, i32)>,
    /// Shadow colour index (offset: system variable 21).
    pub shadow: i32,
    pub font: u8,
    pub antialias: bool,
    /// Ruby glyphs belong to the item before them and appear with it.
    pub ruby: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// Path under `Data/`.
    pub file: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub source: Source,
    pub crisp: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Whole,
    /// Columns, rows, pattern (1-based).
    Div(i32, i32, i32),
    /// X from–to, Y from–to.
    Cut(i32, i32, i32, i32),
    /// Columns, rows, frames per pattern.
    Anime(i32, i32, i32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    WaitKey,
    Pause(u32),
    AutoClose,
    Instant(bool),
    Speed(i32),
    Sound { file: String, volume: i32, frequency: i32 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub items: Vec<Item>,
    /// Events and the number of revealable items before them.
    pub events: Vec<(usize, Event)>,
    pub width: i32,
    pub height: i32,
    /// Items that count for revealing (ruby glyphs ride along).
    pub units: usize,
}

/// Settings of a layout.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub size: u32,
    /// Ruby size (system variable 23).
    pub ruby_size: u32,
    /// Extra pixels between lines (Game.dat line spacing).
    pub line_spacing: i32,
    /// Extra pixels between characters.
    pub char_spacing: i32,
}

pub fn advance(c: char, size: u32) -> i32 {
    let u = c as u32;
    let half = u < 0x80 || (0xff61..=0xff9f).contains(&u);
    if half { size.div_ceil(2) as i32 } else { size as i32 }
}

struct State {
    size: u32,
    ruby_size: u32,
    color: i32,
    edge: Option<(u8, i32)>,
    edge_color: i32,
    shadow: i32,
    ruby_color: i32,
    font: u8,
    antialias: bool,
    narrow: i32,
    image_scale: i32,
    line_height: Option<i32>,
    spacing: i32,
}

pub fn layout(text: &str, style: Style) -> Layout {
    let mut out = Layout::default();
    let mut st = State { size: style.size, ruby_size: style.ruby_size, color: 0, edge: None, edge_color: 0, shadow: 0, ruby_color: 13, font: 0, antialias: true, narrow: 0, image_scale: 100, line_height: None, spacing: style.line_spacing };
    // Items of the current line (indices into out.items) and its state.
    let mut line_start = 0usize;
    let mut line_max = style.size as i32;
    let (mut x, mut y) = (0i32, 0i32);
    let mut base_x = 0i32;
    let mut align = 0u8;
    let mut next_dy = 0i32;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let finish_line = |out: &mut Layout, start: usize, x: i32, align: u8, max: i32, y: i32| {
        let width = x;
        out.width = out.width.max(width);
        let _ = (max, y);
        (start, width, align)
    };
    let mut lines: Vec<(usize, usize, i32, u8)> = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            let (s, w, a) = finish_line(&mut out, line_start, x, align, line_max, y);
            lines.push((s, out.items.len(), w, a));
            y += st.line_height.unwrap_or(line_max) + st.spacing;
            x = base_x;
            line_start = out.items.len();
            line_max = st.size as i32;
            next_dy = 0;
            i += 1;
            continue;
        }
        if c == '\r' {
            i += 1;
            continue;
        }
        if c == '<' && i + 2 < chars.len() && chars[i + 2] == '>' && matches!(chars[i + 1], 'L' | 'C' | 'R') {
            align = match chars[i + 1] {
                'C' => 1,
                'R' => 2,
                _ => 0,
            };
            i += 3;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() {
            let n1 = chars[i + 1];
            match n1 {
                '\\' => {
                    push_glyph(&mut out, &st, '\\', &mut x, y + next_dy, &mut line_max, style.char_spacing);
                    i += 2;
                    continue;
                }
                '!' => {
                    out.events.push((out.units, Event::WaitKey));
                    i += 2;
                    continue;
                }
                '.' => {
                    out.events.push((out.units, Event::Pause(15)));
                    i += 2;
                    continue;
                }
                '^' => {
                    out.events.push((out.units, Event::AutoClose));
                    i += 2;
                    continue;
                }
                '>' => {
                    out.events.push((out.units, Event::Instant(true)));
                    i += 2;
                    continue;
                }
                '<' => {
                    out.events.push((out.units, Event::Instant(false)));
                    i += 2;
                    continue;
                }
                '-' => {
                    let (arg, j) = bracket(&chars, i + 2);
                    st.narrow = num(&arg);
                    i = j;
                    continue;
                }
                _ => {}
            }
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphabetic()) {
                j += 1;
            }
            let mut name: String = chars[i + 1..j].iter().collect();
            // \f+ \A+ \A-
            if j < chars.len() && matches!(chars[j], '+' | '-') && (name == "f" || name == "A") {
                name.push(chars[j]);
                j += 1;
            }
            let has_arg = j < chars.len() && chars[j] == '[';
            let (arg, end) = if has_arg { bracket(&chars, j) } else { (String::new(), j) };
            match name.as_str() {
                "f" => st.size = num(&arg).clamp(1, 512) as u32,
                "f+" => st.size = (st.size as i32 + num(&arg)).clamp(1, 512) as u32,
                "fR" => st.ruby_size = num(&arg).clamp(1, 512) as u32,
                "m" => st.line_height = Some(num(&arg)),
                "c" => st.color = num(&arg),
                "cE" => {
                    st.edge_color = num(&arg);
                    if let Some(e) = &mut st.edge {
                        e.1 = st.edge_color;
                    }
                }
                "cS" => st.shadow = num(&arg),
                "cR" => st.ruby_color = num(&arg),
                "E" => st.edge = Some((1, st.edge_color)),
                "wE" => st.edge = Some((num(&arg).clamp(1, 5) as u8, st.edge_color)),
                "N" => st.edge = None,
                "font" => st.font = num(&arg).clamp(0, 3) as u8,
                "A+" => st.antialias = true,
                "A-" => st.antialias = false,
                "mx" => x += num(&arg),
                "my" => next_dy += num(&arg),
                "ax" => x = num(&arg),
                "ay" => next_dy = num(&arg) - y,
                "bx" => base_x = num(&arg),
                "sp" => out.events.push((out.units, Event::Speed(num(&arg)))),
                "space" => st.spacing = num(&arg),
                "isize" => st.image_scale = num(&arg).max(1),
                "r" => {
                    let (base, ruby) = arg.split_once(',').unwrap_or((arg.as_str(), ""));
                    let start_x = x;
                    for ch in base.chars() {
                        push_glyph(&mut out, &st, ch, &mut x, y + next_dy, &mut line_max, style.char_spacing);
                    }
                    // Ruby centred over the base, above it.
                    let rw: i32 = ruby.chars().map(|ch| advance(ch, st.ruby_size)).sum();
                    let mut rx = start_x + (x - start_x - rw) / 2;
                    for ch in ruby.chars() {
                        out.items.push(Item::Glyph(Glyph { c: ch, size: st.ruby_size, x: rx, y: y + next_dy - st.ruby_size as i32, color: st.ruby_color, edge: st.edge, shadow: st.shadow, font: st.font, antialias: st.antialias, ruby: true }));
                        rx += advance(ch, st.ruby_size);
                    }
                }
                "i" | "iS" => {
                    let n = num(&arg).max(0);
                    let file = if n >= 1000 { format!("BasicData/icon{n}.png") } else { format!("BasicData/icon{n:03}.png") };
                    let s = st.size as i32 * st.image_scale / 100;
                    out.items.push(Item::Image(Picture { file, x, y: y + next_dy, w: s, h: s, source: Source::Whole, crisp: name == "iS" }));
                    out.units += 1;
                    x += s;
                    line_max = line_max.max(s);
                }
                "img" | "imgS" => {
                    let (source, file) = image_spec(&arg);
                    // The image's size is known when drawn; reserve the font
                    // size scaled (the renderer measures the real size).
                    let s = st.size as i32 * st.image_scale / 100;
                    out.items.push(Item::Image(Picture { file, x, y: y + next_dy, w: -st.image_scale, h: s, source, crisp: name == "imgS" }));
                    out.units += 1;
                    x += s;
                }
                "se" => {
                    let (opts, file) = match arg.strip_prefix('<').and_then(|r| r.split_once('>')) {
                        Some((o, f)) => (o.to_owned(), f.to_owned()),
                        None => (String::new(), arg.clone()),
                    };
                    let field = |k: &str| opts.split('/').find_map(|p| p.strip_prefix(k).and_then(|v| v.strip_prefix('='))).map(num);
                    out.events.push((out.units, Event::Sound { file, volume: field("VOL").unwrap_or(100), frequency: field("FREQ").unwrap_or(100) }));
                }
                _ => {}
            }
            i = end;
            continue;
        }
        push_glyph(&mut out, &st, c, &mut x, y + next_dy, &mut line_max, style.char_spacing - st.narrow);
        i += 1;
    }
    let (s, w, a) = finish_line(&mut out, line_start, x, align, line_max, y);
    lines.push((s, out.items.len(), w, a));
    out.height = y + st.line_height.unwrap_or(line_max) + 2;
    // Alignment shifts each line inside the widest one.
    for (s, e, w, a) in lines {
        let dx = match a {
            1 => (out.width - w) / 2,
            2 => out.width - w,
            _ => 0,
        };
        if dx != 0 {
            for item in &mut out.items[s..e] {
                match item {
                    Item::Glyph(g) => g.x += dx,
                    Item::Image(p) => p.x += dx,
                }
            }
        }
    }
    out
}

fn push_glyph(out: &mut Layout, st: &State, c: char, x: &mut i32, y: i32, line_max: &mut i32, spacing: i32) {
    out.items.push(Item::Glyph(Glyph { c, size: st.size, x: *x, y, color: st.color, edge: st.edge, shadow: st.shadow, font: st.font, antialias: st.antialias, ruby: false }));
    out.units += 1;
    *x += advance(c, st.size) + spacing;
    *line_max = (*line_max).max(st.size as i32);
}

/// The text inside `[...]` starting at `chars[at] == '['`, and the index
/// after `]` (nested brackets are kept).
fn bracket(chars: &[char], at: usize) -> (String, usize) {
    if chars.get(at) != Some(&'[') {
        return (String::new(), at);
    }
    let mut depth = 0;
    for (k, &c) in chars.iter().enumerate().skip(at) {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (chars[at + 1..k].iter().collect(), k + 1);
                }
            }
            _ => {}
        }
    }
    (chars[at + 1..].iter().collect(), chars.len())
}

fn num(s: &str) -> i32 {
    crate::vars::parse_int(s)
}

/// `<DIV/X3/Y4/5>file`, `<CUT/X123-150/Y200-300>file`, `<ANIME/X3/Y5/12>file`.
fn image_spec(arg: &str) -> (Source, String) {
    let Some((head, file)) = arg.strip_prefix('<').and_then(|r| r.split_once('>')) else { return (Source::Whole, arg.to_owned()) };
    let parts: Vec<&str> = head.split('/').collect();
    let axis = |k: &str| parts.iter().find_map(|p| p.strip_prefix(k)).unwrap_or("0");
    let last = parts.last().map_or(0, |p| num(p));
    let source = match parts.first().copied() {
        Some("DIV") => Source::Div(num(axis("X")).max(1), num(axis("Y")).max(1), last.max(1)),
        Some("ANIME") => Source::Anime(num(axis("X")).max(1), num(axis("Y")).max(1), last.max(1)),
        Some("CUT") => {
            let range = |s: &str| {
                let (a, b) = s.split_once('-').unwrap_or((s, s));
                (num(a), num(b))
            };
            let (x0, x1) = range(axis("X"));
            let (y0, y1) = range(axis("Y"));
            Source::Cut(x0, x1, y0, y1)
        }
        _ => Source::Whole,
    };
    (source, file.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Style = Style { size: 16, ruby_size: 8, line_spacing: 0, char_spacing: 0 };

    #[test]
    fn codes_lay_out_and_time() {
        let l = layout("a\\c[2]b\\!\\.c\n<R>d", S);
        assert_eq!(l.units, 4);
        assert_eq!(l.events, [(2, Event::WaitKey), (2, Event::Pause(15))]);
        let Item::Glyph(b) = &l.items[1] else { panic!() };
        assert_eq!((b.c, b.color, b.x), ('b', 2, 8));
        let Item::Glyph(d) = &l.items[3] else { panic!() };
        // Right aligned within the widest line (3 half-width glyphs).
        assert_eq!((d.x, d.y), (16, 16));
    }

    #[test]
    fn ruby_and_images() {
        let l = layout("\\r[漢,かん]\\i[5]\\img[<DIV/X3/Y4/5>Pic/a.png]", S);
        assert_eq!(l.units, 3);
        assert!(matches!(&l.items[1], Item::Glyph(g) if g.ruby && g.size == 8));
        assert!(matches!(&l.items[3], Item::Image(p) if p.file == "BasicData/icon005.png"));
        assert!(matches!(&l.items[4], Item::Image(p) if p.source == Source::Div(3, 4, 5) && p.file == "Pic/a.png"));
    }
}
