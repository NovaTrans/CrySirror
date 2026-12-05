//! Pure-Rust, arbitrary-precision System.Numerics.BigInteger intrinsics.
//!
//! Guest values contain a sign and an immutable, managed UInt32[] magnitude.
//! The ordinary struct/boxed-value GC traversal owns every payload reference.
//! Native arithmetic is metered against the optional managed execution budget;
//! neither integer width nor successful results are truncated to a host scalar.
use super::*;
use std::cmp::Ordering;

mod modern;
mod text;
mod advanced;
mod conversions;

const NAME: &str = "System.Numerics.BigInteger";
const SIGN: u32 = 0xfa20_0001;
const LIMBS: u32 = 0xfa20_0002;

pub(super) fn numeric_parents(ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    advanced::parents(ty)
}
pub(super) fn numeric_conversion(vm: &mut Runtime, input: &Value, source: &str, target: &str, mode: numeric_types::Mode) -> Result<Option<Value>> {
    let mut work=Work::new(vm.config.max_steps.map(|limit|limit.saturating_sub(vm.steps)));
    let result=conversions::convert(vm,input,source,target,mode,&mut work);
    vm.steps=vm.steps.checked_add(work.used).ok_or_else(||Error::ResourceLimit("BigInteger conversion work overflow".into()))?;
    result
}
pub(super) fn numeric_valid(vm: &Runtime, input: &Value) -> Result<bool> { Ok(vm.big_integer_read(input)?.is_some()) }

/// Host-selected floating conversion behavior for BigInteger.
///
/// CoreCLR 8 and Mono truncate BigInteger-to-Double discarded bits and convert
/// Single through Double. CoreCLR 11 rounds the exact integer once, to nearest
/// with ties to even. This is runtime policy, never inferred from an assembly's
/// target framework: the same IL can execute under either behavior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BigIntegerFloatMode {
    /// Preserve the independently observed CoreCLR 8 / Mono behavior.
    #[default]
    LegacyTruncate,
    /// Use the independently observed CoreCLR 11 single-rounding behavior.
    NearestEven,
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

fn overflow() -> Error {
    managed("System.OverflowException", "BigInteger conversion overflow")
}

fn memory() -> Error {
    managed(
        "System.OutOfMemoryException",
        "BigInteger allocation failed",
    )
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("BigInteger method {} {:?}", e.name, e.signature)).into()
}

/// Limb operations and allocation units share RuntimeConfig::max_steps with IL.
/// An absent budget does not impose an artificial maximum integer width.
struct Work {
    limit: Option<u64>,
    used: u64,
}

impl Work {
    fn new(limit: Option<u64>) -> Self {
        Self { limit, used: 0 }
    }

    fn charge(&mut self, count: usize) -> Result<()> {
        self.used = self
            .used
            .checked_add(u64::try_from(count).map_err(|_| memory())?)
            .ok_or_else(|| Error::ResourceLimit("BigInteger work counter overflow".into()))?;
        if self.limit.is_some_and(|limit| self.used > limit) {
            return Err(Error::ResourceLimit(
                "BigInteger native arithmetic exhausted the execution budget".into(),
            ));
        }
        Ok(())
    }

    fn product(&mut self, left: usize, right: usize) -> Result<()> {
        self.charge(left.checked_mul(right).ok_or_else(memory)?)
    }

    fn words(&mut self, length: usize) -> Result<Vec<u32>> {
        self.charge(length)?;
        let mut words = Vec::new();
        words.try_reserve_exact(length).map_err(|_| memory())?;
        words.resize(length, 0);
        Ok(words)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Integer {
    sign: i8,
    words: Vec<u32>,
}

impl Integer {
    fn normalized(sign: i8, mut words: Vec<u32>) -> Self {
        while words.last() == Some(&0) {
            words.pop();
        }
        Self {
            sign: if words.is_empty() { 0 } else { sign.signum() },
            words,
        }
    }

    fn zero() -> Self {
        Self {
            sign: 0,
            words: Vec::new(),
        }
    }

    fn from_u64(value: u64) -> Self {
        if value == 0 {
            Self::zero()
        } else if value <= u32::MAX as u64 {
            Self {
                sign: 1,
                words: vec![value as u32],
            }
        } else {
            Self {
                sign: 1,
                words: vec![value as u32, (value >> 32) as u32],
            }
        }
    }

    fn from_i64(value: i64) -> Self {
        let mut result = Self::from_u64(value.unsigned_abs());
        if value < 0 {
            result.sign = -1;
        }
        result
    }

    fn bits(&self) -> usize {
        self.words.last().map_or(0, |last| {
            (self.words.len() - 1) * 32 + (32 - last.leading_zeros()) as usize
        })
    }

    fn abs(&self) -> Self {
        let mut result = self.clone();
        result.sign = result.sign.abs();
        result
    }

    fn negated(&self) -> Self {
        let mut result = self.clone();
        result.sign = -result.sign;
        result
    }

    fn compare_words(left: &[u32], right: &[u32]) -> Ordering {
        left.len()
            .cmp(&right.len())
            .then_with(|| left.iter().rev().cmp(right.iter().rev()))
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.sign.cmp(&other.sign).then_with(|| {
            let order = Self::compare_words(&self.words, &other.words);
            if self.sign < 0 {
                order.reverse()
            } else {
                order
            }
        })
    }

    fn add_words(left: &[u32], right: &[u32], work: &mut Work) -> Result<Vec<u32>> {
        let length = left.len().max(right.len());
        let mut result = work.words(length.checked_add(1).ok_or_else(memory)?)?;
        let mut carry = 0u64;
        for (index, output) in result.iter_mut().take(length).enumerate() {
            let sum = u64::from(left.get(index).copied().unwrap_or(0))
                + u64::from(right.get(index).copied().unwrap_or(0))
                + carry;
            *output = sum as u32;
            carry = sum >> 32;
        }
        result[length] = carry as u32;
        Ok(result)
    }

    /// Subtract a smaller magnitude in place. Both slices are canonical.
    fn subtract_words(left: &mut Vec<u32>, right: &[u32]) {
        let mut borrow = 0u64;
        for (index, word) in left.iter_mut().enumerate() {
            let sub = u64::from(right.get(index).copied().unwrap_or(0)) + borrow;
            let original = u64::from(*word);
            *word = original.wrapping_sub(sub) as u32;
            borrow = u64::from(original < sub);
        }
        debug_assert_eq!(borrow, 0);
        while left.last() == Some(&0) {
            left.pop();
        }
    }

    fn add(&self, other: &Self, work: &mut Work) -> Result<Self> {
        work.charge(self.words.len().max(other.words.len()))?;
        if self.sign == 0 {
            return Ok(other.clone());
        }
        if other.sign == 0 {
            return Ok(self.clone());
        }
        if self.sign == other.sign {
            return Ok(Self::normalized(
                self.sign,
                Self::add_words(&self.words, &other.words, work)?,
            ));
        }
        match Self::compare_words(&self.words, &other.words) {
            Ordering::Equal => Ok(Self::zero()),
            Ordering::Greater => {
                let mut words = self.words.clone();
                Self::subtract_words(&mut words, &other.words);
                Ok(Self::normalized(self.sign, words))
            }
            Ordering::Less => {
                let mut words = other.words.clone();
                Self::subtract_words(&mut words, &self.words);
                Ok(Self::normalized(other.sign, words))
            }
        }
    }

    fn subtract(&self, other: &Self, work: &mut Work) -> Result<Self> {
        self.add(&other.negated(), work)
    }

    fn multiply(&self, other: &Self, work: &mut Work) -> Result<Self> {
        if self.sign == 0 || other.sign == 0 {
            return Ok(Self::zero());
        }
        work.product(self.words.len(), other.words.len())?;
        let length = self
            .words
            .len()
            .checked_add(other.words.len())
            .ok_or_else(memory)?;
        let mut words = work.words(length)?;
        for (i, &left) in self.words.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &right) in other.words.iter().enumerate() {
                let product = u64::from(left) * u64::from(right) + u64::from(words[i + j]) + carry;
                words[i + j] = product as u32;
                carry = product >> 32;
            }
            words[i + other.words.len()] = carry as u32;
        }
        Ok(Self::normalized(self.sign * other.sign, words))
    }

    fn divide_small(words: &mut Vec<u32>, divisor: u32) -> u32 {
        let mut remainder = 0u64;
        for word in words.iter_mut().rev() {
            let value = (remainder << 32) | u64::from(*word);
            *word = (value / u64::from(divisor)) as u32;
            remainder = value % u64::from(divisor);
        }
        while words.last() == Some(&0) {
            words.pop();
        }
        remainder as u32
    }

    fn divide_remainder(&self, other: &Self, work: &mut Work) -> Result<(Self, Self)> {
        if other.sign == 0 {
            return Err(managed(
                "System.DivideByZeroException",
                "BigInteger division by zero",
            ));
        }
        work.charge(self.words.len().max(other.words.len()))?;
        if Self::compare_words(&self.words, &other.words) == Ordering::Less {
            return Ok((Self::zero(), self.clone()));
        }
        if other.words.len() == 1 {
            let mut quotient = self.words.clone();
            let remainder = Self::divide_small(&mut quotient, other.words[0]);
            return Ok((
                Self::normalized(self.sign * other.sign, quotient),
                Self::normalized(self.sign, vec![remainder]),
            ));
        }
        // Binary long division: the temporary divisor is shifted exactly once,
        // then shifted in place. Remainders never require a wider host integer.
        let distance = self.bits() - other.bits();
        work.product(
            distance.checked_add(1).ok_or_else(memory)?,
            self.words.len(),
        )?;
        let mut shifted = other.abs().shift_left(distance, work)?.words;
        let mut remainder = self.words.clone();
        let mut quotient = work.words(distance / 32 + 1)?;
        for bit in (0..=distance).rev() {
            if Self::compare_words(&remainder, &shifted) != Ordering::Less {
                Self::subtract_words(&mut remainder, &shifted);
                quotient[bit / 32] |= 1u32 << (bit % 32);
            }
            let mut carry = 0;
            for word in shifted.iter_mut().rev() {
                let next = *word << 31;
                *word = (*word >> 1) | carry;
                carry = next;
            }
            while shifted.last() == Some(&0) {
                shifted.pop();
            }
        }
        Ok((
            Self::normalized(self.sign * other.sign, quotient),
            Self::normalized(self.sign, remainder),
        ))
    }

    fn shift_left(&self, shift: usize, work: &mut Work) -> Result<Self> {
        if self.sign == 0 || shift == 0 {
            work.charge(self.words.len())?;
            return Ok(self.clone());
        }
        let words_shift = shift / 32;
        let bit_shift = shift % 32;
        let length = self
            .words
            .len()
            .checked_add(words_shift)
            .and_then(|n| n.checked_add(usize::from(bit_shift != 0)))
            .ok_or_else(memory)?;
        let mut result = work.words(length)?;
        let mut carry = 0u64;
        for (index, &word) in self.words.iter().enumerate() {
            let shifted = (u64::from(word) << bit_shift) | carry;
            result[index + words_shift] = shifted as u32;
            carry = shifted >> 32;
        }
        if bit_shift != 0 {
            result[length - 1] = carry as u32;
        }
        Ok(Self::normalized(self.sign, result))
    }

    fn any_low_bits(&self, count: usize) -> bool {
        let whole = count / 32;
        self.words.iter().take(whole).any(|&word| word != 0)
            || count % 32 != 0
                && self
                    .words
                    .get(whole)
                    .is_some_and(|&word| word & ((1u32 << (count % 32)) - 1) != 0)
    }

    fn bit(&self, index: usize) -> bool {
        self.words
            .get(index / 32)
            .is_some_and(|word| word & (1u32 << (index % 32)) != 0)
    }

    fn magnitude_right(&self, shift: usize, work: &mut Work) -> Result<Self> {
        if shift >= self.bits() {
            return Ok(Self::zero());
        }
        let words_shift = shift / 32;
        let bit_shift = shift % 32;
        let mut result = work.words(self.words.len() - words_shift)?;
        for (index, word) in result.iter_mut().enumerate() {
            let source = index + words_shift;
            *word = self.words[source] >> bit_shift;
            if bit_shift != 0 {
                *word |= self.words.get(source + 1).copied().unwrap_or(0) << (32 - bit_shift);
            }
        }
        Ok(Self::normalized(1, result))
    }

    fn shift_right(&self, shift: usize, work: &mut Work) -> Result<Self> {
        if self.sign == 0 {
            return Ok(Self::zero());
        }
        let discarded = self.sign < 0 && self.any_low_bits(shift);
        let mut result = self.magnitude_right(shift, work)?;
        if discarded {
            result = result.add(&Self::from_u64(1), work)?;
        }
        if self.sign < 0 {
            result.sign = -result.sign;
        }
        Ok(result)
    }

    fn shifted(&self, shift: i32, left: bool, work: &mut Work) -> Result<Self> {
        let count = shift.unsigned_abs() as usize;
        if left == (shift >= 0) {
            self.shift_left(count, work)
        } else {
            self.shift_right(count, work)
        }
    }

    fn twos_words(&self, length: usize, work: &mut Work) -> Result<Vec<u32>> {
        let mut result = work.words(length)?;
        result[..self.words.len()].copy_from_slice(&self.words);
        if self.sign < 0 {
            let mut carry = 1u64;
            for word in &mut result {
                let converted = u64::from(!*word) + carry;
                *word = converted as u32;
                carry = converted >> 32;
            }
        }
        Ok(result)
    }

    fn bitwise(&self, other: &Self, operation: &str, work: &mut Work) -> Result<Self> {
        let length = self
            .words
            .len()
            .max(other.words.len())
            .checked_add(1)
            .ok_or_else(memory)?;
        let mut left = self.twos_words(length, work)?;
        let right = other.twos_words(length, work)?;
        for (a, b) in left.iter_mut().zip(right) {
            *a = match operation {
                "and" => *a & b,
                "or" => *a | b,
                _ => *a ^ b,
            };
        }
        let sign = if left[length - 1] & 0x8000_0000 == 0 {
            1
        } else {
            -1
        };
        if sign < 0 {
            let mut carry = 1u64;
            for word in &mut left {
                let converted = u64::from(!*word) + carry;
                *word = converted as u32;
                carry = converted >> 32;
            }
        }
        Ok(Self::normalized(sign, left))
    }

    fn from_bytes(bytes: &[u8], work: &mut Work) -> Result<Self> {
        if bytes.is_empty() {
            return Ok(Self::zero());
        }
        let negative = bytes.last().is_some_and(|b| b & 0x80 != 0);
        let mut words = work.words(bytes.len().checked_add(3).ok_or_else(memory)? / 4)?;
        let mut carry = u16::from(negative);
        for (index, &byte) in bytes.iter().enumerate() {
            let byte = if negative {
                let value = u16::from(!byte) + carry;
                carry = value >> 8;
                value as u8
            } else {
                byte
            };
            words[index / 4] |= u32::from(byte) << ((index % 4) * 8);
        }
        Ok(Self::normalized(if negative { -1 } else { 1 }, words))
    }

    fn to_bytes(&self, unsigned: bool, big_endian: bool, work: &mut Work) -> Result<Vec<u8>> {
        if unsigned && self.sign < 0 {
            return Err(overflow());
        }
        if self.sign == 0 {
            return Ok(vec![0]);
        }
        let length = self
            .words
            .len()
            .checked_mul(4)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(memory)?;
        work.charge(length)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| memory())?;
        for &word in &self.words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        while bytes.last() == Some(&0) {
            bytes.pop();
        }
        if self.sign < 0 {
            let mut carry = 1u16;
            for byte in &mut bytes {
                let converted = u16::from(!*byte) + carry;
                *byte = converted as u8;
                carry = converted >> 8;
            }
            if bytes.last().is_some_and(|byte| byte & 0x80 == 0) {
                bytes.push(0xff);
            }
        } else if !unsigned && bytes.last().is_some_and(|byte| byte & 0x80 != 0) {
            bytes.push(0);
        }
        if big_endian {
            bytes.reverse();
        }
        Ok(bytes)
    }

    fn byte_count(&self, unsigned: bool, work: &mut Work) -> Result<usize> {
        if unsigned && self.sign < 0 {
            return Err(overflow());
        }
        let Some(&last) = self.words.last() else {
            return Ok(1);
        };
        work.charge(self.words.len())?;
        let high_bits = 32 - last.leading_zeros();
        let mut bytes = (self.words.len() - 1)
            .checked_mul(4)
            .and_then(|count| count.checked_add(high_bits.div_ceil(8) as usize))
            .ok_or_else(memory)?;
        if !unsigned && high_bits.is_multiple_of(8) {
            let power_of_two = last.is_power_of_two()
                && self.words[..self.words.len() - 1]
                    .iter()
                    .all(|&word| word == 0);
            if self.sign > 0 || !power_of_two {
                bytes = bytes.checked_add(1).ok_or_else(memory)?;
            }
        }
        Ok(bytes)
    }

    fn decimal(&self, work: &mut Work) -> Result<String> {
        if self.sign == 0 {
            return Ok("0".into());
        }
        work.charge(self.words.len())?;
        let mut words = work.words(self.words.len())?;
        words.copy_from_slice(&self.words);
        let mut groups = Vec::new();
        while !words.is_empty() {
            work.charge(words.len())?;
            groups.try_reserve(1).map_err(|_| memory())?;
            groups.push(Self::divide_small(&mut words, 1_000_000_000));
        }
        let capacity = groups
            .len()
            .checked_mul(9)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(memory)?;
        work.charge(capacity)?;
        let mut text = String::new();
        text.try_reserve_exact(capacity).map_err(|_| memory())?;
        if self.sign < 0 {
            text.push('-');
        }
        text.push_str(&groups.pop().unwrap().to_string());
        for group in groups.iter().rev() {
            text.push_str(&format!("{group:09}"));
        }
        Ok(text)
    }

    fn parse_decimal(text: &[u16], style: i32, work: &mut Work) -> Result<Option<Self>> {
        let whitespace = |c: u16| c == 32 || (9..=13).contains(&c);
        let mut start = 0;
        let mut end = text.len();
        if style & 1 != 0 {
            while start < end && whitespace(text[start]) {
                start += 1;
            }
        }
        // Number parsing permits terminal NULs, including after trailing space.
        while end > start && text[end - 1] == 0 {
            end -= 1;
        }
        if style & 2 != 0 {
            while end > start && whitespace(text[end - 1]) {
                end -= 1;
            }
        }
        let mut sign = 1;
        if style & 4 != 0 && start < end && matches!(text[start], 43 | 45) {
            if text[start] == 45 {
                sign = -1;
            }
            start += 1;
        }
        if start == end {
            return Ok(None);
        }
        let mut words: Vec<u32> = Vec::new();
        for &character in &text[start..end] {
            if !(48..=57).contains(&character) {
                return Ok(None);
            }
            work.charge(words.len().checked_add(1).ok_or_else(memory)?)?;
            let mut carry = u64::from(character - 48);
            for word in &mut words {
                let value = u64::from(*word) * 10 + carry;
                *word = value as u32;
                carry = value >> 32;
            }
            if carry != 0 {
                words.try_reserve(1).map_err(|_| memory())?;
                words.push(carry as u32);
            }
        }
        Ok(Some(Self::normalized(sign, words)))
    }

    fn to_u64(&self) -> Result<u64> {
        if self.sign < 0 || self.words.len() > 2 {
            return Err(overflow());
        }
        Ok(u64::from(self.words.first().copied().unwrap_or(0))
            | (u64::from(self.words.get(1).copied().unwrap_or(0)) << 32))
    }

    fn to_i64(&self) -> Result<i64> {
        let magnitude = self.abs().to_u64()?;
        if self.sign >= 0 {
            i64::try_from(magnitude).map_err(|_| overflow())
        } else if magnitude <= 1u64 << 63 {
            Ok(magnitude.wrapping_neg() as i64)
        } else {
            Err(overflow())
        }
    }

    fn from_f64(value: f64, work: &mut Work) -> Result<Self> {
        if !value.is_finite() {
            return Err(overflow());
        }
        let bits = value.to_bits();
        let biased = ((bits >> 52) & 0x7ff) as i32;
        if biased == 0 {
            return Ok(Self::zero());
        }
        let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let shift = biased - 1023 - 52;
        let value = Self::from_u64(mantissa);
        let mut value = if shift >= 0 {
            value.shift_left(shift as usize, work)?
        } else {
            value.magnitude_right((-shift) as usize, work)?
        };
        if bits >> 63 != 0 {
            value.sign = -value.sign;
        }
        Ok(value)
    }

    /// Round the integer directly to IEEE binary32/64 (ties to even).
    /// This avoids double rounding when converting a large integer to Single.
    fn ieee_bits(
        &self,
        precision: usize,
        exponent_bits: usize,
        round: bool,
        work: &mut Work,
    ) -> Result<u64> {
        let width = precision + exponent_bits;
        let sign_bit = u64::from(self.sign < 0) << (width - 1);
        let bits = self.bits();
        if bits == 0 {
            return Ok(0);
        }
        let bias = (1usize << (exponent_bits - 1)) - 1;
        let mut exponent = bits - 1;
        let infinity = ((1u64 << exponent_bits) - 1) << (precision - 1);
        if exponent > bias {
            return Ok(sign_bit | infinity);
        }
        let mut mantissa = if bits <= precision {
            self.abs().to_u64()? << (precision - bits)
        } else {
            let shift = bits - precision;
            let mut top = self.magnitude_right(shift, work)?.to_u64()?;
            if round && self.bit(shift - 1) && (self.any_low_bits(shift - 1) || top & 1 != 0) {
                top += 1;
            }
            top
        };
        if mantissa == 1u64 << precision {
            mantissa >>= 1;
            exponent += 1;
            if exponent > bias {
                return Ok(sign_bit | infinity);
            }
        }
        let fraction_mask = (1u64 << (precision - 1)) - 1;
        Ok(sign_bit | (((exponent + bias) as u64) << (precision - 1)) | (mantissa & fraction_mask))
    }

    fn pow(&self, exponent: i32, work: &mut Work) -> Result<Self> {
        if exponent < 0 {
            return Err(managed(
                "System.ArgumentOutOfRangeException",
                "negative exponent",
            ));
        }
        let mut exponent = exponent as u32;
        let mut base = self.clone();
        let mut result = Self::from_u64(1);
        while exponent != 0 {
            work.charge(1)?;
            if exponent & 1 != 0 {
                result = result.multiply(&base, work)?;
            }
            exponent >>= 1;
            if exponent != 0 {
                base = base.multiply(&base, work)?;
            }
        }
        Ok(result)
    }

    fn mod_pow(&self, exponent: &Self, modulus: &Self, work: &mut Work) -> Result<Self> {
        if exponent.sign < 0 {
            return Err(managed(
                "System.ArgumentOutOfRangeException",
                "negative exponent",
            ));
        }
        if modulus.sign == 0 {
            return Err(managed("System.DivideByZeroException", "zero modulus"));
        }
        let mut result = Self::from_u64(1).divide_remainder(modulus, work)?.1;
        let mut base = self.divide_remainder(modulus, work)?.1;
        for bit in 0..exponent.bits() {
            work.charge(1)?;
            if exponent.bit(bit) {
                result = result
                    .multiply(&base, work)?
                    .divide_remainder(modulus, work)?
                    .1;
            }
            if bit + 1 < exponent.bits() {
                base = base
                    .multiply(&base, work)?
                    .divide_remainder(modulus, work)?
                    .1;
            }
        }
        Ok(result)
    }

    fn gcd(&self, other: &Self, work: &mut Work) -> Result<Self> {
        let mut left = self.abs();
        let mut right = other.abs();
        while right.sign != 0 {
            work.charge(1)?;
            let remainder = left.divide_remainder(&right, work)?.1;
            left = right;
            right = remainder;
        }
        Ok(left)
    }

    fn hash(&self) -> i32 {
        // Hash codes need the equality contract, not another CLR's randomized
        // implementation detail. Canonical sign/magnitude gives equal hashes.
        let mut hash = 2_166_136_261u32 ^ self.sign as u32;
        for &word in &self.words {
            hash = (hash ^ word).wrapping_mul(16_777_619);
        }
        hash as i32
    }
}

impl Runtime {
    pub(super) fn big_integer_static_target(
        &mut self,
        target: &CallTarget,
        constraint: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        if let Some(target) = advanced::static_target(self, target, constraint)? { return Ok(Some(target)); }
        modern::static_target(self, target, constraint)
    }

    pub(super) fn big_integer_default(&self, ty: TypeHandle) -> Value {
        Value::Struct(Box::new(StructValue {
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, SIGN), Value::I32(0)),
                (field(&ty, LIMBS), Value::Null),
            ]),
            ty,
        }))
    }

    fn big_integer_read(&self, value: &Value) -> Result<Option<Integer>> {
        let value = self.deref(value)?;
        let record = match value {
            Value::Struct(record) => record,
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed { ty, value: Value::Struct(record) } => {
                    if *ty != record.ty { return Err(invalid("BigInteger boxed type/payload mismatch")); }
                    record.clone()
                },
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        if !record.ty.is_builtin()
            || !record.ty.generic_args.is_empty()
            || self.base_type_name(&record.ty)? != NAME
        {
            return Ok(None);
        }
        if record.fields.len() != 2 { return Err(invalid("BigInteger storage field count")); }
        let sign = record
            .fields
            .get(&field(&record.ty, SIGN))
            .ok_or_else(|| invalid("BigInteger has no sign storage"))?
            .as_i32()?;
        if !(-1..=1).contains(&sign) {
            return Err(invalid("invalid BigInteger sign"));
        }
        let payload = record
            .fields
            .get(&field(&record.ty, LIMBS))
            .ok_or_else(|| invalid("BigInteger has no magnitude storage"))?;
        let words = match payload {
            Value::Null => Vec::new(),
            Value::Object(object) => match self.heap.get(*object)? {
                ObjectData::Array {
                    element_type,
                    elements,
                    lengths,
                    lower_bounds,
                } if *element_type == TypeHandle::builtin(9)
                    && lengths.len() == 1
                    && lower_bounds == &[0] =>
                {
                    if lengths[0] != elements.len() {
                        return Err(invalid("invalid BigInteger limb array length"));
                    }
                    if self.config.max_steps.is_some_and(|limit| {
                        u64::try_from(elements.len()).unwrap_or(u64::MAX)
                            > limit.saturating_sub(self.steps)
                    }) {
                        return Err(Error::ResourceLimit(
                            "BigInteger magnitude exceeds the remaining execution budget".into(),
                        ));
                    }
                    let mut words = Vec::new();
                    words
                        .try_reserve_exact(elements.len())
                        .map_err(|_| memory())?;
                    for word in elements.iter() {
                        words.push(word.as_i32()? as u32);
                    }
                    words
                }
                _ => return Err(invalid("invalid BigInteger limb array")),
            },
            _ => return Err(invalid("invalid BigInteger magnitude")),
        };
        if (sign == 0) != words.is_empty() || words.last() == Some(&0) {
            return Err(invalid("noncanonical BigInteger value"));
        }
        Ok(Some(Integer {
            sign: sign as i8,
            words,
        }))
    }

    fn big_integer_operand(
        &self,
        value: &Value,
        declared: &str,
        work: &mut Work,
    ) -> Result<Integer> {
        let value = self.deref(value)?;
        Ok(match declared {
            "System.SByte" => Integer::from_i64(i64::from(value.as_i32()? as i8)),
            "System.Byte" => Integer::from_u64(u64::from(value.as_i32()? as u8)),
            "System.Int16" => Integer::from_i64(i64::from(value.as_i32()? as i16)),
            "System.UInt16" | "System.Char" => Integer::from_u64(u64::from(value.as_i32()? as u16)),
            "System.Int32" => Integer::from_i64(i64::from(value.as_i32()?)),
            "System.UInt32" => Integer::from_u64(u64::from(value.as_i32()? as u32)),
            "System.Int64" => Integer::from_i64(value.as_i64()?),
            "System.UInt64" => Integer::from_u64(value.as_i64()? as u64),
            "System.Single" => match value {
                Value::F32(n) => Integer::from_f64(f64::from(n), work)?,
                _ => return Err(invalid("expected Single")),
            },
            "System.Double" => match value {
                Value::F64(n) => Integer::from_f64(n, work)?,
                _ => return Err(invalid("expected Double")),
            },
            NAME => {
                let integer = self
                    .big_integer_read(&value)?
                    .ok_or_else(|| invalid("expected BigInteger"))?;
                work.charge(integer.words.len())?;
                integer
            }
            _ => return Err(Error::Unsupported(format!("BigInteger operand {declared}"))),
        })
    }

    fn big_integer_value(&mut self, value: Integer, work: &mut Work) -> Result<Value> {
        let ty = self.builtin_type(NAME);
        let magnitude = if value.sign == 0 {
            Value::Null
        } else {
            work.charge(value.words.len())?;
            let length = value.words.len();
            let mut elements = Vec::new();
            elements.try_reserve_exact(length).map_err(|_| memory())?;
            elements.extend(value.words.into_iter().map(|word| Value::I32(word as i32)));
            Value::Object(self.heap.allocate(ObjectData::Array {
                element_type: TypeHandle::builtin(9),
                lengths: vec![length],
                lower_bounds: vec![0],
                elements: elements.into(),
            })?)
        };
        Ok(Value::Struct(Box::new(StructValue {
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, SIGN), Value::I32(i32::from(value.sign))),
                (field(&ty, LIMBS), magnitude),
            ]),
            ty,
        })))
    }

    fn big_integer_write(&mut self, receiver: &Value, value: Value) -> Result<()> {
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed {
                    value: destination, ..
                } => {
                    *destination = value;
                    Ok(())
                }
                _ => Err(invalid(
                    "BigInteger constructor needs boxed or byref storage",
                )),
            },
            _ => Err(invalid(
                "BigInteger constructor requires addressable storage",
            )),
        }
    }

    pub(super) fn big_integer_equal(&self, left: &Value, right: &Value) -> Result<Option<bool>> {
        let left = self.big_integer_read(left)?;
        let right = self.big_integer_read(right)?;
        Ok(match (left, right) {
            (None, None) => None,
            (Some(left), Some(right)) => Some(left == right),
            _ => Some(false),
        })
    }

    pub(super) fn big_integer_hash(&self, value: &Value) -> Result<Option<i32>> {
        Ok(self.big_integer_read(value)?.map(|value| value.hash()))
    }

    pub(super) fn big_integer_text(&mut self, value: &Value) -> Result<Option<String>> {
        let Some(value) = self.big_integer_read(value)? else {
            return Ok(None);
        };
        let mut work = Work::new(
            self.config
                .max_steps
                .map(|limit| limit.saturating_sub(self.steps)),
        );
        let result = value.decimal(&mut work);
        self.steps = self
            .steps
            .checked_add(work.used)
            .ok_or_else(|| Error::ResourceLimit("BigInteger execution counter overflow".into()))?;
        result.map(Some)
    }

    pub(super) fn big_integer_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        if !external.owner.is_builtin()
            || !actual.is_builtin()
            || self.base_type_name(actual)? != NAME
            || !external.signature.has_this
        {
            return Ok(None);
        }
        let declared = self.base_type_name(&external.owner)?;
        // Retain the real UTF-8 interface owner: CoreCLR 8 implements this via
        // INumberBase's default interface method, with distinct short-buffer
        // writes. It is not a public BigInteger.TryFormat(Byte) overload.
        if external.name == "TryFormat" {
            return Ok(None);
        }
        // Preserve generic interface owners so Var(0) keeps its original
        // substitution context in external_key. virtual_call handles them.
        if !matches!(
            declared.as_str(),
            "System.Object" | "System.ValueType" | "System.IComparable" | "System.IFormattable"
        ) || !matches!(
            external.name.as_str(),
            "ToString" | "Equals" | "GetHashCode" | "CompareTo"
        ) {
            return Ok(None);
        }
        let mut forwarded = external.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
        Ok(Some(CallTarget::External(forwarded)))
    }

    pub(super) fn big_integer_virtual_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() || !e.signature.has_this || args.is_empty() {
            return None;
        }
        let declared = match self.base_type_name(&e.owner) {
            Ok(name) => name,
            Err(error) => return Some(Err(error.into())),
        };
        if declared == "System.IUtf8SpanFormattable" && e.name != "TryFormat" {
            return None;
        }
        if !matches!(
            declared.as_str(),
            "System.Object"
                | "System.ValueType"
                | "System.IComparable"
                | "System.IComparable`1"
                | "System.IEquatable`1"
                | "System.IFormattable"
                | "System.ISpanFormattable"
                | "System.IUtf8SpanFormattable"
        ) || !matches!(
            e.name.as_str(),
            "ToString" | "Equals" | "GetHashCode" | "CompareTo" | "TryFormat"
        ) {
            return None;
        }
        match self.big_integer_read(&args[0]) {
            Ok(Some(_)) => Some(self.big_integer_metered_call(e, args)),
            Ok(None) => None,
            Err(error) => Some(Err(error.into())),
        }
    }

    pub(super) fn big_integer_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        match self.base_type_name(&e.owner) {
            Ok(name) if name == NAME || modern::static_owner(self, e, &name) || advanced::owns(self, e, &name) => {
                Some(self.big_integer_metered_call(e, args))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error.into())),
        }
    }

    fn big_integer_metered_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        if advanced::owns(self, e, &owner) && numeric_types::dev19_schema(self, e, args)?.is_none() {
            return Err(unsupported(e));
        }
        let key = self.external_key(e)?;
        let mut work = Work::new(
            self.config
                .max_steps
                .map(|limit| limit.saturating_sub(self.steps)),
        );
        let result = self.big_integer_dispatch(e, args, &key.parameter_types, &mut work);
        self.steps = self
            .steps
            .checked_add(work.used)
            .ok_or_else(|| Error::ResourceLimit("BigInteger execution counter overflow".into()))?;
        result
    }

    fn big_integer_dispatch(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[String],
        work: &mut Work,
    ) -> VmResult<Option<Value>> {
        work.charge(1)?;
        if let Some(result) = advanced::call(self, e, args, work) { return result; }
        if let Some(result) = modern::call(self, e, args, work) {
            return result;
        }
        let params = parameters.iter().map(String::as_str).collect::<Vec<_>>();
        let name = e.name.as_str();
        if e.signature.has_this {
            if name == ".ctor" && args.len() == 2 && params.len() == 1 {
                let value = if params[0] == "System.Byte[]" {
                    if matches!(args[1], Value::Null) {
                        return Err(managed("System.ArgumentNullException", "value").into());
                    }
                    let object = args[1].as_object()?;
                    let bytes = match self.heap.get(object)? {
                        ObjectData::Array {
                            element_type,
                            elements,
                            lengths,
                            lower_bounds,
                        } if *element_type == TypeHandle::builtin(5)
                            && lengths.len() == 1
                            && lower_bounds == &[0] =>
                        {
                            elements
                                .iter()
                                .map(|v| v.as_i32().map(|n| n as u8))
                                .collect::<Result<Vec<_>>>()?
                        }
                        _ => {
                            return Err(
                                invalid("BigInteger byte constructor requires Byte[]").into()
                            )
                        }
                    };
                    Integer::from_bytes(&bytes, work)?
                } else if matches!(
                    params[0],
                    "System.Int32"
                        | "System.UInt32"
                        | "System.Int64"
                        | "System.UInt64"
                        | "System.Single"
                        | "System.Double"
                ) {
                    self.big_integer_operand(&args[1], params[0], work)?
                } else {
                    return Err(unsupported(e));
                };
                let value = self.big_integer_value(value, work)?;
                self.big_integer_write(&args[0], value)?;
                return Ok(None);
            }
            let value = self
                .big_integer_read(&args[0])?
                .ok_or_else(|| invalid("BigInteger receiver expected"))?;
            work.charge(value.words.len())?;
            match (name, args.len()) {
                ("get_Sign", 1) => return Ok(Some(Value::I32(i32::from(value.sign)))),
                ("get_IsZero", 1) => return Ok(Some(Value::I32(i32::from(value.sign == 0)))),
                ("get_IsOne", 1) => {
                    return Ok(Some(Value::I32(i32::from(value == Integer::from_u64(1)))))
                }
                ("get_IsEven", 1) => {
                    return Ok(Some(Value::I32(i32::from(
                        value.words.first().copied().unwrap_or(0) & 1 == 0,
                    ))))
                }
                ("get_IsPowerOfTwo", 1) => {
                    let mut nonzero = value.words.iter().copied().filter(|&word| word != 0);
                    return Ok(Some(Value::I32(i32::from(
                        value.sign > 0
                            && nonzero.next().is_some_and(u32::is_power_of_two)
                            && nonzero.next().is_none(),
                    ))));
                }
                ("GetHashCode", 1) => return Ok(Some(Value::I32(value.hash()))),
                ("Equals", 2) => {
                    let other = if params == ["System.Object"] {
                        self.big_integer_read(&args[1])?
                    } else if matches!(
                        params.as_slice(),
                        [NAME] | ["System.Int64"] | ["System.UInt64"]
                    ) {
                        Some(self.big_integer_operand(&args[1], params[0], work)?)
                    } else {
                        return Err(unsupported(e));
                    };
                    return Ok(Some(Value::I32(i32::from(other.as_ref() == Some(&value)))));
                }
                ("CompareTo", 2) => {
                    let other = if params == ["System.Object"] {
                        if matches!(self.deref(&args[1])?, Value::Null) {
                            return Ok(Some(Value::I32(1)));
                        }
                        self.big_integer_read(&args[1])?.ok_or_else(|| {
                            managed("System.ArgumentException", "object must be BigInteger")
                        })?
                    } else if matches!(
                        params.as_slice(),
                        [NAME] | ["System.Int64"] | ["System.UInt64"]
                    ) {
                        self.big_integer_operand(&args[1], params[0], work)?
                    } else {
                        return Err(unsupported(e));
                    };
                    return Ok(Some(Value::I32(match value.compare(&other) {
                        Ordering::Less => -1,
                        Ordering::Equal => 0,
                        Ordering::Greater => 1,
                    })));
                }
                ("ToString", _) => {
                    let (format, provider) = match params.as_slice() {
                        [] => (None, None),
                        ["System.String"] => (Some(&args[1]), None),
                        ["System.IFormatProvider"] => (None, Some(&args[1])),
                        ["System.String", "System.IFormatProvider"] => {
                            (Some(&args[1]), Some(&args[2]))
                        }
                        _ => return Err(unsupported(e)),
                    };
                    if let Some(provider) = provider {
                        self.big_integer_provider(provider)?;
                    }
                    let text = self.big_integer_format(&value, format, work)?;
                    return Ok(Some(Value::Object(self.string(&text)?)));
                }
                ("ToByteArray", 1 | 3) => {
                    let (unsigned, big_endian) = if params.is_empty() {
                        (false, false)
                    } else if params == ["System.Boolean", "System.Boolean"] {
                        (args[1].as_i32()? != 0, args[2].as_i32()? != 0)
                    } else {
                        return Err(unsupported(e));
                    };
                    let bytes = value.to_bytes(unsigned, big_endian, work)?;
                    return Ok(Some(Value::Object(
                        self.heap.allocate(ObjectData::Array {
                            element_type: TypeHandle::builtin(5),
                            lengths: vec![bytes.len()],
                            lower_bounds: vec![0],
                            elements: bytes
                                .into_iter()
                                .map(|byte| Value::I32(i32::from(byte)))
                                .collect(),
                        })?,
                    )));
                }
                ("GetByteCount", 1 | 2) => {
                    let unsigned = if params.is_empty() {
                        false
                    } else if params == ["System.Boolean"] {
                        args[1].as_i32()? != 0
                    } else {
                        return Err(unsupported(e));
                    };
                    let count = value.byte_count(unsigned, work)?;
                    return Ok(Some(Value::I32(
                        i32::try_from(count).map_err(|_| overflow())?,
                    )));
                }
                _ => return Err(unsupported(e)),
            }
        }

        if matches!(name, "Parse" | "TryParse") {
            return self.big_integer_parse(e, args, &params, work);
        }
        if matches!(name, "op_Implicit" | "op_Explicit" | "op_CheckedExplicit")
            && args.len() == 1
            && params.len() == 1
        {
            use TypeSig::*;
            let output = match &e.signature.return_type {
                I1 | U1 | I2 | U2 | I4 | U4 | I8 | U8 | R4 | R8 => {
                    if name == "op_Implicit" || params != [NAME] {
                        return Err(unsupported(e));
                    }
                    let value = self
                        .big_integer_read(&args[0])?
                        .ok_or_else(|| invalid("conversion requires BigInteger"))?;
                    match &e.signature.return_type {
                        I1 => {
                            Value::I32(i8::try_from(value.to_i64()?).map_err(|_| overflow())? as i32)
                        }
                        U1 => {
                            Value::I32(u8::try_from(value.to_u64()?).map_err(|_| overflow())? as i32)
                        }
                        I2 => Value::I32(
                            i16::try_from(value.to_i64()?).map_err(|_| overflow())? as i32
                        ),
                        U2 => Value::I32(
                            u16::try_from(value.to_u64()?).map_err(|_| overflow())? as i32
                        ),
                        I4 => Value::I32(i32::try_from(value.to_i64()?).map_err(|_| overflow())?),
                        U4 => Value::I32(
                            u32::try_from(value.to_u64()?).map_err(|_| overflow())? as i32
                        ),
                        I8 => Value::I64(value.to_i64()?),
                        U8 => Value::I64(value.to_u64()? as i64),
                        R4 => Value::F32(match self.config.big_integer_float_mode {
                            BigIntegerFloatMode::LegacyTruncate => {
                                f64::from_bits(value.ieee_bits(53, 11, false, work)?) as f32
                            }
                            BigIntegerFloatMode::NearestEven => {
                                f32::from_bits(value.ieee_bits(24, 8, true, work)? as u32)
                            }
                        }),
                        R8 => Value::F64(f64::from_bits(value.ieee_bits(
                            53,
                            11,
                            self.config.big_integer_float_mode == BigIntegerFloatMode::NearestEven,
                            work,
                        )?)),
                        _ => unreachable!(),
                    }
                }
                _ => {
                    let ty = self.resolve_sig(
                        e.assembly,
                        &e.signature.return_type,
                        &e.owner.generic_args,
                        &e.method_args,
                    )?;
                    if !ty.is_builtin() || self.base_type_name(&ty)? != NAME {
                        return Err(unsupported(e));
                    }
                    if name == "op_Implicit"
                        && matches!(params[0], "System.Single" | "System.Double")
                    {
                        return Err(unsupported(e));
                    }
                    let value = self.big_integer_operand(&args[0], params[0], work)?;
                    self.big_integer_value(value, work)?
                }
            };
            return Ok(Some(output));
        }

        let value = match (name, args.len()) {
            ("get_Zero", 0) => Integer::zero(),
            ("get_One", 0) => Integer::from_u64(1),
            ("get_MinusOne", 0) => Integer::from_i64(-1),
            (
                "Abs" | "Negate" | "op_UnaryNegation" | "op_UnaryPlus" | "op_Increment"
                | "op_Decrement" | "op_OnesComplement",
                1,
            ) if params == [NAME] => {
                let value = self.big_integer_operand(&args[0], NAME, work)?;
                match name {
                    "Abs" => value.abs(),
                    "Negate" | "op_UnaryNegation" => value.negated(),
                    "op_Increment" => value.add(&Integer::from_u64(1), work)?,
                    "op_Decrement" => value.subtract(&Integer::from_u64(1), work)?,
                    "op_OnesComplement" => value.negated().subtract(&Integer::from_u64(1), work)?,
                    _ => value,
                }
            }
            ("Pow", 2) if params == [NAME, "System.Int32"] => self
                .big_integer_operand(&args[0], NAME, work)?
                .pow(args[1].as_i32()?, work)?,
            ("ModPow", 3) if params == [NAME, NAME, NAME] => {
                let value = self.big_integer_operand(&args[0], NAME, work)?;
                let exponent = self.big_integer_operand(&args[1], NAME, work)?;
                let modulus = self.big_integer_operand(&args[2], NAME, work)?;
                value.mod_pow(&exponent, &modulus, work)?
            }
            ("DivRem", 3)
                if params.len() == 3
                    && params[0] == NAME
                    && params[1] == NAME
                    && params[2] == "System.Numerics.BigInteger&" =>
            {
                let dividend = self.big_integer_operand(&args[0], NAME, work)?;
                let divisor = self.big_integer_operand(&args[1], NAME, work)?;
                let (quotient, remainder) = dividend.divide_remainder(&divisor, work)?;
                let remainder = self.big_integer_value(remainder, work)?;
                let Value::ByRef(reference) = &args[2] else {
                    return Err(invalid("DivRem remainder needs byref").into());
                };
                self.write_byref(reference, remainder)?;
                quotient
            }
            ("op_LeftShift" | "op_RightShift", 2) if params == [NAME, "System.Int32"] => self
                .big_integer_operand(&args[0], NAME, work)?
                .shifted(args[1].as_i32()?, name == "op_LeftShift", work)?,
            (_, 2) if params.len() == 2 => {
                let left = self.big_integer_operand(&args[0], params[0], work)?;
                let right = self.big_integer_operand(&args[1], params[1], work)?;
                let compare = left.compare(&right);
                match name {
                    "op_Equality"
                    | "op_Inequality"
                    | "op_LessThan"
                    | "op_LessThanOrEqual"
                    | "op_GreaterThan"
                    | "op_GreaterThanOrEqual"
                        if matches!(
                            params.as_slice(),
                            [NAME, NAME]
                                | [NAME, "System.Int64"]
                                | [NAME, "System.UInt64"]
                                | ["System.Int64", NAME]
                                | ["System.UInt64", NAME]
                        ) =>
                    {
                        let result = match name {
                            "op_Equality" => compare == Ordering::Equal,
                            "op_Inequality" => compare != Ordering::Equal,
                            "op_LessThan" => compare == Ordering::Less,
                            "op_LessThanOrEqual" => compare != Ordering::Greater,
                            "op_GreaterThan" => compare == Ordering::Greater,
                            _ => compare != Ordering::Less,
                        };
                        return Ok(Some(Value::I32(i32::from(result))));
                    }
                    "Compare" if params == [NAME, NAME] => {
                        return Ok(Some(Value::I32(match compare {
                            Ordering::Less => -1,
                            Ordering::Equal => 0,
                            Ordering::Greater => 1,
                        })))
                    }
                    "Add" | "op_Addition" | "op_CheckedAddition" if params == [NAME, NAME] => {
                        left.add(&right, work)?
                    }
                    "Subtract" | "op_Subtraction" | "op_CheckedSubtraction"
                        if params == [NAME, NAME] =>
                    {
                        left.subtract(&right, work)?
                    }
                    "Multiply" | "op_Multiply" | "op_CheckedMultiply" if params == [NAME, NAME] => {
                        left.multiply(&right, work)?
                    }
                    "Divide" | "op_Division" if params == [NAME, NAME] => {
                        left.divide_remainder(&right, work)?.0
                    }
                    "Remainder" | "op_Modulus" if params == [NAME, NAME] => {
                        left.divide_remainder(&right, work)?.1
                    }
                    "GreatestCommonDivisor" if params == [NAME, NAME] => left.gcd(&right, work)?,
                    "Min" if params == [NAME, NAME] => {
                        if compare == Ordering::Greater {
                            right
                        } else {
                            left
                        }
                    }
                    "Max" if params == [NAME, NAME] => {
                        if compare == Ordering::Less {
                            right
                        } else {
                            left
                        }
                    }
                    "op_BitwiseAnd" if params == [NAME, NAME] => {
                        left.bitwise(&right, "and", work)?
                    }
                    "op_BitwiseOr" if params == [NAME, NAME] => left.bitwise(&right, "or", work)?,
                    "op_ExclusiveOr" if params == [NAME, NAME] => {
                        left.bitwise(&right, "xor", work)?
                    }
                    _ => return Err(unsupported(e)),
                }
            }
            _ => return Err(unsupported(e)),
        };
        Ok(Some(self.big_integer_value(value, work)?))
    }

    fn big_integer_provider(&self, provider: &Value) -> Result<()> {
        if self.time_invariant_provider(provider)? {
            Ok(())
        } else {
            Err(Error::Unsupported(
                "BigInteger supports null or InvariantCulture providers".into(),
            ))
        }
    }

    fn big_integer_format(
        &self,
        value: &Integer,
        format: Option<&Value>,
        work: &mut Work,
    ) -> Result<String> {
        let format = match format {
            None | Some(Value::Null) => String::new(),
            Some(value) => String::from_utf16(&self.string_value(value)?)
                .map_err(|_| managed("System.FormatException", "invalid numeric format"))?,
        };
        let mut precision = 0usize;
        if !format.is_empty() {
            let bytes = format.as_bytes();
            if !matches!(bytes[0], b'D' | b'd' | b'G' | b'g' | b'R' | b'r') {
                if matches!(
                    bytes[0],
                    b'X' | b'x'
                        | b'B'
                        | b'b'
                        | b'N'
                        | b'n'
                        | b'C'
                        | b'c'
                        | b'F'
                        | b'f'
                        | b'E'
                        | b'e'
                        | b'P'
                        | b'p'
                ) {
                    return Err(Error::Unsupported(
                        "BigInteger formatting currently supports decimal D, G, R".into(),
                    ));
                }
                return Err(managed(
                    "System.FormatException",
                    "unsupported numeric format specifier",
                ));
            }
            for &digit in &bytes[1..] {
                if !digit.is_ascii_digit() {
                    return Err(managed(
                        "System.FormatException",
                        "invalid numeric precision",
                    ));
                }
                precision = precision
                    .checked_mul(10)
                    .and_then(|n| n.checked_add(usize::from(digit - b'0')))
                    .filter(|&n| n <= 999_999_999)
                    .ok_or_else(|| {
                        managed("System.FormatException", "numeric precision too large")
                    })?;
            }
        }
        let text = value.decimal(work)?;
        let digits = text.len() - usize::from(value.sign < 0);
        if precision <= digits {
            return Ok(text);
        }
        let width = precision
            .checked_add(usize::from(value.sign < 0))
            .ok_or_else(memory)?;
        work.charge(width)?;
        let mut padded = String::new();
        padded.try_reserve_exact(width).map_err(|_| memory())?;
        if value.sign < 0 {
            padded.push('-');
        }
        for _ in digits..precision {
            padded.push('0');
        }
        padded.push_str(&text[usize::from(value.sign < 0)..]);
        Ok(padded)
    }

    fn big_integer_parse(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        work: &mut Work,
    ) -> VmResult<Option<Value>> {
        let trying = e.name == "TryParse";
        let length = params
            .len()
            .checked_sub(usize::from(trying))
            .ok_or_else(|| unsupported(e))?;
        if params.first() != Some(&"System.String")
            || trying && params.last() != Some(&"System.Numerics.BigInteger&")
        {
            return Err(unsupported(e));
        }
        let mut style = 7;
        match &params[..length] {
            ["System.String"] => {}
            ["System.String", "System.IFormatProvider"] => self.big_integer_provider(&args[1])?,
            ["System.String", "System.Globalization.NumberStyles"] => style = args[1].as_i32()?,
            ["System.String", "System.Globalization.NumberStyles", "System.IFormatProvider"] => {
                style = args[1].as_i32()?;
                self.big_integer_provider(&args[2])?;
            }
            _ => return Err(unsupported(e)),
        }
        if style < 0 || style & !0x7ff != 0 {
            return Err(managed("System.ArgumentException", "invalid NumberStyles").into());
        }
        if style & 0x600 != 0 && (style & 0x600 == 0x600 || style & !0x603 != 0) {
            return Err(managed(
                "System.ArgumentException",
                "invalid hexadecimal/binary NumberStyles combination",
            )
            .into());
        }
        if style & !7 != 0 {
            return Err(Error::Unsupported("BigInteger Parse supports decimal leading/trailing whitespace and leading sign flags".into()).into());
        }
        let parsed = if matches!(args[0], Value::Null) {
            if !trying {
                return Err(managed("System.ArgumentNullException", "value").into());
            }
            None
        } else {
            Integer::parse_decimal(&self.string_value(&args[0])?, style, work)?
        };
        if trying {
            let success = parsed.is_some();
            let value = self.big_integer_value(parsed.unwrap_or_else(Integer::zero), work)?;
            let Value::ByRef(reference) = &args[length] else {
                return Err(invalid("TryParse needs out BigInteger").into());
            };
            self.write_byref(reference, value)?;
            Ok(Some(Value::I32(i32::from(success))))
        } else {
            let value = parsed
                .ok_or_else(|| managed("System.FormatException", "input was not an integer"))?;
            Ok(Some(self.big_integer_value(value, work)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Integer {
        Integer::parse_decimal(
            &text.encode_utf16().collect::<Vec<_>>(),
            7,
            &mut Work::new(None),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn exact_large_arithmetic_and_decimal_roundtrip() {
        let mut work = Work::new(None);
        let power = Integer::from_u64(5).pow(100, &mut work).unwrap();
        assert_eq!(
            power.decimal(&mut work).unwrap(),
            "7888609052210118054117285652827862296732064351090230047702789306640625"
        );
        let a = parse("987654321098765432109876543210987654321098765432109876543210987654321");
        let b = parse("123456789012345678901234567890123456789");
        let product = a.multiply(&b, &mut work).unwrap();
        let (quotient, remainder) = product.divide_remainder(&a, &mut work).unwrap();
        assert_eq!(quotient, b);
        assert_eq!(remainder, Integer::zero());
        assert_eq!(parse(&product.decimal(&mut work).unwrap()), product);
    }

    #[test]
    fn negative_division_arithmetic_shift_and_twos_complement() {
        let mut work = Work::new(None);
        for a in -80i64..=80 {
            for b in -20i64..=20 {
                if b == 0 {
                    continue;
                }
                let left = Integer::from_i64(a);
                let right = Integer::from_i64(b);
                let (q, r) = left.divide_remainder(&right, &mut work).unwrap();
                assert_eq!(q.to_i64().unwrap(), a / b);
                assert_eq!(r.to_i64().unwrap(), a % b);
                assert_eq!(
                    left.bitwise(&right, "and", &mut work)
                        .unwrap()
                        .to_i64()
                        .unwrap(),
                    a & b
                );
                assert_eq!(
                    left.bitwise(&right, "or", &mut work)
                        .unwrap()
                        .to_i64()
                        .unwrap(),
                    a | b
                );
                assert_eq!(
                    left.bitwise(&right, "xor", &mut work)
                        .unwrap()
                        .to_i64()
                        .unwrap(),
                    a ^ b
                );
            }
            for shift in 0..10 {
                assert_eq!(
                    Integer::from_i64(a)
                        .shift_right(shift, &mut work)
                        .unwrap()
                        .to_i64()
                        .unwrap(),
                    a >> shift
                );
            }
        }
    }

    #[test]
    fn minimal_signed_bytes_and_ieee_rounding() {
        let mut work = Work::new(None);
        for (integer, bytes) in [
            (0, vec![0]),
            (127, vec![127]),
            (128, vec![128, 0]),
            (-1, vec![255]),
            (-128, vec![128]),
            (-129, vec![127, 255]),
            (-256, vec![0, 255]),
            (i64::MIN, vec![0, 0, 0, 0, 0, 0, 0, 128]),
        ] {
            let value = Integer::from_i64(integer);
            assert_eq!(value.to_bytes(false, false, &mut work).unwrap(), bytes);
            assert_eq!(Integer::from_bytes(&bytes, &mut work).unwrap(), value);
        }
        for n in [
            16_777_217i64,
            16_777_219,
            9_007_199_254_740_993,
            9_007_199_254_740_995,
            i64::MAX,
            i64::MIN,
        ] {
            let value = Integer::from_i64(n);
            assert_eq!(
                f64::from_bits(value.ieee_bits(53, 11, true, &mut work).unwrap()),
                n as f64
            );
            assert_eq!(
                f32::from_bits(value.ieee_bits(24, 8, true, &mut work).unwrap() as u32),
                n as f32
            );
        }
        assert_eq!(
            Integer::from_f64(-123.875, &mut work).unwrap(),
            Integer::from_i64(-123)
        );
        assert!(Integer::from_f64(f64::INFINITY, &mut work).is_err());
    }
}
