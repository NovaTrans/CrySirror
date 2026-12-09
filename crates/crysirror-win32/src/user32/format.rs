// SPDX-License-Identifier: MPL-2.0
//! wsprintfA/W: the USER32 subset of printf (no floating point), with a
//! 1024-character output limit.
type Result<T> = std::result::Result<T, u32>;

pub trait Args {
    fn next(&mut self) -> Result<u32>;
    fn text(&mut self, pointer: u32, wide: bool) -> Result<String>;
}

/// Format `fmt`; `wide` is the W form (default %s width).
pub fn wsprintf(fmt: &str, args: &mut dyn Args, wide: bool) -> Result<String> {
    let mut out = String::new();
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut left = false;
        let mut prefix = false;
        let mut zero = false;
        loop {
            match chars.peek() {
                Some('-') => left = true,
                Some('#') => prefix = true,
                Some('0') => zero = true,
                _ => break,
            }
            chars.next();
        }
        let mut width = 0usize;
        while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
            width = width * 10 + d as usize;
            chars.next();
        }
        let mut precision = None;
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut p = 0usize;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                p = p * 10 + d as usize;
                chars.next();
            }
            precision = Some(p);
        }
        let mut size = None;
        while let Some(&m) = chars.peek() {
            if matches!(m, 'l' | 'h' | 'w') {
                size = Some(m);
                chars.next();
            } else if m == 'I' {
                chars.next();
                if chars.peek() == Some(&'6') {
                    chars.next();
                    chars.next();
                    size = Some('L');
                } else {
                    size = Some('l');
                }
            } else {
                break;
            }
        }
        let Some(conv) = chars.next() else { break };
        let body = match conv {
            '%' => "%".into(),
            'c' | 'C' => {
                let v = args.next()?;
                char::from_u32(v & if (conv == 'C') != wide || size == Some('l') { 0xffff } else { 0xff }).unwrap_or('?').to_string()
            }
            's' | 'S' => {
                let v = args.next()?;
                let w = match size {
                    Some('h') => false,
                    Some('l' | 'w') => true,
                    _ => (conv == 'S') != wide,
                };
                let mut t = if v == 0 { "(null)".into() } else { args.text(v, w)? };
                if let Some(p) = precision {
                    t = t.chars().take(p).collect();
                }
                t
            }
            'd' | 'i' => {
                let v = if size == Some('L') { i64::from(args.next()?) | i64::from(args.next()?) << 32 } else { i64::from(args.next()? as i32) };
                let mut d = v.unsigned_abs().to_string();
                if let Some(p) = precision {
                    while d.len() < p {
                        d.insert(0, '0');
                    }
                }
                if v < 0 { format!("-{d}") } else { d }
            }
            'u' | 'x' | 'X' => {
                let v = if size == Some('L') { u64::from(args.next()?) | u64::from(args.next()?) << 32 } else { u64::from(args.next()?) };
                let mut d = match conv {
                    'u' => v.to_string(),
                    'x' => format!("{v:x}"),
                    _ => format!("{v:X}"),
                };
                if let Some(p) = precision {
                    while d.len() < p {
                        d.insert(0, '0');
                    }
                }
                if prefix && conv != 'u' && v != 0 {
                    d.insert_str(0, if conv == 'x' { "0x" } else { "0X" });
                }
                d
            }
            other => {
                // An unknown type copies the character, as USER32 does.
                other.to_string()
            }
        };
        let pad = width.saturating_sub(body.chars().count());
        if left {
            out.push_str(&body);
            out.extend(std::iter::repeat_n(' ', pad));
        } else if zero && matches!(conv, 'd' | 'i' | 'u' | 'x' | 'X') {
            let (sign, digits) = body.split_at(usize::from(body.starts_with('-')));
            out.push_str(sign);
            out.extend(std::iter::repeat_n('0', pad));
            out.push_str(digits);
        } else {
            out.extend(std::iter::repeat_n(' ', pad));
            out.push_str(&body);
        }
        if out.chars().count() >= 1024 {
            return Ok(out.chars().take(1023).collect());
        }
    }
    Ok(out)
}
