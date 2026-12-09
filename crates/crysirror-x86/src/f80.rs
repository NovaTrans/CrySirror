// SPDX-License-Identifier: MPL-2.0
//! The x87 80-bit extended format in software. Registers keep the raw
//! 80-bit encoding (including unnormals and pseudo-denormals, which
//! arithmetic rejects as invalid or treats as denormal as the x87 does).
//! Arithmetic is exact before one rounding to the precision-control width
//! (24, 53 or 64 bits) in the rounding-control mode, over the full extended
//! exponent range. Tininess is detected after rounding.
//!
//! Transcendental functions compute in a 128-bit significand (`Big`) and
//! round once to 64 bits; FSIN/FCOS/FSINCOS/FPTAN reduce with the 66-bit
//! approximation of pi that the x87 uses, so large arguments follow the
//! processor rather than exact reduction.
use std::cmp::Ordering;

pub const IE: u8 = 0x01;
pub const DE: u8 = 0x02;
pub const ZE: u8 = 0x04;
pub const OE: u8 = 0x08;
pub const UE: u8 = 0x10;
pub const PE: u8 = 0x20;

const BIAS: i32 = 16383;

/// An 80-bit register or memory value: sign/exponent word and significand
/// with its explicit integer bit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct F80 {
    pub se: u16,
    pub m: u64,
}

/// The QNaN "real indefinite".
pub const INDEFINITE: F80 = F80 { se: 0xffff, m: 0xc000_0000_0000_0000 };
pub const ONE: F80 = F80 { se: 0x3fff, m: 1 << 63 };
pub const ZERO: F80 = F80 { se: 0, m: 0 };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Zero,
    Normal,
    Denormal,
    Infinity,
    QNaN,
    SNaN,
    /// Unnormal, pseudo-NaN or pseudo-infinity: invalid operands.
    Unsupported,
}

/// Rounding state of one instruction: control bits in, flags and C1 out.
#[derive(Clone, Copy, Debug)]
pub struct Env {
    /// 0 nearest-even, 1 down, 2 up, 3 toward zero.
    pub rc: u8,
    /// Significand bits of PC-controlled results: 24, 53 or 64.
    pub pc: u32,
    /// Exception masks (control word bits 0-5).
    pub masks: u8,
    pub flags: u8,
    /// The result was rounded up in magnitude.
    pub c1: bool,
    /// SSE: round results directly to this IEEE format (exponent and
    /// fraction bits) instead of an extended register.
    pub format: Option<(u32, u32)>,
    /// SSE NaN rule: with two NaN operands the first is returned (x87:
    /// the one with the larger significand).
    pub first_nan: bool,
    /// A rounding saw a tiny result (detected after rounding).
    pub tiny: bool,
}
impl Env {
    pub fn new(control: u16) -> Self {
        let pc = match control >> 8 & 3 {
            0 => 24,
            2 => 53,
            _ => 64,
        };
        Self { rc: (control >> 10 & 3) as u8, pc, masks: (control & 0x3f) as u8, flags: 0, c1: false, format: None, first_nan: false, tiny: false }
    }
    fn unmasked(&self, f: u8) -> bool {
        self.masks & f == 0
    }
}

impl F80 {
    pub fn sign(self) -> bool {
        self.se & 0x8000 != 0
    }
    fn exp(self) -> i32 {
        i32::from(self.se & 0x7fff)
    }
    pub fn class(self) -> Class {
        let (e, m) = (self.exp(), self.m);
        let int = m >> 63 != 0;
        match e {
            0x7fff if !int => Class::Unsupported,
            0x7fff if m << 1 == 0 => Class::Infinity,
            0x7fff if m & 1 << 62 != 0 => Class::QNaN,
            0x7fff => Class::SNaN,
            0 if m == 0 => Class::Zero,
            0 => Class::Denormal,
            _ if !int => Class::Unsupported,
            _ => Class::Normal,
        }
    }
    pub fn is_nan(self) -> bool {
        matches!(self.class(), Class::QNaN | Class::SNaN)
    }
    pub fn neg(self) -> Self {
        Self { se: self.se ^ 0x8000, m: self.m }
    }
    pub fn abs(self) -> Self {
        Self { se: self.se & 0x7fff, m: self.m }
    }
    fn with_sign(self, s: bool) -> Self {
        Self { se: self.se & 0x7fff | if s { 0x8000 } else { 0 }, m: self.m }
    }
    pub fn inf(s: bool) -> Self {
        Self { se: 0x7fff | if s { 0x8000 } else { 0 }, m: 1 << 63 }
    }
    pub fn zero(s: bool) -> Self {
        Self { se: if s { 0x8000 } else { 0 }, m: 0 }
    }
    fn quiet(self) -> Self {
        Self { se: self.se, m: self.m | 1 << 62 }
    }
    /// (sign, unbiased exponent, significand) with value = m * 2^(e - 63);
    /// denormals are normalized. Only for Normal/Denormal/Zero.
    fn unpack(self) -> (bool, i32, u64) {
        let s = self.sign();
        if self.m == 0 {
            return (s, 0, 0);
        }
        let mut e = self.exp().max(1) - BIAS;
        let z = self.m.leading_zeros();
        e -= z as i32;
        (s, e, self.m << z)
    }
    pub fn from_f64(v: f64) -> Self {
        Self::from_ieee(v.to_bits(), 11, 52)
    }
    pub fn from_f32(v: f32) -> Self {
        Self::from_ieee(u64::from(v.to_bits()), 8, 23)
    }
    /// Exact conversion from an IEEE binary format (NaN payloads kept,
    /// signaling NaNs stay signaling: the load decides IE).
    pub fn from_ieee(bits: u64, ebits: u32, fbits: u32) -> Self {
        let s = bits >> (ebits + fbits) & 1 != 0;
        let emax = (1i32 << ebits) - 1;
        let bias = (1i32 << (ebits - 1)) - 1;
        let e = (bits >> fbits) as i32 & emax;
        let f = bits & ((1u64 << fbits) - 1);
        let sign = if s { 0x8000 } else { 0 };
        if e == emax {
            return Self { se: sign | 0x7fff, m: 1 << 63 | f << (63 - fbits) };
        }
        if e == 0 {
            if f == 0 {
                return Self::zero(s);
            }
            let z = f.leading_zeros() - (64 - fbits - 1);
            let m = f << (63 - fbits + z);
            return Self { se: sign | (1 - bias - z as i32 + BIAS) as u16, m };
        }
        Self { se: sign | (e - bias + BIAS) as u16, m: 1 << 63 | f << (63 - fbits) }
    }
    pub fn from_i64(v: i64) -> Self {
        if v == 0 {
            return ZERO;
        }
        let (s, a) = (v < 0, v.unsigned_abs());
        let z = a.leading_zeros();
        Self { se: if s { 0x8000 } else { 0 } | (BIAS + 63 - z as i32) as u16, m: a << z }
    }
    /// A host f64 approximation (diagnostics and host math helpers).
    pub fn to_f64_lossy(self) -> f64 {
        let mut env = Env::new(0x037f);
        f64::from_bits(self.to_ieee(11, 52, &mut env))
    }
    pub fn bytes(self) -> [u8; 10] {
        let mut b = [0; 10];
        b[..8].copy_from_slice(&self.m.to_le_bytes());
        b[8..].copy_from_slice(&self.se.to_le_bytes());
        b
    }
    pub fn from_bytes(b: &[u8; 10]) -> Self {
        Self { m: u64::from_le_bytes(b[..8].try_into().unwrap()), se: u16::from_le_bytes([b[8], b[9]]) }
    }

    /// Round to an IEEE binary format for FST/FSTP m32/m64.
    pub fn to_ieee(self, ebits: u32, fbits: u32, env: &mut Env) -> u64 {
        let emax = (1u64 << ebits) - 1;
        let sbit = u64::from(self.sign()) << (ebits + fbits);
        match self.class() {
            Class::Zero => return sbit,
            Class::Infinity => return sbit | emax << fbits,
            Class::QNaN | Class::SNaN | Class::Unsupported => {
                let v = if self.class() == Class::QNaN { self } else {
                    env.flags |= IE;
                    if self.class() == Class::Unsupported { INDEFINITE } else { self.quiet() }
                };
                let s = u64::from(v.sign()) << (ebits + fbits);
                return s | emax << fbits | (v.m << 1 >> 1) >> (63 - fbits);
            }
            Class::Denormal | Class::Normal => {}
        }
        let (s, e, m) = self.unpack();
        let bias = (1i32 << (ebits - 1)) - 1;
        let prec = fbits + 1;
        let r = round_core(s, e + bias, u128::from(m) << 64, false, prec, 1, emax as i32, env);
        match r {
            Rounded::Value { biased, sig } => {
                let frac = (sig >> (128 - prec)) as u64 & ((1u64 << fbits) - 1);
                let field = if sig >> 127 == 0 { 0 } else { biased as u64 };
                sbit | field << fbits | frac
            }
            Rounded::Inf => sbit | emax << fbits,
            Rounded::Max => sbit | (emax - 1) << fbits | ((1u64 << fbits) - 1),
        }
    }
}

enum Rounded {
    /// Biased exponent (denormal results report 1) and significand at bit 127.
    Value { biased: i32, sig: u128 },
    Inf,
    Max,
}

/// Round `sig` (msb at bit 127; value = sig * 2^(biased - bias - 127)) to
/// `prec` bits for a format whose normal biased exponents are 1..emax-1.
#[allow(clippy::too_many_arguments)]
fn round_core(s: bool, biased: i32, sig: u128, sticky_in: bool, prec: u32, min: i32, emax: i32, env: &mut Env) -> Rounded {
    debug_assert!(sig >> 127 == 1);
    let drop = 128 - prec;
    let half = 1u128 << (drop - 1);
    let increment = |sig: u128, sticky: bool, env: &Env| -> bool {
        let rem = sig & ((1u128 << drop) - 1);
        let inexact = rem != 0 || sticky;
        let lsb = sig >> drop & 1 != 0;
        match env.rc {
            0 => rem > half || rem == half && (sticky || lsb),
            1 => s && inexact,
            2 => !s && inexact,
            _ => false,
        }
    };
    let (mut b, mut x, mut sticky) = (biased, sig, sticky_in);
    let mut tiny = false;
    if b < min {
        // Tininess after rounding: would the value, rounded with an
        // unbounded exponent, still be below the smallest normal?
        tiny = b < min - 1 || {
            let up = increment(x, sticky, env);
            let mask = !((1u128 << drop) - 1);
            !(up && (x & mask).wrapping_add(1u128 << drop) == 0)
        };
        let shift = (min - b) as u32;
        if shift >= 128 {
            sticky |= x != 0;
            x = 0;
        } else {
            sticky |= x & ((1u128 << shift) - 1) != 0;
            x >>= shift;
        }
        b = min;
    }
    let rem = x & ((1u128 << drop) - 1);
    let inexact = rem != 0 || sticky;
    let up = increment(x, sticky, env);
    x &= !((1u128 << drop) - 1);
    if up {
        let (v, carry) = x.overflowing_add(1u128 << drop);
        x = if carry { b += 1; 1u128 << 127 } else { v };
    }
    if inexact {
        env.flags |= PE;
    }
    env.c1 = up;
    if tiny && inexact {
        env.flags |= UE;
    }
    env.tiny |= tiny;
    if b >= emax {
        env.flags |= OE | PE;
        let to_inf = match env.rc {
            0 => true,
            1 => s,
            2 => !s,
            _ => false,
        };
        env.c1 = to_inf;
        return if to_inf { Rounded::Inf } else { Rounded::Max };
    }
    Rounded::Value { biased: b, sig: x }
}

/// Round an exact result for an extended register. `e` is unbiased with
/// value = sig * 2^(e - 127); `prec` 24/53/64.
fn pack(s: bool, e: i32, sig: u128, sticky: bool, prec: u32, env: &mut Env) -> F80 {
    if sig == 0 {
        return F80::zero(s);
    }
    let z = sig.leading_zeros();
    let (sig, e) = (sig << z, e - z as i32);
    if let Some((ebits, fbits)) = env.format {
        return pack_format(s, e, sig, sticky, ebits, fbits, env);
    }
    // Unmasked overflow/underflow deliver the result with the exponent
    // wrapped by 24576 (the x87 bias adjustment).
    let unbounded = env.unmasked(OE) && e + BIAS >= 0x7fff || env.unmasked(UE) && e + BIAS < 1;
    if unbounded {
        let adjust = if e + BIAS >= 0x7fff { -24576 } else { 24576 };
        let flag = if adjust < 0 { OE } else { UE };
        let r = round_core(s, e + BIAS + adjust, sig, sticky, prec, 1, 0x7fff, env);
        env.flags |= flag;
        if let Rounded::Value { biased, sig } = r {
            return F80 { se: if s { 0x8000 } else { 0 } | biased.clamp(0, 0x7ffe) as u16, m: (sig >> 64) as u64 };
        }
    }
    match round_core(s, e + BIAS, sig, sticky, prec, 1, 0x7fff, env) {
        Rounded::Value { biased, sig } => {
            let field = if sig >> 127 == 0 { 0 } else { biased as u16 };
            F80 { se: if s { 0x8000 } else { 0 } | field, m: (sig >> 64) as u64 }
        }
        Rounded::Inf => F80::inf(s),
        Rounded::Max => {
            let m = if prec == 64 { u64::MAX } else { !((1u64 << (64 - prec)) - 1) };
            F80 { se: if s { 0x8000 } else { 0 } | 0x7ffe, m }
        }
    }
}

/// Round to an IEEE format and hold the (exactly representable) result in
/// extended form; no bias-adjusted delivery (SSE writes no result for an
/// unmasked exception).
fn pack_format(s: bool, e: i32, sig: u128, sticky: bool, ebits: u32, fbits: u32, env: &mut Env) -> F80 {
    let bias = (1i32 << (ebits - 1)) - 1;
    let emax = (1i32 << ebits) - 1;
    let sign = if s { 0x8000 } else { 0 };
    match round_core(s, e + bias, sig, sticky, fbits + 1, 1, emax, env) {
        Rounded::Value { biased, sig } => {
            if sig == 0 {
                return F80::zero(s);
            }
            let z = sig.leading_zeros();
            F80 { se: sign | (biased - bias - z as i32 + BIAS) as u16, m: (sig << z >> 64) as u64 }
        }
        Rounded::Inf => F80::inf(s),
        Rounded::Max => F80 { se: sign | (emax - 1 - bias + BIAS) as u16, m: !((1u64 << (63 - fbits)) - 1) },
    }
}

/// NaN and invalid-operand handling shared by two-operand arithmetic.
fn propagate(a: F80, b: F80, env: &mut Env) -> Option<F80> {
    let (ca, cb) = (a.class(), b.class());
    if ca == Class::Unsupported || cb == Class::Unsupported {
        env.flags |= IE;
        return Some(INDEFINITE);
    }
    let na = matches!(ca, Class::QNaN | Class::SNaN);
    let nb = matches!(cb, Class::QNaN | Class::SNaN);
    if ca == Class::SNaN || cb == Class::SNaN {
        env.flags |= IE;
    }
    match (na, nb) {
        (true, true) => {
            // The NaN with the larger significand; on a tie, the first.
            let pick = if !env.first_nan && (b.m << 1) > (a.m << 1) { b } else { a };
            Some(pick.quiet())
        }
        (true, false) => Some(a.quiet()),
        (false, true) => Some(b.quiet()),
        _ => None,
    }
}
fn denormal_check(a: F80, env: &mut Env) {
    if a.class() == Class::Denormal {
        env.flags |= DE;
    }
}

pub fn add(a: F80, b: F80, subtract: bool, env: &mut Env) -> F80 {
    if let Some(n) = propagate(a, b, env) {
        return n;
    }
    denormal_check(a, env);
    denormal_check(b, env);
    let b = if subtract { b.neg() } else { b };
    match (a.class(), b.class()) {
        (Class::Infinity, Class::Infinity) => {
            if a.sign() != b.sign() {
                env.flags |= IE;
                return INDEFINITE;
            }
            return a;
        }
        (Class::Infinity, _) => return a,
        (_, Class::Infinity) => return b,
        _ => {}
    }
    let (sa, ea, ma) = a.unpack();
    let (sb, eb, mb) = b.unpack();
    if ma == 0 && mb == 0 {
        let s = if sa == sb { sa } else { env.rc == 1 };
        return F80::zero(s);
    }
    if ma == 0 {
        return pack(sb, eb, u128::from(mb) << 64, false, env.pc, env);
    }
    if mb == 0 {
        return pack(sa, ea, u128::from(ma) << 64, false, env.pc, env);
    }
    // Operands at bit 126 leave a carry bit; lost bits are jammed into bit 0.
    let ((s1, e1, m1), (s2, e2, m2)) = if ea >= eb { ((sa, ea, ma), (sb, eb, mb)) } else { ((sb, eb, mb), (sa, ea, ma)) };
    let x = u128::from(m1) << 63;
    let d = (e1 - e2) as u32;
    let full = u128::from(m2) << 63;
    let y = if d >= 127 { u128::from(full != 0) } else { full >> d | u128::from(full & ((1u128 << d) - 1) != 0) };
    let (s, r) = if s1 == s2 {
        (s1, x + y)
    } else if x >= y {
        (s1, x - y)
    } else {
        (s2, y - x)
    };
    if r == 0 {
        return F80::zero(env.rc == 1);
    }
    // value = r * 2^(e1 - 126) = r * 2^((e1 + 1) - 127)
    pack(s, e1 + 1, r, false, env.pc, env)
}

pub fn mul(a: F80, b: F80, env: &mut Env) -> F80 {
    if let Some(n) = propagate(a, b, env) {
        return n;
    }
    denormal_check(a, env);
    denormal_check(b, env);
    let s = a.sign() != b.sign();
    let (ia, ib) = (a.class() == Class::Infinity, b.class() == Class::Infinity);
    let (za, zb) = (a.class() == Class::Zero, b.class() == Class::Zero);
    if ia && zb || ib && za {
        env.flags |= IE;
        return INDEFINITE;
    }
    if ia || ib {
        return F80::inf(s);
    }
    if za || zb {
        return F80::zero(s);
    }
    let (_, ea, ma) = a.unpack();
    let (_, eb, mb) = b.unpack();
    let p = u128::from(ma) * u128::from(mb);
    // value = p * 2^(ea + eb - 126)
    pack(s, ea + eb + 1, p, false, env.pc, env)
}

pub fn div(a: F80, b: F80, env: &mut Env) -> F80 {
    if let Some(n) = propagate(a, b, env) {
        return n;
    }
    denormal_check(a, env);
    denormal_check(b, env);
    let s = a.sign() != b.sign();
    match (a.class(), b.class()) {
        (Class::Infinity, Class::Infinity) | (Class::Zero, Class::Zero) => {
            env.flags |= IE;
            return INDEFINITE;
        }
        (Class::Infinity, _) => return F80::inf(s),
        (_, Class::Infinity) | (Class::Zero, _) => return F80::zero(s),
        (_, Class::Zero) => {
            env.flags |= ZE;
            return F80::inf(s);
        }
        _ => {}
    }
    let (_, ea, ma) = a.unpack();
    let (_, eb, mb) = b.unpack();
    let (q, sticky, adj) = divide(ma, mb);
    pack(s, ea - eb - adj, q, sticky, env.pc, env)
}

/// ma/mb (both with bit 63 set) as a quotient with msb at bit 127.
fn divide(ma: u64, mb: u64) -> (u128, bool, i32) {
    let d = u128::from(mb);
    let (mut r, adj) = if ma < mb { (u128::from(ma) << 1, 1) } else { (u128::from(ma), 0) };
    let mut q = 0u128;
    for _ in 0..128 {
        q <<= 1;
        if r >= d {
            r -= d;
            q |= 1;
        }
        r <<= 1;
    }
    (q, r != 0, adj)
}

pub fn sqrt(a: F80, env: &mut Env) -> F80 {
    match a.class() {
        Class::Unsupported => {
            env.flags |= IE;
            return INDEFINITE;
        }
        Class::SNaN => {
            env.flags |= IE;
            return a.quiet();
        }
        Class::QNaN | Class::Zero => return a,
        Class::Infinity if !a.sign() => return a,
        _ => {}
    }
    if a.sign() {
        env.flags |= IE;
        return INDEFINITE;
    }
    denormal_check(a, env);
    let (_, e, m) = a.unpack();
    let mut t = e - 63;
    let mut x = u128::from(m);
    if t & 1 != 0 {
        x <<= 1;
        t -= 1;
    }
    let (root, rem, extra) = isqrt_bits(x, 67);
    // value = root * 2^(t/2 - extra) = root * 2^((t/2 - extra + 127) - 127)
    pack(false, t / 2 - extra + 127, root, rem != 0, env.pc, env)
}

/// Digit-by-digit square root of x * 4^extra with at least `bits` root bits.
fn isqrt_bits(x: u128, bits: u32) -> (u128, u128, i32) {
    let n = (128 - x.leading_zeros()).div_ceil(2);
    let (mut rem, mut root) = (0u128, 0u128);
    let step = |pair: u128, rem: &mut u128, root: &mut u128| {
        *rem = *rem << 2 | pair;
        let trial = *root << 2 | 1;
        if *rem >= trial {
            *rem -= trial;
            *root = *root << 1 | 1;
        } else {
            *root <<= 1;
        }
    };
    for i in (0..n).rev() {
        step(x >> (2 * i) & 3, &mut rem, &mut root);
    }
    let mut extra = 0;
    while 128 - root.leading_zeros() < bits {
        step(0, &mut rem, &mut root);
        extra += 1;
    }
    (root, rem, extra)
}

/// Unordered compares report None.
pub fn compare(a: F80, b: F80, signaling: bool, env: &mut Env) -> Option<Ordering> {
    let (ca, cb) = (a.class(), b.class());
    if ca == Class::Unsupported || cb == Class::Unsupported {
        env.flags |= IE;
        return None;
    }
    let nan = |c| matches!(c, Class::QNaN | Class::SNaN);
    if nan(ca) || nan(cb) {
        if signaling || ca == Class::SNaN || cb == Class::SNaN {
            env.flags |= IE;
        }
        return None;
    }
    denormal_check(a, env);
    denormal_check(b, env);
    Some(order(a, b))
}
fn order(a: F80, b: F80) -> Ordering {
    let key = |v: F80| -> (i8, i32, u64) {
        match v.class() {
            Class::Zero => (0, 0, 0),
            Class::Infinity => (if v.sign() { -2 } else { 2 }, 0, 0),
            _ => {
                let (s, e, m) = v.unpack();
                (if s { -1 } else { 1 }, e, m)
            }
        }
    };
    let (ka, kb) = (key(a), key(b));
    match ka.0.cmp(&kb.0) {
        Ordering::Equal if ka.0 == 1 => (ka.1, ka.2).cmp(&(kb.1, kb.2)),
        Ordering::Equal if ka.0 == -1 => (kb.1, kb.2).cmp(&(ka.1, ka.2)),
        o => o,
    }
}

/// Round to an integer (as an exact integer value) by RC: (value, inexact, up).
fn round_int(a: F80, rc: u8) -> Option<(i128, bool, bool)> {
    let (s, e, m) = a.unpack();
    if m == 0 {
        return Some((0, false, false));
    }
    if e > 64 {
        return None;
    }
    let (int, frac, fbits): (u128, u128, u32) = if e >= 63 {
        (u128::from(m) << (e - 63), 0, 1)
    } else if e < -2 {
        (0, 1, 2) // a nonzero fraction below one half
    } else {
        let shift = (63 - e) as u32; // 1..=65
        (u128::from(m) >> shift, u128::from(m) & ((1u128 << shift) - 1), shift)
    };
    let inexact = frac != 0;
    let half = 1u128 << (fbits - 1);
    let up = inexact
        && match rc {
            0 => frac > half || frac == half && int & 1 != 0,
            1 => s,
            2 => !s,
            _ => false,
        };
    let mag = int + u128::from(up);
    let v = if s { -(mag as i128) } else { mag as i128 };
    Some((v, inexact, up))
}

/// FIST/FISTP: the integer of `bits` width, or the integer indefinite.
pub fn to_int(a: F80, bits: u32, env: &mut Env) -> i64 {
    let indefinite = i64::MIN >> (64 - bits);
    match a.class() {
        Class::Zero => return 0,
        Class::Normal | Class::Denormal => {}
        _ => {
            env.flags |= IE;
            return indefinite;
        }
    }
    let Some((v, inexact, up)) = round_int(a, env.rc) else {
        env.flags |= IE;
        return indefinite;
    };
    let lim = 1i128 << (bits - 1);
    if v < -lim || v >= lim {
        env.flags |= IE;
        return indefinite;
    }
    if inexact {
        env.flags |= PE;
    }
    env.c1 = up;
    v as i64
}

/// FRNDINT.
pub fn round_to_integer(a: F80, env: &mut Env) -> F80 {
    match a.class() {
        Class::Unsupported => {
            env.flags |= IE;
            return INDEFINITE;
        }
        Class::SNaN => {
            env.flags |= IE;
            return a.quiet();
        }
        Class::Normal | Class::Denormal => {}
        _ => return a,
    }
    denormal_check(a, env);
    let (s, e, _) = a.unpack();
    if e >= 63 {
        return a;
    }
    let (v, inexact, up) = round_int(a, env.rc).expect("small exponent");
    if inexact {
        env.flags |= PE;
    }
    env.c1 = up;
    if v == 0 {
        return F80::zero(s);
    }
    let mag = v.unsigned_abs();
    let z = mag.leading_zeros();
    F80 { se: if s { 0x8000 } else { 0 } | (BIAS + 127 - z as i32) as u16, m: (mag << z >> 64) as u64 }
}

/// FSCALE: a * 2^trunc(b).
pub fn scale(a: F80, b: F80, env: &mut Env) -> F80 {
    if let Some(n) = propagate(a, b, env) {
        return n;
    }
    denormal_check(a, env);
    denormal_check(b, env);
    match (a.class(), b.class()) {
        (Class::Zero, Class::Infinity) if !b.sign() => {
            env.flags |= IE;
            INDEFINITE
        }
        (Class::Infinity, Class::Infinity) if b.sign() => {
            env.flags |= IE;
            INDEFINITE
        }
        (Class::Zero | Class::Infinity, _) => a,
        (_, Class::Infinity) => if b.sign() { F80::zero(a.sign()) } else { F80::inf(a.sign()) },
        _ => {
            let (sb, eb, mb) = b.unpack();
            let n = if mb == 0 || eb < 0 {
                0
            } else if eb >= 30 {
                1 << 30
            } else {
                (mb >> (63 - eb)) as i32
            };
            let n = if sb { -n } else { n };
            let (s, e, m) = a.unpack();
            pack(s, e.saturating_add(n), u128::from(m) << 64, false, 64, env)
        }
    }
}

/// FXTRACT: (exponent, significand).
pub fn extract(a: F80, env: &mut Env) -> (F80, F80) {
    match a.class() {
        Class::Unsupported => {
            env.flags |= IE;
            (INDEFINITE, INDEFINITE)
        }
        Class::SNaN | Class::QNaN => {
            if a.class() == Class::SNaN {
                env.flags |= IE;
            }
            (a.quiet(), a.quiet())
        }
        Class::Infinity => (F80::inf(false), a),
        Class::Zero => {
            env.flags |= ZE;
            (F80::inf(true), a)
        }
        _ => {
            denormal_check(a, env);
            let (s, e, m) = a.unpack();
            (F80::from_i64(i64::from(e)), F80 { se: if s { 0x8000 } else { 0 } | BIAS as u16, m })
        }
    }
}

/// FPREM (truncating) / FPREM1 (nearest): (remainder, quotient low bits,
/// complete). An exponent difference of 64 or more reduces partially by
/// 2^(d - n) with n = 32 + (d mod 32) and reports C2.
pub fn remainder(a: F80, b: F80, nearest: bool, env: &mut Env) -> (F80, u64, bool) {
    if let Some(n) = propagate(a, b, env) {
        return (n, 0, true);
    }
    match (a.class(), b.class()) {
        (Class::Infinity, _) | (_, Class::Zero) => {
            env.flags |= IE;
            return (INDEFINITE, 0, true);
        }
        (Class::Zero, _) | (_, Class::Infinity) => {
            denormal_check(a, env);
            return (canonical(a), 0, true);
        }
        _ => {}
    }
    denormal_check(a, env);
    denormal_check(b, env);
    let (sa, ea, ma) = a.unpack();
    let (_, eb, mb) = b.unpack();
    let d = ea - eb;
    if d < -1 || d == -1 && !nearest {
        return (canonical(a), 0, true);
    }
    let (shift, complete) = if d >= 64 { (d - ((d & 31) | 32), false) } else { (0, true) };
    // Numerator and divisor in units of 2^(unit - 63).
    let (n, div, unit) = if d >= 0 {
        (u128::from(ma) << (d - shift), u128::from(mb), eb + shift)
    } else {
        (u128::from(ma), u128::from(mb) << 1, ea)
    };
    let (mut q, mut r, mut s) = (n / div, n % div, sa);
    if nearest && complete && (r << 1 > div || r << 1 == div && q & 1 != 0) {
        q += 1;
        r = div - r;
        s = !s;
    }
    if r == 0 {
        return (F80::zero(sa), q as u64, complete);
    }
    let mut exact = Env::new(0x037f);
    (pack(s, unit + 64, r, false, 64, &mut exact), q as u64, complete)
}

/// A pseudo-denormal (exponent 0 with the integer bit) in normal form.
fn canonical(a: F80) -> F80 {
    if a.se & 0x7fff == 0 && a.m >> 63 != 0 { F80 { se: a.se | 1, m: a.m } } else { a }
}

// ------------------------------------------------------------ constants

/// x87 constants from 128-bit values, rounded by RC (FLDPI etc.).
pub fn constant(k: Const, rc: u8) -> F80 {
    let (e, m) = match k {
        Const::L2T => (1, 0xd49a_784b_cd1b_8afe_492b_f6ff_4daf_db4c_u128),
        Const::L2E => (0, 0xb8aa_3b29_5c17_f0bb_be87_fed0_691d_3e88_u128),
        Const::Pi => (1, PI_M),
        Const::Lg2 => (-2, 0x9a20_9a84_fbcf_f798_8f89_59ac_0b7c_9178_u128),
        Const::Ln2 => (-1, LN2_M),
    };
    let mut env = Env { rc, ..Env::new(0x037f) };
    pack(false, e, m, false, 64, &mut env)
}
#[derive(Clone, Copy)]
pub enum Const {
    L2T,
    L2E,
    Pi,
    Lg2,
    Ln2,
}
const PI_M: u128 = 0xc90f_daa2_2168_c234_c4c6_628b_80dc_1cd1;
const LN2_M: u128 = 0xb172_17f7_d1cf_79ab_c9e3_b398_03f2_f6af;

// ------------------------------------------------------- transcendentals

/// A working float: value = m * 2^(e - 127), m normalized or zero.
#[derive(Clone, Copy, Debug)]
struct Big {
    s: bool,
    e: i32,
    m: u128,
}
impl Big {
    const ZERO: Big = Big { s: false, e: 0, m: 0 };
    fn norm(s: bool, e: i32, m: u128) -> Big {
        if m == 0 {
            return Big::ZERO;
        }
        let z = m.leading_zeros();
        Big { s, e: e - z as i32, m: m << z }
    }
    fn from_f80(a: F80) -> Big {
        let (s, e, m) = a.unpack();
        Big::norm(s, e, u128::from(m) << 64)
    }
    fn int(v: u64) -> Big {
        Big::norm(false, 127, u128::from(v))
    }
    fn neg(self) -> Big {
        Big { s: !self.s, ..self }
    }
    fn add(self, o: Big) -> Big {
        if self.m == 0 {
            return o;
        }
        if o.m == 0 {
            return self;
        }
        let (a, b) = if self.e >= o.e { (self, o) } else { (o, self) };
        let d = (a.e - b.e) as u32;
        let x = a.m >> 1;
        let y = if d >= 127 { 0 } else { (b.m >> 1) >> d };
        if a.s == b.s {
            Big::norm(a.s, a.e + 1, x + y)
        } else if x >= y {
            Big::norm(a.s, a.e + 1, x - y)
        } else {
            Big::norm(b.s, a.e + 1, y - x)
        }
    }
    fn sub(self, o: Big) -> Big {
        self.add(o.neg())
    }
    fn mul(self, o: Big) -> Big {
        if self.m == 0 || o.m == 0 {
            return Big::ZERO;
        }
        let (ah, al) = (self.m >> 64, self.m & u128::from(u64::MAX));
        let (bh, bl) = (o.m >> 64, o.m & u128::from(u64::MAX));
        let hh = ah * bh;
        let mid = (ah * bl >> 64) + (al * bh >> 64);
        let cross = ((ah * bl) & u128::from(u64::MAX)) + ((al * bh) & u128::from(u64::MAX)) + (al * bl >> 64);
        let hi = hh + mid + (cross >> 64);
        Big::norm(self.s != o.s, self.e + o.e + 1, hi)
    }
    fn div(self, o: Big) -> Big {
        if self.m == 0 {
            return Big::ZERO;
        }
        // One bit of each operand is dropped so the remainder stays in range.
        let (a, b) = (self.m >> 1, o.m >> 1);
        let (mut r, mut q) = (a, 0u128);
        for _ in 0..128 {
            q <<= 1;
            if r >= b {
                r -= b;
                q |= 1;
            }
            r <<= 1;
        }
        // q * 2^-127 = a / b
        Big::norm(self.s != o.s, self.e - o.e, q)
    }
    fn shl(self, n: i32) -> Big {
        if self.m == 0 { self } else { Big { e: self.e + n, ..self } }
    }
    fn mag_below(self, e: i32) -> bool {
        self.m == 0 || self.e < e
    }
    fn round(self, env: &mut Env) -> F80 {
        if self.m == 0 {
            return F80::zero(self.s);
        }
        // value = m * 2^(e - 127); exact results (log2 of a power of two)
        // keep zero low bits and round without an inexact flag.
        pack(self.s, self.e, self.m, false, 64, env)
    }
    /// Round a result whose true magnitude lies just below (`dir` < 0) or
    /// above (> 0) this value by less than the working precision (the
    /// first series term of a tiny argument).
    fn round_dir(self, dir: i8, env: &mut Env) -> F80 {
        match dir {
            0 => self.round(env),
            d => {
                let m = if d < 0 { self.m - 1 } else { self.m };
                pack(self.s, self.e, m, true, 64, env)
            }
        }
    }
    fn sqrt(self) -> Big {
        // Newton from an f64 seed: three steps reach the working precision.
        let seed = (self.m >> 75) as f64 * 2f64.powi(self.e - 52);
        let mut x = Big::from_f80(F80::from_f64(seed.sqrt()));
        let half = Big::int(1).shl(-1);
        for _ in 0..4 {
            x = x.add(self.div(x)).mul(half);
        }
        x
    }
}
fn pi() -> Big {
    Big { s: false, e: 1, m: PI_M }
}
fn ln2() -> Big {
    Big { s: false, e: -1, m: LN2_M }
}

/// ln(m) for m in [1, 2): 2 atanh((m-1)/(m+1)).
fn ln_mantissa(m: Big) -> Big {
    let one = Big::int(1);
    let z = m.sub(one).div(m.add(one));
    let z2 = z.mul(z);
    let (mut term, mut sum) = (z, z);
    for k in 1..200u64 {
        term = term.mul(z2);
        let t = term.div(Big::int(2 * k + 1));
        if t.mag_below(sum.e - 130) {
            break;
        }
        sum = sum.add(t);
    }
    sum.shl(1)
}
/// log2(x) for x > 0, with the mantissa in [sqrt(1/2), sqrt(2)) so values
/// near 1 keep their relative precision.
fn log2(x: Big) -> Big {
    const SQRT2_M: u128 = 0xb504_f333_f9de_6484_597d_89b3_754a_be9f;
    let (mant, k) = if x.m > SQRT2_M { (Big { s: false, e: -1, m: x.m }, x.e + 1) } else { (Big { s: false, e: 0, m: x.m }, x.e) };
    let l = ln_mantissa(mant).div(ln2());
    let int = if k >= 0 { Big::int(k as u64) } else { Big::int(u64::from(k.unsigned_abs())).neg() };
    int.add(l)
}
/// 2^x - 1 for |x| <= 1.
fn exp2m1(x: Big) -> Big {
    let y = x.mul(ln2());
    let k = 10;
    let y = y.shl(-k);
    // expm1 series on a small argument.
    let (mut term, mut sum) = (y, y);
    for n in 2..60u64 {
        term = term.mul(y).div(Big::int(n));
        if term.mag_below(sum.e - 132) {
            break;
        }
        sum = sum.add(term);
    }
    let two = Big::int(2);
    for _ in 0..k {
        sum = sum.mul(sum.add(two));
    }
    sum
}
/// atan(z) for z >= 0.
fn atan(z: Big) -> Big {
    if z.m == 0 {
        return Big::ZERO;
    }
    let one = Big::int(1);
    let (z, invert) = if z.e > 0 || z.e == 0 && z.m > 1u128 << 127 { (one.div(z), true) } else { (z, false) };
    // Halve the angle three times: atan(z) = 2 atan(z / (1 + sqrt(1 + z^2))).
    let mut w = z;
    for _ in 0..3 {
        w = w.div(one.add(one.add(w.mul(w)).sqrt()));
    }
    let w2 = w.mul(w);
    let (mut term, mut sum) = (w, w);
    for k in 1..200u64 {
        term = term.mul(w2);
        let t = term.div(Big::int(2 * k + 1));
        if t.mag_below(sum.e - 130) {
            break;
        }
        sum = if k & 1 == 1 { sum.sub(t) } else { sum.add(t) };
    }
    let a = sum.shl(3);
    if invert { pi().shl(-1).sub(a) } else { a }
}
/// (sin, cos) of r with |r| <= pi/4.
fn sin_cos_small(r: Big) -> (Big, Big) {
    let r2 = r.mul(r);
    let (mut ts, mut s) = (r, r);
    let (mut tc, mut c) = (Big::int(1), Big::int(1));
    for n in 1..60u64 {
        ts = ts.mul(r2).div(Big::int((2 * n) * (2 * n + 1))).neg();
        tc = tc.mul(r2).div(Big::int((2 * n - 1) * (2 * n))).neg();
        if ts.mag_below(-140) && tc.mag_below(-140) {
            break;
        }
        s = s.add(ts);
        c = c.add(tc);
    }
    (s, c)
}

/// Reduce |x| by the x87's 66-bit pi/2: (r, quadrant). Requires |x| < 2^63.
fn reduce(x: F80) -> (Big, u64) {
    // pi66 = H * 2^-64, so pi/2 = H * 2^-65.
    const H: u128 = 0x3_243f_6a88_85a3_08d3;
    let (_, e, m) = x.unpack();
    let xb = Big::norm(false, e, u128::from(m) << 64);
    let half_pi = Big::norm(false, 127 - 65, H);
    let quarter = half_pi.shl(-1);
    if xb.e < quarter.e || xb.e == quarter.e && xb.m <= quarter.m {
        return (xb, 0);
    }
    let approx = xb.div(half_pi);
    let q = if approx.e < 0 {
        u64::from(approx.e == -1)
    } else {
        let shift = (127 - approx.e) as u32;
        ((approx.m >> shift) + (approx.m >> (shift - 1) & 1)) as u64
    };
    // |x| = m * 2^(e - 63) = (m << (e + 2)) * 2^-65 with e + 2 in 1..=64;
    // |r| < 2^127 units, so the difference modulo 2^128 is exact.
    let x_int = u128::from(m) << (e + 2);
    let r = x_int.wrapping_sub(u128::from(q).wrapping_mul(H)) as i128;
    (Big::norm(r < 0, 62, r.unsigned_abs()), q)
}

/// FSIN / FCOS / FPTAN: one rounded result (0 sin, 1 cos, 2 tan); None
/// when |x| >= 2^63 (C2 set, operand unchanged).
pub fn trig(x: F80, which: u8, env: &mut Env) -> Option<F80> {
    match x.class() {
        Class::Unsupported | Class::Infinity => {
            env.flags |= IE;
            return Some(INDEFINITE);
        }
        Class::SNaN | Class::QNaN => {
            if x.class() == Class::SNaN {
                env.flags |= IE;
            }
            return Some(x.quiet());
        }
        Class::Zero => return Some(if which == 1 { ONE } else { x }),
        _ => {}
    }
    denormal_check(x, env);
    let (_, e, _) = x.unpack();
    if e >= 63 {
        return None;
    }
    let (r, q) = reduce(x);
    let (s, c) = sin_cos_small(r);
    // For a tiny reduced argument sin r = r - r^3/6 and cos r = 1 - r^2/2
    // fall just below the computed values.
    let tiny = r.m != 0 && r.e < -30;
    let below: i8 = if tiny { -1 } else { 0 };
    let ((sin, sd), (cos, cd)) = match q & 3 {
        0 => ((s, below), (c, below)),
        1 => ((c, below), (s.neg(), below)),
        2 => ((s.neg(), below), (c.neg(), below)),
        _ => ((c.neg(), below), (s, below)),
    };
    // sin and tan are odd, cos even.
    let sin = if x.sign() { sin.neg() } else { sin };
    // tan r = r + r^3/3 lies above; cot r = 1/r - r/3 below.
    let td: i8 = if tiny { if q & 1 == 0 { 1 } else { -1 } } else { 0 };
    Some(match which {
        0 => sin.round_dir(sd, env),
        1 => cos.round_dir(cd, env),
        _ => sin.div(cos).round_dir(td, env),
    })
}

/// F2XM1.
pub fn f2xm1(x: F80, env: &mut Env) -> F80 {
    match x.class() {
        Class::Unsupported => {
            env.flags |= IE;
            return INDEFINITE;
        }
        Class::SNaN => {
            env.flags |= IE;
            return x.quiet();
        }
        Class::QNaN | Class::Zero => return x,
        Class::Infinity => return if x.sign() { ONE.neg() } else { x },
        _ => {}
    }
    denormal_check(x, env);
    exp2m1(Big::from_f80(x)).round(env)
}

/// FYL2X (`plus_one` false) and FYL2XP1: y * log2(x [+ 1]).
pub fn fyl2x(x: F80, y: F80, plus_one: bool, env: &mut Env) -> F80 {
    if let Some(n) = propagate(x, y, env) {
        return n;
    }
    let (cx, cy) = (x.class(), y.class());
    // Special operands are decided before the denormal-operand check.
    let special = matches!(cx, Class::Zero | Class::Infinity) || matches!(cy, Class::Infinity) || !plus_one && x.sign();
    if !special {
        denormal_check(x, env);
        denormal_check(y, env);
    }
    if plus_one {
        if cx == Class::Zero {
            return if cy == Class::Infinity { env.flags |= IE; INDEFINITE } else { F80::zero(x.sign() != y.sign()) };
        }
        if cx == Class::Infinity {
            env.flags |= IE;
            return INDEFINITE;
        }
        // log2(1 + x) has the sign of x.
        if cy == Class::Infinity {
            return F80::inf(x.sign() != y.sign());
        }
        if cy == Class::Zero {
            return F80::zero(x.sign() != y.sign());
        }
        let one = Big::int(1);
        let xb = Big::from_f80(x);
        // ln(1 + x) = 2 atanh(x / (2 + x)).
        let z = xb.div(one.add(one).add(xb));
        let z2 = z.mul(z);
        let (mut term, mut sum) = (z, z);
        for k in 1..400u64 {
            term = term.mul(z2);
            let t = term.div(Big::int(2 * k + 1));
            if t.mag_below(sum.e - 130) {
                break;
            }
            sum = sum.add(t);
        }
        // log1p x = x - x^2/2: below x for x > 0, above |x| for x < 0.
        let dir = if xb.e < -128 { if x.sign() { 1 } else { -1 } } else { 0 };
        return sum.shl(1).div(ln2()).mul(Big::from_f80(y)).round_dir(dir, env);
    }
    if x.sign() && cx != Class::Zero {
        env.flags |= IE;
        return INDEFINITE;
    }
    match (cx, cy) {
        (Class::Zero, Class::Zero) => {
            env.flags |= IE;
            return INDEFINITE;
        }
        (Class::Zero, _) => {
            env.flags |= ZE;
            return F80::inf(!y.sign());
        }
        (Class::Infinity, Class::Zero) => {
            env.flags |= IE;
            return INDEFINITE;
        }
        (Class::Infinity, _) => return F80::inf(y.sign()),
        _ => {}
    }
    let l = log2(Big::from_f80(x));
    if l.m == 0 {
        if cy == Class::Infinity {
            env.flags |= IE;
            return INDEFINITE;
        }
        return F80::zero(y.sign());
    }
    if cy == Class::Infinity {
        return F80::inf(y.sign() != l.s);
    }
    if cy == Class::Zero {
        return F80::zero(y.sign() != l.s);
    }
    l.mul(Big::from_f80(y)).round(env)
}

/// FPATAN: atan(y / x) with the quadrant of (x, y).
pub fn patan(x: F80, y: F80, env: &mut Env) -> F80 {
    if let Some(n) = propagate(y, x, env) {
        return n;
    }
    denormal_check(x, env);
    denormal_check(y, env);
    let (cx, cy) = (x.class(), y.class());
    let (sx, sy) = (x.sign(), y.sign());
    let p = pi();
    // Special operands give fixed multiples of pi rounded to nearest.
    let finite = !matches!(cx, Class::Zero | Class::Infinity) && !matches!(cy, Class::Zero | Class::Infinity);
    let r = match (cx, cy) {
        (_, Class::Zero) if cx != Class::Infinity => {
            if sx { p } else { return F80::zero(sy) }
        }
        (Class::Infinity, Class::Infinity) => if sx { p.mul(Big::int(3)).shl(-2) } else { p.shl(-2) },
        (Class::Infinity, _) => if sx { p } else { return F80::zero(sy) },
        (_, Class::Infinity) | (Class::Zero, _) => p.shl(-1),
        _ => {
            let (ax, ay) = (Big::from_f80(x.abs()), Big::from_f80(y.abs()));
            let a = atan(ay.div(ax));
            if sx { p.sub(a) } else { a }
        }
    };
    if finite {
        // A quotient in the denormal range is returned as y/x itself.
        if !sx {
            let q = Big::from_f80(y.abs()).div(Big::from_f80(x.abs()));
            if q.m != 0 && q.e < -16382 {
                let mut e64 = Env { pc: 64, ..*env };
                let v = div(y.abs(), x.abs(), &mut e64);
                env.flags |= e64.flags;
                env.c1 = e64.c1;
                return v.with_sign(sy);
            }
        }
        // atan z = z - z^3/3 lies below a small quotient.
        let tiny = !sx && r.m != 0 && r.e < -30;
        return Big { s: sy, ..r }.round_dir(if tiny { -1 } else { 0 }, env);
    }
    let mut nearest = Env { rc: 0, ..*env };
    let v = Big { s: sy, ..r }.round(&mut nearest);
    env.flags |= nearest.flags;
    env.c1 = nearest.c1;
    v
}

/// FBLD: packed BCD to a register.
pub fn from_bcd(b: &[u8; 10]) -> F80 {
    let mut v: i64 = 0;
    for k in (0..9).rev() {
        v = v * 100 + i64::from(b[k] >> 4) * 10 + i64::from(b[k] & 0xf);
    }
    let r = F80::from_i64(v);
    if b[9] & 0x80 != 0 { r.with_sign(true) } else { r }
}
/// FBSTP: the packed BCD, or the BCD indefinite.
pub fn to_bcd(a: F80, env: &mut Env) -> [u8; 10] {
    const INDEF: [u8; 10] = [0, 0, 0, 0, 0, 0, 0, 0xc0, 0xff, 0xff];
    let v = match a.class() {
        Class::Zero => 0,
        Class::Normal | Class::Denormal => {
            match round_int(a, env.rc) {
                Some((v, inexact, up)) if v.unsigned_abs() < 1_000_000_000_000_000_000 => {
                    if inexact {
                        env.flags |= PE;
                    }
                    env.c1 = up;
                    v
                }
                _ => {
                    env.flags |= IE;
                    return INDEF;
                }
            }
        }
        _ => {
            env.flags |= IE;
            return INDEF;
        }
    };
    let mut n = v.unsigned_abs();
    let mut b = [0u8; 10];
    for byte in b.iter_mut().take(9) {
        *byte = ((n / 10 % 10) << 4 | n % 10) as u8;
        n /= 100;
    }
    b[9] = if a.sign() { 0x80 } else { 0 };
    b
}
