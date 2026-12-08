// SPDX-License-Identifier: MPL-2.0
//! Instruction decoding and integer execution. Flags are computed eagerly.
use crate::{AF, Bus, CF, Cpu, DF, EAX, EBP, ECX, EDI, EDX, ESI, ESP, Fault, ID, OF, PF, SF, ZF, status};

pub(crate) type R<T> = Result<T, Fault>;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Loc {
    Reg(u8),
    Mem(u32),
}

pub(crate) struct Ins<'a> {
    pub cpu: &'a mut Cpu,
    pub bus: &'a mut dyn Bus,
    pub op16: bool,
    pub addr16: bool,
    pub seg: u32,
    pub rep: u8,
    /// Mandatory SSE prefix (0x66, 0xf2, 0xf3) seen before 0x0f.
    pub simd: u8,
    pub start: u32,
}

pub(crate) fn mask(size: u32) -> u32 {
    if size == 4 { u32::MAX } else { (1u32 << (size * 8)) - 1 }
}
pub(crate) fn sign(size: u32) -> u32 {
    1u32 << (size * 8 - 1)
}
fn sext(v: u32, size: u32) -> u32 {
    match size {
        1 => v as u8 as i8 as i32 as u32,
        2 => v as u16 as i16 as i32 as u32,
        _ => v,
    }
}
fn parity(v: u32) -> bool {
    (v as u8).count_ones() % 2 == 0
}

impl Ins<'_> {
    pub fn fault(&self, code: u32) -> Fault {
        Fault { code, eip: self.start, info: [0, 0] }
    }
    pub fn ud(&self) -> Fault {
        self.fault(status::ILLEGAL_INSTRUCTION)
    }
    pub fn read_mem(&mut self, a: u32, out: &mut [u8]) -> R<()> {
        self.bus.read(a, out).map_err(|_| Fault { code: status::ACCESS_VIOLATION, eip: self.start, info: [0, a] })
    }
    pub fn write_mem(&mut self, a: u32, data: &[u8]) -> R<()> {
        self.bus.write(a, data).map_err(|_| Fault { code: status::ACCESS_VIOLATION, eip: self.start, info: [1, a] })
    }
    pub fn load(&mut self, a: u32, size: u32) -> R<u32> {
        let mut b = [0u8; 4];
        self.read_mem(a, &mut b[..size as usize])?;
        Ok(u32::from_le_bytes(b))
    }
    pub fn store(&mut self, a: u32, size: u32, v: u32) -> R<()> {
        self.write_mem(a, &v.to_le_bytes()[..size as usize])
    }
    pub fn load64(&mut self, a: u32) -> R<u64> {
        let mut b = [0u8; 8];
        self.read_mem(a, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    pub fn store64(&mut self, a: u32, v: u64) -> R<()> {
        self.write_mem(a, &v.to_le_bytes())
    }
    pub fn fetch8(&mut self) -> R<u32> {
        let mut b = [0u8; 1];
        let a = self.cpu.eip;
        self.bus.read(a, &mut b).map_err(|_| Fault { code: status::ACCESS_VIOLATION, eip: self.start, info: [8, a] })?;
        self.cpu.eip = a.wrapping_add(1);
        Ok(u32::from(b[0]))
    }
    pub fn fetch16(&mut self) -> R<u32> {
        Ok(self.fetch8()? | self.fetch8()? << 8)
    }
    pub fn fetch32(&mut self) -> R<u32> {
        Ok(self.fetch16()? | self.fetch16()? << 16)
    }
    pub fn fetch(&mut self, size: u32) -> R<u32> {
        match size {
            1 => self.fetch8(),
            2 => self.fetch16(),
            _ => self.fetch32(),
        }
    }
    fn osize(&self) -> u32 {
        if self.op16 { 2 } else { 4 }
    }

    pub fn reg(&self, i: u8, size: u32) -> u32 {
        let i = i as usize;
        match size {
            1 if i < 4 => self.cpu.regs[i] & 0xff,
            1 => self.cpu.regs[i - 4] >> 8 & 0xff,
            2 => self.cpu.regs[i] & 0xffff,
            _ => self.cpu.regs[i],
        }
    }
    pub fn set_reg(&mut self, i: u8, size: u32, v: u32) {
        let i = i as usize;
        match size {
            1 if i < 4 => self.cpu.regs[i] = self.cpu.regs[i] & !0xff | v & 0xff,
            1 => self.cpu.regs[i - 4] = self.cpu.regs[i - 4] & !0xff00 | (v & 0xff) << 8,
            2 => self.cpu.regs[i] = self.cpu.regs[i] & !0xffff | v & 0xffff,
            _ => self.cpu.regs[i] = v,
        }
    }
    pub fn get(&mut self, l: Loc, size: u32) -> R<u32> {
        match l {
            Loc::Reg(r) => Ok(self.reg(r, size)),
            Loc::Mem(a) => self.load(a, size),
        }
    }
    pub fn put(&mut self, l: Loc, size: u32, v: u32) -> R<()> {
        match l {
            Loc::Reg(r) => {
                self.set_reg(r, size, v);
                Ok(())
            }
            Loc::Mem(a) => self.store(a, size, v),
        }
    }

    /// Decode a ModRM operand; returns (reg field, r/m location).
    pub fn modrm(&mut self) -> R<(u8, Loc)> {
        let m = self.fetch8()?;
        let (md, reg, rm) = (m >> 6, (m >> 3 & 7) as u8, (m & 7) as u8);
        if md == 3 {
            return Ok((reg, Loc::Reg(rm)));
        }
        let ea = if self.addr16 { self.ea16(md, rm)? } else { self.ea32(md, rm)? };
        Ok((reg, Loc::Mem(ea.wrapping_add(self.seg))))
    }
    fn ea32(&mut self, md: u32, rm: u8) -> R<u32> {
        let r = &self.cpu.regs;
        let mut base;
        if rm == 4 {
            let sib = self.fetch8()?;
            let (scale, index, b) = (sib >> 6, (sib >> 3 & 7) as usize, (sib & 7) as usize);
            let regs = self.cpu.regs;
            base = if b == 5 && md == 0 { self.fetch32()? } else { regs[b] };
            if index != 4 {
                base = base.wrapping_add(regs[index] << scale);
            }
        } else if rm == 5 && md == 0 {
            return self.fetch32();
        } else {
            base = r[rm as usize];
        }
        Ok(match md {
            1 => base.wrapping_add(sext(self.fetch8()?, 1)),
            2 => base.wrapping_add(self.fetch32()?),
            _ => base,
        })
    }
    fn ea16(&mut self, md: u32, rm: u8) -> R<u32> {
        let r = self.cpu.regs.map(|v| v & 0xffff);
        let base = match rm {
            0 => r[3] + r[6],
            1 => r[3] + r[7],
            2 => r[5] + r[6],
            3 => r[5] + r[7],
            4 => r[6],
            5 => r[7],
            6 if md == 0 => return self.fetch16(),
            6 => r[5],
            _ => r[3],
        };
        let disp = match md {
            1 => sext(self.fetch8()?, 1),
            2 => sext(self.fetch16()?, 2),
            _ => 0,
        };
        Ok(base.wrapping_add(disp) & 0xffff)
    }

    pub fn flag(&self, f: u32) -> bool {
        self.cpu.eflags & f != 0
    }
    pub fn set_flag(&mut self, f: u32, on: bool) {
        if on { self.cpu.eflags |= f } else { self.cpu.eflags &= !f }
    }
    fn szp(&mut self, res: u32, size: u32) {
        let res = res & mask(size);
        self.set_flag(ZF, res == 0);
        self.set_flag(SF, res & sign(size) != 0);
        self.set_flag(PF, parity(res));
    }

    /// The eight group-1 ALU operations; CMP returns None.
    pub fn alu(&mut self, op: u32, a: u32, b: u32, size: u32) -> Option<u32> {
        let m = mask(size);
        let (a, b) = (a & m, b & m);
        let carry = u32::from(self.flag(CF));
        let res = match op {
            0 | 2 => {
                let c = if op == 2 { carry } else { 0 };
                let wide = u64::from(a) + u64::from(b) + u64::from(c);
                let res = wide as u32 & m;
                self.set_flag(CF, wide > u64::from(m));
                self.set_flag(OF, (a ^ res) & (b ^ res) & sign(size) != 0);
                self.set_flag(AF, (a ^ b ^ res) & 0x10 != 0);
                res
            }
            3 | 5 | 7 => {
                let c = if op == 3 { carry } else { 0 };
                let res = a.wrapping_sub(b).wrapping_sub(c) & m;
                self.set_flag(CF, u64::from(a) < u64::from(b) + u64::from(c));
                self.set_flag(OF, (a ^ b) & (a ^ res) & sign(size) != 0);
                self.set_flag(AF, (a ^ b ^ res) & 0x10 != 0);
                res
            }
            1 | 4 | 6 => {
                let res = match op {
                    1 => a | b,
                    4 => a & b,
                    _ => a ^ b,
                };
                self.set_flag(CF, false);
                self.set_flag(OF, false);
                self.set_flag(AF, false);
                res
            }
            _ => unreachable!(),
        };
        self.szp(res, size);
        (op != 7).then_some(res)
    }

    fn inc_dec(&mut self, v: u32, size: u32, dec: bool) -> u32 {
        let m = mask(size);
        let res = if dec { v.wrapping_sub(1) } else { v.wrapping_add(1) } & m;
        self.set_flag(OF, if dec { v & m == sign(size) } else { res == sign(size) });
        self.set_flag(AF, (v ^ res) & 0x10 != 0);
        self.szp(res, size);
        res
    }

    /// Group-2 shifts and rotates.
    fn shift(&mut self, op: u32, v: u32, count: u32, size: u32) -> u32 {
        let bits = size * 8;
        let m = mask(size);
        let v = v & m;
        let count = count & 0x1f;
        if count == 0 {
            return v;
        }
        let cf = self.flag(CF);
        let res = match op {
            0 => {
                let c = count % bits;
                let r = if c == 0 { v } else { (v << c | v >> (bits - c)) & m };
                self.set_flag(CF, r & 1 != 0);
                self.set_flag(OF, (r & sign(size) != 0) ^ (r & 1 != 0));
                return r;
            }
            1 => {
                let c = count % bits;
                let r = if c == 0 { v } else { (v >> c | v << (bits - c)) & m };
                self.set_flag(CF, r & sign(size) != 0);
                self.set_flag(OF, ((r ^ r << 1) & sign(size)) != 0);
                return r;
            }
            2 | 3 => {
                // RCL/RCR rotate through CF over bits+1 positions.
                let c = count % (bits + 1);
                let mut r = u64::from(v) | u64::from(cf) << bits;
                let width = bits + 1;
                let full = (1u64 << width) - 1;
                for _ in 0..c {
                    r = if op == 2 { (r << 1 | r >> (width - 1)) & full } else { (r >> 1 | (r & 1) << (width - 1)) & full };
                }
                let res = r as u32 & m;
                self.set_flag(CF, r >> bits & 1 != 0);
                if op == 2 {
                    self.set_flag(OF, (res & sign(size) != 0) ^ self.flag(CF));
                } else {
                    self.set_flag(OF, ((res ^ res << 1) & sign(size)) != 0);
                }
                return res;
            }
            4 | 6 => {
                let r = if count >= bits { 0 } else { v << count & m };
                let out = count <= bits && (v >> (bits - count)) & 1 != 0;
                self.set_flag(CF, out);
                self.set_flag(OF, (r & sign(size) != 0) ^ out);
                r
            }
            5 => {
                let r = if count >= bits { 0 } else { v >> count };
                self.set_flag(CF, count <= bits && (v >> (count - 1)) & 1 != 0);
                self.set_flag(OF, v & sign(size) != 0);
                r
            }
            _ => {
                let s = sext(v, size) as i32;
                let r = (s >> count.min(31)) as u32 & m;
                self.set_flag(CF, (s >> (count - 1).min(31)) & 1 != 0);
                self.set_flag(OF, false);
                r
            }
        };
        self.set_flag(AF, false);
        self.szp(res, size);
        res
    }

    pub fn cond(&self, cc: u32) -> bool {
        let f = |x| self.flag(x);
        let r = match cc >> 1 {
            0 => f(OF),
            1 => f(CF),
            2 => f(ZF),
            3 => f(CF) || f(ZF),
            4 => f(SF),
            5 => f(PF),
            6 => f(SF) != f(OF),
            _ => f(ZF) || f(SF) != f(OF),
        };
        r != (cc & 1 != 0)
    }

    fn push(&mut self, v: u32) -> R<()> {
        let size = self.osize();
        let sp = self.cpu.regs[ESP].wrapping_sub(size);
        self.store(sp, size, v)?;
        self.cpu.regs[ESP] = sp;
        Ok(())
    }
    fn pop(&mut self) -> R<u32> {
        let size = self.osize();
        let sp = self.cpu.regs[ESP];
        let v = self.load(sp, size)?;
        self.cpu.regs[ESP] = sp.wrapping_add(size);
        Ok(v)
    }
    fn jump_rel(&mut self, size: u32, taken: bool) -> R<()> {
        let d = sext(self.fetch(size)?, size);
        if taken {
            self.cpu.eip = self.cpu.eip.wrapping_add(d);
            if self.op16 {
                self.cpu.eip &= 0xffff;
            }
        }
        Ok(())
    }

    /// String instruction element (MOVS/CMPS/STOS/LODS/SCAS) with REP.
    fn string(&mut self, op: u32, size: u32) -> R<()> {
        let step = if self.flag(DF) { size.wrapping_neg() } else { size };
        let counted = self.rep != 0;
        let cx = |s: &Self| if s.addr16 { s.cpu.regs[ECX] & 0xffff } else { s.cpu.regs[ECX] };
        loop {
            if counted && cx(self) == 0 {
                break;
            }
            let (si, di) = (self.cpu.regs[ESI], self.cpu.regs[EDI]);
            let src = si.wrapping_add(self.seg);
            let mut compare = false;
            match op {
                0xa4 => {
                    let v = self.load(src, size)?;
                    self.store(di, size, v)?;
                }
                0xa6 => {
                    let (a, b) = (self.load(src, size)?, self.load(di, size)?);
                    self.alu(7, a, b, size);
                    compare = true;
                }
                0xaa => {
                    let v = self.reg(0, size);
                    self.store(di, size, v)?;
                }
                0xac => {
                    let v = self.load(src, size)?;
                    self.set_reg(0, size, v);
                }
                _ => {
                    let (a, b) = (self.reg(0, size), self.load(di, size)?);
                    self.alu(7, a, b, size);
                    compare = true;
                }
            }
            if matches!(op, 0xa4 | 0xa6 | 0xac) {
                self.cpu.regs[ESI] = si.wrapping_add(step);
            }
            if matches!(op, 0xa4 | 0xa6 | 0xaa | 0xae) {
                self.cpu.regs[EDI] = di.wrapping_add(step);
            }
            if !counted {
                break;
            }
            self.cpu.regs[ECX] = if self.addr16 {
                self.cpu.regs[ECX] & !0xffff | (self.cpu.regs[ECX].wrapping_sub(1) & 0xffff)
            } else {
                self.cpu.regs[ECX].wrapping_sub(1)
            };
            if compare && ((self.rep == 0xf3) != self.flag(ZF)) {
                break;
            }
        }
        Ok(())
    }

    fn mul_group(&mut self, sub: u8, l: Loc, size: u32) -> R<()> {
        let v = self.get(l, size)?;
        let bits = size * 8;
        match sub {
            0 | 1 => {
                let imm = self.fetch(size)?;
                self.alu(4, v, imm, size);
            }
            2 => self.put(l, size, !v & mask(size))?,
            3 => {
                let r = self.alu(5, 0, v, size).unwrap();
                self.set_flag(CF, v & mask(size) != 0);
                self.put(l, size, r)?;
            }
            4 | 5 => {
                let a = self.reg(0, size);
                let (lo, hi, over) = if sub == 4 {
                    let p = u64::from(a) * u64::from(v & mask(size));
                    (p as u32 & mask(size), (p >> bits) as u32 & mask(size), p >> bits != 0)
                } else {
                    let p = i64::from(sext(a, size) as i32) * i64::from(sext(v, size) as i32);
                    let lo = p as u32 & mask(size);
                    (lo, (p >> bits) as u32 & mask(size), p != i64::from(sext(lo, size) as i32))
                };
                if size == 1 {
                    self.set_reg(0, 2, hi << 8 | lo);
                } else {
                    self.set_reg(0, size, lo);
                    self.set_reg(2, size, hi);
                }
                self.set_flag(CF, over);
                self.set_flag(OF, over);
                self.szp(lo, size);
            }
            _ => {
                let d = v & mask(size);
                if d == 0 {
                    return Err(self.fault(status::INTEGER_DIVIDE_BY_ZERO));
                }
                let dividend: u64 = if size == 1 {
                    u64::from(self.reg(0, 2))
                } else {
                    u64::from(self.reg(2, size)) << bits | u64::from(self.reg(0, size))
                };
                let (q, r) = if sub == 6 {
                    let q = dividend / u64::from(d);
                    if q > u64::from(mask(size)) {
                        return Err(self.fault(status::INTEGER_DIVIDE_BY_ZERO));
                    }
                    (q as u32, (dividend % u64::from(d)) as u32)
                } else {
                    let n = if size == 4 { dividend as i64 } else { ((dividend << (64 - 2 * bits)) as i64) >> (64 - 2 * bits) };
                    let dd = i64::from(sext(d, size) as i32);
                    if dd == -1 && n == i64::MIN {
                        return Err(self.fault(status::INTEGER_DIVIDE_BY_ZERO));
                    }
                    let q = n / dd;
                    let lim = 1i64 << (bits - 1);
                    if q >= lim || q < -lim {
                        return Err(self.fault(status::INTEGER_DIVIDE_BY_ZERO));
                    }
                    (q as u32 & mask(size), (n % dd) as u32 & mask(size))
                };
                if size == 1 {
                    self.set_reg(0, 2, r << 8 | q & 0xff);
                } else {
                    self.set_reg(0, size, q);
                    self.set_reg(2, size, r);
                }
            }
        }
        Ok(())
    }

    fn bit_op(&mut self, op: u32, l: Loc, bit: u32, size: u32, from_reg: bool) -> R<()> {
        // A register bit offset addresses memory beyond the operand.
        let (l, bit) = match l {
            Loc::Mem(a) if from_reg => {
                let off = sext(bit, size) as i32;
                let bits = (size * 8) as i32;
                (Loc::Mem(a.wrapping_add((off.div_euclid(bits) * (size as i32)) as u32)), off.rem_euclid(bits) as u32)
            }
            _ => (l, bit % (size * 8)),
        };
        let v = self.get(l, size)?;
        self.set_flag(CF, v >> bit & 1 != 0);
        let r = match op {
            1 => v | 1 << bit,
            2 => v & !(1 << bit),
            3 => v ^ 1 << bit,
            _ => return Ok(()),
        };
        self.put(l, size, r)
    }

    fn double_shift(&mut self, left: bool, l: Loc, reg: u8, count: u32, size: u32) -> R<()> {
        let count = count & 0x1f;
        if count == 0 {
            return Ok(());
        }
        let bits = size * 8;
        let (d, s) = (u64::from(self.get(l, size)?), u64::from(self.reg(reg, size)));
        let r = if left {
            let w = (d << bits | s) << count;
            self.set_flag(CF, (d >> (bits - count)) & 1 != 0);
            (w >> bits) as u32 & mask(size)
        } else {
            let w = (s << bits | d) >> count;
            self.set_flag(CF, (d >> (count - 1)) & 1 != 0);
            w as u32 & mask(size)
        };
        self.set_flag(OF, (r ^ d as u32) & sign(size) != 0);
        self.szp(r, size);
        self.put(l, size, r)
    }

    fn cpuid(&mut self) {
        let leaf = self.cpu.regs[EAX];
        let r = match leaf {
            0 => [1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69], // "GenuineIntel"
            // FPU, TSC, CX8, CMOV, MMX, FXSR, SSE, SSE2: only implemented
            // features (no SSE3).
            1 => [0x0000_06f6, 0x0001_0800, 0, 1 | 1 << 4 | 1 << 8 | 1 << 15 | 1 << 23 | 1 << 24 | 1 << 25 | 1 << 26],
            _ => [0, 0, 0, 0],
        };
        // EAX, EBX, ECX, EDX order of the vendor string is EBX, EDX, ECX.
        let regs = &mut self.cpu.regs;
        if leaf == 0 {
            regs[EAX] = r[0];
            regs[3] = r[1];
            regs[EDX] = r[2];
            regs[ECX] = r[3];
        } else {
            regs[EAX] = r[0];
            regs[3] = r[1];
            regs[ECX] = r[2];
            regs[EDX] = r[3];
        }
    }
}

/// Execute one instruction.
pub(crate) fn step(cpu: &mut Cpu, bus: &mut dyn Bus) -> R<()> {
    let start = cpu.eip;
    let mut x = Ins { cpu, bus, op16: false, addr16: false, seg: 0, rep: 0, simd: 0, start };
    let mut op;
    let mut prefixes = 0;
    loop {
        op = x.fetch8()?;
        match op {
            0x66 => {
                x.op16 = true;
                x.simd = 0x66;
            }
            0x67 => x.addr16 = true,
            0xf2 | 0xf3 => {
                x.rep = op as u8;
                x.simd = op as u8;
            }
            0xf0 | 0x2e | 0x36 | 0x3e | 0x26 => {}
            0x64 => x.seg = x.cpu.fs_base,
            0x65 => x.seg = x.cpu.gs_base,
            _ => break,
        }
        prefixes += 1;
        if prefixes > 14 {
            return Err(x.ud());
        }
    }
    let s = x.osize();
    match op {
        0x00..=0x3f if op & 7 < 6 => {
            let alu = op >> 3;
            match op & 7 {
                0..=3 => {
                    let size = if op & 1 == 0 { 1 } else { s };
                    let (reg, l) = x.modrm()?;
                    let (a, b, to_reg) = if op & 2 == 0 {
                        (x.get(l, size)?, x.reg(reg, size), false)
                    } else {
                        (x.reg(reg, size), x.get(l, size)?, true)
                    };
                    if let Some(r) = x.alu(alu, a, b, size) {
                        if to_reg { x.set_reg(reg, size, r) } else { x.put(l, size, r)? }
                    }
                }
                _ => {
                    let size = if op & 1 == 0 { 1 } else { s };
                    let imm = x.fetch(size)?;
                    let a = x.reg(0, size);
                    if let Some(r) = x.alu(alu, a, imm, size) {
                        x.set_reg(0, size, r);
                    }
                }
            }
        }
        0x06 | 0x0e | 0x16 | 0x1e => x.push(match op { 0x0e => 0x1b, _ => 0x23 })?,
        0x07 | 0x17 | 0x1f => {
            x.pop()?;
        }
        0x0f => two_byte(&mut x)?,
        0x27 | 0x2f => {
            // DAA / DAS
            let al = x.reg(0, 1);
            let (cf, af) = (x.flag(CF), x.flag(AF));
            let mut v = al;
            let mut ncf = false;
            if al & 0xf > 9 || af {
                v = if op == 0x27 { v.wrapping_add(6) } else { v.wrapping_sub(6) } & 0xff;
                x.set_flag(AF, true);
            } else {
                x.set_flag(AF, false);
            }
            if al > 0x99 || cf {
                v = if op == 0x27 { v.wrapping_add(0x60) } else { v.wrapping_sub(0x60) } & 0xff;
                ncf = true;
            }
            x.set_flag(CF, ncf);
            x.set_reg(0, 1, v);
            x.szp(v, 1);
        }
        0x37 | 0x3f => {
            // AAA / AAS
            let ax = x.reg(0, 2);
            if ax & 0xf > 9 || x.flag(AF) {
                let al = if op == 0x37 { ax.wrapping_add(6) } else { ax.wrapping_sub(6) } & 0xf;
                let ah = if op == 0x37 { (ax >> 8).wrapping_add(1) } else { (ax >> 8).wrapping_sub(1) } & 0xff;
                x.set_reg(0, 2, ah << 8 | al);
                x.set_flag(AF, true);
                x.set_flag(CF, true);
            } else {
                x.set_reg(0, 2, ax & 0xff0f);
                x.set_flag(AF, false);
                x.set_flag(CF, false);
            }
        }
        0x40..=0x4f => {
            let r = (op & 7) as u8;
            let v = x.reg(r, s);
            let cf = x.flag(CF);
            let n = x.inc_dec(v, s, op >= 0x48);
            x.set_flag(CF, cf);
            x.set_reg(r, s, n);
        }
        0x50..=0x57 => {
            let v = x.reg((op & 7) as u8, s);
            x.push(v)?;
        }
        0x58..=0x5f => {
            let v = x.pop()?;
            x.set_reg((op & 7) as u8, s, v);
        }
        0x60 => {
            let sp = x.reg(4, s);
            for r in 0..8u8 {
                let v = if r == 4 { sp } else { x.reg(r, s) };
                x.push(v)?;
            }
        }
        0x61 => {
            for r in (0..8u8).rev() {
                let v = x.pop()?;
                if r != 4 {
                    x.set_reg(r, s, v);
                }
            }
        }
        0x68 | 0x6a => {
            let v = if op == 0x68 { x.fetch(s)? } else { sext(x.fetch8()?, 1) };
            x.push(v)?;
        }
        0x69 | 0x6b => {
            let (reg, l) = x.modrm()?;
            let a = x.get(l, s)?;
            let b = if op == 0x69 { x.fetch(s)? } else { sext(x.fetch8()?, 1) };
            let p = i64::from(sext(a, s) as i32) * i64::from(sext(b, s) as i32);
            let r = p as u32 & mask(s);
            let over = p != i64::from(sext(r, s) as i32);
            x.set_flag(CF, over);
            x.set_flag(OF, over);
            x.szp(r, s);
            x.set_reg(reg, s, r);
        }
        0x70..=0x7f => {
            let c = x.cond(op & 0xf);
            x.jump_rel(1, c)?;
        }
        0x80..=0x83 => {
            let size = if op & 1 == 0 { 1 } else { s };
            let (sub, l) = x.modrm()?;
            let imm = if op == 0x83 { sext(x.fetch8()?, 1) } else { x.fetch(size)? };
            let a = x.get(l, size)?;
            if let Some(r) = x.alu(u32::from(sub), a, imm, size) {
                x.put(l, size, r)?;
            }
        }
        0x84 | 0x85 => {
            let size = if op == 0x84 { 1 } else { s };
            let (reg, l) = x.modrm()?;
            let (a, b) = (x.get(l, size)?, x.reg(reg, size));
            x.alu(4, a, b, size);
        }
        0x86 | 0x87 => {
            let size = if op == 0x86 { 1 } else { s };
            let (reg, l) = x.modrm()?;
            let (a, b) = (x.get(l, size)?, x.reg(reg, size));
            x.put(l, size, b)?;
            x.set_reg(reg, size, a);
        }
        0x88..=0x8b => {
            let size = if op & 1 == 0 { 1 } else { s };
            let (reg, l) = x.modrm()?;
            if op & 2 == 0 {
                let v = x.reg(reg, size);
                x.put(l, size, v)?;
            } else {
                let v = x.get(l, size)?;
                x.set_reg(reg, size, v);
            }
        }
        0x8c => {
            // Flat selectors: CS 0x1b, SS/DS/ES 0x23, FS 0x3b, GS 0.
            let (reg, l) = x.modrm()?;
            let v = match reg { 1 => 0x1b, 4 => 0x3b, 5 => 0, _ => 0x23 };
            let size = if matches!(l, Loc::Reg(_)) { s } else { 2 };
            x.put(l, size, v)?;
        }
        0x8e => {
            let (_, l) = x.modrm()?;
            x.get(l, 2)?;
        }
        0x8d => {
            let (reg, l) = x.modrm()?;
            match l {
                Loc::Mem(a) => x.set_reg(reg, s, a.wrapping_sub(x.seg)),
                Loc::Reg(_) => return Err(x.ud()),
            }
        }
        0x8f => {
            let v = x.pop()?;
            let (_, l) = x.modrm()?;
            x.put(l, s, v)?;
        }
        0x90 => {}
        0x91..=0x97 => {
            let r = (op & 7) as u8;
            let (a, b) = (x.reg(0, s), x.reg(r, s));
            x.set_reg(0, s, b);
            x.set_reg(r, s, a);
        }
        0x98 => {
            if x.op16 {
                let v = sext(x.reg(0, 1), 1);
                x.set_reg(0, 2, v);
            } else {
                x.cpu.regs[EAX] = sext(x.cpu.regs[EAX], 2);
            }
        }
        0x99 => {
            let neg = x.reg(0, s) & sign(s) != 0;
            x.set_reg(2, s, if neg { u32::MAX } else { 0 });
        }
        0x9b => {
            // FWAIT raises a pending unmasked x87 exception.
            if let Some(code) = x.cpu.fpu.pending() {
                return Err(x.fault(code));
            }
        }
        0x9c => {
            let v = x.cpu.eflags & 0x00fc_ffff | 2;
            x.push(v)?;
        }
        0x9d => {
            let v = x.pop()?;
            let keep = if x.op16 { 0xffff_0000 } else { 0 };
            x.cpu.eflags = (x.cpu.eflags & keep | v & !keep) & (0x0024_7fd5 | ID) | 2;
        }
        0x9e => {
            let ah = x.reg(4, 1);
            x.cpu.eflags = x.cpu.eflags & !0xd5 | ah & 0xd5 | 2;
        }
        0x9f => {
            let v = x.cpu.eflags & 0xd5 | 2;
            x.set_reg(4, 1, v);
        }
        0xa0..=0xa3 => {
            let size = if op & 1 == 0 { 1 } else { s };
            let a = if x.addr16 { x.fetch16()? } else { x.fetch32()? }.wrapping_add(x.seg);
            if op < 0xa2 {
                let v = x.load(a, size)?;
                x.set_reg(0, size, v);
            } else {
                let v = x.reg(0, size);
                x.store(a, size, v)?;
            }
        }
        0xa4..=0xa7 | 0xaa..=0xaf => {
            let size = if op & 1 == 0 { 1 } else { s };
            x.string(op & !1, size)?;
        }
        0xa8 | 0xa9 => {
            let size = if op == 0xa8 { 1 } else { s };
            let imm = x.fetch(size)?;
            let a = x.reg(0, size);
            x.alu(4, a, imm, size);
        }
        0xb0..=0xb7 => {
            let v = x.fetch8()?;
            x.set_reg((op & 7) as u8, 1, v);
        }
        0xb8..=0xbf => {
            let v = x.fetch(s)?;
            x.set_reg((op & 7) as u8, s, v);
        }
        0xc0 | 0xc1 | 0xd0..=0xd3 => {
            let size = if op & 1 == 0 { 1 } else { s };
            let (sub, l) = x.modrm()?;
            let count = match op {
                0xc0 | 0xc1 => x.fetch8()?,
                0xd0 | 0xd1 => 1,
                _ => x.reg(1, 1),
            };
            let v = x.get(l, size)?;
            let r = x.shift(u32::from(sub), v, count, size);
            x.put(l, size, r)?;
        }
        0xc2 | 0xc3 => {
            let n = if op == 0xc2 { x.fetch16()? } else { 0 };
            let ret = x.pop()?;
            x.cpu.regs[ESP] = x.cpu.regs[ESP].wrapping_add(n);
            x.cpu.eip = ret;
        }
        0xc6 | 0xc7 => {
            let size = if op == 0xc6 { 1 } else { s };
            let (_, l) = x.modrm()?;
            let v = x.fetch(size)?;
            x.put(l, size, v)?;
        }
        0xc8 => {
            let size = x.fetch16()?;
            let level = x.fetch8()? & 31;
            let bp = x.cpu.regs[EBP];
            x.push(bp)?;
            let frame = x.cpu.regs[ESP];
            for i in 1..level {
                let v = x.load(bp.wrapping_sub(i * s), s)?;
                x.push(v)?;
            }
            if level > 0 {
                x.push(frame)?;
            }
            x.cpu.regs[EBP] = frame;
            x.cpu.regs[ESP] = x.cpu.regs[ESP].wrapping_sub(size);
        }
        0xc9 => {
            x.cpu.regs[ESP] = x.cpu.regs[EBP];
            let v = x.pop()?;
            x.set_reg(5, s, v);
        }
        0xcc => return Err(x.fault(status::BREAKPOINT)),
        0xcd => {
            let n = x.fetch8()?;
            return Err(Fault { code: if n == 3 { status::BREAKPOINT } else { status::ACCESS_VIOLATION }, eip: start, info: [0, u32::MAX] });
        }
        0xce => {
            if x.flag(OF) {
                return Err(x.fault(status::INTEGER_OVERFLOW));
            }
        }
        0xd4 => {
            let base = x.fetch8()?;
            if base == 0 {
                return Err(x.fault(status::INTEGER_DIVIDE_BY_ZERO));
            }
            let al = x.reg(0, 1);
            let v = (al / base) << 8 | al % base;
            x.set_reg(0, 2, v);
            x.szp(v, 1);
        }
        0xd5 => {
            let base = x.fetch8()?;
            let ax = x.reg(0, 2);
            let al = (ax & 0xff).wrapping_add((ax >> 8).wrapping_mul(base)) & 0xff;
            x.set_reg(0, 2, al);
            x.szp(al, 1);
        }
        0xd6 => {
            let v = if x.flag(CF) { 0xff } else { 0 };
            x.set_reg(0, 1, v);
        }
        0xd7 => {
            let a = x.cpu.regs[3].wrapping_add(x.reg(0, 1)).wrapping_add(x.seg);
            let v = x.load(a, 1)?;
            x.set_reg(0, 1, v);
        }
        0xd8..=0xdf => crate::fpu::execute(&mut x, op)?,
        0xe0..=0xe3 => {
            let cx = if x.addr16 { x.cpu.regs[ECX] & 0xffff } else { x.cpu.regs[ECX] };
            let taken = if op == 0xe3 {
                cx == 0
            } else {
                let n = cx.wrapping_sub(1) & if x.addr16 { 0xffff } else { u32::MAX };
                x.cpu.regs[ECX] = if x.addr16 { x.cpu.regs[ECX] & !0xffff | n } else { n };
                n != 0 && match op {
                    0xe0 => !x.flag(ZF),
                    0xe1 => x.flag(ZF),
                    _ => true,
                }
            };
            x.jump_rel(1, taken)?;
        }
        0xe8 => {
            let d = x.fetch(s)?;
            let ret = x.cpu.eip;
            x.push(ret)?;
            x.cpu.eip = ret.wrapping_add(sext(d, s));
        }
        0xe9 => x.jump_rel(s, true)?,
        0xeb => x.jump_rel(1, true)?,
        0xf5 => {
            let c = x.flag(CF);
            x.set_flag(CF, !c);
        }
        0xf6 | 0xf7 => {
            let size = if op == 0xf6 { 1 } else { s };
            let (sub, l) = x.modrm()?;
            x.mul_group(sub, l, size)?;
        }
        0xf8 | 0xf9 => x.set_flag(CF, op == 0xf9),
        0xfc | 0xfd => x.set_flag(DF, op == 0xfd),
        0xfe | 0xff => {
            let size = if op == 0xfe { 1 } else { s };
            let (sub, l) = x.modrm()?;
            match sub {
                0 | 1 => {
                    let v = x.get(l, size)?;
                    let cf = x.flag(CF);
                    let r = x.inc_dec(v, size, sub == 1);
                    x.set_flag(CF, cf);
                    x.put(l, size, r)?;
                }
                2 if op == 0xff => {
                    let target = x.get(l, s)?;
                    let ret = x.cpu.eip;
                    x.push(ret)?;
                    x.cpu.eip = target;
                }
                4 if op == 0xff => x.cpu.eip = x.get(l, s)?,
                6 if op == 0xff => {
                    let v = x.get(l, s)?;
                    x.push(v)?;
                }
                _ => return Err(x.ud()),
            }
        }
        0x6c..=0x6f | 0xe4..=0xe7 | 0xec..=0xef | 0xf4 | 0xfa | 0xfb | 0xcf | 0x9a | 0xea | 0xca | 0xcb | 0xc4 | 0xc5 | 0x62 | 0x63 => {
            return Err(x.fault(status::PRIVILEGED_INSTRUCTION));
        }
        _ => return Err(x.ud()),
    }
    Ok(())
}

fn two_byte(x: &mut Ins) -> R<()> {
    let op = x.fetch8()?;
    let s = x.osize();
    match op {
        0x0b => return Err(x.ud()),
        0x0d | 0x18..=0x1f => {
            // Prefetch hints and multi-byte NOP.
            x.modrm()?;
        }
        0x31 => {
            let t = x.cpu.instructions;
            x.cpu.regs[EAX] = t as u32;
            x.cpu.regs[EDX] = (t >> 32) as u32;
        }
        0xa2 => x.cpuid(),
        0x40..=0x4f => {
            let (reg, l) = x.modrm()?;
            let v = x.get(l, s)?;
            if x.cond(u32::from(op & 0xf)) {
                x.set_reg(reg, s, v);
            }
        }
        0x80..=0x8f => {
            let c = x.cond(u32::from(op & 0xf));
            x.jump_rel(s, c)?;
        }
        0x90..=0x9f => {
            let (_, l) = x.modrm()?;
            let v = u32::from(x.cond(u32::from(op & 0xf)));
            x.put(l, 1, v)?;
        }
        0xa3 | 0xab | 0xb3 | 0xbb => {
            let (reg, l) = x.modrm()?;
            let bit = x.reg(reg, s);
            let kind = match op { 0xa3 => 0, 0xab => 1, 0xb3 => 2, _ => 3 };
            x.bit_op(kind, l, bit, s, true)?;
        }
        0xba => {
            let (sub, l) = x.modrm()?;
            let bit = x.fetch8()?;
            if sub < 4 {
                return Err(x.ud());
            }
            x.bit_op(u32::from(sub - 4), l, bit, s, false)?;
        }
        0xa4 | 0xa5 | 0xac | 0xad => {
            let (reg, l) = x.modrm()?;
            let count = if op & 1 == 0 { x.fetch8()? } else { x.reg(1, 1) };
            x.double_shift(op < 0xa8, l, reg, count, s)?;
        }
        0xaf => {
            let (reg, l) = x.modrm()?;
            let (a, b) = (x.reg(reg, s), x.get(l, s)?);
            let p = i64::from(sext(a, s) as i32) * i64::from(sext(b, s) as i32);
            let r = p as u32 & mask(s);
            let over = p != i64::from(sext(r, s) as i32);
            x.set_flag(CF, over);
            x.set_flag(OF, over);
            x.szp(r, s);
            x.set_reg(reg, s, r);
        }
        0xb0 | 0xb1 => {
            let size = if op == 0xb0 { 1 } else { s };
            let (reg, l) = x.modrm()?;
            let v = x.get(l, size)?;
            let a = x.reg(0, size);
            x.alu(7, a, v, size);
            if x.flag(ZF) {
                let n = x.reg(reg, size);
                x.put(l, size, n)?;
            } else {
                x.put(l, size, v)?;
                x.set_reg(0, size, v);
            }
        }
        0xc0 | 0xc1 => {
            let size = if op == 0xc0 { 1 } else { s };
            let (reg, l) = x.modrm()?;
            let (d, r) = (x.get(l, size)?, x.reg(reg, size));
            let sum = x.alu(0, d, r, size).unwrap();
            x.set_reg(reg, size, d);
            x.put(l, size, sum)?;
        }
        0xc7 => {
            let (sub, l) = x.modrm()?;
            let Loc::Mem(a) = l else { return Err(x.ud()) };
            if sub != 1 {
                return Err(x.ud());
            }
            let cur = x.load64(a)?;
            let expect = u64::from(x.cpu.regs[EDX]) << 32 | u64::from(x.cpu.regs[EAX]);
            if cur == expect {
                let n = u64::from(x.cpu.regs[ECX]) << 32 | u64::from(x.cpu.regs[3]);
                x.store64(a, n)?;
                x.set_flag(ZF, true);
            } else {
                x.store64(a, cur)?;
                x.cpu.regs[EAX] = cur as u32;
                x.cpu.regs[EDX] = (cur >> 32) as u32;
                x.set_flag(ZF, false);
            }
        }
        0xb6 | 0xb7 | 0xbe | 0xbf => {
            let size = if op & 1 == 0 { 1 } else { 2 };
            let (reg, l) = x.modrm()?;
            let v = x.get(l, size)?;
            let v = if op >= 0xbe { sext(v, size) } else { v };
            x.set_reg(reg, s, v);
        }
        0xbc | 0xbd => {
            let (reg, l) = x.modrm()?;
            let v = x.get(l, s)? & mask(s);
            if x.rep == 0xf3 {
                // TZCNT / LZCNT
                let n = if op == 0xbc { if v == 0 { s * 8 } else { v.trailing_zeros() } } else if v == 0 { s * 8 } else { v.leading_zeros() - (32 - s * 8) };
                x.set_flag(CF, v == 0);
                x.set_flag(ZF, n == 0);
                x.set_reg(reg, s, n);
            } else if v == 0 {
                x.set_flag(ZF, true);
            } else {
                x.set_flag(ZF, false);
                let n = if op == 0xbc { v.trailing_zeros() } else { 31 - v.leading_zeros() };
                x.set_reg(reg, s, n);
            }
        }
        0xc8..=0xcf => {
            let r = (op & 7) as u8;
            let v = x.cpu.regs[r as usize].swap_bytes();
            x.cpu.regs[r as usize] = v;
        }
        0xae => {
            // FXSAVE/FXRSTOR, LDMXCSR/STMXCSR, fences.
            let (sub, l) = x.modrm()?;
            match (sub, l) {
                (0 | 1, Loc::Mem(a)) => crate::mmx::fxsave(x, sub, a)?,
                (2, Loc::Mem(a)) => {
                    let v = x.load(a, 4)?;
                    if v & !crate::mmx::MXCSR_MASK != 0 {
                        return Err(x.fault(status::ACCESS_VIOLATION));
                    }
                    x.cpu.mxcsr = v;
                }
                (3, Loc::Mem(a)) => {
                    let v = x.cpu.mxcsr;
                    x.store(a, 4, v)?;
                }
                (5..=7, Loc::Reg(_)) => {}
                (7, Loc::Mem(_)) => {}
                _ => return Err(x.ud()),
            }
        }
        0x00 | 0x01 | 0x05 | 0x06 | 0x07 | 0x08 | 0x09 | 0x30 | 0x32 | 0x33 | 0x34 | 0x35 => {
            return Err(x.fault(status::PRIVILEGED_INSTRUCTION));
        }
        _ => crate::sse::execute(x, op)?,
    }
    Ok(())
}
