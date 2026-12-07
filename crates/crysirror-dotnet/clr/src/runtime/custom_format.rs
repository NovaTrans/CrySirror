//! .NET custom numeric format strings ("0.00", "#,##0", "00%", "0.###E+0",
//! "pos;neg;zero"), applied to an exact decimal expansion of the value.
//! Output uses the invariant culture's symbols; culture-specific symbols are
//! substituted by the caller's number-format profile when needed.

/// An exact decimal value: sign, integer digits and fraction digits.
#[derive(Clone, Debug)]
pub(crate) struct Decimal {
    pub negative: bool,
    pub int: Vec<u8>,
    pub frac: Vec<u8>,
}

impl Decimal {
    pub fn from_integer(negative: bool, magnitude: u128) -> Self {
        Self { negative, int: magnitude.to_string().into_bytes().iter().map(|b| b - b'0').collect(), frac: Vec::new() }
    }

    /// Doubles format from 15 significant digits, as .NET Framework does.
    pub fn from_f64(v: f64, significant: usize) -> Self {
        let negative = v.is_sign_negative() && v != 0.0;
        let s = format!("{:.*e}", significant.saturating_sub(1), v.abs());
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let exp: i32 = e.parse().unwrap_or(0);
        let digits: Vec<u8> = m.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
        let point = exp + 1;
        let (int, frac) = if point <= 0 {
            (vec![0], std::iter::repeat_n(0, (-point) as usize).chain(digits.iter().copied()).collect())
        } else if point as usize >= digits.len() {
            (digits.iter().copied().chain(std::iter::repeat_n(0, point as usize - digits.len())).collect(), Vec::new())
        } else {
            (digits[..point as usize].to_vec(), digits[point as usize..].to_vec())
        };
        let mut d = Self { negative, int, frac };
        d.trim();
        d
    }

    fn trim(&mut self) {
        while self.int.len() > 1 && self.int[0] == 0 {
            self.int.remove(0);
        }
        if self.int.is_empty() {
            self.int.push(0);
        }
        while self.frac.last() == Some(&0) {
            self.frac.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.int.iter().all(|&d| d == 0) && self.frac.iter().all(|&d| d == 0)
    }

    /// Multiply by 10^n (n may be negative).
    fn shift(&mut self, n: i32) {
        let mut all: Vec<u8> = self.int.iter().chain(&self.frac).copied().collect();
        let mut point = self.int.len() as i32 + n;
        if point < 0 {
            let pad = (-point) as usize;
            all.splice(0..0, std::iter::repeat_n(0, pad));
            point = 0;
        }
        while all.len() < point as usize {
            all.push(0);
        }
        self.int = all[..point as usize].to_vec();
        self.frac = all[point as usize..].to_vec();
        self.trim();
    }

    /// Round half away from zero to `places` fraction digits.
    fn round(&mut self, places: usize) {
        if self.frac.len() <= places {
            return;
        }
        let up = self.frac[places] >= 5;
        self.frac.truncate(places);
        if up {
            let mut carry = true;
            for d in self.frac.iter_mut().rev().chain(self.int.iter_mut().rev()) {
                if !carry {
                    break;
                }
                if *d == 9 {
                    *d = 0;
                } else {
                    *d += 1;
                    carry = false;
                }
            }
            if carry {
                self.int.insert(0, 1);
            }
        }
        self.trim();
    }
}

enum Tok {
    Zero,
    Hash,
    Point,
    Comma,
    Percent,
    PerMille,
    Exp { upper: bool, plus: bool, digits: usize },
    Lit(String),
}

fn sections(format: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = format.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                out.last_mut().unwrap().push(c);
            }
            (Some(_), c) => out.last_mut().unwrap().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                out.last_mut().unwrap().push(c);
            }
            (None, '\\') => {
                out.last_mut().unwrap().push('\\');
                if let Some(n) = chars.next() {
                    out.last_mut().unwrap().push(n);
                }
            }
            (None, ';') => out.push(String::new()),
            (None, c) => out.last_mut().unwrap().push(c),
        }
    }
    out
}

fn tokens(section: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let chars: Vec<char> = section.chars().collect();
    let mut i = 0;
    let mut lit = |out: &mut Vec<Tok>, s: String| match out.last_mut() {
        Some(Tok::Lit(l)) => l.push_str(&s),
        _ => out.push(Tok::Lit(s)),
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '0' => out.push(Tok::Zero),
            '#' => out.push(Tok::Hash),
            '.' => out.push(Tok::Point),
            ',' => out.push(Tok::Comma),
            '%' => out.push(Tok::Percent),
            '\u{2030}' => out.push(Tok::PerMille),
            'E' | 'e' => {
                let mut j = i + 1;
                let mut plus = false;
                if j < chars.len() && matches!(chars[j], '+' | '-') {
                    plus = chars[j] == '+';
                    j += 1;
                }
                let start = j;
                while j < chars.len() && chars[j] == '0' {
                    j += 1;
                }
                if j > start {
                    out.push(Tok::Exp { upper: c == 'E', plus, digits: j - start });
                    i = j;
                    continue;
                }
                lit(&mut out, c.to_string());
            }
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    lit(&mut out, n.to_string());
                    i += 1;
                }
            }
            '\'' | '"' => {
                let mut j = i + 1;
                let mut s = String::new();
                while j < chars.len() && chars[j] != c {
                    s.push(chars[j]);
                    j += 1;
                }
                lit(&mut out, s);
                i = j;
            }
            other => lit(&mut out, other.to_string()),
        }
        i += 1;
    }
    out
}

/// Format `value` under a custom pattern (`decimal_sep`, `group_sep`, `negative_sign`).
pub(crate) fn format(value: &Decimal, pattern: &str, symbols: (&str, &str, &str, &str)) -> String {
    let (decimal_sep, group_sep, negative_sign, percent) = symbols;
    let secs = sections(pattern);
    let zero = value.is_zero();
    let (section, explicit_negative) = match (secs.len(), value.negative, zero) {
        (1, _, _) => (secs[0].clone(), false),
        (_, true, false) if !secs[1].is_empty() => (secs[1].clone(), true),
        (3, _, true) if !secs[2].is_empty() => (secs[2].clone(), false),
        _ => (secs[0].clone(), false),
    };
    let toks = tokens(&section);
    // Layout: placeholders before/after the point, scaling commas, grouping.
    let point = toks.iter().position(|t| matches!(t, Tok::Point));
    let int_end = point.unwrap_or(toks.iter().position(|t| matches!(t, Tok::Exp { .. })).unwrap_or(toks.len()));
    let is_ph = |t: &Tok| matches!(t, Tok::Zero | Tok::Hash);
    let int_ph: Vec<usize> = (0..int_end).filter(|&i| is_ph(&toks[i])).collect();
    let frac_ph: Vec<usize> = point
        .map(|p| (p + 1..toks.len()).take_while(|&i| !matches!(toks[i], Tok::Exp { .. })).filter(|&i| is_ph(&toks[i])).collect())
        .unwrap_or_default();
    let exp = toks.iter().find_map(|t| match t {
        Tok::Exp { upper, plus, digits } => Some((*upper, *plus, *digits)),
        _ => None,
    });
    let mut scale = 0i32;
    // Commas immediately before the point (or end of integer part) divide by 1000 each.
    if let Some(&last) = int_ph.last() {
        let mut i = last + 1;
        while i < int_end && matches!(toks[i], Tok::Comma) {
            scale -= 3;
            i += 1;
        }
    }
    let grouping = int_ph.first().is_some_and(|&f| {
        let last = *int_ph.last().unwrap();
        (f..last).any(|i| matches!(toks[i], Tok::Comma))
    });
    for t in &toks {
        match t {
            Tok::Percent => scale += 2,
            Tok::PerMille => scale += 3,
            _ => {}
        }
    }
    let mut v = value.clone();
    v.shift(scale);
    let mut exponent = 0i32;
    if exp.is_some() {
        // Normalize so the integer part has as many digits as placeholders.
        let want = int_ph.len().max(1) as i32;
        if !v.is_zero() {
            let lead = v.int.iter().position(|&d| d != 0).map(|p| (v.int.len() - p) as i32).unwrap_or_else(|| {
                -(v.frac.iter().position(|&d| d != 0).unwrap_or(0) as i32)
            });
            exponent = lead - want;
            v.shift(-exponent);
        }
    }
    v.round(frac_ph.len());
    let min_int = int_ph.iter().position(|&i| matches!(toks[i], Tok::Zero)).map_or(0, |p| int_ph.len() - p);
    let mut int_digits: Vec<u8> = v.int.clone();
    if int_digits == [0] && min_int == 0 {
        int_digits.clear();
    }
    while int_digits.len() < min_int {
        int_digits.insert(0, 0);
    }
    let last_zero_frac = frac_ph.iter().rposition(|&i| matches!(toks[i], Tok::Zero)).map_or(0, |p| p + 1);
    let mut frac_digits: Vec<u8> = v.frac.clone();
    frac_digits.resize(frac_ph.len(), 0);
    let mut keep = frac_digits.len();
    while keep > last_zero_frac && frac_digits[keep - 1] == 0 {
        keep -= 1;
    }
    frac_digits.truncate(keep);
    let int_text: String = {
        let raw: String = int_digits.iter().map(|d| char::from(b'0' + d)).collect();
        if grouping {
            let mut s = String::new();
            for (i, c) in raw.chars().enumerate() {
                if i > 0 && (raw.len() - i) % 3 == 0 {
                    s.push_str(group_sep);
                }
                s.push(c);
            }
            s
        } else {
            raw
        }
    };
    let rounded_zero = v.is_zero() && exponent == 0;
    let mut out = String::new();
    if value.negative && !explicit_negative && !rounded_zero {
        out.push_str(negative_sign);
    }
    let first_int = int_ph.first().copied();
    let mut frac_i = 0;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Zero | Tok::Hash if i < int_end => {
                if Some(i) == first_int {
                    out.push_str(&int_text);
                }
            }
            Tok::Zero | Tok::Hash => {
                if let Some(&d) = frac_digits.get(frac_i) {
                    out.push(char::from(b'0' + d));
                }
                frac_i += 1;
            }
            Tok::Point => {
                if !frac_digits.is_empty() {
                    out.push_str(decimal_sep);
                }
            }
            Tok::Comma => {}
            Tok::Percent => out.push_str(percent),
            Tok::PerMille => out.push('\u{2030}'),
            Tok::Exp { upper, plus, digits } => {
                out.push(if *upper { 'E' } else { 'e' });
                if exponent < 0 {
                    out.push('-');
                } else if *plus {
                    out.push('+');
                }
                out.push_str(&format!("{:0width$}", exponent.unsigned_abs(), width = *digits));
            }
            Tok::Lit(s) => out.push_str(s),
        }
    }
    if first_int.is_none() && !int_text.is_empty() && int_text != "0" {
        // No integer placeholders: the integer part still appears before the point.
        if let Some(p) = out.find(decimal_sep) {
            out.insert_str(p, &int_text);
        }
    }
    out
}

/// A format string that is not a standard one (letter + optional digits).
pub(crate) fn is_custom(format: &str) -> bool {
    let b = format.as_bytes();
    !(b.is_empty() || (b[0].is_ascii_alphabetic() && b[1..].iter().all(u8::is_ascii_digit)))
}

#[cfg(test)]
mod tests {
    use super::*;
    const INV: (&str, &str, &str, &str) = (".", ",", "-", "%");
    fn int(v: i64, p: &str) -> String {
        format(&Decimal::from_integer(v < 0, v.unsigned_abs() as u128), p, INV)
    }
    fn dbl(v: f64, p: &str) -> String {
        format(&Decimal::from_f64(v, 15), p, INV)
    }
    #[test]
    fn dotnet_custom_numeric_examples() {
        assert_eq!(int(5, "00"), "05");
        assert_eq!(int(123, "00"), "123");
        assert_eq!(int(1234567, "#,##0"), "1,234,567");
        assert_eq!(int(-42, "0;(0)"), "(42)");
        assert_eq!(int(0, "0;-0;zero"), "zero");
        assert_eq!(int(0, "#"), "");
        assert_eq!(dbl(1.5, "0.00"), "1.50");
        assert_eq!(dbl(1.2345, "0.##"), "1.23");
        assert_eq!(dbl(0.456, "0%"), "46%");
        assert_eq!(dbl(-0.001, "0.0"), "0.0");
        assert_eq!(dbl(1234.5, "#,0.0"), "1,234.5");
        assert_eq!(dbl(1500000.0, "0,,"), "2");
        assert_eq!(dbl(12345.678, "0.00E+00"), "1.23E+04");
        assert_eq!(dbl(0.5, "#.#"), ".5");
        assert_eq!(dbl(3.0, "0.#"), "3");
        assert_eq!(int(7, "'#'0"), "#7");
    }
}
