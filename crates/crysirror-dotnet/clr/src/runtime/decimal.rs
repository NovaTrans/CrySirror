//! Exact 96-bit System.Decimal values with bounded integer intermediates.
//! Arithmetic, parsing and formatting never use binary floating point.
//! Explicit Single/Double conversions use the selected CoreCLR 8 contract.
use super::*;
use std::cmp::Ordering;

mod binary;
mod span;

const NAME: &str = "System.Decimal";
const LOW: u32 = 0xfa40_0001;
const HIGH: u32 = 0xfa40_0002;
const FLAGS: u32 = 0xfa40_0003;
const MAX: u128 = (1u128 << 96) - 1;
const SIGN: u32 = 0x8000_0000;
const SCALE: u32 = 0x00ff_0000;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

/// CoreCLR's sequential flags/hi32/lo64 storage. Preserve every raw flag bit
/// at the binary boundary; Decimal arithmetic retains its existing validity
/// checks when an untrusted bit pattern is later used as a decimal number.
pub(super) fn native_value_layout(ty: &TypeHandle) -> crate::heap::NativeValueLayout {
    use crate::heap::{NativeScalar, NativeValueKind, NativeValueLayout};
    let word = NativeScalar::U32.layout();
    let low = NativeScalar::I64.layout();
    NativeValueLayout {
        size: 16,
        align: low.align.max(word.align),
        kind: NativeValueKind::Fields(vec![
            (field(ty, FLAGS), 0, word.clone()),
            (field(ty, HIGH), 4, word),
            (field(ty, LOW), 8, low),
        ]),
    }
}
fn overflow() -> Error {
    managed(
        "System.OverflowException",
        "value exceeds the Decimal range",
    )
}
fn format_error() -> Error {
    managed("System.FormatException", "invalid invariant Decimal text")
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Decimal method {} {:?}", e.name, e.signature)).into()
}

/// Exact integral portion for BigInteger conversion. The coefficient is always
/// bounded to 96 bits; division by the stored decimal scale truncates to zero.
pub(super) fn integer_words(vm: &Runtime, value: &Value) -> Result<([u32; 3], bool)> {
    let value = vm
        .decimal_read(value)?
        .ok_or_else(|| invalid("BigInteger conversion requires Decimal"))?;
    let coefficient = value.coefficient / 10u128.pow(value.scale);
    Ok((
        [
            coefficient as u32,
            (coefficient >> 32) as u32,
            (coefficient >> 64) as u32,
        ],
        value.negative,
    ))
}

/// Construct a Decimal from an already range-checked integer magnitude.
pub(super) fn from_integer_words(vm: &mut Runtime, words: [u32; 3], negative: bool) -> Value {
    vm.decimal_value(Decimal {
        coefficient: u128::from(words[0])
            | (u128::from(words[1]) << 32)
            | (u128::from(words[2]) << 64),
        scale: 0,
        negative,
    })
}

/// Shared exact managed conversion for Half's Decimal conversion operators and
/// generic Create paths. The selected Decimal binary profile stays centralized.
pub(super) fn numeric_single(vm: &Runtime, input: &Value) -> Result<f32> {
    let number = vm.decimal_operand(input)?;
    Ok(binary::to_double(number) as f32)
}

pub(super) fn from_numeric_single(vm: &mut Runtime, input: f32) -> Result<Value> {
    Ok(vm.decimal_value(binary::from_single(input)?))
}
pub(super) fn numeric_double(vm: &Runtime, input: &Value) -> Result<f64> {
    Ok(binary::to_double(vm.decimal_operand(input)?))
}
pub(super) fn from_numeric_double(vm: &mut Runtime, input: f64) -> Result<Value> {
    Ok(vm.decimal_value(binary::from_double(input)?))
}
pub(super) fn numeric_nan_zero(vm: &mut Runtime) -> Value {
    vm.decimal_value(Decimal { coefficient: 0, scale: 1, negative: false })
}

/// Eight little-endian words are sufficient for every aligned 96-bit pair and
/// the complete 192-bit product. This is independent of the BigInteger BCL.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Wide([u32; 8]);
impl Wide {
    fn from(value: u128) -> Self {
        let mut words = [0; 8];
        for (i, word) in words.iter_mut().take(4).enumerate() {
            *word = (value >> (i * 32)) as u32;
        }
        Self(words)
    }
    fn compare(&self, other: &Self) -> Ordering {
        self.0.iter().rev().cmp(other.0.iter().rev())
    }
    fn is_zero(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }
    fn fits96(&self) -> bool {
        self.0[3..].iter().all(|word| *word == 0)
    }
    fn low128(&self) -> u128 {
        self.0[..4]
            .iter()
            .enumerate()
            .fold(0, |n, (i, word)| n | (u128::from(*word) << (i * 32)))
    }
    fn add(&mut self, other: &Self) {
        let mut carry = 0u64;
        for i in 0..8 {
            let n = u64::from(self.0[i]) + u64::from(other.0[i]) + carry;
            self.0[i] = n as u32;
            carry = n >> 32;
        }
        debug_assert_eq!(carry, 0);
    }
    fn sub(&mut self, other: &Self) {
        debug_assert!(self.compare(other) != Ordering::Less);
        let mut borrow = 0u64;
        for i in 0..8 {
            let n = u64::from(self.0[i]);
            let sub = u64::from(other.0[i]) + borrow;
            self.0[i] = n.wrapping_sub(sub) as u32;
            borrow = u64::from(n < sub);
        }
        debug_assert_eq!(borrow, 0);
    }
    fn mul_small(&mut self, other: u32) {
        let mut carry = 0u64;
        for word in &mut self.0 {
            let n = u64::from(*word) * u64::from(other) + carry;
            *word = n as u32;
            carry = n >> 32;
        }
        debug_assert_eq!(carry, 0);
    }
    fn pow10(&mut self, count: u32) {
        for _ in 0..count {
            self.mul_small(10);
        }
    }
    fn product(left: u128, right: u128) -> Self {
        let left = Self::from(left);
        let right = Self::from(right);
        let mut out = Self::from(0);
        for i in 0..3 {
            let mut carry = 0u64;
            for j in 0..3 {
                let k = i + j;
                let n = u64::from(left.0[i]) * u64::from(right.0[j]) + u64::from(out.0[k]) + carry;
                out.0[k] = n as u32;
                carry = n >> 32;
            }
            let mut k = i + 3;
            while carry != 0 {
                let n = u64::from(out.0[k]) + carry;
                out.0[k] = n as u32;
                carry = n >> 32;
                k += 1;
            }
        }
        out
    }
    fn div_small(&mut self, divisor: u32) -> u32 {
        let mut remainder = 0u64;
        for word in self.0.iter_mut().rev() {
            let n = (remainder << 32) | u64::from(*word);
            *word = (n / u64::from(divisor)) as u32;
            remainder = n % u64::from(divisor);
        }
        remainder as u32
    }
    fn remainder(&self, divisor: &Self) -> Self {
        debug_assert!(!divisor.is_zero());
        let mut rem = Self::from(0);
        for bit in (0..256).rev() {
            let mut carry = (self.0[bit / 32] >> (bit % 32)) & 1;
            for word in &mut rem.0 {
                let next = *word >> 31;
                *word = (*word << 1) | carry;
                carry = next;
            }
            debug_assert_eq!(carry, 0);
            if rem.compare(divisor) != Ordering::Less {
                rem.sub(divisor);
            }
        }
        rem
    }
}

#[derive(Clone, Copy, Debug)]
struct Decimal {
    coefficient: u128,
    scale: u32,
    negative: bool,
}
impl Decimal {
    const ZERO: Self = Self {
        coefficient: 0,
        scale: 0,
        negative: false,
    };
    fn flags(self) -> u32 {
        (self.scale << 16) | if self.negative { SIGN } else { 0 }
    }
    fn from_integer(value: i128) -> Self {
        Self {
            coefficient: value.unsigned_abs(),
            scale: 0,
            negative: value < 0,
        }
    }
    fn bits(self) -> [i32; 4] {
        [
            self.coefficient as i32,
            (self.coefficient >> 32) as i32,
            (self.coefficient >> 64) as i32,
            self.flags() as i32,
        ]
    }
    fn normalized(mut self) -> Self {
        while self.scale > 0 && self.coefficient % 10 == 0 {
            self.coefficient /= 10;
            self.scale -= 1;
        }
        self
    }
    fn compare(self, other: Self) -> Ordering {
        if self.coefficient == 0 && other.coefficient == 0 {
            return Ordering::Equal;
        }
        if self.negative != other.negative {
            return if self.negative {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let scale = self.scale.max(other.scale);
        let mut left = Wide::from(self.coefficient);
        let mut right = Wide::from(other.coefficient);
        left.pow10(scale - self.scale);
        right.pow10(scale - other.scale);
        let order = left.compare(&right);
        if self.negative {
            order.reverse()
        } else {
            order
        }
    }
    fn fit(coefficient: Wide, scale: u32, negative: bool) -> Result<Self> {
        let mut drop = scale.saturating_sub(28);
        loop {
            let mut quotient = coefficient;
            let mut guard = 0;
            let mut sticky = false;
            for i in 0..drop {
                if i != 0 {
                    sticky |= guard != 0;
                }
                guard = quotient.div_small(10);
            }
            if quotient.fits96() {
                let mut n = quotient.low128();
                if drop != 0 && (guard > 5 || guard == 5 && (sticky || n & 1 != 0)) {
                    n += 1;
                }
                if n <= MAX {
                    return Ok(Self {
                        coefficient: n,
                        scale: scale - drop,
                        negative,
                    });
                }
            }
            if drop == scale {
                return Err(overflow());
            }
            drop += 1;
        }
    }
    fn add(self, mut other: Self, subtract: bool) -> Result<Self> {
        other.negative ^= subtract;
        if self.scale != other.scale {
            let (low, high) = if self.scale < other.scale {
                (self, other)
            } else {
                (other, self)
            };
            if low.coefficient == 0 {
                return Ok(high);
            }
        }
        let scale = self.scale.max(other.scale);
        let mut left = Wide::from(self.coefficient);
        let mut right = Wide::from(other.coefficient);
        left.pow10(scale - self.scale);
        right.pow10(scale - other.scale);
        let preferred = if self.scale <= other.scale {
            self.negative
        } else {
            other.negative
        };
        let negative = if self.negative == other.negative {
            left.add(&right);
            self.negative
        } else {
            match left.compare(&right) {
                Ordering::Greater => {
                    left.sub(&right);
                    self.negative
                }
                Ordering::Less => {
                    right.sub(&left);
                    left = right;
                    other.negative
                }
                Ordering::Equal => {
                    left = Wide::from(0);
                    preferred
                }
            }
        };
        Self::fit(left, scale, negative)
    }
    fn multiply(self, other: Self) -> Result<Self> {
        let scale = self.scale + other.scale;
        let small =
            self.coefficient <= u128::from(u32::MAX) && other.coefficient <= u128::from(u32::MAX);
        // CoreCLR's small-coefficient path preserves scale/sign except for
        // values so tiny that its complete 64-bit product necessarily vanishes.
        if small && scale > 47 || !small && (self.coefficient == 0 || other.coefficient == 0) {
            return Ok(Self::ZERO);
        }
        Self::fit(
            Wide::product(self.coefficient, other.coefficient),
            scale,
            self.negative ^ other.negative,
        )
    }
    fn divide(self, other: Self) -> Result<Self> {
        if other.coefficient == 0 {
            return Err(managed(
                "System.DivideByZeroException",
                "Decimal divisor is zero",
            ));
        }
        let denominator = other.coefficient;
        let mut quotient = self.coefficient / denominator;
        let mut remainder = self.coefficient % denominator;
        let mut scale = self.scale as i32 - other.scale as i32;
        let mut unscale = false;
        loop {
            if remainder == 0 && scale >= 0 {
                break;
            }
            unscale |= remainder != 0;
            if scale == 28 || quotient > MAX / 10 {
                if scale < 0 {
                    return Err(overflow());
                }
                if remainder * 2 > denominator || remainder * 2 == denominator && quotient & 1 != 0
                {
                    quotient += 1;
                }
                if quotient > MAX {
                    if scale == 0 {
                        return Err(overflow());
                    }
                    let tail = quotient % 10;
                    quotient /= 10;
                    scale -= 1;
                    if tail >= 5 {
                        quotient += 1;
                    }
                }
                break;
            }
            let expanded = remainder * 10;
            let digit = expanded / denominator;
            let next = quotient * 10 + digit;
            if next > MAX {
                if scale < 0 {
                    return Err(overflow());
                }
                if remainder * 2 > denominator || remainder * 2 == denominator && quotient & 1 != 0
                {
                    quotient += 1;
                }
                break;
            }
            quotient = next;
            remainder = expanded % denominator;
            scale += 1;
        }
        let mut result = Self {
            coefficient: quotient,
            scale: scale as u32,
            negative: self.negative ^ other.negative,
        };
        if unscale {
            result = result.normalized();
        }
        Ok(result)
    }
    fn remainder(self, other: Self) -> Result<Self> {
        if other.coefficient == 0 {
            return Err(managed(
                "System.DivideByZeroException",
                "Decimal divisor is zero",
            ));
        }
        if self.coefficient == 0 {
            return Ok(self);
        }
        let left = Self {
            negative: false,
            ..self
        };
        let right = Self {
            negative: false,
            ..other
        };
        if left.compare(right) == Ordering::Less {
            return Ok(self);
        }
        let scale = self.scale.max(other.scale);
        let mut left = Wide::from(self.coefficient);
        let mut right = Wide::from(other.coefficient);
        left.pow10(scale - self.scale);
        right.pow10(scale - other.scale);
        let remainder = left.remainder(&right);
        debug_assert!(remainder.fits96());
        Ok(Self {
            coefficient: remainder.low128(),
            scale,
            negative: self.negative,
        })
    }
    fn round(mut self, digits: u32, mode: i32) -> Self {
        if digits >= self.scale {
            return self;
        }
        let divisor = 10u128.pow(self.scale - digits);
        let remainder = self.coefficient % divisor;
        self.coefficient /= divisor;
        self.scale = digits;
        let increase = match mode {
            0 => remainder * 2 > divisor || remainder * 2 == divisor && self.coefficient & 1 != 0,
            1 => remainder * 2 >= divisor,
            2 => false,
            3 => self.negative && remainder != 0,
            4 => !self.negative && remainder != 0,
            _ => unreachable!(),
        };
        if increase {
            self.coefficient += 1;
        }
        self
    }
    fn hash(self) -> i32 {
        if self.coefficient == 0 {
            return 0;
        }
        let value = self.normalized();
        value.bits().iter().fold(0, |hash, word| hash ^ word)
    }
    fn text(self) -> String {
        decimal_point(
            &self.coefficient.to_string(),
            self.scale as usize,
            self.negative && self.coefficient != 0,
        )
    }
}

fn decimal_point(digits: &str, scale: usize, negative: bool) -> String {
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if scale == 0 {
        out.push_str(digits);
    } else if scale >= digits.len() {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', scale - digits.len()));
        out.push_str(digits);
    } else {
        let at = digits.len() - scale;
        out.push_str(&digits[..at]);
        out.push('.');
        out.push_str(&digits[at..]);
    }
    out
}

fn rounded_digits(digits: &str, keep: usize) -> (String, bool) {
    if digits.len() <= keep {
        return (digits.to_owned(), false);
    }
    let mut out = digits.as_bytes()[..keep].to_vec();
    if digits.as_bytes()[keep] >= b'5' {
        let mut at = out.len();
        while at > 0 && out[at - 1] == b'9' {
            out[at - 1] = b'0';
            at -= 1;
        }
        if at == 0 {
            out.insert(0, b'1');
            return (String::from_utf8(out).unwrap(), true);
        }
        out[at - 1] += 1;
    }
    (String::from_utf8(out).unwrap(), false)
}

fn custom_decimal(value: &Decimal, format: &str) -> String {
    let text = value.text();
    let negative = text.starts_with('-');
    let body = text.trim_start_matches('-');
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let digits = |s: &str| s.bytes().map(|b| b - b'0').collect::<Vec<_>>();
    let d = super::custom_format::Decimal { negative, int: digits(int), frac: digits(frac) };
    super::custom_format::format(&d, format, (".", ",", "-", "%"))
}

fn decimal_format(value: Decimal, format: &str) -> Result<String> {
    if format.is_empty() || matches!(format, "G" | "g") {
        return Ok(value.text());
    }
    let bytes = format.as_bytes();
    let kind = bytes[0] as char;
    if !matches!(kind, 'G' | 'g' | 'F' | 'f' | 'N' | 'n' | 'E' | 'e' | 'C' | 'c' | 'P' | 'p') {
        if bytes[0].is_ascii_alphabetic() && bytes[1..].iter().all(u8::is_ascii_digit) {
            return Err(format_error());
        }
        return Ok(custom_decimal(&value, format));
    }
    if !bytes[1..].iter().all(u8::is_ascii_digit) {
        return Ok(custom_decimal(&value, format));
    }
    let mut precision = if bytes.len() == 1 {
        if matches!(kind, 'E' | 'e') {
            6
        } else {
            2
        }
    } else {
        format[1..].parse::<usize>().map_err(|_| {
            Error::Unsupported("Decimal format precision exceeds the selected range".into())
        })?
    };
    if precision > 99 {
        return Err(Error::Unsupported(
            "Decimal format precision above 99 is not implemented".into(),
        ));
    }
    if matches!(kind, 'C' | 'c' | 'P' | 'p') {
        // Percent changes presentation scale, not the public Decimal value.
        // A 96-bit coefficient multiplied by 100 fits in the working u128.
        let scaled = if matches!(kind, 'P' | 'p') {
            if value.scale >= 2 { Decimal { scale: value.scale - 2, ..value } }
            else { Decimal { coefficient: value.coefficient * 10u128.pow(2 - value.scale), scale: 0, ..value } }
        } else { value };
        let body = decimal_format(scaled, &format!("N{precision}"))?;
        return Ok(if matches!(kind, 'C' | 'c') {
            if let Some(magnitude) = body.strip_prefix('-') { format!("(¤{magnitude})") }
            else { format!("¤{body}") }
        } else { format!("{body} %") });
    }
    if matches!(kind, 'F' | 'f' | 'N' | 'n') {
        let rounded = value.round(precision.min(28) as u32, 1);
        let mut digits = rounded.coefficient.to_string();
        if precision > rounded.scale as usize {
            digits.extend(std::iter::repeat_n('0', precision - rounded.scale as usize));
        }
        let mut text = decimal_point(
            &digits,
            precision,
            value.negative && rounded.coefficient != 0,
        );
        if matches!(kind, 'N' | 'n') {
            let end = text.find('.').unwrap_or(text.len());
            let start = usize::from(text.starts_with('-'));
            let mut at = end;
            while at > start + 3 {
                at -= 3;
                text.insert(at, ',');
            }
        }
        return Ok(text);
    }
    if matches!(kind, 'G' | 'g') && precision == 0 {
        precision = value.coefficient.to_string().len();
    }
    let scientific = matches!(kind, 'E' | 'e');
    let keep = if scientific { precision + 1 } else { precision };
    let original = value.coefficient.to_string();
    let mut exponent = if value.coefficient == 0 {
        0
    } else {
        original.len() as i32 - value.scale as i32 - 1
    };
    let (mut digits, carry) = rounded_digits(&original, keep);
    if carry {
        exponent += 1;
        digits.truncate(keep);
    }
    let negative = value.negative && value.coefficient != 0;
    if scientific {
        digits.extend(std::iter::repeat_n('0', keep.saturating_sub(digits.len())));
    } else {
        while digits.len() > 1 && digits.ends_with('0') {
            digits.pop();
        }
    }
    let use_scientific = scientific || exponent < -4 || exponent >= precision as i32;
    if use_scientific {
        let mut out = String::new();
        if negative {
            out.push('-');
        }
        out.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push(if kind.is_ascii_uppercase() { 'E' } else { 'e' });
        out.push(if exponent < 0 { '-' } else { '+' });
        let width = if scientific { 3 } else { 2 };
        out.push_str(&format!(
            "{:0width$}",
            exponent.unsigned_abs(),
            width = width
        ));
        Ok(out)
    } else {
        let point = exponent + 1;
        if point >= digits.len() as i32 {
            digits.extend(std::iter::repeat_n(
                '0',
                (point - digits.len() as i32) as usize,
            ));
            Ok(decimal_point(&digits, 0, negative))
        } else {
            Ok(decimal_point(
                &digits,
                (digits.len() as i32 - point) as usize,
                negative,
            ))
        }
    }
}

fn decimal_parse(text: &str, styles: i32) -> Result<Decimal> {
    // NumberStyles flags through AllowExponent are supported. Hex/binary are
    // invalid Decimal styles; currency symbols require a wider culture model.
    if styles < 0 || styles & !0x1ff != 0 {
        return Err(argument("invalid NumberStyles for Decimal"));
    }
    if styles & 0x100 != 0 {
        return Err(Error::Unsupported(
            "Decimal currency parsing is not implemented".into(),
        ));
    }
    let allow = |flag| styles & flag != 0;
    // CLR numeric whitespace includes vertical tab; Rust's ASCII whitespace
    // predicate deliberately excludes it.
    let whitespace = |byte: u8| matches!(byte, b'\t'..=b'\r' | b' ');
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();
    // Numeric parsers accept trailing NUL terminators, but not an embedded NUL.
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    if allow(1) {
        while start < end && whitespace(bytes[start]) {
            start += 1;
        }
    }
    if allow(2) {
        while end > start && whitespace(bytes[end - 1]) {
            end -= 1;
        }
    }
    let mut negative = false;
    let mut sign_seen = false;
    let mut parenthesized = false;
    if allow(16) && start < end && bytes[start] == b'(' {
        parenthesized = true;
        negative = true;
        sign_seen = true;
        start += 1;
        if start == end || bytes[end - 1] != b')' {
            return Err(format_error());
        }
        end -= 1;
        if allow(2) {
            while end > start && whitespace(bytes[end - 1]) {
                end -= 1;
            }
        }
    }
    if allow(4) && start < end && matches!(bytes[start], b'+' | b'-') && !sign_seen {
        negative = bytes[start] == b'-';
        sign_seen = true;
        start += 1;
    }
    if allow(8) && start < end && matches!(bytes[end - 1], b'+' | b'-') && !sign_seen {
        negative = bytes[end - 1] == b'-';
        sign_seen = true;
        end -= 1;
        if allow(2) {
            while end > start && whitespace(bytes[end - 1]) {
                end -= 1;
            }
        }
    }
    let _ = (parenthesized, sign_seen);
    let mut digits = Vec::new();
    let mut fractional = 0i64;
    let mut decimal = false;
    let mut any = false;
    let mut exponent = 0i64;
    let mut at = start;
    while at < end {
        match bytes[at] {
            b'0'..=b'9' => {
                digits.push(bytes[at]);
                any = true;
                if decimal {
                    fractional = fractional.saturating_add(1);
                }
                at += 1;
            }
            b'.' if allow(32) && !decimal => {
                decimal = true;
                at += 1;
            }
            b',' if allow(64) && !decimal && any => {
                at += 1;
            }
            b'e' | b'E' if allow(128) && any => {
                at += 1;
                let mut sign = 1;
                if at < end && matches!(bytes[at], b'+' | b'-') {
                    if bytes[at] == b'-' {
                        sign = -1;
                    }
                    at += 1;
                }
                if at == end || !bytes[at].is_ascii_digit() {
                    return Err(format_error());
                }
                while at < end && bytes[at].is_ascii_digit() {
                    exponent = (exponent.saturating_mul(10) + i64::from(bytes[at] - b'0'))
                        .min(1_000_000_000);
                    at += 1;
                }
                exponent *= sign;
                break;
            }
            _ => return Err(format_error()),
        }
    }
    if at != end || !any {
        return Err(format_error());
    }
    let first = digits
        .iter()
        .position(|digit| *digit != b'0')
        .unwrap_or(digits.len());
    let significant = &digits[first..];
    let scale = fractional.saturating_sub(exponent);
    if significant.is_empty() {
        return Ok(Decimal {
            coefficient: 0,
            scale: scale.clamp(0, 28) as u32,
            negative,
        });
    }
    if scale < 0 {
        if significant.len() as i64 - scale > 29 {
            return Err(overflow());
        }
        let mut coefficient = 0u128;
        for digit in significant {
            coefficient = coefficient * 10 + u128::from(*digit - b'0');
        }
        coefficient *= 10u128.pow((-scale) as u32);
        if coefficient > MAX {
            return Err(overflow());
        }
        return Ok(Decimal {
            coefficient,
            scale: 0,
            negative,
        });
    }
    let mut drop = (scale - 28).max(significant.len() as i64 - 29).max(0);
    loop {
        if drop > scale {
            return Err(overflow());
        }
        let keep = (significant.len() as i64 - drop).max(0) as usize;
        let mut coefficient = 0u128;
        for digit in &significant[..keep] {
            coefficient = coefficient * 10 + u128::from(*digit - b'0');
        }
        let guard = if drop > 0 && drop <= significant.len() as i64 {
            significant[keep] - b'0'
        } else {
            0
        };
        let sticky = if drop > 0 && keep < significant.len() {
            significant[keep + 1..].iter().any(|digit| *digit != b'0')
        } else {
            false
        };
        if guard > 5 || guard == 5 && (sticky || coefficient & 1 != 0) {
            coefficient += 1;
        }
        if coefficient <= MAX {
            return Ok(Decimal {
                coefficient,
                scale: (scale - drop) as u32,
                negative,
            });
        }
        drop += 1;
    }
}

fn integer_source(value: &Value, name: &str) -> Result<Decimal> {
    if name == "System.Single" {
        let value = match value {
            Value::F32(value) => *value,
            Value::F64(value) => *value as f32,
            _ => return Err(invalid("Single conversion requires a floating operand")),
        };
        return binary::from_single(value);
    }
    if name == "System.Double" {
        let value = match value {
            Value::F32(value) => f64::from(*value),
            Value::F64(value) => *value,
            _ => return Err(invalid("Double conversion requires a floating operand")),
        };
        return binary::from_double(value);
    }
    let signed = match name {
        "System.SByte" => i128::from(value.as_i32()? as i8),
        "System.Byte" => i128::from(value.as_i32()? as u8),
        "System.Int16" => i128::from(value.as_i32()? as i16),
        "System.UInt16" | "System.Char" => i128::from(value.as_i32()? as u16),
        "System.Int32" => i128::from(value.as_i32()?),
        "System.UInt32" => i128::from(value.as_i32()? as u32),
        "System.Int64" => i128::from(value.as_i64()?),
        "System.UInt64" => i128::from(value.as_i64()? as u64),
        "System.Boolean" => i128::from(value.as_i32()? != 0),
        _ => {
            return Err(Error::Unsupported(format!(
                "Decimal conversion from {name} is not implemented"
            )))
        }
    };
    Ok(Decimal::from_integer(signed))
}
fn integer_result(value: Decimal, name: &str, round: bool) -> Result<Value> {
    if name == "System.Single" {
        return Ok(Value::F32(binary::to_double(value) as f32));
    }
    if name == "System.Double" {
        return Ok(Value::F64(binary::to_double(value)));
    }
    let value = value.round(0, if round { 0 } else { 2 });
    let signed = if value.negative {
        -(value.coefficient as i128)
    } else {
        value.coefficient as i128
    };
    let (min, max, wide) = match name {
        "System.SByte" => (i128::from(i8::MIN), i128::from(i8::MAX), false),
        "System.Byte" => (0, i128::from(u8::MAX), false),
        "System.Int16" => (i128::from(i16::MIN), i128::from(i16::MAX), false),
        "System.UInt16" | "System.Char" => (0, i128::from(u16::MAX), false),
        "System.Int32" => (i128::from(i32::MIN), i128::from(i32::MAX), false),
        "System.UInt32" => (0, i128::from(u32::MAX), false),
        "System.Int64" => (i128::from(i64::MIN), i128::from(i64::MAX), true),
        "System.UInt64" => (0, i128::from(u64::MAX), true),
        _ => {
            return Err(Error::Unsupported(format!(
                "Decimal conversion to {name} is not implemented"
            )))
        }
    };
    if signed < min || signed > max {
        return Err(overflow());
    }
    Ok(if wide {
        Value::I64(signed as i64)
    } else {
        Value::I32(signed as i32)
    })
}
fn conversion_type(method: &str) -> Option<&'static str> {
    Some(match method {
        "ToSByte" => "System.SByte",
        "ToByte" => "System.Byte",
        "ToInt16" => "System.Int16",
        "ToUInt16" => "System.UInt16",
        "ToInt32" => "System.Int32",
        "ToUInt32" => "System.UInt32",
        "ToInt64" => "System.Int64",
        "ToUInt64" => "System.UInt64",
        "ToChar" => "System.Char",
        "ToSingle" => "System.Single",
        "ToDouble" => "System.Double",
        _ => return None,
    })
}

impl Runtime {
    fn decimal_value_for(ty: TypeHandle, value: Decimal) -> Value {
        Value::Struct(Box::new(StructValue {
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, LOW), Value::I64(value.coefficient as i64)),
                (
                    field(&ty, HIGH),
                    Value::I32((value.coefficient >> 64) as i32),
                ),
                (field(&ty, FLAGS), Value::I32(value.flags() as i32)),
            ]),
            ty,
        }))
    }
    fn decimal_value(&mut self, value: Decimal) -> Value {
        Self::decimal_value_for(self.builtin_type(NAME), value)
    }
    pub(crate) fn decimal_default(&self, ty: TypeHandle) -> Value {
        Self::decimal_value_for(ty, Decimal::ZERO)
    }
    pub(crate) fn decimal_from_resource_bits(&mut self, bits: [u32; 4]) -> Result<Value> {
        let scale = (bits[3] & SCALE) >> 16;
        if bits[3] & !(SIGN | SCALE) != 0 || scale > 28 {
            return Err(managed(
                "System.BadImageFormatException",
                "invalid resource Decimal flags",
            ));
        }
        Ok(self.decimal_value(Decimal {
            coefficient: u128::from(bits[0])
                | (u128::from(bits[1]) << 32)
                | (u128::from(bits[2]) << 64),
            scale,
            negative: bits[3] & SIGN != 0,
        }))
    }
    pub(crate) fn decimal_linq_add(&mut self, left: &Value, right: &Value) -> Result<Value> {
        self.decimal_charge(1)?;
        let result = self
            .decimal_operand(left)?
            .add(self.decimal_operand(right)?, false)?;
        Ok(self.decimal_value(result))
    }
    pub(crate) fn decimal_linq_divide_count(&mut self, sum: &Value, count: i64) -> Result<Value> {
        self.decimal_charge(1)?;
        let result = self
            .decimal_operand(sum)?
            .divide(Decimal::from_integer(count as i128))?;
        Ok(self.decimal_value(result))
    }
    pub(crate) fn decimal_linq_compare(&self, left: &Value, right: &Value) -> Result<i32> {
        Ok(
            match self
                .decimal_operand(left)?
                .compare(self.decimal_operand(right)?)
            {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            },
        )
    }
    fn decimal_read(&self, value: &Value) -> Result<Option<Decimal>> {
        let value = self.deref(value)?;
        match value {
            Value::Struct(value)
                if value.ty.is_builtin() && self.base_type_name(&value.ty)? == NAME =>
            {
                let low = value
                    .fields
                    .get(&field(&value.ty, LOW))
                    .map(Value::as_i64)
                    .transpose()?
                    .unwrap_or(0) as u64;
                let high = value
                    .fields
                    .get(&field(&value.ty, HIGH))
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or(0) as u32;
                let flags = value
                    .fields
                    .get(&field(&value.ty, FLAGS))
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or(0) as u32;
                let scale = (flags & SCALE) >> 16;
                if flags & !(SIGN | SCALE) != 0 || scale > 28 {
                    return Err(invalid("invalid intrinsic Decimal payload"));
                }
                Ok(Some(Decimal {
                    coefficient: u128::from(low) | (u128::from(high) << 64),
                    scale,
                    negative: flags & SIGN != 0,
                }))
            }
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed { ty, value }
                    if ty.is_builtin() && self.base_type_name(ty)? == NAME =>
                {
                    self.decimal_read(value)
                }
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    }
    fn decimal_operand(&self, value: &Value) -> Result<Decimal> {
        self.decimal_read(value)?
            .ok_or_else(|| invalid("expected Decimal value"))
    }
    fn decimal_write(&mut self, receiver: &Value, value: Decimal) -> Result<()> {
        let value = self.decimal_value(value);
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: slot, .. } => {
                    *slot = value;
                    Ok(())
                }
                _ => Err(invalid("Decimal constructor needs addressable storage")),
            },
            _ => Err(invalid("Decimal constructor needs addressable storage")),
        }
    }
    fn decimal_charge(&mut self, units: usize) -> Result<()> {
        self.steps = self
            .steps
            .checked_add(units as u64)
            .ok_or_else(|| Error::ResourceLimit("Decimal execution budget overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit(
                "Decimal native operation exhausted the execution budget".into(),
            ));
        }
        Ok(())
    }
    fn decimal_provider(&self, value: &Value) -> Result<()> {
        if self.time_invariant_provider(value)? {
            Ok(())
        } else {
            Err(Error::Unsupported(
                "Decimal supports only null/invariant format providers".into(),
            ))
        }
    }
    fn decimal_format_provider(&mut self, value: Decimal, format: &str, provider: &Value) -> VmResult<Vec<u16>> {
        self.decimal_format_output(value, format, provider, false, globalization::NumberFormatTarget::String)?
            .ok_or_else(|| invalid("Decimal String result was truncated").into())
    }
    fn decimal_format_output(&mut self, value: Decimal, format: &str, provider: &Value, utf8: bool, target: globalization::NumberFormatTarget) -> VmResult<Option<Vec<u16>>> {
        let profile = self.number_format_profile(provider)?;
        let standard = profile.standard_format(format);
        let invariant = decimal_format(value, &standard)?;
        self.number_format_output(Some(&profile), &invariant, format, utf8, target, |vm, count| {
            vm.decimal_charge(count)?;
            if matches!(target, globalization::NumberFormatTarget::Span(_)) { vm.decimal_charge(count)?; }
            Ok(())
        })
    }
    fn decimal_string(&self, value: &Value) -> Result<String> {
        Ok(String::from_utf16_lossy(&self.string_value(value)?))
    }
    pub(crate) fn decimal_equal(&self, left: &Value, right: &Value) -> Result<Option<bool>> {
        Ok(
            match (self.decimal_read(left)?, self.decimal_read(right)?) {
                (None, None) => None,
                (Some(left), Some(right)) => Some(left.compare(right) == Ordering::Equal),
                _ => Some(false),
            },
        )
    }
    pub(crate) fn decimal_hash(&self, value: &Value) -> Result<Option<i32>> {
        Ok(self.decimal_read(value)?.map(Decimal::hash))
    }
    pub(crate) fn decimal_text(&self, value: &Value) -> Result<Option<String>> {
        Ok(self.decimal_read(value)?.map(Decimal::text))
    }
    /// The JSON reader validates JSON number syntax before entering this exact
    /// decimal conversion. No host floating-point conversion is involved.
    pub(crate) fn decimal_from_json_number(&mut self, text: &str) -> Result<Value> {
        self.decimal_charge(text.len())?;
        let value = decimal_parse(text, 4 | 32 | 128)?;
        Ok(self.decimal_value(value))
    }
    pub(crate) fn decimal_intrinsic_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        if !owner.is_builtin() || self.base_type_name(owner)? != NAME {
            return Ok(None);
        }
        let (token, value) = match name {
            "Zero" => (0xfa40_0100, Decimal::ZERO),
            "One" => (0xfa40_0101, Decimal::from_integer(1)),
            "MinusOne" => (0xfa40_0102, Decimal::from_integer(-1)),
            "MinValue" => (
                0xfa40_0103,
                Decimal {
                    coefficient: MAX,
                    scale: 0,
                    negative: true,
                },
            ),
            "MaxValue" => (
                0xfa40_0104,
                Decimal {
                    coefficient: MAX,
                    scale: 0,
                    negative: false,
                },
            ),
            _ => return Ok(None),
        };
        let key = field(owner, token);
        let value = Self::decimal_value_for(owner.clone(), value);
        self.statics.entry(key.clone()).or_insert(value);
        Ok(Some((key, owner.clone())))
    }
    pub(crate) fn decimal_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        if !actual.is_builtin()
            || self.base_type_name(actual)? != NAME
            || !external.owner.is_builtin()
            || !external.signature.has_this
        {
            return Ok(None);
        }
        let owner = self.base_type_name(&external.owner)?;
        if !span::interface_method(&owner, external) {
            return Ok(None);
        }
        if !matches!(
            owner.as_str(),
            "System.Object"
                | "System.ValueType"
                | "System.IComparable"
                | "System.IFormattable"
                | "System.ISpanFormattable"
                | "System.IUtf8SpanFormattable"
                | "System.IConvertible"
        ) || !decimal_instance_method(&external.name)
        {
            return Ok(None);
        }
        let mut forwarded = external.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
        Ok(Some(CallTarget::External(forwarded)))
    }
    pub(crate) fn decimal_virtual_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin()
            || !e.signature.has_this
            || args.is_empty()
            || !decimal_instance_method(&e.name)
        {
            return None;
        }
        let owner = match self.base_type_name(&e.owner) {
            Ok(owner) => owner,
            Err(error) => return Some(Err(error.into())),
        };
        if !span::interface_method(&owner, e) {
            return None;
        }
        if !matches!(
            owner.as_str(),
            "System.Object"
                | "System.ValueType"
                | "System.IComparable"
                | "System.IComparable`1"
                | "System.IEquatable`1"
                | "System.IFormattable"
                | "System.ISpanFormattable"
                | "System.IUtf8SpanFormattable"
                | "System.IConvertible"
        ) {
            return None;
        }
        match self.decimal_read(&args[0]) {
            Ok(Some(_)) => Some(self.decimal_dispatch(e, args)),
            Ok(None) => None,
            Err(error) => Some(Err(error.into())),
        }
    }
    pub(crate) fn decimal_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = match self.base_type_name(&e.owner) {
            Ok(owner) => owner,
            Err(error) => return Some(Err(error.into())),
        };
        if let Some(result) = binary::primitive_to_decimal(self, e, args, &owner) {
            return Some(result);
        }
        if owner == NAME {
            return Some(self.decimal_dispatch(e, args));
        }
        if matches!(owner.as_str(), "System.Math" | "System.Convert") && !e.signature.has_this {
            let key = match self.external_key(e) {
                Ok(key) => key,
                Err(error) => return Some(Err(error.into())),
            };
            let decimal_parameter = key.parameter_types.iter().any(|name| name == NAME);
            let decimal_object = args
                .first()
                .is_some_and(|value| self.decimal_read(value).ok().flatten().is_some());
            if decimal_parameter
                || owner == "System.Convert" && (e.name == "ToDecimal" || decimal_object)
            {
                return Some(if owner == "System.Convert" {
                    self.decimal_convert(e, args)
                } else {
                    self.decimal_dispatch(e, args)
                });
            }
        }
        None
    }
    fn decimal_convert(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        self.decimal_charge(1)?;
        let key = self.external_key(e)?;
        let parameters = key
            .parameter_types
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        if args.is_empty() || parameters.len() != args.len() || args.len() > 2 {
            return Err(unsupported(e));
        }
        if args.len() == 2 {
            if parameters[1] != "System.IFormatProvider" {
                return Err(unsupported(e));
            }
            // Numeric IConvertible conversions do not consult a format provider.
            // Keep the established invariant restriction for text conversions.
            let binary_numeric = matches!(e.name.as_str(), "ToSingle" | "ToDouble")
                || e.name == "ToDecimal"
                    && (matches!(parameters[0], "System.Single" | "System.Double")
                        || parameters[0] == "System.Object"
                            && binary::boxed_float(self, &args[0])?.is_some());
            if !binary_numeric && e.name != "ToString" {
                self.decimal_provider(&args[1])?;
            }
        }
        if e.name == "ToDecimal" {
            let value = if matches!(args[0], Value::Null)
                && matches!(parameters[0], "System.String" | "System.Object")
            {
                Decimal::ZERO
            } else if let Some(decimal) = self.decimal_read(&args[0])? {
                decimal
            } else if parameters[0] == "System.String" {
                let text = self.decimal_string(&args[0])?;
                self.decimal_charge(text.len())?;
                decimal_parse(&text, 111)?
            } else if parameters[0] == "System.Object" {
                let object = args[0].as_object()?;
                match self.heap.get(object)?.clone() {
                    ObjectData::String(_)=>{let text=self.decimal_string(&args[0])?;self.decimal_charge(text.len())?;decimal_parse(&text,111)?}
                    ObjectData::Boxed{ty,value}=>{let name=self.type_name(&ty)?;if name=="System.Char" {return Err(managed("System.InvalidCastException","Char cannot be converted to Decimal by IConvertible").into());}integer_source(&value,&name)?}
                    _=>return Err(Error::Unsupported("Convert.ToDecimal(object) requires a selected primitive or Decimal; arbitrary IConvertible is not implemented".into()).into()),
                }
            } else {
                if parameters[0] == "System.Char" {
                    return Err(managed(
                        "System.InvalidCastException",
                        "Char cannot be converted to Decimal by Convert",
                    )
                    .into());
                }
                integer_source(&args[0], parameters[0])?
            };
            return Ok(Some(self.decimal_value(value)));
        }
        let value = self.decimal_operand(&args[0])?;
        if e.name == "ToBoolean" {
            return Ok(Some(Value::I32(i32::from(value.coefficient != 0))));
        }
        if e.name == "ToString" {
            let provider = args.get(1).unwrap_or(&Value::Null);
            let text = self.decimal_format_provider(value, "", provider)?;
            return Ok(Some(Value::Object(self.string_utf16(text)?)));
        }
        if e.name == "ToChar" || e.name == "ToDateTime" {
            return Err(managed(
                "System.InvalidCastException",
                "Decimal does not support this Convert target",
            )
            .into());
        }
        if let Some(target) = conversion_type(&e.name) {
            return Ok(Some(integer_result(value, target, true)?));
        }
        Err(unsupported(e))
    }
    fn decimal_dispatch(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if let Some(result) = span::call(self, e, args) {
            return result;
        }
        self.decimal_charge(1)?;
        let key = self.external_key(e)?;
        let parameters = key
            .parameter_types
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let p = parameters.as_slice();
        let name = e.name.as_str();
        if e.signature.has_this {
            if name == ".ctor" {
                let value = match p {
                    ["System.Int32" | "System.UInt32" | "System.Int64" | "System.UInt64"
                    | "System.Single" | "System.Double"] => integer_source(&args[1], p[0])?,
                    ["System.Int32", "System.Int32", "System.Int32", "System.Boolean", "System.Byte"] =>
                    {
                        let scale = args[5].as_i32()?;
                        if !(0..=28).contains(&scale) {
                            return Err(range("scale must be between 0 and 28").into());
                        }
                        Decimal {
                            coefficient: u128::from(args[1].as_i32()? as u32)
                                | (u128::from(args[2].as_i32()? as u32) << 32)
                                | (u128::from(args[3].as_i32()? as u32) << 64),
                            scale: scale as u32,
                            negative: args[4].as_i32()? != 0,
                        }
                    }
                    ["System.Int32[]"] => {
                        if matches!(args[1], Value::Null) {
                            return Err(managed("System.ArgumentNullException", "bits").into());
                        }
                        let bits = match self.heap.get(args[1].as_object()?)? {
                            ObjectData::Array {
                                element_type,
                                elements,
                                lengths,
                                lower_bounds,
                            } if *element_type == TypeHandle::builtin(8)
                                && lengths.len() == 1
                                && lower_bounds == &[0] =>
                            {
                                elements
                                    .iter()
                                    .map(|v| v.as_i32())
                                    .collect::<Result<Vec<_>>>()?
                            }
                            _ => return Err(invalid("Decimal bits must be Int32[]").into()),
                        };
                        if bits.len() != 4 {
                            return Err(
                                argument("Decimal bits array must contain four elements").into()
                            );
                        }
                        let flags = bits[3] as u32;
                        let scale = (flags & SCALE) >> 16;
                        if flags & !(SIGN | SCALE) != 0 || scale > 28 {
                            return Err(argument("invalid Decimal flags").into());
                        }
                        Decimal {
                            coefficient: u128::from(bits[0] as u32)
                                | (u128::from(bits[1] as u32) << 32)
                                | (u128::from(bits[2] as u32) << 64),
                            scale,
                            negative: flags & SIGN != 0,
                        }
                    }
                    _ => return Err(unsupported(e)),
                };
                self.decimal_write(&args[0], value)?;
                return Ok(None);
            }
            let value = self.decimal_operand(&args[0])?;
            match (name, p) {
                ("ToString", [])
                | ("ToString", ["System.String"])
                | ("ToString", ["System.IFormatProvider"])
                | ("ToString", ["System.String", "System.IFormatProvider"]) => {
                    let format =
                        if p.first() == Some(&"System.String") && !matches!(args[1], Value::Null) {
                            self.decimal_string(&args[1])?
                        } else {
                            String::new()
                        };
                    let provider = if p.last() == Some(&"System.IFormatProvider") { args.last().unwrap() } else { &Value::Null };
                    self.decimal_charge(format.len())?;
                    let text = self.decimal_format_provider(value, &format, provider)?;
                    return Ok(Some(Value::Object(self.string_utf16(text)?)));
                }
                ("Equals", ["System.Object" | "System.Decimal"]) => {
                    return Ok(Some(Value::I32(i32::from(
                        self.decimal_read(&args[1])?
                            .is_some_and(|other| value.compare(other) == Ordering::Equal),
                    ))))
                }
                ("CompareTo", ["System.Object" | "System.Decimal"]) => {
                    if matches!(args[1], Value::Null) && p[0] == "System.Object" {
                        return Ok(Some(Value::I32(1)));
                    }
                    let other = self
                        .decimal_read(&args[1])?
                        .ok_or_else(|| argument("object must be a Decimal"))?;
                    return Ok(Some(Value::I32(order_value(value.compare(other)))));
                }
                ("GetHashCode", []) => return Ok(Some(Value::I32(value.hash()))),
                ("GetTypeCode", []) => return Ok(Some(Value::I32(15))),
                ("ToDecimal", ["System.IFormatProvider"]) => {
                    return Ok(Some(self.decimal_value(value)))
                }
                ("ToBoolean", ["System.IFormatProvider"]) => {
                    return Ok(Some(Value::I32(i32::from(value.coefficient != 0))))
                }
                ("ToChar" | "ToDateTime", ["System.IFormatProvider"]) => {
                    return Err(managed(
                        "System.InvalidCastException",
                        "Decimal IConvertible target is invalid",
                    )
                    .into())
                }
                (_, ["System.IFormatProvider"]) if conversion_type(name).is_some() => {
                    return Ok(Some(integer_result(
                        value,
                        conversion_type(name).unwrap(),
                        true,
                    )?))
                }
                _ => return Err(unsupported(e)),
            }
        }
        if matches!(name, "Parse" | "TryParse") {
            return self.decimal_parse_call(e, args, p);
        }
        if name == "GetBits" && p == [NAME] {
            let bits = self.decimal_operand(&args[0])?.bits();
            return Ok(Some(Value::Object(self.heap.allocate(
                ObjectData::Array {
                    element_type: TypeHandle::builtin(8),
                    lengths: vec![4],
                    lower_bounds: vec![0],
                    elements: bits.into_iter().map(Value::I32).collect(),
                },
            )?)));
        }
        if matches!(name, "op_Implicit" | "op_Explicit") && p.len() == 1 {
            let result_type = self.resolve_sig(
                e.assembly,
                &e.signature.return_type,
                &e.owner.generic_args,
                &e.method_args,
            )?;
            let result_name = self.type_name(&result_type)?;
            if result_name == NAME {
                let value = integer_source(&args[0], p[0])?;
                return Ok(Some(self.decimal_value(value)));
            }
            if p[0] == NAME {
                return Ok(Some(integer_result(
                    self.decimal_operand(&args[0])?,
                    &result_name,
                    false,
                )?));
            }
            return Err(unsupported(e));
        }
        if p == [NAME] && conversion_type(name).is_some() {
            return Ok(Some(integer_result(
                self.decimal_operand(&args[0])?,
                conversion_type(name).unwrap(),
                false,
            )?));
        }
        let result = match (name, p) {
            ("Add" | "op_Addition", [NAME, NAME]) => self
                .decimal_operand(&args[0])?
                .add(self.decimal_operand(&args[1])?, false)?,
            ("Subtract" | "op_Subtraction", [NAME, NAME]) => self
                .decimal_operand(&args[0])?
                .add(self.decimal_operand(&args[1])?, true)?,
            ("Multiply" | "op_Multiply", [NAME, NAME]) => self
                .decimal_operand(&args[0])?
                .multiply(self.decimal_operand(&args[1])?)?,
            ("Divide" | "op_Division", [NAME, NAME]) => self
                .decimal_operand(&args[0])?
                .divide(self.decimal_operand(&args[1])?)?,
            ("Remainder" | "op_Modulus", [NAME, NAME]) => self
                .decimal_operand(&args[0])?
                .remainder(self.decimal_operand(&args[1])?)?,
            ("Negate" | "op_UnaryNegation", [NAME]) => {
                let mut value = self.decimal_operand(&args[0])?;
                value.negative = !value.negative;
                value
            }
            ("op_UnaryPlus", [NAME]) => self.decimal_operand(&args[0])?,
            ("op_Increment", [NAME]) => self
                .decimal_operand(&args[0])?
                .add(Decimal::from_integer(1), false)?,
            ("op_Decrement", [NAME]) => self
                .decimal_operand(&args[0])?
                .add(Decimal::from_integer(1), true)?,
            ("Abs", [NAME]) => Decimal {
                negative: false,
                ..self.decimal_operand(&args[0])?
            },
            ("Truncate", [NAME]) => self.decimal_operand(&args[0])?.round(0, 2),
            ("Floor", [NAME]) => self.decimal_operand(&args[0])?.round(0, 3),
            ("Ceiling", [NAME]) => self.decimal_operand(&args[0])?.round(0, 4),
            ("Round", [NAME])
            | ("Round", [NAME, "System.Int32"])
            | ("Round", [NAME, "System.MidpointRounding"])
            | ("Round", [NAME, "System.Int32", "System.MidpointRounding"]) => {
                let digits = if p.get(1) == Some(&"System.Int32") {
                    args[1].as_i32()?
                } else {
                    0
                };
                if !(0..=28).contains(&digits) {
                    return Err(range("decimal places must be between 0 and 28").into());
                }
                let mode = if p.last() == Some(&"System.MidpointRounding") {
                    args.last().unwrap().as_i32()?
                } else {
                    0
                };
                if !(0..=4).contains(&mode) {
                    return Err(argument("invalid MidpointRounding value").into());
                }
                self.decimal_operand(&args[0])?.round(digits as u32, mode)
            }
            ("Min" | "Max", [NAME, NAME]) => {
                let left = self.decimal_operand(&args[0])?;
                let right = self.decimal_operand(&args[1])?;
                let order = left.compare(right);
                if if name == "Max" {
                    order != Ordering::Less
                } else {
                    order == Ordering::Less
                } {
                    left
                } else {
                    right
                }
            }
            ("Clamp", [NAME, NAME, NAME]) => {
                let value = self.decimal_operand(&args[0])?;
                let min = self.decimal_operand(&args[1])?;
                let max = self.decimal_operand(&args[2])?;
                if min.compare(max) == Ordering::Greater {
                    return Err(argument("minimum exceeds maximum").into());
                }
                if value.compare(min) == Ordering::Less {
                    min
                } else if value.compare(max) == Ordering::Greater {
                    max
                } else {
                    value
                }
            }
            ("Sign", [NAME]) => {
                let value = self.decimal_operand(&args[0])?;
                return Ok(Some(Value::I32(if value.coefficient == 0 {
                    0
                } else if value.negative {
                    -1
                } else {
                    1
                })));
            }
            (
                "Compare"
                | "Equals"
                | "op_Equality"
                | "op_Inequality"
                | "op_LessThan"
                | "op_LessThanOrEqual"
                | "op_GreaterThan"
                | "op_GreaterThanOrEqual",
                [NAME, NAME],
            ) => {
                let order = self
                    .decimal_operand(&args[0])?
                    .compare(self.decimal_operand(&args[1])?);
                let value = match name {
                    "Compare" => order_value(order),
                    "Equals" | "op_Equality" => i32::from(order == Ordering::Equal),
                    "op_Inequality" => i32::from(order != Ordering::Equal),
                    "op_LessThan" => i32::from(order == Ordering::Less),
                    "op_LessThanOrEqual" => i32::from(order != Ordering::Greater),
                    "op_GreaterThan" => i32::from(order == Ordering::Greater),
                    _ => i32::from(order != Ordering::Less),
                };
                return Ok(Some(Value::I32(value)));
            }
            _ => return Err(unsupported(e)),
        };
        Ok(Some(self.decimal_value(result)))
    }
    fn decimal_parse_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
    ) -> VmResult<Option<Value>> {
        let try_parse = e.name == "TryParse";
        let mut p = parameters;
        let mut values = args;
        let out = if try_parse {
            if p.last() != Some(&"System.Decimal&") {
                return Err(unsupported(e));
            }
            let Value::ByRef(address) = args.last().unwrap() else {
                return Err(invalid("TryParse result must be a managed reference").into());
            };
            p = &p[..p.len() - 1];
            values = &args[..args.len() - 1];
            Some(address)
        } else {
            None
        };
        if !matches!(
            p,
            ["System.String"]
                | ["System.String", "System.IFormatProvider"]
                | ["System.String", "System.Globalization.NumberStyles"]
                | [
                    "System.String",
                    "System.Globalization.NumberStyles",
                    "System.IFormatProvider"
                ]
        ) {
            return Err(unsupported(e));
        }
        let styles = if p.get(1) == Some(&"System.Globalization.NumberStyles") {
            values[1].as_i32()?
        } else {
            111
        };
        if styles < 0 || styles & !0x1ff != 0 {
            return Err(argument("invalid NumberStyles for Decimal").into());
        }
        if styles & 0x100 != 0 {
            return Err(
                Error::Unsupported("Decimal currency parsing is not implemented".into()).into(),
            );
        }
        if p.last() == Some(&"System.IFormatProvider") {
            self.decimal_provider(values.last().unwrap())?;
        }
        let parsed = if matches!(values[0], Value::Null) {
            if try_parse {
                Err(format_error())
            } else {
                return Err(managed("System.ArgumentNullException", "s").into());
            }
        } else {
            let text = self.decimal_string(&values[0])?;
            self.decimal_charge(text.len())?;
            decimal_parse(&text, styles)
        };
        if let Some(out) = out {
            let (success, value) = match parsed {
                Ok(value) => (true, value),
                Err(Error::Managed { type_name, .. })
                    if matches!(
                        type_name.as_str(),
                        "System.FormatException" | "System.OverflowException"
                    ) =>
                {
                    (false, Decimal::ZERO)
                }
                Err(error) => return Err(error.into()),
            };
            let value = self.decimal_value(value);
            self.write_byref(out, value)?;
            Ok(Some(Value::I32(i32::from(success))))
        } else {
            Ok(Some(self.decimal_value(parsed?)))
        }
    }
}
fn order_value(order: Ordering) -> i32 {
    match order {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}
fn decimal_instance_method(name: &str) -> bool {
    matches!(
        name,
        "ToString"
            | "TryFormat"
            | "Equals"
            | "GetHashCode"
            | "CompareTo"
            | "GetTypeCode"
            | "ToBoolean"
            | "ToByte"
            | "ToSByte"
            | "ToInt16"
            | "ToUInt16"
            | "ToInt32"
            | "ToUInt32"
            | "ToInt64"
            | "ToUInt64"
            | "ToChar"
            | "ToSingle"
            | "ToDouble"
            | "ToDecimal"
            | "ToDateTime"
            | "ToType"
    )
}
