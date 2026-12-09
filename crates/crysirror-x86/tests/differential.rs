// SPDX-License-Identifier: MPL-2.0
//! Run clang-compiled i386 code (x87 and SSE2 builds of tests/guest/suite.c)
//! and compare every checksum with the same C compiled for the host.
use crysirror_x86::{Bus, Cpu, EAX, ESP, Stop};
use std::collections::BTreeMap;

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

const RETURN: u32 = 0xdead_0000;

fn call(mem: &mut Flat, entry: u32, arg: u32) -> u32 {
    let mut cpu = Cpu::default();
    // Windows thread state (53-bit precision): x87 results then equal host
    // double arithmetic; 64-bit precision is covered by tests/x87.rs.
    cpu.fpu.control = 0x027f;
    cpu.regs[ESP] = 0x0f0_0000;
    cpu.push(mem, arg).unwrap();
    cpu.push(mem, RETURN).unwrap();
    cpu.eip = entry;
    match cpu.run(mem, 50_000_000, &|eip| eip == RETURN) {
        Stop::Trap(RETURN) => cpu.regs[EAX],
        other => panic!("{other:?} at {:#x}", cpu.eip),
    }
}

fn suite(variant: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/guest/");
    let image = std::fs::read(format!("{dir}{variant}.bin")).unwrap();
    let mut mem = Flat(vec![0; 0x100_0000]);
    mem.0[0x10000..0x10000 + image.len()].copy_from_slice(&image);
    let symbols: BTreeMap<String, u32> = std::fs::read_to_string(format!("{dir}{variant}.sym"))
        .unwrap()
        .lines()
        .map(|l| {
            let (n, a) = l.split_once(' ').unwrap();
            (n.to_owned(), u32::from_str_radix(a, 16).unwrap())
        })
        .collect();
    let mut failures = Vec::new();
    for line in std::fs::read_to_string(format!("{dir}expected.txt")).unwrap().lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (name, seed, want) = (f[0], f[1].parse().unwrap(), f[2].parse::<u32>().unwrap());
        let got = call(&mut mem, symbols[name], seed);
        if got != want {
            failures.push(format!("{variant} {name}({seed}) = {got}, host {want}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn x87_build_matches_host() {
    suite("x87");
}

#[test]
fn sse2_build_matches_host() {
    suite("sse2");
}
