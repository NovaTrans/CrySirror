// SPDX-License-Identifier: MPL-2.0
//! MMX against reference vectors from real execution (tests/mmx/gen.sh), the
//! x87/MMX register aliasing and transitions, the mixed SSE/MMX forms and the
//! FXSAVE/FXRSTOR layout.
use crysirror_x86::{Bus, Cpu, EAX, EDI, Stop, status};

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
const DATA: u32 = 0x2000;

/// Run `code` once from CODE with `cpu`, returning how it stopped.
fn exec(cpu: &mut Cpu, mem: &mut Flat, code: &[u8]) -> Stop {
    mem.0[CODE as usize..CODE as usize + code.len()].copy_from_slice(code);
    cpu.eip = CODE;
    let end = CODE + code.len() as u32;
    cpu.run(mem, 64, &|e| e == end)
}

fn ok(stop: Stop, code: &[u8]) {
    assert!(matches!(stop, Stop::Trap(e) if e == CODE + code.len() as u32), "{code:02x?}: {stop:?}");
}

/// Encoding of a vector line: the register form (mm0, mm1), PSHUFW mm0,
/// mm1, imm, or (".i") the immediate shift of mm0.
fn encode(name: &str, imm: u8) -> Vec<u8> {
    if let Some(base) = name.strip_suffix(".i") {
        let (op, sub) = match base {
            "psrlw" => (0x71, 2), "psraw" => (0x71, 4), "psllw" => (0x71, 6),
            "psrld" => (0x72, 2), "psrad" => (0x72, 4), "pslld" => (0x72, 6),
            "psrlq" => (0x73, 2), "psllq" => (0x73, 6),
            _ => panic!("no immediate form of {base}"),
        };
        return vec![0x0f, op, 0xc0 | sub << 3, imm];
    }
    let op = match name {
        "pshufw" => return vec![0x0f, 0x70, 0xc1, imm],
        "punpcklbw" => 0x60, "punpcklwd" => 0x61, "punpckldq" => 0x62, "packsswb" => 0x63,
        "pcmpgtb" => 0x64, "pcmpgtw" => 0x65, "pcmpgtd" => 0x66, "packuswb" => 0x67,
        "punpckhbw" => 0x68, "punpckhwd" => 0x69, "punpckhdq" => 0x6a, "packssdw" => 0x6b,
        "pcmpeqb" => 0x74, "pcmpeqw" => 0x75, "pcmpeqd" => 0x76,
        "psrlw" => 0xd1, "psrld" => 0xd2, "psrlq" => 0xd3, "paddq" => 0xd4, "pmullw" => 0xd5,
        "psubusb" => 0xd8, "psubusw" => 0xd9, "pminub" => 0xda, "pand" => 0xdb,
        "paddusb" => 0xdc, "paddusw" => 0xdd, "pmaxub" => 0xde, "pandn" => 0xdf,
        "pavgb" => 0xe0, "psraw" => 0xe1, "psrad" => 0xe2, "pavgw" => 0xe3,
        "pmulhuw" => 0xe4, "pmulhw" => 0xe5, "psubsb" => 0xe8, "psubsw" => 0xe9,
        "pminsw" => 0xea, "por" => 0xeb, "paddsb" => 0xec, "paddsw" => 0xed,
        "pmaxsw" => 0xee, "pxor" => 0xef, "psllw" => 0xf1, "pslld" => 0xf2, "psllq" => 0xf3,
        "pmuludq" => 0xf4, "pmaddwd" => 0xf5, "psadbw" => 0xf6, "psubb" => 0xf8,
        "psubw" => 0xf9, "psubd" => 0xfa, "psubq" => 0xfb, "paddb" => 0xfc,
        "paddw" => 0xfd, "paddd" => 0xfe,
        _ => panic!("no encoding for {name}"),
    };
    vec![0x0f, op, 0xc1]
}

#[test]
fn mmx_matches_reference_vectors() {
    let text = include_str!("mmx/vectors.txt");
    let mut bad = Vec::new();
    let mut total = 0;
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (name, imm) = (f[0], u8::from_str_radix(f[1], 16).unwrap());
        let a = u64::from_str_radix(f[2], 16).unwrap();
        let b = u64::from_str_radix(f[3], 16).unwrap();
        let want = u64::from_str_radix(f[4], 16).unwrap();
        let code = encode(name, imm);
        let mut cpu = Cpu::default();
        cpu.fpu.st[0].m = a;
        cpu.fpu.st[1].m = b;
        let mut mem = Flat(vec![0; 0x4000]);
        let stop = exec(&mut cpu, &mut mem, &code);
        total += 1;
        let got = cpu.fpu.st[0].m;
        if (!matches!(stop, Stop::Trap(_)) || got != want) && bad.len() < 20 {
            bad.push(format!("{line} => {got:016x} {stop:?}"));
        }
    }
    assert!(total > 20000);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn mmx_aliases_the_x87_registers() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x4000]);
    // FLD1 FLD1 (TOP = 6), then MOVQ mm2, mm7
    cpu.fpu.control = 0x037f;
    let code = [0xd9, 0xe8, 0xd9, 0xe8, 0x0f, 0x6f, 0xd7];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!((cpu.fpu.top, cpu.fpu.empty), (0, 0), "TOP 0, all valid");
    assert_eq!(cpu.fpu.tag_word() & 0x30, 0x20, "R2 holds a special (exponent all ones)");
    assert_eq!(cpu.fpu.st[2].se, 0xffff);
    assert_eq!(cpu.fpu.st[2].m, cpu.fpu.st[7].m);
    // the significand of the 1.0 pushed to R7 (first push: TOP 7)
    assert_eq!(cpu.fpu.st[7].m, 1 << 63);
    // EMMS empties every register
    let code = [0x0f, 0x77];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(cpu.fpu.empty, 0xff);
    assert_eq!(cpu.fpu.tag_word(), 0xffff);
}

#[test]
fn mmx_takes_a_pending_x87_exception() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x4000]);
    cpu.fpu.control = 0x037b; // ZE unmasked
    // FLD1, FLDZ, FDIVP (ZE pending), then PXOR mm0, mm0
    let code = [0xd9, 0xe8, 0xd9, 0xee, 0xde, 0xf9, 0x0f, 0xef, 0xc0];
    match exec(&mut cpu, &mut mem, &code) {
        Stop::Fault(f) => {
            assert_eq!(f.code, status::FLT_DIVIDE_BY_ZERO);
            assert_eq!(f.eip, CODE + 6);
        }
        other => panic!("{other:?}"),
    }
    assert_ne!(cpu.fpu.top, 0, "no transition on the fault");
}

#[test]
fn faulting_mmx_load_keeps_the_x87_state() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x4000]);
    // FLD1, then MOVQ mm0, [0x10000000]
    let code = [0xd9, 0xe8, 0x0f, 0x6f, 0x05, 0, 0, 0, 0x10];
    match exec(&mut cpu, &mut mem, &code) {
        Stop::Fault(f) => assert_eq!((f.code, f.eip), (status::ACCESS_VIOLATION, CODE + 2)),
        other => panic!("{other:?}"),
    }
    assert_eq!((cpu.fpu.top, cpu.fpu.empty), (7, 0x7f));
}

#[test]
fn mmx_moves_and_word_access() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x4000]);
    cpu.regs[EAX] = 0x1234_5678;
    // MOVD mm1, eax; PINSRW mm1, eax, 3; PEXTRW ecx, mm1, 1; PMOVMSKB edx, mm1
    let code = [0x0f, 0x6e, 0xc8, 0x0f, 0xc4, 0xc8, 0x03, 0x0f, 0xc5, 0xc9, 0x01, 0x0f, 0xd7, 0xd1];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(cpu.fpu.st[1].m, 0x5678_0000_1234_5678);
    assert_eq!(cpu.regs[1], 0x1234);
    assert_eq!(cpu.regs[2], 0, "no byte of mm1 has bit 7 set");
    // MOVD [DATA], mm1; MOVQ [DATA+8], mm1
    let code = [0x0f, 0x7e, 0x0d, 0x00, 0x20, 0, 0, 0x0f, 0x7f, 0x0d, 0x08, 0x20, 0, 0];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(&mem.0[DATA as usize..DATA as usize + 4], &0x1234_5678u32.to_le_bytes());
    assert_eq!(&mem.0[DATA as usize + 8..DATA as usize + 16], &0x5678_0000_1234_5678u64.to_le_bytes());
    // MASKMOVQ mm0, mm1 with mask bytes 0x80 at 0 and 7 only
    cpu.fpu.st[0].m = 0x1122_3344_5566_7788;
    cpu.fpu.st[1].m = 0x8000_0000_0000_0080;
    cpu.regs[EDI] = DATA + 0x100;
    let code = [0x0f, 0xf7, 0xc1];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(&mem.0[DATA as usize + 0x100..DATA as usize + 0x108], &[0x88, 0, 0, 0, 0, 0, 0, 0x11]);
}

#[test]
fn mixed_sse_mmx_conversions() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x4000]);
    cpu.fpu.st[1].m = (-3i32 as u32 as u64) << 32 | 7;
    cpu.xmm[0] = [0xaa; 16];
    // CVTPI2PS xmm0, mm1 (upper half kept)
    let code = [0x0f, 0x2a, 0xc1];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(f32::from_le_bytes(cpu.xmm[0][..4].try_into().unwrap()), 7.0);
    assert_eq!(f32::from_le_bytes(cpu.xmm[0][4..8].try_into().unwrap()), -3.0);
    assert_eq!(&cpu.xmm[0][8..], &[0xaa; 8]);
    // CVTPI2PD xmm2, mm1
    let code = [0x66, 0x0f, 0x2a, 0xd1];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(f64::from_le_bytes(cpu.xmm[2][8..].try_into().unwrap()), -3.0);
    // CVTTPS2PI mm3, xmm4 truncates, CVTPS2PI mm5, xmm4 rounds to even
    cpu.xmm[4][..4].copy_from_slice(&2.5f32.to_le_bytes());
    cpu.xmm[4][4..8].copy_from_slice(&(-1.75f32).to_le_bytes());
    let code = [0x0f, 0x2c, 0xdc, 0x0f, 0x2d, 0xec];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(cpu.fpu.st[3].m, (-1i32 as u32 as u64) << 32 | 2);
    assert_eq!(cpu.fpu.st[5].m, (-2i32 as u32 as u64) << 32 | 2);
    // MOVQ2DQ xmm6, mm1 zeroes the upper half; MOVDQ2Q mm7, xmm4
    cpu.xmm[6] = [0xff; 16];
    let code = [0xf3, 0x0f, 0xd6, 0xf1, 0xf2, 0x0f, 0xd6, 0xfc];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!(u64::from_le_bytes(cpu.xmm[6][..8].try_into().unwrap()), cpu.fpu.st[1].m);
    assert_eq!(&cpu.xmm[6][8..], &[0; 8]);
    assert_eq!(cpu.fpu.st[7].m, u64::from_le_bytes(cpu.xmm[4][..8].try_into().unwrap()));
}

#[test]
fn fxsave_layout_and_round_trip() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0x5a; 0x4000]);
    cpu.fpu.control = 0x027f;
    cpu.mxcsr = 0x1fa0;
    for (i, x) in cpu.xmm.iter_mut().enumerate() {
        *x = [i as u8 + 1; 16];
    }
    // FLD1, FLDPI, FXSAVE [DATA]
    let code = [0xd9, 0xe8, 0xd9, 0xeb, 0x0f, 0xae, 0x05, 0x00, 0x20, 0, 0];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    let b = &mem.0[DATA as usize..DATA as usize + 512];
    assert_eq!(u16::from_le_bytes([b[0], b[1]]), 0x027f);
    assert_eq!(u16::from_le_bytes([b[2], b[3]]) >> 11 & 7, 6, "TOP");
    assert_eq!(b[4], 0b1100_0000, "abridged tags: R6 and R7 valid");
    assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 0x1fa0);
    assert_eq!(u32::from_le_bytes(b[28..32].try_into().unwrap()), 0xffff);
    // ST(0) = pi, ST(1) = 1, in stack order
    assert_eq!(&b[32..42], &[0x35, 0xc2, 0x68, 0x21, 0xa2, 0xda, 0x0f, 0xc9, 0x00, 0x40]);
    assert_eq!(&b[48..58], &[0, 0, 0, 0, 0, 0, 0, 0x80, 0xff, 0x3f]);
    assert_eq!(&b[160..176], &[1; 16]);
    assert_eq!(&b[272..288], &[8; 16]);
    assert!(b[288..].iter().all(|&v| v == 0x5a), "bytes 288-511 untouched");
    // FXSAVE keeps the FPU state (unlike FSAVE)
    assert_eq!(cpu.fpu.top, 6);
    let saved = (cpu.fpu.st, cpu.fpu.top, cpu.fpu.empty, cpu.fpu.control, cpu.xmm, cpu.mxcsr);
    // FNINIT, clear XMM, then FXRSTOR [DATA]
    cpu.xmm = [[0; 16]; 8];
    cpu.mxcsr = 0x1f80;
    let code = [0xdb, 0xe3, 0x0f, 0xae, 0x0d, 0x00, 0x20, 0, 0];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    assert_eq!((cpu.fpu.st[6], cpu.fpu.st[7], cpu.fpu.top, cpu.fpu.empty, cpu.fpu.control), (saved.0[6], saved.0[7], saved.1, saved.2, saved.3));
    assert_eq!((cpu.xmm, cpu.mxcsr), (saved.4, saved.5));
    // misaligned area and reserved MXCSR bits fault
    let code = [0x0f, 0xae, 0x05, 0x08, 0x20, 0, 0];
    assert!(matches!(exec(&mut cpu, &mut mem, &code), Stop::Fault(f) if f.code == status::ACCESS_VIOLATION));
    mem.0[DATA as usize + 26] = 1;
    let code = [0x0f, 0xae, 0x0d, 0x00, 0x20, 0, 0];
    assert!(matches!(exec(&mut cpu, &mut mem, &code), Stop::Fault(f) if f.code == status::ACCESS_VIOLATION));
}

#[test]
fn cpuid_reports_mmx_and_fxsr() {
    let mut cpu = Cpu::default();
    let mut mem = Flat(vec![0; 0x4000]);
    cpu.regs[EAX] = 1;
    let code = [0x0f, 0xa2];
    ok(exec(&mut cpu, &mut mem, &code), &code);
    let edx = cpu.regs[2];
    assert_eq!(edx & (1 << 23 | 1 << 24 | 1 << 25 | 1 << 26), 1 << 23 | 1 << 24 | 1 << 25 | 1 << 26);
}
