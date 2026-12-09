// SPDX-License-Identifier: MPL-2.0
//! MMX (with the SSE/SSE2 integer forms on MM registers) and FXSAVE/FXRSTOR.
//!
//! MM0-MM7 are the significands of the physical x87 registers R0-R7. Every
//! MMX instruction except EMMS first takes a pending unmasked x87 exception,
//! then sets TOP to 0 and tags all registers valid; a write stores the
//! 64-bit value with the sign/exponent word all ones. EMMS tags them empty.
use crate::exec::{Ins, Loc, R};
use crate::sse::{int_op, shift_lanes};
use crate::ssefp::{Fmt, Mx, lane, set_lane};
use crate::status;

type X = [u8; 16];

fn pad(v: u64) -> X {
    let mut o = [0u8; 16];
    o[..8].copy_from_slice(&v.to_le_bytes());
    o
}
fn low(v: &X) -> u64 {
    u64::from_le_bytes(v[..8].try_into().unwrap())
}

impl Ins<'_> {
    /// The x87-to-MMX transition.
    pub(crate) fn mmx_enter(&mut self) -> R<()> {
        if let Some(code) = self.cpu.fpu.pending() {
            return Err(self.fault(code));
        }
        self.cpu.fpu.top = 0;
        self.cpu.fpu.empty = 0;
        Ok(())
    }
    pub(crate) fn mm(&self, i: u8) -> u64 {
        self.cpu.fpu.st[usize::from(i & 7)].m
    }
    pub(crate) fn set_mm(&mut self, i: u8, v: u64) {
        let r = &mut self.cpu.fpu.st[usize::from(i & 7)];
        r.m = v;
        r.se = 0xffff;
    }
    /// Source operand: an MM register or 8 bytes of memory.
    pub(crate) fn msrc(&mut self, l: Loc) -> R<u64> {
        match l {
            Loc::Reg(r) => Ok(self.mm(r)),
            Loc::Mem(a) => self.load64(a),
        }
    }
}

/// Integer SIMD opcodes that have an MMX (no prefix) form.
pub(crate) fn is_mmx(op: u8) -> bool {
    matches!(op, 0x60..=0x6b | 0x6e..=0x77 | 0x7e | 0x7f | 0xc4 | 0xc5 | 0xd1..=0xd5 | 0xd7..=0xdf | 0xe0..=0xe5 | 0xe7..=0xef | 0xf1..=0xfe)
}

/// Run an MMX instruction; a fault leaves TOP, the tags and the registers
/// as they were.
fn undo_on_fault(x: &mut Ins, f: impl FnOnce(&mut Ins) -> R<()>) -> R<()> {
    let saved = (x.cpu.fpu.top, x.cpu.fpu.empty, x.cpu.fpu.st, x.cpu.xmm);
    let r = f(x);
    if r.is_err() {
        (x.cpu.fpu.top, x.cpu.fpu.empty, x.cpu.fpu.st, x.cpu.xmm) = saved;
    }
    r
}

pub(crate) fn execute(x: &mut Ins, op: u8) -> R<()> {
    undo_on_fault(x, |x| mmx_op(x, op))
}

fn mmx_op(x: &mut Ins, op: u8) -> R<()> {
    x.mmx_enter()?;
    match op {
        0x77 => x.cpu.fpu.empty = 0xff,
        0x6e => {
            let (reg, l) = x.modrm()?;
            let v = x.get(l, 4)?;
            x.set_mm(reg, u64::from(v));
        }
        0x7e => {
            let (reg, l) = x.modrm()?;
            let v = x.mm(reg) as u32;
            x.put(l, 4, v)?;
        }
        0x6f => {
            let (reg, l) = x.modrm()?;
            let v = x.msrc(l)?;
            x.set_mm(reg, v);
        }
        0x7f | 0xe7 => {
            // MOVQ / MOVNTQ (memory only)
            let (reg, l) = x.modrm()?;
            let v = x.mm(reg);
            match l {
                Loc::Reg(d) if op == 0x7f => x.set_mm(d, v),
                Loc::Mem(a) => x.store64(a, v)?,
                _ => return Err(x.ud()),
            }
        }
        0x70 => {
            let (reg, l) = x.modrm()?;
            let s = x.msrc(l)?;
            let imm = x.fetch8()?;
            let v = (0..4).map(|i| (s >> ((imm >> (i * 2) & 3) * 16) & 0xffff) << (i * 16)).sum();
            x.set_mm(reg, v);
        }
        0x71..=0x73 => {
            let (sub, l) = x.modrm()?;
            let Loc::Reg(r) = l else { return Err(x.ud()) };
            let n = x.fetch8()?;
            let valid = match op { 0x73 => matches!(sub, 2 | 6), _ => matches!(sub, 2 | 4 | 6) };
            if !valid {
                return Err(x.ud());
            }
            let w = match op { 0x71 => 2, 0x72 => 4, _ => 8 };
            let v = low(&shift_lanes(&pad(x.mm(r)), w, sub, u64::from(n)));
            x.set_mm(r, v);
        }
        0xd1..=0xd3 | 0xe1 | 0xe2 | 0xf1..=0xf3 => {
            let (reg, l) = x.modrm()?;
            let n = x.msrc(l)?;
            let w = match op & 0xf { 1 => 2, 2 => 4, _ => 8 };
            let sub = match op >> 4 { 0xd => 2, 0xe => 4, _ => 6 };
            let v = low(&shift_lanes(&pad(x.mm(reg)), w, sub, n));
            x.set_mm(reg, v);
        }
        0xc4 => {
            let (reg, l) = x.modrm()?;
            let v = u64::from(x.get(l, 2)? & 0xffff);
            let at = (x.fetch8()? & 3) * 16;
            let d = x.mm(reg) & !(0xffff << at) | v << at;
            x.set_mm(reg, d);
        }
        0xc5 => {
            let (reg, l) = x.modrm()?;
            let Loc::Reg(s) = l else { return Err(x.ud()) };
            let at = (x.fetch8()? & 3) * 16;
            let v = (x.mm(s) >> at & 0xffff) as u32;
            x.set_reg(reg, 4, v);
        }
        0xd7 => {
            let (reg, l) = x.modrm()?;
            let Loc::Reg(s) = l else { return Err(x.ud()) };
            let v = x.mm(s);
            let m = (0..8).map(|i| ((v >> (i * 8 + 7) & 1) as u32) << i).sum();
            x.set_reg(reg, 4, m);
        }
        0xf7 => {
            // MASKMOVQ: bytes of mm1 whose mask byte in mm2 has bit 7 set, to DS:[EDI]
            let (reg, l) = x.modrm()?;
            let Loc::Reg(m) = l else { return Err(x.ud()) };
            let (v, mask) = (x.mm(reg).to_le_bytes(), x.mm(m).to_le_bytes());
            let base = x.cpu.regs[7].wrapping_add(x.seg);
            for i in 0..8 {
                if mask[i] & 0x80 != 0 {
                    x.write_mem(base.wrapping_add(i as u32), &v[i..i + 1])?;
                }
            }
        }
        0x6c | 0x6d => return Err(x.ud()),
        _ => {
            let (reg, l) = x.modrm()?;
            let s = x.msrc(l)?;
            let d = x.mm(reg);
            let v = low(&int_op(op, &pad(d), &pad(s), 8));
            x.set_mm(reg, v);
        }
    }
    Ok(())
}

/// The mixed SSE/MMX conversions and moves: CVTPI2PS/PD, CVT(T)PS2PI,
/// CVT(T)PD2PI, MOVQ2DQ, MOVDQ2Q. An MM register operand makes the x87-to-MMX
/// transition (a memory source does not).
pub(crate) fn mixed(x: &mut Ins, op: u8) -> R<()> {
    undo_on_fault(x, |x| mixed_op(x, op))
}

fn mixed_op(x: &mut Ins, op: u8) -> R<()> {
    let p = x.simd;
    let (reg, l) = x.modrm()?;
    match op {
        0x2a => {
            let v = match l {
                Loc::Reg(r) => {
                    x.mmx_enter()?;
                    x.mm(r)
                }
                Loc::Mem(a) => x.load64(a)?,
            };
            let f = if p == 0x66 { Fmt::D } else { Fmt::S };
            let mut mx = Mx::new(x.cpu.mxcsr);
            let a = [mx.from_int(v as u32 as i32, f), mx.from_int((v >> 32) as u32 as i32, f)];
            mx.commit(x)?;
            let d = &mut x.cpu.xmm[usize::from(reg)];
            for (i, bits) in a.into_iter().enumerate() {
                set_lane(d, i, f.width(), bits);
            }
        }
        0x2c | 0x2d => {
            let f = if p == 0x66 { Fmt::D } else { Fmt::S };
            let s = x.xsrc(l, f.width() * 2)?;
            let mut mx = Mx::new(x.cpu.mxcsr);
            let t = op == 0x2c;
            let v = [mx.to_int(lane(&s, 0, f.width()), f, t), mx.to_int(lane(&s, 1, f.width()), f, t)];
            mx.commit(x)?;
            x.mmx_enter()?;
            x.set_mm(reg, u64::from(v[0]) | u64::from(v[1]) << 32);
        }
        _ => {
            // 0xd6: F3 MOVQ2DQ xmm, mm; F2 MOVDQ2Q mm, xmm
            let Loc::Reg(s) = l else { return Err(x.ud()) };
            x.mmx_enter()?;
            if p == 0xf3 {
                x.cpu.xmm[usize::from(reg)] = pad(x.mm(s));
            } else {
                let v = low(&x.cpu.xmm[usize::from(s)]);
                x.set_mm(reg, v);
            }
        }
    }
    Ok(())
}

/// MXCSR bits that LDMXCSR/FXRSTOR accept (with DAZ).
pub(crate) const MXCSR_MASK: u32 = 0xffff;

/// FXSAVE (sub 0) / FXRSTOR (sub 1): the 512-byte legacy layout of 32-bit
/// mode. Instruction and data pointers are not tracked and save as zero;
/// bytes 288-511 (XMM8-15 and the software area) are left as they are.
pub(crate) fn fxsave(x: &mut Ins, sub: u8, a: u32) -> R<()> {
    if a & 15 != 0 {
        return Err(x.fault(status::ACCESS_VIOLATION));
    }
    if sub == 0 {
        let f = &x.cpu.fpu;
        let mut b = [0u8; 288];
        b[0..2].copy_from_slice(&(f.control | 0x40).to_le_bytes());
        b[2..4].copy_from_slice(&f.status_word().to_le_bytes());
        b[4] = !f.empty;
        b[24..28].copy_from_slice(&x.cpu.mxcsr.to_le_bytes());
        b[28..32].copy_from_slice(&MXCSR_MASK.to_le_bytes());
        for k in 0..8u8 {
            let at = 32 + usize::from(k) * 16;
            b[at..at + 10].copy_from_slice(&f.get(k).bytes());
        }
        for (i, v) in x.cpu.xmm.iter().enumerate() {
            b[160 + i * 16..176 + i * 16].copy_from_slice(v);
        }
        x.write_mem(a, &b)
    } else {
        let mut b = [0u8; 288];
        x.read_mem(a, &mut b)?;
        let mxcsr = u32::from_le_bytes(b[24..28].try_into().unwrap());
        if mxcsr & !MXCSR_MASK != 0 {
            return Err(x.fault(status::ACCESS_VIOLATION));
        }
        let f = &mut x.cpu.fpu;
        f.control = u16::from_le_bytes([b[0], b[1]]);
        let sw = u16::from_le_bytes([b[2], b[3]]);
        f.top = (sw >> 11 & 7) as u8;
        f.status = sw & !0x3800;
        for k in 0..8u8 {
            let at = 32 + usize::from(k) * 16;
            let r: [u8; 10] = b[at..at + 10].try_into().unwrap();
            f.set(k, crate::f80::F80::from_bytes(&r));
        }
        f.empty = !b[4];
        x.cpu.mxcsr = mxcsr;
        for i in 0..8 {
            x.cpu.xmm[i].copy_from_slice(&b[160 + i * 16..176 + i * 16]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::from_lanes;

    #[test]
    fn pad_and_low_round_trip() {
        assert_eq!(low(&pad(0x0123_4567_89ab_cdef)), 0x0123_4567_89ab_cdef);
        assert_eq!(from_lanes(&[1, 2], 4)[..8], pad(0x2_0000_0001)[..8]);
    }
}
