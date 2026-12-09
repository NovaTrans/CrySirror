// SPDX-License-Identifier: MPL-2.0
//! x87 floating point over the 80-bit format of `f80`. Registers hold raw
//! extended values; precision control applies to FADD/FSUB/FMUL/FDIV/FSQRT
//! and their forms, rounding control to every rounding operation.
//! Exceptions set the status flags; masked ones deliver the x87 default
//! result, unmasked ones set ES/B and fault at the next waiting x87
//! instruction (or FWAIT), with the destination left unchanged for invalid,
//! denormal and zero-divide exceptions.
use crate::exec::{Ins, Loc, R};
use crate::f80::{self, Class, Env, F80, INDEFINITE};
use crate::{CF, PF, ZF, status};
use std::cmp::Ordering;

#[derive(Clone, Debug)]
pub struct Fpu {
    pub st: [F80; 8],
    pub top: u8,
    /// Bit i set: physical register i is empty.
    pub empty: u8,
    pub control: u16,
    pub status: u16,
}
impl Default for Fpu {
    fn default() -> Self {
        Self { st: [F80::default(); 8], top: 0, empty: 0xff, control: 0x037f, status: 0 }
    }
}

const SF: u16 = 0x40;
const ES: u16 = 0x80 | 0x8000;
const C1: u16 = 1 << 9;

impl Fpu {
    fn phys(&self, i: u8) -> usize {
        usize::from((self.top + i) & 7)
    }
    fn is_empty(&self, i: u8) -> bool {
        self.empty & (1 << self.phys(i)) != 0
    }
    /// Raw register contents (no stack checks).
    pub fn get(&self, i: u8) -> F80 {
        self.st[self.phys(i)]
    }
    pub fn set(&mut self, i: u8, v: F80) {
        let p = self.phys(i);
        self.st[p] = v;
        self.empty &= !(1 << p);
    }
    /// Push a host double exactly (results of host-implemented math helpers).
    pub fn push(&mut self, v: f64) {
        self.push_raw(F80::from_f64(v));
    }
    pub fn push_raw(&mut self, v: F80) {
        self.top = self.top.wrapping_sub(1) & 7;
        if self.empty & (1 << self.top) == 0 {
            // Stack overflow: the masked response stores the indefinite.
            self.status |= SF | 1 | C1;
            self.set(0, INDEFINITE);
            return;
        }
        self.set(0, v);
    }
    pub fn pop(&mut self) -> F80 {
        let v = self.get(0);
        self.empty |= 1 << self.top;
        self.top = (self.top + 1) & 7;
        v
    }
    /// Read ST(i); an empty register is a stack underflow (indefinite).
    fn read(&mut self, i: u8, env: &mut Env) -> F80 {
        if self.is_empty(i) {
            env.flags |= f80::IE;
            self.status = self.status & !C1 | SF;
            return INDEFINITE;
        }
        self.get(i)
    }
    /// Status word with TOP in bits 11-13.
    pub fn status_word(&self) -> u16 {
        self.status & !0x3800 | u16::from(self.top) << 11
    }
    /// Tag word: 00 valid, 01 zero, 10 special, 11 empty.
    pub fn tag_word(&self) -> u16 {
        (0..8)
            .map(|p| {
                let t = if self.empty & (1 << p) != 0 {
                    3
                } else {
                    match self.st[p].class() {
                        Class::Zero => 1,
                        Class::Normal => 0,
                        _ => 2,
                    }
                };
                t << (p * 2)
            })
            .sum()
    }
    fn set_cc(&mut self, c: [bool; 4]) {
        self.status &= !0x4700;
        for (bit, on) in [8u16, 9, 10, 14].iter().zip(c) {
            if on {
                self.status |= 1 << bit;
            }
        }
    }
    pub(crate) fn env(&self) -> Env {
        Env::new(self.control)
    }
    /// Merge an instruction's flags; true when its result may be stored
    /// (no unmasked pre-computation exception).
    fn finish(&mut self, env: &Env, c1: bool) -> bool {
        self.status |= u16::from(env.flags);
        if self.status & SF == 0 || env.flags & f80::IE == 0 {
            self.status = self.status & !C1 | if c1 { C1 } else { 0 };
        }
        let unmasked = env.flags & !env.masks & 0x3f;
        if unmasked != 0 {
            self.status |= ES;
        }
        unmasked & (f80::IE | f80::DE | f80::ZE) == 0
    }
    /// The fault of a pending unmasked exception (ES set).
    pub(crate) fn pending(&self) -> Option<u32> {
        if self.status & 0x80 == 0 {
            return None;
        }
        let f = self.status as u8 & !(self.control as u8) & 0x3f;
        Some(if self.status & SF != 0 && f & f80::IE != 0 {
            status::FLT_STACK_CHECK
        } else if f & f80::IE != 0 {
            status::FLT_INVALID_OPERATION
        } else if f & f80::DE != 0 {
            status::FLT_DENORMAL_OPERAND
        } else if f & f80::ZE != 0 {
            status::FLT_DIVIDE_BY_ZERO
        } else if f & f80::OE != 0 {
            status::FLT_OVERFLOW
        } else if f & f80::UE != 0 {
            status::FLT_UNDERFLOW
        } else {
            status::FLT_INEXACT_RESULT
        })
    }
}

fn mem(x: &Ins, l: Loc) -> R<u32> {
    match l {
        Loc::Mem(a) => Ok(a),
        Loc::Reg(_) => Err(x.ud()),
    }
}

/// FLD/arithmetic memory operands: m32/m64 reals signal on SNaN and denormal.
fn load_real(x: &mut Ins, a: u32, size: u32, env: &mut Env) -> R<F80> {
    let v = match size {
        4 => F80::from_f32(f32::from_bits(x.load(a, 4)?)),
        8 => F80::from_f64(f64::from_bits(x.load64(a)?)),
        _ => {
            let mut b = [0u8; 10];
            x.read_mem(a, &mut b)?;
            return Ok(F80::from_bytes(&b));
        }
    };
    let denormal_source = match size {
        4 => x.load(a, 4)? >> 23 & 0xff == 0 && x.load(a, 4)? & 0x7f_ffff != 0,
        _ => x.load64(a)? >> 52 & 0x7ff == 0 && x.load64(a)? & ((1 << 52) - 1) != 0,
    };
    if denormal_source {
        env.flags |= f80::DE;
    }
    if v.class() == Class::SNaN {
        env.flags |= f80::IE;
        return Ok(F80 { se: v.se, m: v.m | 1 << 62 });
    }
    Ok(v)
}
fn load_int(x: &mut Ins, a: u32, size: u32) -> R<F80> {
    Ok(F80::from_i64(match size {
        2 => i64::from(x.load(a, 2)? as u16 as i16),
        4 => i64::from(x.load(a, 4)? as i32),
        _ => x.load64(a)? as i64,
    }))
}

fn arith(op: u8, a: F80, b: F80, env: &mut Env) -> F80 {
    match op {
        0 => f80::add(a, b, false, env),
        1 => f80::mul(a, b, env),
        4 => f80::add(a, b, true, env),
        5 => f80::add(b, a, true, env),
        6 => f80::div(a, b, env),
        _ => f80::div(b, a, env),
    }
}

/// C3 C2 C0 of a compare: [C0, C1, C2, C3].
fn cc(o: Option<Ordering>) -> [bool; 4] {
    match o {
        None => [true, false, true, true],
        Some(Ordering::Less) => [true, false, false, false],
        Some(Ordering::Equal) => [false, false, false, true],
        Some(Ordering::Greater) => [false; 4],
    }
}

/// FNSTENV/FLDENV in the 28-byte protected-mode layout.
fn env_bytes(f: &Fpu) -> [u8; 28] {
    let mut b = [0u8; 28];
    b[0..2].copy_from_slice(&(f.control | 0x40).to_le_bytes());
    b[4..6].copy_from_slice(&f.status_word().to_le_bytes());
    b[8..10].copy_from_slice(&f.tag_word().to_le_bytes());
    b
}
fn load_env(f: &mut Fpu, b: &[u8]) {
    f.control = u16::from_le_bytes([b[0], b[1]]);
    let sw = u16::from_le_bytes([b[4], b[5]]);
    f.top = (sw >> 11 & 7) as u8;
    f.status = sw & !0x3800;
    let tags = u16::from_le_bytes([b[8], b[9]]);
    f.empty = (0..8).map(|p| u8::from(tags >> (p * 2) & 3 == 3) << p).sum();
}

/// Control instructions that do not wait for a pending exception.
fn no_wait(op: u32, m: u8) -> bool {
    let sub = m >> 3 & 7;
    let mem = m >> 6 != 3;
    match op {
        0xd9 => mem && matches!(sub, 4..=7),
        0xdb => m == 0xe2 || m == 0xe3,
        0xdd => mem && matches!(sub, 4 | 6 | 7),
        0xdf => m == 0xe0,
        _ => false,
    }
}

pub(crate) fn execute(x: &mut Ins, op: u32) -> R<()> {
    let m = x.fetch8()? as u8;
    if !no_wait(op, m)
        && let Some(code) = x.cpu.fpu.pending()
    {
        return Err(x.fault(code));
    }
    let reg_form = m >> 6 == 3;
    let (sub, i) = ((m >> 3 & 7) as u8, (m & 7) as u8);
    let l = if reg_form {
        Loc::Reg(i)
    } else {
        x.cpu.eip = x.cpu.eip.wrapping_sub(1);
        x.modrm()?.1
    };
    let mut env = x.cpu.fpu.env();
    match (op, reg_form) {
        (0xd8 | 0xdc | 0xda | 0xde, false) => {
            let a = mem(x, l)?;
            let v = match op {
                0xd8 => load_real(x, a, 4, &mut env)?,
                0xdc => load_real(x, a, 8, &mut env)?,
                0xda => load_int(x, a, 4)?,
                _ => load_int(x, a, 2)?,
            };
            let f = &mut x.cpu.fpu;
            let st0 = f.read(0, &mut env);
            match sub {
                2 | 3 => {
                    let c = cc(f80::compare(st0, v, true, &mut env));
                    if f.finish(&env, false) {
                        f.set_cc(c);
                        if sub == 3 {
                            f.pop();
                        }
                    }
                }
                _ => {
                    let r = arith(sub, st0, v, &mut env);
                    if f.finish(&env, env.c1) {
                        f.set(0, r);
                    }
                }
            }
        }
        (0xd8, true) => {
            let f = &mut x.cpu.fpu;
            let (st0, v) = (f.read(0, &mut env), f.read(i, &mut env));
            match sub {
                2 | 3 => {
                    let c = cc(f80::compare(st0, v, true, &mut env));
                    if f.finish(&env, false) {
                        f.set_cc(c);
                        if sub == 3 {
                            f.pop();
                        }
                    }
                }
                _ => {
                    let r = arith(sub, st0, v, &mut env);
                    if f.finish(&env, env.c1) {
                        f.set(0, r);
                    }
                }
            }
        }
        (0xdc, true) | (0xde, true) => {
            let f = &mut x.cpu.fpu;
            if op == 0xde && sub == 3 {
                if i != 1 {
                    return Err(x.ud());
                }
                let (a, b) = (f.read(0, &mut env), f.read(1, &mut env));
                let c = cc(f80::compare(a, b, true, &mut env));
                if f.finish(&env, false) {
                    f.set_cc(c);
                    f.pop();
                    f.pop();
                }
                return Ok(());
            }
            if sub == 2 || sub == 3 {
                // DC D0/D8 aliases of FCOM/FCOMP.
                let (a, b) = (f.read(0, &mut env), f.read(i, &mut env));
                let c = cc(f80::compare(a, b, true, &mut env));
                if f.finish(&env, false) {
                    f.set_cc(c);
                    if sub == 3 {
                        f.pop();
                    }
                }
                return Ok(());
            }
            // ST(i) = ST(i) op ST(0); the reverse forms swap for DC/DE.
            let swapped = match sub { 4 => 5, 5 => 4, 6 => 7, 7 => 6, o => o };
            let (a, b) = (f.read(i, &mut env), f.read(0, &mut env));
            let r = arith(swapped, a, b, &mut env);
            if f.finish(&env, env.c1) {
                f.set(i, r);
                if op == 0xde {
                    f.pop();
                }
            }
        }
        (0xd9, false) => {
            let a = mem(x, l)?;
            match sub {
                0 => {
                    let v = load_real(x, a, 4, &mut env)?;
                    let f = &mut x.cpu.fpu;
                    if f.finish(&env, false) {
                        f.push_raw(v);
                    }
                }
                2 | 3 => {
                    let f = &mut x.cpu.fpu;
                    let v = f.read(0, &mut env);
                    let bits = v.to_ieee(8, 23, &mut env) as u32;
                    if x.cpu.fpu.finish(&env, env.c1) {
                        x.store(a, 4, bits)?;
                        if sub == 3 {
                            x.cpu.fpu.pop();
                        }
                    }
                }
                4 => {
                    let mut b = [0u8; 28];
                    x.read_mem(a, &mut b)?;
                    load_env(&mut x.cpu.fpu, &b);
                }
                5 => x.cpu.fpu.control = x.load(a, 2)? as u16,
                6 => {
                    let b = env_bytes(&x.cpu.fpu);
                    x.write_mem(a, &b)?;
                    // FNSTENV masks all exceptions afterwards.
                    x.cpu.fpu.control |= 0x3f;
                }
                7 => {
                    let c = u32::from(x.cpu.fpu.control);
                    x.store(a, 2, c)?;
                }
                _ => return Err(x.ud()),
            }
        }
        (0xd9, true) => d9_register(x, m, i, &mut env)?,
        (0xda, true) | (0xdb, true) if m < 0xe0 => {
            let (cf, zf, pf) = (x.flag(CF), x.flag(ZF), x.flag(PF));
            let cond = match sub & 3 {
                0 => cf,
                1 => zf,
                2 => cf || zf,
                _ => pf,
            };
            let f = &mut x.cpu.fpu;
            let v = f.read(i, &mut env);
            if f.finish(&env, false) && cond != (op == 0xdb) {
                f.set(0, v);
            }
        }
        (0xda, true) => {
            if m != 0xe9 {
                return Err(x.ud());
            }
            let f = &mut x.cpu.fpu;
            let (a, b) = (f.read(0, &mut env), f.read(1, &mut env));
            let c = cc(f80::compare(a, b, false, &mut env));
            if f.finish(&env, false) {
                f.set_cc(c);
                f.pop();
                f.pop();
            }
        }
        (0xdb, false) | (0xdf, false) | (0xdd, false) => memory_forms(x, op, sub, l, &mut env)?,
        (0xdb, true) => {
            match m {
                0xe0 | 0xe1 | 0xe4 => {} // FENI/FDISI/FSETPM: no-ops on later processors
                0xe2 => x.cpu.fpu.status &= 0x7f00,
                0xe3 => x.cpu.fpu = Fpu::default(),
                0xe8..=0xf7 => {
                    let f = &mut x.cpu.fpu;
                    let (a, b) = (f.read(0, &mut env), f.read(i, &mut env));
                    let c = cc(f80::compare(a, b, m >= 0xf0, &mut env));
                    if f.finish(&env, false) {
                        x.set_flag(ZF, c[3]);
                        x.set_flag(PF, c[2]);
                        x.set_flag(CF, c[0]);
                    }
                }
                _ => return Err(x.ud()),
            }
        }
        (0xdd, true) => {
            let f = &mut x.cpu.fpu;
            match sub {
                0 => {
                    let p = f.phys(i);
                    f.empty |= 1 << p;
                }
                1 => {
                    // FXCH4 alias.
                    let (a, b) = (f.read(0, &mut env), f.read(i, &mut env));
                    if f.finish(&env, false) {
                        f.set(0, b);
                        f.set(i, a);
                    }
                }
                2 | 3 => {
                    let v = f.read(0, &mut env);
                    if f.finish(&env, false) {
                        f.set(i, v);
                        if sub == 3 {
                            f.pop();
                        }
                    }
                }
                4 | 5 => {
                    let (a, b) = (f.read(0, &mut env), f.read(i, &mut env));
                    let c = cc(f80::compare(a, b, false, &mut env));
                    if f.finish(&env, false) {
                        f.set_cc(c);
                        if sub == 5 {
                            f.pop();
                        }
                    }
                }
                _ => return Err(x.ud()),
            }
        }
        (0xdf, true) => match m {
            0xe0 => {
                let sw = u32::from(x.cpu.fpu.status_word());
                x.set_reg(0, 2, sw);
            }
            0xe8..=0xf7 => {
                let f = &mut x.cpu.fpu;
                let (a, b) = (f.read(0, &mut env), f.read(i, &mut env));
                let c = cc(f80::compare(a, b, m >= 0xf0, &mut env));
                if f.finish(&env, false) {
                    f.pop();
                    x.set_flag(ZF, c[3]);
                    x.set_flag(PF, c[2]);
                    x.set_flag(CF, c[0]);
                }
            }
            0xc0..=0xc7 => {
                // FFREEP
                let f = &mut x.cpu.fpu;
                let p = f.phys(i);
                f.empty |= 1 << p;
                f.pop();
            }
            0xc8..=0xcf => {
                // FXCH7 alias.
                let f = &mut x.cpu.fpu;
                let (a, b) = (f.read(0, &mut env), f.read(i, &mut env));
                if f.finish(&env, false) {
                    f.set(0, b);
                    f.set(i, a);
                }
            }
            0xd0..=0xdf => {
                // FSTP1 aliases.
                let f = &mut x.cpu.fpu;
                let v = f.read(0, &mut env);
                if f.finish(&env, false) {
                    f.set(i, v);
                    f.pop();
                }
            }
            _ => return Err(x.ud()),
        },
        _ => return Err(x.ud()),
    }
    Ok(())
}

fn d9_register(x: &mut Ins, m: u8, i: u8, env: &mut Env) -> R<()> {
    let f = &mut x.cpu.fpu;
    match m {
        0xc0..=0xc7 => {
            let v = f.read(i, env);
            if f.finish(env, false) {
                f.push_raw(v);
            }
        }
        0xc8..=0xcf => {
            let (a, b) = (f.read(0, env), f.read(i, env));
            if f.finish(env, false) {
                f.set(0, b);
                f.set(i, a);
            }
        }
        0xd0 => {}
        0xd8..=0xdf => {
            // FSTP1 alias.
            let v = f.read(0, env);
            if f.finish(env, false) {
                f.set(i, v);
                f.pop();
            }
        }
        0xe0 | 0xe1 => {
            let v = f.read(0, env);
            if f.finish(env, false) {
                f.set(0, if m == 0xe0 { v.neg() } else { v.abs() });
            }
        }
        0xe4 => {
            let v = f.read(0, env);
            let c = cc(f80::compare(v, f80::ZERO, true, env));
            if f.finish(env, false) {
                f.set_cc(c);
            }
        }
        0xe5 => {
            let v = f.get(0);
            let neg = v.sign();
            // [C0, C1, C2, C3]
            let c = if f.is_empty(0) {
                [true, neg, false, true]
            } else {
                match v.class() {
                    Class::Unsupported => [false, neg, false, false],
                    Class::QNaN | Class::SNaN => [true, neg, false, false],
                    Class::Normal => [false, neg, true, false],
                    Class::Infinity => [true, neg, true, false],
                    Class::Zero => [false, neg, false, true],
                    Class::Denormal => [false, neg, true, true],
                }
            };
            f.set_cc(c);
        }
        0xe8..=0xee => {
            let v = match m {
                0xe8 => f80::ONE,
                0xe9 => f80::constant(f80::Const::L2T, env.rc),
                0xea => f80::constant(f80::Const::L2E, env.rc),
                0xeb => f80::constant(f80::Const::Pi, env.rc),
                0xec => f80::constant(f80::Const::Lg2, env.rc),
                0xed => f80::constant(f80::Const::Ln2, env.rc),
                _ => f80::ZERO,
            };
            f.push_raw(v);
        }
        0xf0 => {
            let v = f.read(0, env);
            let r = f80::f2xm1(v, env);
            if f.finish(env, env.c1) {
                f.set(0, r);
            }
        }
        0xf1 | 0xf9 => {
            let (a, b) = (f.read(0, env), f.read(1, env));
            let r = f80::fyl2x(a, b, m == 0xf9, env);
            if f.finish(env, env.c1) {
                f.pop();
                f.set(0, r);
            }
        }
        0xf2 => {
            let v = f.read(0, env);
            match f80::trig(v, 2, env) {
                Some(r) => {
                    if f.finish(env, env.c1) {
                        f.set(0, r);
                        f.push_raw(f80::ONE);
                        f.status &= !(1 << 10);
                    }
                }
                None => f.status |= 1 << 10,
            }
        }
        0xf3 => {
            let (a, b) = (f.read(0, env), f.read(1, env));
            let r = f80::patan(a, b, env);
            if f.finish(env, env.c1) {
                f.pop();
                f.set(0, r);
            }
        }
        0xf4 => {
            let v = f.read(0, env);
            let (e, sig) = f80::extract(v, env);
            if f.finish(env, false) {
                f.set(0, e);
                f.push_raw(sig);
            }
        }
        0xf5 | 0xf8 => {
            let (a, b) = (f.read(0, env), f.read(1, env));
            let (r, q, complete) = f80::remainder(a, b, m == 0xf5, env);
            if f.finish(env, false) {
                f.set(0, r);
                if complete {
                    f.set_cc([q & 4 != 0, q & 1 != 0, false, q & 2 != 0]);
                } else {
                    f.set_cc([false, false, true, false]);
                }
            }
        }
        0xf6 => {
            f.top = f.top.wrapping_sub(1) & 7;
            f.status &= !C1;
        }
        0xf7 => {
            f.top = (f.top + 1) & 7;
            f.status &= !C1;
        }
        0xfa => {
            let v = f.read(0, env);
            let r = f80::sqrt(v, env);
            if f.finish(env, env.c1) {
                f.set(0, r);
            }
        }
        0xfb => {
            let v = f.read(0, env);
            let mut e2 = *env;
            match (f80::trig(v, 0, env), f80::trig(v, 1, &mut e2)) {
                (Some(s), Some(c)) => {
                    env.flags |= e2.flags;
                    if f.finish(env, e2.c1) {
                        f.set(0, s);
                        f.push_raw(c);
                        f.status &= !(1 << 10);
                    }
                }
                _ => f.status |= 1 << 10,
            }
        }
        0xfc => {
            let v = f.read(0, env);
            let r = f80::round_to_integer(v, env);
            if f.finish(env, env.c1) {
                f.set(0, r);
            }
        }
        0xfd => {
            let (a, b) = (f.read(0, env), f.read(1, env));
            let r = f80::scale(a, b, env);
            if f.finish(env, env.c1) {
                f.set(0, r);
            }
        }
        0xfe | 0xff => {
            let v = f.read(0, env);
            match f80::trig(v, if m == 0xfe { 0 } else { 1 }, env) {
                Some(r) => {
                    if f.finish(env, env.c1) {
                        f.set(0, r);
                        f.status &= !(1 << 10);
                    }
                }
                None => f.status |= 1 << 10,
            }
        }
        _ => return Err(x.ud()),
    }
    Ok(())
}

fn memory_forms(x: &mut Ins, op: u32, sub: u8, l: Loc, env: &mut Env) -> R<()> {
    let a = mem(x, l)?;
    match (op, sub) {
        (0xdb, 0) | (0xdf, 0) | (0xdf, 5) => {
            let v = load_int(x, a, match (op, sub) { (0xdb, _) => 4, (_, 0) => 2, _ => 8 })?;
            x.cpu.fpu.push_raw(v);
        }
        (0xdb, 1..=3) | (0xdf, 1..=3) | (0xdd, 1) | (0xdf, 7) => {
            let size = match op { 0xdb => 4, 0xdd => 8, _ if sub == 7 => 8, _ => 2 };
            let f = &mut x.cpu.fpu;
            let v = f.read(0, env);
            // FISTTP (sub 1) truncates whatever the rounding control.
            let mut e = if sub == 1 { Env { rc: 3, ..*env } } else { *env };
            let r = f80::to_int(v, size * 8, &mut e) as u64;
            env.flags |= e.flags;
            if x.cpu.fpu.finish(env, e.c1) {
                if size == 8 { x.store64(a, r)? } else { x.store(a, size, r as u32)? }
                if sub != 2 {
                    x.cpu.fpu.pop();
                }
            }
        }
        (0xdb, 5) => {
            let v = load_real(x, a, 10, env)?;
            x.cpu.fpu.push_raw(v);
        }
        (0xdb, 7) => {
            let f = &mut x.cpu.fpu;
            let v = f.read(0, env);
            if f.finish(env, false) {
                x.write_mem(a, &v.bytes())?;
                x.cpu.fpu.pop();
            }
        }
        (0xdd, 0) => {
            let v = load_real(x, a, 8, env)?;
            let f = &mut x.cpu.fpu;
            if f.finish(env, false) {
                f.push_raw(v);
            }
        }
        (0xdd, 2 | 3) => {
            let f = &mut x.cpu.fpu;
            let v = f.read(0, env);
            let bits = v.to_ieee(11, 52, env);
            if x.cpu.fpu.finish(env, env.c1) {
                x.store64(a, bits)?;
                if sub == 3 {
                    x.cpu.fpu.pop();
                }
            }
        }
        (0xdd, 4) => {
            let mut b = [0u8; 108];
            x.read_mem(a, &mut b)?;
            load_env(&mut x.cpu.fpu, &b[..28]);
            for k in 0..8u8 {
                let r: [u8; 10] = b[28 + usize::from(k) * 10..38 + usize::from(k) * 10].try_into().unwrap();
                let p = x.cpu.fpu.phys(k);
                x.cpu.fpu.st[p] = F80::from_bytes(&r);
            }
        }
        (0xdd, 6) => {
            let mut b = vec![0u8; 108];
            b[..28].copy_from_slice(&env_bytes(&x.cpu.fpu));
            for k in 0..8u8 {
                b[28 + usize::from(k) * 10..38 + usize::from(k) * 10].copy_from_slice(&x.cpu.fpu.get(k).bytes());
            }
            x.write_mem(a, &b)?;
            x.cpu.fpu = Fpu::default();
        }
        (0xdd, 7) => {
            let sw = u32::from(x.cpu.fpu.status_word());
            x.store(a, 2, sw)?;
        }
        (0xdf, 4) => {
            let mut b = [0u8; 10];
            x.read_mem(a, &mut b)?;
            x.cpu.fpu.push_raw(f80::from_bcd(&b));
        }
        (0xdf, 6) => {
            let f = &mut x.cpu.fpu;
            let v = f.read(0, env);
            let b = f80::to_bcd(v, env);
            if x.cpu.fpu.finish(env, env.c1) {
                x.write_mem(a, &b)?;
                x.cpu.fpu.pop();
            }
        }
        _ => return Err(x.ud()),
    }
    Ok(())
}
