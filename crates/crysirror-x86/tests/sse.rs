// SPDX-License-Identifier: MPL-2.0
//! SSE/SSE2 scalar floating point against reference vectors from real
//! execution (tests/sse/gen.sh): arithmetic, MIN/MAX, conversions, compares
//! and COMIS/UCOMIS in every rounding mode with DAZ/FTZ; result bits, EFLAGS
//! and MXCSR flags. Also the packed forms and unmasked exceptions.
use crysirror_x86::{Bus, Cpu, EAX, Stop, status};

struct Flat(Vec<u8>);
impl Bus for Flat {
    fn read(&mut self, a: u32, out: &mut [u8]) -> Result<(), ()> {
        let a = a as usize;
        out.copy_from_slice(self.0.get(a..a + out.len()).ok_or(())?);
        Ok(())
    }
    fn write(&mut self, a: u32, data: &[u8]) -> Result<(), ()> {
        let a = a as usize;
        self.0.get_mut(a..a + data.len()).ok_or(())?.copy_from_slice(data);
        Ok(())
    }
}

const CODE: u32 = 0x1000;

fn exec(cpu: &mut Cpu, code: &[u8]) -> Stop {
    let mut mem = Flat(vec![0; 0x2000]);
    mem.0[CODE as usize..CODE as usize + code.len()].copy_from_slice(code);
    cpu.eip = CODE;
    let end = CODE + code.len() as u32;
    cpu.run(&mut mem, 4, &|e| e == end)
}

/// How a vector's result is read: an XMM0 lane of `width` bytes, EAX, or EFLAGS.
enum Out {
    Xmm(usize),
    Eax,
    Flags,
}

/// (encoding, result, input width of a and b in bytes)
fn encode(name: &str) -> (Vec<u8>, Out, usize) {
    let arith = |prefix: u8, op: u8, w: usize| (vec![prefix, 0x0f, op, 0xc1], Out::Xmm(w), w);
    let ss = |op| arith(0xf3, op, 4);
    let sd = |op| arith(0xf2, op, 8);
    match name {
        "addss" => ss(0x58), "subss" => ss(0x5c), "mulss" => ss(0x59), "divss" => ss(0x5e),
        "sqrtss" => ss(0x51), "minss" => ss(0x5d), "maxss" => ss(0x5f),
        "addsd" => sd(0x58), "subsd" => sd(0x5c), "mulsd" => sd(0x59), "divsd" => sd(0x5e),
        "sqrtsd" => sd(0x51), "minsd" => sd(0x5d), "maxsd" => sd(0x5f),
        "cvtss2sd" => (vec![0xf3, 0x0f, 0x5a, 0xc1], Out::Xmm(8), 4),
        "cvtsd2ss" => (vec![0xf2, 0x0f, 0x5a, 0xc1], Out::Xmm(4), 8),
        "cmpltss" => (vec![0xf3, 0x0f, 0xc2, 0xc1, 1], Out::Xmm(4), 4),
        "cmpeqss" => (vec![0xf3, 0x0f, 0xc2, 0xc1, 0], Out::Xmm(4), 4),
        "cmpunordsd" => (vec![0xf2, 0x0f, 0xc2, 0xc1, 3], Out::Xmm(8), 8),
        "cmplesd" => (vec![0xf2, 0x0f, 0xc2, 0xc1, 2], Out::Xmm(8), 8),
        "cvtss2si" => (vec![0xf3, 0x0f, 0x2d, 0xc0], Out::Eax, 4),
        "cvttss2si" => (vec![0xf3, 0x0f, 0x2c, 0xc0], Out::Eax, 4),
        "cvtsd2si" => (vec![0xf2, 0x0f, 0x2d, 0xc0], Out::Eax, 8),
        "cvttsd2si" => (vec![0xf2, 0x0f, 0x2c, 0xc0], Out::Eax, 8),
        "comiss" => (vec![0x0f, 0x2f, 0xc1], Out::Flags, 4),
        "ucomiss" => (vec![0x0f, 0x2e, 0xc1], Out::Flags, 4),
        "comisd" => (vec![0x66, 0x0f, 0x2f, 0xc1], Out::Flags, 8),
        "ucomisd" => (vec![0x66, 0x0f, 0x2e, 0xc1], Out::Flags, 8),
        "cvtsi2ss" => (vec![0xf3, 0x0f, 0x2a, 0xc0], Out::Xmm(4), 0),
        "cvtsi2sd" => (vec![0xf2, 0x0f, 0x2a, 0xc0], Out::Xmm(8), 0),
        _ => panic!("no encoding for {name}"),
    }
}

fn set(v: &mut [u8; 16], bits: u64, width: usize) {
    *v = [0; 16];
    v[..width].copy_from_slice(&bits.to_le_bytes()[..width]);
}

#[test]
fn sse_matches_reference_vectors() {
    let text = include_str!("sse/vectors.txt");
    let mut bad: std::collections::BTreeMap<String, (usize, Vec<String>)> = Default::default();
    let mut total = 0;
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let name = f[0];
        let hex = |s: &str| u64::from_str_radix(s, 16).unwrap();
        let (mode, a, b, want, want_mx) = (hex(f[1]) as u32, hex(f[2]), hex(f[3]), hex(f[4]), hex(f[5]) as u32);
        let (code, out, width) = encode(name);
        let mut cpu = Cpu::default();
        cpu.mxcsr = mode;
        if width == 0 {
            cpu.regs[EAX] = a as u32;
        } else {
            set(&mut cpu.xmm[0], a, width);
            set(&mut cpu.xmm[1], b, width);
        }
        let stop = exec(&mut cpu, &code);
        total += 1;
        let got = match out {
            Out::Xmm(w) => {
                let mut bytes = [0u8; 8];
                bytes[..w].copy_from_slice(&cpu.xmm[0][..w]);
                u64::from_le_bytes(bytes)
            }
            Out::Eax => u64::from(cpu.regs[EAX]),
            Out::Flags => u64::from(cpu.eflags & 0x8d5),
        };
        if !matches!(stop, Stop::Trap(_)) || got != want || cpu.mxcsr != want_mx {
            let e = bad.entry(name.to_string()).or_default();
            e.0 += 1;
            if e.1.len() < 4 {
                e.1.push(format!("{line} => {got:x} {:x} {stop:?}", cpu.mxcsr));
            }
        }
    }
    assert!(total > 30000);
    let report: Vec<String> = bad.iter().map(|(n, (c, ex))| format!("{n}: {c} differ\n  {}", ex.join("\n  "))).collect();
    assert!(bad.is_empty(), "{}", report.join("\n"));
}

#[test]
fn packed_lanes_round_and_flag_together() {
    let mut cpu = Cpu::default();
    let one = 1.0f32.to_bits();
    let third = (1.0f32 / 3.0).to_bits();
    for (i, v) in [one, one, 0x0000_0001, 0x7f7f_ffff].iter().enumerate() {
        cpu.xmm[0][i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in [3.0f32.to_bits(), 0, one, 2.0f32.to_bits()].iter().enumerate() {
        cpu.xmm[1][i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    // DIVPS xmm0, xmm1: 1/3 (PE), 1/0 (ZE), denormal/1 (DE), max/2
    assert!(matches!(exec(&mut cpu, &[0x0f, 0x5e, 0xc1]), Stop::Trap(_)));
    let lane = |i: usize| u32::from_le_bytes(cpu.xmm[0][i * 4..i * 4 + 4].try_into().unwrap());
    assert_eq!([lane(0), lane(1), lane(2), lane(3)], [third, 0x7f80_0000, 1, 0x7eff_ffff]);
    assert_eq!(cpu.mxcsr & 0x3f, 0x20 | 0x04 | 0x02);
}

#[test]
fn unmasked_exceptions_fault_without_a_result() {
    let mut cpu = Cpu::default();
    cpu.mxcsr = 0x1f80 & !0x200; // ZM clear
    cpu.xmm[0][..4].copy_from_slice(&1.0f32.to_bits().to_le_bytes());
    cpu.xmm[1] = [0; 16];
    match exec(&mut cpu, &[0xf3, 0x0f, 0x5e, 0xc1]) {
        Stop::Fault(f) => assert_eq!((f.code, f.eip), (status::FLOAT_MULTIPLE_TRAPS, CODE)),
        other => panic!("{other:?}"),
    }
    assert_eq!(u32::from_le_bytes(cpu.xmm[0][..4].try_into().unwrap()), 1.0f32.to_bits(), "destination kept");
    assert_eq!(cpu.mxcsr & 0x3f, 0x04, "ZE recorded");
    // a precision exception is post-computation: unmasked PM faults on 1/3
    let mut cpu = Cpu::default();
    cpu.mxcsr = 0x1f80 & !0x1000;
    cpu.xmm[0][..4].copy_from_slice(&1.0f32.to_bits().to_le_bytes());
    cpu.xmm[1][..4].copy_from_slice(&3.0f32.to_bits().to_le_bytes());
    assert!(matches!(exec(&mut cpu, &[0xf3, 0x0f, 0x5e, 0xc1]), Stop::Fault(f) if f.code == status::FLOAT_MULTIPLE_TRAPS));
    assert_eq!(cpu.mxcsr & 0x3f, 0x20);
}

#[test]
fn reserved_mxcsr_bits_fault() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x2000]);
    mem.0[0x1800..0x1804].copy_from_slice(&0x1_1f80u32.to_le_bytes());
    let code = [0x0f, 0xae, 0x15, 0x00, 0x18, 0, 0];
    mem.0[CODE as usize..CODE as usize + code.len()].copy_from_slice(&code);
    cpu.eip = CODE;
    let stop = cpu.run(&mut mem, 4, &|e| e == CODE + 7);
    assert!(matches!(stop, Stop::Fault(f) if f.code == status::ACCESS_VIOLATION));
    assert_eq!(cpu.mxcsr, 0x1f80);
}
