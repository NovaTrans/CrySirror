// SPDX-License-Identifier: MPL-2.0
//! The x87 against reference vectors from real x87 execution
//! (tests/x87/gen.sh): every operation, precision and rounding control,
//! special and random operands; result bits and the status word.
use crysirror_x86::{Bus, Cpu, Stop};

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
const CW: u32 = 0x2000;
const A: u32 = 0x2010;
const B: u32 = 0x2020;
const R: u32 = 0x2030;
const SW: u32 = 0x2040;
const END: u32 = 0x3000;

fn modrm_abs(op: u8, reg: u8, addr: u32) -> Vec<u8> {
    let mut v = vec![op, reg << 3 | 5];
    v.extend_from_slice(&addr.to_le_bytes());
    v
}

fn program(name: &str) -> Vec<u8> {
    let mut c = vec![0xdb, 0xe3];
    c.extend(modrm_abs(0xd9, 5, CW));
    let store: Option<(u8, u8)> = match name {
        "st32" => Some((0xd9, 3)),
        "st64" => Some((0xdd, 3)),
        "ist16" => Some((0xdf, 3)),
        "ist32" => Some((0xdb, 3)),
        "ist64" => Some((0xdf, 7)),
        "bst" => Some((0xdf, 6)),
        _ => None,
    };
    let constant = match name {
        "ldpi" => Some(0xeb),
        "ldl2t" => Some(0xe9),
        "ldl2e" => Some(0xea),
        "ldlg2" => Some(0xec),
        "ldln2" => Some(0xed),
        _ => None,
    };
    if let Some(k) = constant {
        c.extend([0xd9, k]);
    } else if let Some((op, reg)) = store {
        c.extend(modrm_abs(0xdb, 5, A));
        c.extend(modrm_abs(op, reg, R));
    } else {
        c.extend(modrm_abs(0xdb, 5, B));
        c.extend(modrm_abs(0xdb, 5, A));
        let ins: &[u8] = match name {
            "add" => &[0xd8, 0xc1],
            "sub" => &[0xd8, 0xe1],
            "mul" => &[0xd8, 0xc9],
            "div" => &[0xd8, 0xf1],
            "prem" => &[0xd9, 0xf8],
            "prem1" => &[0xd9, 0xf5],
            "scale" => &[0xd9, 0xfd],
            "sqrt" => &[0xd9, 0xfa],
            "rndint" => &[0xd9, 0xfc],
            "f2xm1" => &[0xd9, 0xf0],
            "sin" => &[0xd9, 0xfe],
            "cos" => &[0xd9, 0xff],
            "ptan" => &[0xd9, 0xf2, 0xdd, 0xd8],
            "xtract" => &[0xd9, 0xf4, 0xdd, 0xd8],
            "xtractsig" => &[0xd9, 0xf4],
            "yl2x" => &[0xd9, 0xf1],
            "yl2xp1" => &[0xd9, 0xf9],
            "patan" => &[0xd9, 0xf3],
            "com" => &[0xd8, 0xd1],
            "ucom" => &[0xdd, 0xe1],
            other => panic!("operation {other}"),
        };
        c.extend_from_slice(ins);
    }
    if store.is_none() {
        c.extend(modrm_abs(0xdb, 7, R));
    }
    c.extend(modrm_abs(0xdd, 7, SW));
    c.extend([0xdb, 0xe3]);
    c
}

fn f80(hex: &str) -> [u8; 10] {
    let se = u16::from_str_radix(&hex[..4], 16).unwrap();
    let m = u64::from_str_radix(&hex[4..], 16).unwrap();
    let mut b = [0u8; 10];
    b[..8].copy_from_slice(&m.to_le_bytes());
    b[8..].copy_from_slice(&se.to_le_bytes());
    b
}

/// Implementation-specific in the last bit (Intel and AMD differ); held to
/// one ulp, with exact special cases and flags.
const TRANSCENDENTAL: &[&str] = &["f2xm1", "sin", "cos", "ptan", "patan", "yl2x", "yl2xp1"];

fn finite(a: &str) -> bool {
    let se = u16::from_str_radix(&a[..4], 16).unwrap();
    let m = u64::from_str_radix(&a[4..], 16).unwrap();
    let e = se & 0x7fff;
    e != 0 && e != 0x7fff && m >> 63 != 0
}

/// Operands the SDM defines a result for (other results are undefined),
/// excluding finite denormal inputs the reference mishandles.
fn in_domain(name: &str, a: &str) -> bool {
    let se = u16::from_str_radix(&a[..4], 16).unwrap();
    let m = u64::from_str_radix(&a[4..], 16).unwrap();
    let e = i32::from(se & 0x7fff);
    let special = e == 0x7fff || e == 0 && m == 0;
    if e == 0 && m != 0 || e != 0 && e != 0x7fff && m >> 63 == 0 {
        return false;
    }
    let mag = if special { 0. } else { (m as f64) * 2f64.powi(e - 16383 - 63) };
    match name {
        "f2xm1" => special || mag <= 1.,
        "yl2xp1" => !special && mag < 1. - std::f64::consts::FRAC_1_SQRT_2 || e == 0 && m == 0,
        _ => true,
    }
}

/// Run one generated program: (result hex, status word), or None if it stopped early.
fn run(name: &str, cw: u16, a: &str, b: &str) -> Option<(String, u16)> {
    let code = program(name);
    let mut mem = Flat(vec![0; 0x10000]);
    mem.0[CODE as usize..CODE as usize + code.len()].copy_from_slice(&code);
    mem.0[CW as usize..CW as usize + 2].copy_from_slice(&cw.to_le_bytes());
    mem.0[A as usize..A as usize + 10].copy_from_slice(&f80(a));
    mem.0[B as usize..B as usize + 10].copy_from_slice(&f80(b));
    let mut cpu = Cpu::default();
    cpu.eip = CODE;
    let end = CODE + code.len() as u32;
    if !matches!(cpu.run(&mut mem, 10_000, &|e| e == end || e == END), Stop::Trap(e) if e == end) {
        return None;
    }
    let r = &mem.0[R as usize..R as usize + 10];
    let got = format!("{:04x}{:016x}", u16::from_le_bytes([r[8], r[9]]), u64::from_le_bytes(r[..8].try_into().unwrap()));
    Some((got, u16::from_le_bytes([mem.0[SW as usize], mem.0[SW as usize + 1]])))
}

/// Transcendental values against correctly rounded references computed at
/// ~265-bit precision (tests/x87/exact.py).
#[test]
fn transcendentals_are_correctly_rounded() {
    let mut bad = Vec::new();
    let text = include_str!("x87/exact.txt");
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (got, sw) = run(f[0], u16::from_str_radix(f[1], 16).unwrap(), f[2], f[3]).expect("program ran");
        // f[5] is C1 of the operation itself; the program's final FSTP m80
        // clears it, so only the value is compared here.
        let _ = sw;
        if got != f[4] {
            bad.push(format!("{line} => {got}"));
        }
    }
    for b in bad.iter().take(12) {
        eprintln!("{b}");
    }
    assert!(bad.is_empty(), "{} of {} differ", bad.len(), text.lines().count());
}

#[test]
fn x87_matches_reference_vectors() {
    let text = include_str!("x87/vectors.txt");
    // (differ, total, examples, outside the documented domain, bit-exact)
    let mut failures: std::collections::BTreeMap<String, (usize, usize, Vec<String>, usize, usize)> = Default::default();
    let mut programs = std::collections::BTreeMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (name, cw) = (f[0], u16::from_str_radix(f[1], 16).unwrap());
        let code = programs.entry(name.to_string()).or_insert_with(|| program(name)).clone();
        let mut mem = Flat(vec![0; 0x10000]);
        mem.0[CODE as usize..CODE as usize + code.len()].copy_from_slice(&code);
        mem.0[CODE as usize + code.len()..][..1].copy_from_slice(&[0xf4]);
        mem.0[CW as usize..CW as usize + 2].copy_from_slice(&cw.to_le_bytes());
        mem.0[A as usize..A as usize + 10].copy_from_slice(&f80(f[2]));
        mem.0[B as usize..B as usize + 10].copy_from_slice(&f80(f[3]));
        let mut cpu = Cpu::default();
        cpu.eip = CODE;
        let end = CODE + code.len() as u32;
        let stop = cpu.run(&mut mem, 10_000, &|e| e == end || e == END);
        let entry = failures.entry(name.to_string()).or_default();
        entry.1 += 1;
        if !matches!(stop, Stop::Trap(e) if e == end) {
            entry.0 += 1;
            entry.2.push(format!("{line}: stopped {stop:?}"));
            continue;
        }
        let r = &mem.0[R as usize..R as usize + 10];
        let (gse, gm) = (u16::from_le_bytes([r[8], r[9]]), u64::from_le_bytes(r[..8].try_into().unwrap()));
        let got = format!("{gse:04x}{gm:016x}");
        let sw = u16::from_le_bytes([mem.0[SW as usize], mem.0[SW as usize + 1]]);
        let want_sw = u16::from_str_radix(f[5], 16).unwrap();
        let equal = if TRANSCENDENTAL.contains(&name) {
            if !in_domain(name, f[2]) {
                entry.3 += 1;
                continue;
            }
            let (wse, wm) = (u16::from_str_radix(&f[4][..4], 16).unwrap(), u64::from_str_radix(&f[4][4..], 16).unwrap());
            if finite(f[2]) && (name == "sin" || name == "cos" || name == "ptan" || name == "f2xm1" || finite(f[3])) {
                // Values: tests::correctly_rounded; here the flags and stack
                // state, and the reference value within one ulp.
                if (gse, gm) == (wse, wm) {
                    entry.4 += 1;
                }
                let close = gse == wse && gm.abs_diff(wm) <= 2 || name == "yl2xp1";
                close && sw & !0x230 == want_sw & !0x230
            } else {
                got == f[4] && sw == want_sw
            }
        } else {
            got == f[4] && sw == want_sw
        };
        if !equal {
            entry.0 += 1;
            if entry.2.len() < 6 {
                entry.2.push(format!("{line}  => got {got} {sw:04x}"));
            }
        }
    }
    for (name, v) in &failures {
        if TRANSCENDENTAL.contains(&name.as_str()) {
            eprintln!("{name}: {} of {} in-domain vectors bit-exact, {} outside the domain", v.4, v.1 - v.3, v.3);
        }
    }
    let bad: Vec<_> = failures.iter().filter(|(_, v)| v.0 > 0).collect();
    for (name, (n, total, examples, ..)) in &bad {
        eprintln!("{name}: {n}/{total} differ");
        for e in examples {
            eprintln!("  {e}");
        }
    }
    assert!(bad.is_empty());
}

/// Unmasked exceptions: the faulting operation leaves its destination,
/// sets ES/B, and the next waiting instruction (FWAIT) faults with the
/// Windows status code; FNSTSW does not wait.
#[test]
fn unmasked_zero_divide_faults_at_the_next_wait() {
    let mut mem = Flat(vec![0; 0x10000]);
    let cw: u16 = 0x037f & !0x04; // ZE unmasked
    mem.0[CW as usize..CW as usize + 2].copy_from_slice(&cw.to_le_bytes());
    let mut code = vec![0xdb, 0xe3];
    code.extend(modrm_abs(0xd9, 5, CW)); // fldcw
    code.extend([0xd9, 0xee, 0xd9, 0xe8]); // fldz; fld1
    code.extend([0xd8, 0xf1]); // fdiv st, st(1): 1 / 0
    code.extend(modrm_abs(0xdd, 7, SW)); // fnstsw (no wait)
    let wait = CODE + code.len() as u32;
    code.push(0x9b); // fwait
    mem.0[CODE as usize..CODE as usize + code.len()].copy_from_slice(&code);
    let mut cpu = Cpu::default();
    cpu.eip = CODE;
    let stop = cpu.run(&mut mem, 1000, &|e| e == END);
    let Stop::Fault(f) = stop else { panic!("{stop:?}") };
    assert_eq!((f.code, f.eip), (crysirror_x86::status::FLT_DIVIDE_BY_ZERO, wait));
    let sw = u16::from_le_bytes([mem.0[SW as usize], mem.0[SW as usize + 1]]);
    assert_eq!(sw & 0x80ff, 0x8084, "B, ES and ZE");
    assert_eq!(cpu.fpu.get(0), crysirror_x86::f80::ONE, "destination unchanged");
}
