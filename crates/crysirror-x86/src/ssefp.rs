// SPDX-License-Identifier: MPL-2.0
//! SSE/SSE2 floating point on the software float core: every result is
//! rounded once, straight to single or double, in the MXCSR rounding mode.
//! MXCSR supplies the masks, DAZ (denormal sources read as zero) and FTZ
//! (tiny results with underflow masked become zero, raising UE and PE).
//! Tininess is detected after rounding. NaNs follow the SSE rules: the first
//! NaN source is returned quieted, an invalid operation returns the negative
//! default NaN. Flags of all lanes accumulate; an unmasked exception writes
//! no result and faults with STATUS_FLOAT_MULTIPLE_TRAPS (the code Windows
//! reports for #XM). Unmasked pre-computation exceptions (IE, DE, ZE) take
//! precedence and suppress the post-computation flags.
//!
//! RCPPS/RCPSS/RSQRTPS/RSQRTSS are approximations whose exact bits are
//! implementation-specific; they are computed from the correctly rounded
//! value truncated to 12 fraction bits, within the documented
//! 1.5 * 2^-12 relative error.
use crate::exec::{Ins, R};
use crate::f80::{self, Class, DE, Env, F80, IE, PE, UE, ZE};
use crate::status;
use std::cmp::Ordering;

type X = [u8; 16];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fmt {
    S,
    D,
}
use Fmt::{D, S};

impl Fmt {
    fn bits(self) -> (u32, u32) {
        match self {
            S => (8, 23),
            D => (11, 52),
        }
    }
    pub(crate) fn width(self) -> usize {
        match self {
            S => 4,
            D => 8,
        }
    }
}

pub(crate) fn lane(v: &X, i: usize, w: usize) -> u64 {
    let mut b = [0u8; 8];
    b[..w].copy_from_slice(&v[i * w..i * w + w]);
    u64::from_le_bytes(b)
}
pub(crate) fn set_lane(v: &mut X, i: usize, w: usize, value: u64) {
    v[i * w..i * w + w].copy_from_slice(&value.to_le_bytes()[..w]);
}

/// The MXCSR state of one instruction and the flags its lanes raise.
pub(crate) struct Mx {
    rc: u8,
    masks: u8,
    daz: bool,
    ftz: bool,
    flags: u8,
}

impl Mx {
    pub(crate) fn new(mxcsr: u32) -> Self {
        Self { rc: (mxcsr >> 13 & 3) as u8, masks: (mxcsr >> 7 & 0x3f) as u8, daz: mxcsr & 0x40 != 0, ftz: mxcsr & 0x8000 != 0, flags: 0 }
    }
    fn env(&self, format: Option<Fmt>) -> Env {
        let mut e = Env::new(0x037f);
        e.rc = self.rc;
        e.masks = self.masks;
        e.format = format.map(Fmt::bits);
        e.first_nan = true;
        e
    }
    /// A source operand: denormals read as zero under DAZ.
    fn read(&self, bits: u64, f: Fmt) -> F80 {
        let (eb, fb) = f.bits();
        let e = bits >> fb & ((1 << eb) - 1);
        let frac = bits & ((1 << fb) - 1);
        if e == 0 && frac != 0 && self.daz {
            return F80::zero(bits >> (eb + fb) & 1 != 0);
        }
        F80::from_ieee(bits, eb, fb)
    }
    /// Source operands, and whether one is a denormal (not read as zero).
    fn load<const N: usize>(&self, bits: [u64; N], f: Fmt) -> ([F80; N], bool) {
        let (eb, fb) = f.bits();
        let v = bits.map(|b| self.read(b, f));
        let denormal = bits.iter().zip(&v).any(|(&b, x)| b >> fb & ((1 << eb) - 1) == 0 && x.class() != Class::Zero);
        (v, denormal)
    }
    /// The denormal-operand flag: a NaN source, an invalid operation and a
    /// division by zero take precedence over it.
    fn denormal(&mut self, denormal: bool, operands: &[F80], raised: u8) {
        if denormal && !operands.iter().any(|x| x.is_nan()) && raised & (IE | ZE) == 0 {
            self.flags |= DE;
        }
    }
    /// Finish a result: `exact` already holds a value of format `f` (from a
    /// format-rounded operation), else it is rounded here. FTZ and unmasked
    /// underflow apply to tiny results.
    fn store(&mut self, v: F80, f: Fmt, mut env: Env, exact: bool) -> u64 {
        let (eb, fb) = f.bits();
        let bits = if exact {
            let mut scratch = self.env(None);
            v.to_ieee(eb, fb, &mut scratch)
        } else {
            v.to_ieee(eb, fb, &mut env)
        };
        if env.tiny && !matches!(v.class(), Class::Zero | Class::QNaN | Class::SNaN | Class::Infinity) {
            if self.ftz && self.masks & UE != 0 {
                self.flags |= env.flags | UE | PE;
                return bits & 1 << (eb + fb);
            }
            if self.masks & UE == 0 {
                env.flags |= UE;
            }
        }
        self.flags |= env.flags;
        bits
    }
    /// Write MXCSR flags; an unmasked exception faults before the result.
    pub(crate) fn commit(self, x: &mut Ins) -> R<()> {
        let unmasked = !self.masks & 0x3f;
        let pre = self.flags & (IE | DE | ZE);
        let raised = if pre & unmasked != 0 { pre } else { self.flags };
        x.cpu.mxcsr |= u32::from(raised);
        if raised & unmasked != 0 {
            return Err(x.fault(status::FLOAT_MULTIPLE_TRAPS));
        }
        Ok(())
    }

    fn arith(&mut self, op: u8, a: u64, b: u64, f: Fmt) -> u64 {
        let mut env = self.env(Some(f));
        let r = if op == 0x51 {
            let ([y], den) = self.load([b], f);
            let r = f80::sqrt(y, &mut env);
            self.denormal(den, &[y], env.flags);
            r
        } else {
            let ([x, y], den) = self.load([a, b], f);
            let r = match op {
                0x58 => f80::add(x, y, false, &mut env),
                0x5c => f80::add(x, y, true, &mut env),
                0x59 => f80::mul(x, y, &mut env),
                _ => f80::div(x, y, &mut env),
            };
            self.denormal(den, &[x, y], env.flags);
            r
        };
        self.store(r, f, env, true)
    }

    /// MIN/MAX: the second source when either is a NaN (IE) or both are zero.
    fn minmax(&mut self, max: bool, a: u64, b: u64, f: Fmt) -> u64 {
        let ([x, y], den) = self.load([a, b], f);
        // the operands as read (DAZ applied)
        let back = |v: F80, raw: u64| if v.class() == Class::Zero { raw & 1 << (f.bits().0 + f.bits().1) } else { raw };
        let (xa, yb) = (back(x, a), back(y, b));
        if x.is_nan() || y.is_nan() {
            self.flags |= IE;
            return yb;
        }
        self.denormal(den, &[x, y], 0);
        if x.class() == Class::Zero && y.class() == Class::Zero {
            return yb;
        }
        let mut env = self.env(None);
        let o = f80::compare(x, y, false, &mut env);
        let first = if max { o == Some(Ordering::Greater) } else { o == Some(Ordering::Less) };
        if first { xa } else { yb }
    }

    /// `unordered_only`: CMPUNORD/CMPORD, which report a denormal source
    /// even beside a NaN (as the reference executions do).
    fn compare(&mut self, a: u64, b: u64, f: Fmt, signaling: bool, unordered_only: bool) -> Option<Ordering> {
        let ([x, y], den) = self.load([a, b], f);
        let mut env = self.env(None);
        let o = f80::compare(x, y, signaling, &mut env);
        self.flags |= env.flags & IE;
        if unordered_only {
            if den {
                self.flags |= DE;
            }
        } else {
            self.denormal(den, &[x, y], env.flags);
        }
        o
    }

    /// Single <-> double.
    fn convert(&mut self, a: u64, from: Fmt, to: Fmt) -> u64 {
        let ([x], den) = self.load([a], from);
        self.denormal(den, &[x], 0);
        let env = self.env(None);
        self.store(x, to, env, false)
    }

    pub(crate) fn from_int(&mut self, v: i32, to: Fmt) -> u64 {
        let env = self.env(None);
        self.store(F80::from_i64(i64::from(v)), to, env, false)
    }

    /// To int32 in the MXCSR mode or truncating; the integer indefinite on
    /// NaN or overflow (IE).
    pub(crate) fn to_int(&mut self, a: u64, f: Fmt, truncate: bool) -> u32 {
        let x = self.read(a, f);
        let mut env = self.env(None);
        if truncate {
            env.rc = 3;
        }
        let v = f80::to_int(x, 32, &mut env);
        self.flags |= env.flags & (IE | PE);
        v as i32 as u32
    }
}

/// RCP (reciprocal) / RSQRT approximations on single precision.
fn approx(bits: u32, sqrt: bool) -> u32 {
    let v = f32::from_bits(bits);
    let s = bits & 0x8000_0000;
    let e = bits >> 23 & 0xff;
    if e == 0xff && bits & 0x7f_ffff != 0 {
        return bits | 0x40_0000;
    }
    // denormal sources read as zero
    if e == 0 {
        return s | 0x7f80_0000;
    }
    if e == 0xff {
        return if sqrt && s != 0 { 0xffc0_0000 } else { s };
    }
    if sqrt && s != 0 {
        return 0xffc0_0000;
    }
    let r = if sqrt { 1.0 / f64::from(v).sqrt() } else { 1.0 / f64::from(v) };
    let r = r as f32;
    // results below the smallest normal are flushed
    if r.abs() < f32::MIN_POSITIVE {
        return s;
    }
    r.to_bits() & !0x7ff
}

fn size_of(p: u8, f: Fmt) -> usize {
    if p == 0xf3 || p == 0xf2 { f.width() } else { 16 }
}

pub(crate) fn execute(x: &mut Ins, op: u8) -> R<()> {
    let p = x.simd;
    // format and lane count of the arithmetic group
    let (f, n) = match p {
        0xf3 => (S, 1),
        0xf2 => (D, 1),
        0x66 => (D, 2),
        _ => (S, 4),
    };
    let w = f.width();
    match op {
        0x51 | 0x58 | 0x59 | 0x5c..=0x5f => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, size_of(p, f))?;
            let r = usize::from(reg);
            let mut out = x.cpu.xmm[r];
            let mut mx = Mx::new(x.cpu.mxcsr);
            for i in 0..n {
                let (a, b) = (lane(&out, i, w), lane(&s, i, w));
                let v = match op {
                    0x5d => mx.minmax(false, a, b, f),
                    0x5f => mx.minmax(true, a, b, f),
                    _ => mx.arith(op, a, b, f),
                };
                set_lane(&mut out, i, w, v);
            }
            mx.commit(x)?;
            x.cpu.xmm[r] = out;
        }
        0x52 | 0x53 if p == 0 || p == 0xf3 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, size_of(p, S))?;
            let r = usize::from(reg);
            for i in 0..n {
                let v = approx(lane(&s, i, 4) as u32, op == 0x52);
                set_lane(&mut x.cpu.xmm[r], i, 4, u64::from(v));
            }
        }
        0x2e | 0x2f => {
            // UCOMIS*/COMIS*: COMIS signals on QNaN as well
            let (reg, l) = x.modrm()?;
            let f = if p == 0x66 { D } else { S };
            let s = x.xsrc(l, f.width())?;
            let a = lane(&x.cpu.xmm[usize::from(reg)], 0, f.width());
            let mut mx = Mx::new(x.cpu.mxcsr);
            let o = mx.compare(a, lane(&s, 0, f.width()), f, op == 0x2f, false);
            mx.commit(x)?;
            let (zf, pf, cf) = match o {
                None => (true, true, true),
                Some(Ordering::Less) => (false, false, true),
                Some(Ordering::Equal) => (true, false, false),
                Some(Ordering::Greater) => (false, false, false),
            };
            x.set_flag(crate::ZF, zf);
            x.set_flag(crate::PF, pf);
            x.set_flag(crate::CF, cf);
            x.set_flag(crate::OF, false);
            x.set_flag(crate::SF, false);
            x.set_flag(crate::AF, false);
        }
        0xc2 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, size_of(p, f))?;
            let pred = x.fetch8()? & 7;
            let r = usize::from(reg);
            let mut out = x.cpu.xmm[r];
            let mut mx = Mx::new(x.cpu.mxcsr);
            let signaling = matches!(pred, 1 | 2 | 5 | 6);
            for i in 0..n {
                let o = mx.compare(lane(&out, i, w), lane(&s, i, w), f, signaling, pred & 3 == 3);
                let t = match pred {
                    0 => o == Some(Ordering::Equal),
                    1 => o == Some(Ordering::Less),
                    2 => matches!(o, Some(Ordering::Less | Ordering::Equal)),
                    3 => o.is_none(),
                    4 => o != Some(Ordering::Equal),
                    5 => o != Some(Ordering::Less),
                    6 => !matches!(o, Some(Ordering::Less | Ordering::Equal)),
                    _ => o.is_some(),
                };
                set_lane(&mut out, i, w, if t { u64::MAX } else { 0 });
            }
            mx.commit(x)?;
            x.cpu.xmm[r] = out;
        }
        0x5a => {
            // CVTSS2SD, CVTSD2SS, CVTPS2PD, CVTPD2PS
            let (reg, l) = x.modrm()?;
            let r = usize::from(reg);
            let mut mx = Mx::new(x.cpu.mxcsr);
            let mut out = x.cpu.xmm[r];
            match p {
                0xf3 => {
                    let s = x.xsrc(l, 4)?;
                    set_lane(&mut out, 0, 8, mx.convert(lane(&s, 0, 4), S, D));
                }
                0xf2 => {
                    let s = x.xsrc(l, 8)?;
                    set_lane(&mut out, 0, 4, mx.convert(lane(&s, 0, 8), D, S));
                }
                0x66 => {
                    let s = x.xsrc(l, 16)?;
                    out = [0; 16];
                    for i in 0..2 {
                        set_lane(&mut out, i, 4, mx.convert(lane(&s, i, 8), D, S));
                    }
                }
                _ => {
                    let s = x.xsrc(l, 8)?;
                    for i in 0..2 {
                        set_lane(&mut out, i, 8, mx.convert(lane(&s, i, 4), S, D));
                    }
                }
            }
            mx.commit(x)?;
            x.cpu.xmm[r] = out;
        }
        0x5b => {
            // CVTDQ2PS; 66 CVTPS2DQ; F3 CVTTPS2DQ
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let mut mx = Mx::new(x.cpu.mxcsr);
            let mut out = [0u8; 16];
            for i in 0..4 {
                let v = lane(&s, i, 4);
                let r = match p {
                    0 => mx.from_int(v as u32 as i32, S),
                    0x66 => u64::from(mx.to_int(v, S, false)),
                    0xf3 => u64::from(mx.to_int(v, S, true)),
                    _ => return Err(x.ud()),
                };
                set_lane(&mut out, i, 4, r);
            }
            mx.commit(x)?;
            x.cpu.xmm[usize::from(reg)] = out;
        }
        0xe6 if p != 0 => {
            // F3 CVTDQ2PD; F2 CVTPD2DQ; 66 CVTTPD2DQ
            let (reg, l) = x.modrm()?;
            let mut mx = Mx::new(x.cpu.mxcsr);
            let mut out = [0u8; 16];
            if p == 0xf3 {
                let s = x.xsrc(l, 8)?;
                for i in 0..2 {
                    set_lane(&mut out, i, 8, mx.from_int(lane(&s, i, 4) as u32 as i32, D));
                }
            } else {
                let s = x.xsrc(l, 16)?;
                for i in 0..2 {
                    set_lane(&mut out, i, 4, u64::from(mx.to_int(lane(&s, i, 8), D, p == 0x66)));
                }
            }
            mx.commit(x)?;
            x.cpu.xmm[usize::from(reg)] = out;
        }
        0x2a => {
            // CVTSI2SS / CVTSI2SD
            let (reg, l) = x.modrm()?;
            let v = x.get(l, 4)? as i32;
            let f = if p == 0xf2 { D } else { S };
            let mut mx = Mx::new(x.cpu.mxcsr);
            let bits = mx.from_int(v, f);
            mx.commit(x)?;
            set_lane(&mut x.cpu.xmm[usize::from(reg)], 0, f.width(), bits);
        }
        0x2c | 0x2d => {
            // CVT(T)SS2SI / CVT(T)SD2SI
            let (reg, l) = x.modrm()?;
            let f = if p == 0xf2 { D } else { S };
            let s = x.xsrc(l, f.width())?;
            let mut mx = Mx::new(x.cpu.mxcsr);
            let v = mx.to_int(lane(&s, 0, f.width()), f, op == 0x2c);
            mx.commit(x)?;
            x.set_reg(reg, 4, v);
        }
        _ => return Err(x.ud()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approximations_stay_within_the_documented_error() {
        for v in [1.0f32, 3.0, 0.1, 1e30, 7.5e-30, 12345.678] {
            let r = f32::from_bits(approx(v.to_bits(), false));
            assert!(((r * v) - 1.0).abs() <= 1.5 * 2f32.powi(-12), "rcp {v}");
            let q = f32::from_bits(approx(v.to_bits(), true));
            assert!(((q * q * v) - 1.0).abs() <= 3.0 * 2f32.powi(-12), "rsqrt {v}");
        }
        assert_eq!(approx(0, false), 0x7f80_0000);
        assert_eq!(approx(0x8000_0000, true), 0xff80_0000);
        assert_eq!(approx((-4.0f32).to_bits(), true), 0xffc0_0000);
    }
}
