// SPDX-License-Identifier: MPL-2.0
//! CSS colour values (CSS Color Module Level 4 sRGB forms): `#rgb`, `#rgba`,
//! `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()` and `hsl()`/`hsla()` in comma or
//! space syntax with optional `/ alpha`, numbers or percentages, the 148
//! named colours and `transparent`. Returns straight RGBA8, or None for a
//! value a canvas or style must ignore.

pub fn parse(s: &str) -> Option<[u8; 4]> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        return hex(h);
    }
    let l = s.to_ascii_lowercase();
    if let Some(open) = l.find('(') {
        let name = l[..open].trim();
        let body = l[open + 1..].strip_suffix(')')?;
        return match name {
            "rgb" | "rgba" => rgb(body),
            "hsl" | "hsla" => hsl(body),
            _ => None,
        };
    }
    named(&l)
}

fn hex(h: &str) -> Option<[u8; 4]> {
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let d = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|v| v * 17);
    let dd = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some(match h.len() {
        3 => [d(0)?, d(1)?, d(2)?, 255],
        4 => [d(0)?, d(1)?, d(2)?, d(3)?],
        6 => [dd(0)?, dd(2)?, dd(4)?, 255],
        8 => [dd(0)?, dd(2)?, dd(4)?, dd(6)?],
        _ => return None,
    })
}

/// Arguments split on commas or whitespace, with the alpha after `/`.
fn args(body: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let (main, alpha) = match body.split_once('/') {
        Some((m, a)) => (m, Some(a.trim())),
        None => (body, None),
    };
    let parts: Vec<&str> = if main.contains(',') { main.split(',').map(str::trim).collect() } else { main.split_whitespace().collect() };
    if main.contains(',') && alpha.is_some() {
        return None;
    }
    Some((parts, alpha))
}
fn number(v: &str) -> Option<f64> {
    let n: f64 = v.trim().parse().ok()?;
    n.is_finite().then_some(n)
}
fn alpha(v: &str) -> Option<u8> {
    let a = match v.strip_suffix('%') {
        Some(p) => number(p)? / 100.,
        None => number(v)?,
    };
    Some((a.clamp(0., 1.) * 255.).round() as u8)
}
fn channel(v: &str) -> Option<u8> {
    let c = match v.strip_suffix('%') {
        Some(p) => number(p)? * 2.55,
        None => number(v)?,
    };
    Some(c.round().clamp(0., 255.) as u8)
}
fn rgb(body: &str) -> Option<[u8; 4]> {
    let (p, slash) = args(body)?;
    let a = match (p.len(), slash) {
        (3, None) => 255,
        (3, Some(a)) => alpha(a)?,
        (4, None) => alpha(p[3])?,
        _ => return None,
    };
    Some([channel(p[0])?, channel(p[1])?, channel(p[2])?, a])
}
fn hsl(body: &str) -> Option<[u8; 4]> {
    let (p, slash) = args(body)?;
    let a = match (p.len(), slash) {
        (3, None) => 255,
        (3, Some(a)) => alpha(a)?,
        (4, None) => alpha(p[3])?,
        _ => return None,
    };
    let hue = p[0];
    let h = if let Some(v) = hue.strip_suffix("deg") {
        number(v)?
    } else if let Some(v) = hue.strip_suffix("grad") {
        number(v)? * 0.9
    } else if let Some(v) = hue.strip_suffix("rad") {
        number(v)?.to_degrees()
    } else if let Some(v) = hue.strip_suffix("turn") {
        number(v)? * 360.
    } else {
        number(hue)?
    };
    let pct = |v: &str| number(v.strip_suffix('%').unwrap_or(v)).map(|n| (n / 100.).clamp(0., 1.));
    let (s, l) = (pct(p[1])?, pct(p[2])?);
    let h = h.rem_euclid(360.) / 30.;
    let a2 = s * l.min(1. - l);
    let f = |n: f64| {
        let k = (n + h) % 12.;
        let v = l - a2 * (k - 3.).min(9. - k).clamp(-1., 1.);
        (v * 255.).round().clamp(0., 255.) as u8
    };
    Some([f(0.), f(8.), f(4.), a])
}

fn named(n: &str) -> Option<[u8; 4]> {
    if n == "transparent" {
        return Some([0; 4]);
    }
    let i = NAMES.binary_search_by(|(k, _)| k.cmp(&n)).ok()?;
    let v = NAMES[i].1;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
}

/// CSS named colours, sorted by name.
const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e), ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000),
    ("greenyellow", 0xadff2f), ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3), ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f),
    ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forms() {
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(NAMES.len(), 148);
        assert_eq!(parse("#f80"), Some([255, 136, 0, 255]));
        assert_eq!(parse("#11223344"), Some([0x11, 0x22, 0x33, 0x44]));
        assert_eq!(parse("rgba(255, 0, 0, 0.5)"), Some([255, 0, 0, 128]));
        assert_eq!(parse("rgb(100% 0% 0% / 25%)"), Some([255, 0, 0, 64]));
        assert_eq!(parse("hsl(120, 100%, 50%)"), Some([0, 255, 0, 255]));
        assert_eq!(parse("hsla(240deg 100% 25% / 1)"), Some([0, 0, 128, 255]));
        assert_eq!(parse("RebeccaPurple"), Some([0x66, 0x33, 0x99, 255]));
        assert_eq!(parse("transparent"), Some([0; 4]));
        assert_eq!(parse("nonsense"), None);
        assert_eq!(parse("#12"), None);
    }
}
