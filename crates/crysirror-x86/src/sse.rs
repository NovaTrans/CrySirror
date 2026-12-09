// SPDX-License-Identifier: MPL-2.0
//! SSE and SSE2 on XMM registers. The MMX register forms are in `mmx`.
use crate::exec::{Ins, Loc, R};

type X = [u8; 16];

fn lanes(v: &[u8], w: usize) -> Vec<u64> {
    v.chunks_exact(w).map(|c| { let mut b = [0u8; 8]; b[..w].copy_from_slice(c); u64::from_le_bytes(b) }).collect()
}
pub(crate) fn from_lanes(l: &[u64], w: usize) -> X {
    let mut o = [0u8; 16];
    for (i, v) in l.iter().enumerate() {
        o[i * w..i * w + w].copy_from_slice(&v.to_le_bytes()[..w]);
    }
    o
}
fn sx(v: u64, w: usize) -> i64 {
    let bits = w * 8;
    ((v << (64 - bits)) as i64) >> (64 - bits)
}
fn sat_s(v: i64, w: usize) -> u64 {
    let bits = w as u32 * 8;
    let (lo, hi) = (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1);
    (v.clamp(lo, hi) as u64) & ((1u64 << bits) - 1)
}
fn sat_u(v: i64, w: usize) -> u64 {
    let hi = (1i64 << (w * 8)) - 1;
    v.clamp(0, hi) as u64
}

impl Ins<'_> {
    /// Source operand: an XMM register or `size` bytes of memory.
    pub(crate) fn xsrc(&mut self, l: Loc, size: usize) -> R<X> {
        match l {
            Loc::Reg(r) => Ok(self.cpu.xmm[usize::from(r)]),
            Loc::Mem(a) => {
                let mut o = [0u8; 16];
                self.read_mem(a, &mut o[..size])?;
                Ok(o)
            }
        }
    }
    fn xdst(&mut self, l: Loc, v: X, size: usize) -> R<()> {
        match l {
            Loc::Reg(r) => {
                let d = &mut self.cpu.xmm[usize::from(r)];
                d[..size].copy_from_slice(&v[..size]);
                Ok(())
            }
            Loc::Mem(a) => self.write_mem(a, &v[..size]),
        }
    }
}

pub(crate) fn execute(x: &mut Ins, op: u32) -> R<()> {
    let op = op as u8;
    let p = x.simd;
    if p == 0 && crate::mmx::is_mmx(op) {
        return crate::mmx::execute(x, op);
    }
    match op {
        0x2a | 0x2c | 0x2d if p == 0 || p == 0x66 => return crate::mmx::mixed(x, op),
        0xd6 if p == 0xf2 || p == 0xf3 => return crate::mmx::mixed(x, op),
        0x2a | 0x2c | 0x2d | 0x2e | 0x2f | 0x51..=0x53 | 0x58 | 0x59 | 0x5a..=0x5f | 0xc2 => return crate::ssefp::execute(x, op),
        0xe6 if p != 0 => return crate::ssefp::execute(x, op),
        0x2b | 0xe7 if p == 0 || p == 0x66 => {
            // MOVNTPS/MOVNTPD/MOVNTDQ: memory destination only
            let (reg, l) = x.modrm()?;
            let Loc::Mem(a) = l else { return Err(x.ud()) };
            if a & 15 != 0 {
                return Err(x.fault(crate::status::ACCESS_VIOLATION));
            }
            let v = x.cpu.xmm[usize::from(reg)];
            x.write_mem(a, &v)?;
        }
        0xc3 if p == 0 => {
            // MOVNTI m32, r32
            let (reg, l) = x.modrm()?;
            let Loc::Mem(_) = l else { return Err(x.ud()) };
            let v = x.reg(reg, 4);
            x.put(l, 4, v)?;
        }
        0xf7 if p == 0x66 => {
            // MASKMOVDQU: bytes of xmm1 selected by bit 7 of xmm2's bytes, to DS:[EDI]
            let (reg, l) = x.modrm()?;
            let Loc::Reg(m) = l else { return Err(x.ud()) };
            let (v, mask) = (x.cpu.xmm[usize::from(reg)], x.cpu.xmm[usize::from(m)]);
            let base = x.cpu.regs[7].wrapping_add(x.seg);
            for i in 0..16 {
                if mask[i] & 0x80 != 0 {
                    x.write_mem(base.wrapping_add(i as u32), &v[i..i + 1])?;
                }
            }
        }
        0x10 | 0x11 => {
            let (reg, l) = x.modrm()?;
            let size = match p { 0xf3 => 4, 0xf2 => 8, _ => 16 };
            if op == 0x10 {
                let v = x.xsrc(l, size)?;
                let d = &mut x.cpu.xmm[usize::from(reg)];
                if matches!(l, Loc::Mem(_)) {
                    *d = v;
                } else {
                    d[..size].copy_from_slice(&v[..size]);
                }
            } else {
                let v = x.cpu.xmm[usize::from(reg)];
                x.xdst(l, v, size)?;
            }
        }
        0x12 | 0x13 | 0x16 | 0x17 => {
            let (reg, l) = x.modrm()?;
            let hi = op >= 0x16;
            let r = usize::from(reg);
            match (op & 1, l) {
                (0, Loc::Reg(s)) => {
                    let src = x.cpu.xmm[usize::from(s)];
                    if hi { x.cpu.xmm[r][8..].copy_from_slice(&src[..8]) } else { x.cpu.xmm[r][..8].copy_from_slice(&src[8..]) }
                }
                (0, Loc::Mem(a)) => {
                    let mut b = [0u8; 8];
                    x.read_mem(a, &mut b)?;
                    if hi { x.cpu.xmm[r][8..].copy_from_slice(&b) } else { x.cpu.xmm[r][..8].copy_from_slice(&b) }
                }
                (_, Loc::Mem(a)) => {
                    let v = x.cpu.xmm[r];
                    x.write_mem(a, if hi { &v[8..] } else { &v[..8] })?;
                }
                _ => return Err(x.ud()),
            }
        }
        0x14 | 0x15 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let d = x.cpu.xmm[usize::from(reg)];
            let w = if p == 0x66 { 8 } else { 4 };
            let (dl, sl) = (lanes(&d, w), lanes(&s, w));
            let half = dl.len() / 2;
            let base = if op == 0x15 { half } else { 0 };
            let mut out = Vec::new();
            for i in 0..half {
                out.push(dl[base + i]);
                out.push(sl[base + i]);
            }
            x.cpu.xmm[usize::from(reg)] = from_lanes(&out, w);
        }
        0x28 | 0x29 | 0x6f | 0x7f if op < 0x30 || p == 0x66 || p == 0xf3 => {
            let (reg, l) = x.modrm()?;
            if op == 0x28 || op == 0x6f {
                let v = x.xsrc(l, 16)?;
                x.cpu.xmm[usize::from(reg)] = v;
            } else {
                let v = x.cpu.xmm[usize::from(reg)];
                x.xdst(l, v, 16)?;
            }
        }
        0x50 => {
            let (reg, l) = x.modrm()?;
            let v = x.xsrc(l, 16)?;
            let m = if p == 0x66 { u32::from(v[7] >> 7) | u32::from(v[15] >> 7) << 1 } else { (0..4).map(|i| u32::from(v[i * 4 + 3] >> 7) << i).sum() };
            x.set_reg(reg, 4, m);
        }
        0x54 | 0x55 | 0x56 | 0x57 | 0xdb | 0xdf | 0xeb | 0xef if op < 0x60 || p == 0x66 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let d = &mut x.cpu.xmm[usize::from(reg)];
            for i in 0..16 {
                d[i] = match op {
                    0x54 | 0xdb => d[i] & s[i],
                    0x55 | 0xdf => !d[i] & s[i],
                    0x56 | 0xeb => d[i] | s[i],
                    _ => d[i] ^ s[i],
                };
            }
        }
        0x6e => {
            if p != 0x66 {
                return Err(x.ud());
            }
            let (reg, l) = x.modrm()?;
            let v = x.get(l, 4)?;
            x.cpu.xmm[usize::from(reg)] = from_lanes(&[u64::from(v), 0, 0, 0], 4);
        }
        0x7e => {
            let (reg, l) = x.modrm()?;
            match p {
                0x66 => {
                    let v = u32::from_le_bytes(x.cpu.xmm[usize::from(reg)][..4].try_into().unwrap());
                    x.put(l, 4, v)?;
                }
                0xf3 => {
                    let v = x.xsrc(l, 8)?;
                    let mut o = [0u8; 16];
                    o[..8].copy_from_slice(&v[..8]);
                    x.cpu.xmm[usize::from(reg)] = o;
                }
                _ => return Err(x.ud()),
            }
        }
        0xd6 if p == 0x66 => {
            let (reg, l) = x.modrm()?;
            let v = x.cpu.xmm[usize::from(reg)];
            match l {
                Loc::Reg(d) => {
                    let mut o = [0u8; 16];
                    o[..8].copy_from_slice(&v[..8]);
                    x.cpu.xmm[usize::from(d)] = o;
                }
                Loc::Mem(a) => x.write_mem(a, &v[..8])?,
            }
        }
        0x70 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let imm = x.fetch8()?;
            let sel = |i: u32| ((imm >> (i * 2)) & 3) as usize;
            let r = usize::from(reg);
            x.cpu.xmm[r] = match p {
                0x66 => {
                    let d = lanes(&s, 4);
                    from_lanes(&(0..4).map(|i| d[sel(i)]).collect::<Vec<_>>(), 4)
                }
                0xf2 | 0xf3 => {
                    let w = lanes(&s, 2);
                    let base = if p == 0xf3 { 4 } else { 0 };
                    let mut o = w.clone();
                    for i in 0..4 {
                        o[base + i as usize] = w[base + sel(i)];
                    }
                    from_lanes(&o, 2)
                }
                _ => return Err(x.ud()),
            };
        }
        0x71..=0x73 if p == 0x66 => {
            let (sub, l) = x.modrm()?;
            let Loc::Reg(r) = l else { return Err(x.ud()) };
            let n = x.fetch8()?;
            let r = usize::from(r);
            let v = x.cpu.xmm[r];
            x.cpu.xmm[r] = if op == 0x73 && (sub == 3 || sub == 7) {
                let n = n.min(16) as usize;
                let mut o = [0u8; 16];
                for i in 0..16 {
                    if sub == 3 && i + n < 16 {
                        o[i] = v[i + n];
                    } else if sub == 7 && i >= n {
                        o[i] = v[i - n];
                    }
                }
                o
            } else {
                let w = match op { 0x71 => 2, 0x72 => 4, _ => 8 };
                shift_lanes(&v, w, sub, u64::from(n))
            };
        }
        0xd1..=0xd3 | 0xe1 | 0xe2 | 0xf1..=0xf3 if p == 0x66 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let n = u64::from_le_bytes(s[..8].try_into().unwrap());
            let w = match op & 0xf { 1 => 2, 2 => 4, _ => 8 };
            let sub = match op >> 4 { 0xd => 2, 0xe => 4, _ => 6 };
            let r = usize::from(reg);
            let v = x.cpu.xmm[r];
            x.cpu.xmm[r] = shift_lanes(&v, w, sub, n);
        }
        0xc6 => {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let imm = x.fetch8()?;
            let r = usize::from(reg);
            let d = x.cpu.xmm[r];
            x.cpu.xmm[r] = if p == 0x66 {
                let (a, b) = (lanes(&d, 8), lanes(&s, 8));
                from_lanes(&[a[(imm & 1) as usize], b[(imm >> 1 & 1) as usize]], 8)
            } else {
                let (a, b) = (lanes(&d, 4), lanes(&s, 4));
                let sel = |i: u32| ((imm >> (i * 2)) & 3) as usize;
                from_lanes(&[a[sel(0)], a[sel(1)], b[sel(2)], b[sel(3)]], 4)
            };
        }
        0xc4 | 0xc5 if p == 0x66 => {
            let (reg, l) = x.modrm()?;
            let imm = (x.fetch8()? & 7) as usize;
            if op == 0xc5 {
                let Loc::Reg(s) = l else { return Err(x.ud()) };
                let v = lanes(&x.cpu.xmm[usize::from(s)], 2)[imm];
                x.set_reg(reg, 4, v as u32);
            } else {
                let v = x.get(l, 2)?;
                let r = usize::from(reg);
                x.cpu.xmm[r][imm * 2..imm * 2 + 2].copy_from_slice(&(v as u16).to_le_bytes());
            }
        }
        0xd7 if p == 0x66 => {
            let (reg, l) = x.modrm()?;
            let v = x.xsrc(l, 16)?;
            let m = (0..16).map(|i| u32::from(v[i] >> 7) << i).sum();
            x.set_reg(reg, 4, m);
        }
        0x60..=0x6d | 0x74..=0x76 | 0xd4 | 0xd5 | 0xd8..=0xda | 0xdc..=0xde | 0xe0 | 0xe3..=0xe5 | 0xe8..=0xea
        | 0xec..=0xee | 0xf4..=0xf6 | 0xf8..=0xfe
            if p == 0x66 =>
        {
            let (reg, l) = x.modrm()?;
            let s = x.xsrc(l, 16)?;
            let r = usize::from(reg);
            let d = x.cpu.xmm[r];
            x.cpu.xmm[r] = int_op(op, &d, &s, 16);
        }
        _ => return Err(x.ud()),
    }
    Ok(())
}

pub(crate) fn shift_lanes(v: &X, w: usize, sub: u8, n: u64) -> X {
    let bits = (w * 8) as u64;
    let l = lanes(v, w);
    let m = if w == 8 { u64::MAX } else { (1u64 << bits) - 1 };
    let out: Vec<u64> = l.iter().map(|&a| match sub {
        2 => if n >= bits { 0 } else { a >> n },
        4 => (sx(a, w) >> n.min(bits - 1)) as u64 & m,
        _ => if n >= bits { 0 } else { a << n & m },
    }).collect();
    from_lanes(&out, w)
}

/// An integer SIMD operation over the low `n` bytes (16 for XMM, 8 for MMX);
/// bytes from `n` up are zero.
pub(crate) fn int_op(op: u8, d: &X, s: &X, n: usize) -> X {
    let (d, s) = (&d[..n], &s[..n]);
    let lane_op = |w: usize, f: &dyn Fn(u64, u64) -> u64| {
        let (a, b) = (lanes(d, w), lanes(s, w));
        let m = if w == 8 { u64::MAX } else { (1u64 << (w * 8)) - 1 };
        from_lanes(&a.iter().zip(&b).map(|(&x, &y)| f(x, y) & m).collect::<Vec<_>>(), w)
    };
    let interleave = |w: usize, high: bool| {
        let (a, b) = (lanes(d, w), lanes(s, w));
        let half = a.len() / 2;
        let base = if high { half } else { 0 };
        let mut o = Vec::new();
        for i in 0..half {
            o.push(a[base + i]);
            o.push(b[base + i]);
        }
        from_lanes(&o, w)
    };
    let pack = |w: usize, signed: bool| {
        let (a, b) = (lanes(d, w), lanes(s, w));
        let h = w / 2;
        let o: Vec<u64> = a.iter().chain(&b).map(|&v| if signed { sat_s(sx(v, w), h) } else { sat_u(sx(v, w), h) }).collect();
        from_lanes(&o, h)
    };
    match op {
        0x60 => interleave(1, false),
        0x61 => interleave(2, false),
        0x62 => interleave(4, false),
        0x6c => interleave(8, false),
        0x68 => interleave(1, true),
        0x69 => interleave(2, true),
        0x6a => interleave(4, true),
        0x6d => interleave(8, true),
        0x63 => pack(2, true),
        0x6b => pack(4, true),
        0x67 => pack(2, false),
        0x64..=0x66 => {
            let w = 1 << (op - 0x64);
            lane_op(w, &|a, b| if sx(a, w) > sx(b, w) { u64::MAX } else { 0 })
        }
        0x74..=0x76 => {
            let w = 1 << (op - 0x74);
            lane_op(w, &|a, b| if a == b { u64::MAX } else { 0 })
        }
        0xdb => lane_op(8, &|a, b| a & b),
        0xdf => lane_op(8, &|a, b| !a & b),
        0xeb => lane_op(8, &|a, b| a | b),
        0xef => lane_op(8, &|a, b| a ^ b),
        0xfc => lane_op(1, &|a, b| a.wrapping_add(b)),
        0xfd => lane_op(2, &|a, b| a.wrapping_add(b)),
        0xfe => lane_op(4, &|a, b| a.wrapping_add(b)),
        0xd4 => lane_op(8, &|a, b| a.wrapping_add(b)),
        0xf8 => lane_op(1, &|a, b| a.wrapping_sub(b)),
        0xf9 => lane_op(2, &|a, b| a.wrapping_sub(b)),
        0xfa => lane_op(4, &|a, b| a.wrapping_sub(b)),
        0xfb => lane_op(8, &|a, b| a.wrapping_sub(b)),
        0xec => lane_op(1, &|a, b| sat_s(sx(a, 1) + sx(b, 1), 1)),
        0xed => lane_op(2, &|a, b| sat_s(sx(a, 2) + sx(b, 2), 2)),
        0xe8 => lane_op(1, &|a, b| sat_s(sx(a, 1) - sx(b, 1), 1)),
        0xe9 => lane_op(2, &|a, b| sat_s(sx(a, 2) - sx(b, 2), 2)),
        0xdc => lane_op(1, &|a, b| sat_u(a as i64 + b as i64, 1)),
        0xdd => lane_op(2, &|a, b| sat_u(a as i64 + b as i64, 2)),
        0xd8 => lane_op(1, &|a, b| sat_u(a as i64 - b as i64, 1)),
        0xd9 => lane_op(2, &|a, b| sat_u(a as i64 - b as i64, 2)),
        0xda => lane_op(1, &|a, b| a.min(b)),
        0xde => lane_op(1, &|a, b| a.max(b)),
        0xea => lane_op(2, &|a, b| if sx(a, 2) < sx(b, 2) { a } else { b }),
        0xee => lane_op(2, &|a, b| if sx(a, 2) > sx(b, 2) { a } else { b }),
        0xe0 => lane_op(1, &|a, b| (a + b + 1) >> 1),
        0xe3 => lane_op(2, &|a, b| (a + b + 1) >> 1),
        0xd5 => lane_op(2, &|a, b| (sx(a, 2) * sx(b, 2)) as u64),
        0xe5 => lane_op(2, &|a, b| ((sx(a, 2) * sx(b, 2)) >> 16) as u64),
        0xe4 => lane_op(2, &|a, b| (a * b) >> 16),
        0xf4 => {
            let (a, b) = (lanes(d, 4), lanes(s, 4));
            from_lanes(&(0..n / 8).map(|i| a[i * 2] * b[i * 2]).collect::<Vec<_>>(), 8)
        }
        0xf5 => {
            let (a, b) = (lanes(d, 2), lanes(s, 2));
            let o: Vec<u64> = (0..n / 4).map(|i| (sx(a[i * 2], 2) * sx(b[i * 2], 2) + sx(a[i * 2 + 1], 2) * sx(b[i * 2 + 1], 2)) as u64 & 0xffff_ffff).collect();
            from_lanes(&o, 4)
        }
        _ => {
            // 0xf6 PSADBW
            let sum = |r: std::ops::Range<usize>| r.map(|i| u64::from(d[i].abs_diff(s[i]))).sum::<u64>();
            from_lanes(&(0..n / 8).map(|i| sum(i * 8..i * 8 + 8)).collect::<Vec<_>>(), 8)
        }
    }
}
