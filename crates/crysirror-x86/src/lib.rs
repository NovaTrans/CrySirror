// SPDX-License-Identifier: MPL-2.0
//! A 32-bit x86 (i686 + x87 + SSE2 subset) interpreter for guest code. The
//! CPU executes from guest memory through a [`Bus`]; it never produces host
//! machine code. Execution stops at host trap addresses (imported functions
//! and return sentinels), on faults, interrupts, or when the budget ends.
#![forbid(unsafe_code)]

mod exec;
pub mod f80;
pub mod fpu;
mod mmx;
mod sse;
mod ssefp;

/// Guest memory as seen by the CPU. Errors are access faults.
pub trait Bus {
    fn read(&mut self, address: u32, out: &mut [u8]) -> Result<(), ()>;
    fn write(&mut self, address: u32, data: &[u8]) -> Result<(), ()>;
}

pub const EAX: usize = 0;
pub const ECX: usize = 1;
pub const EDX: usize = 2;
pub const EBX: usize = 3;
pub const ESP: usize = 4;
pub const EBP: usize = 5;
pub const ESI: usize = 6;
pub const EDI: usize = 7;

pub const CF: u32 = 1;
pub const PF: u32 = 1 << 2;
pub const AF: u32 = 1 << 4;
pub const ZF: u32 = 1 << 6;
pub const SF: u32 = 1 << 7;
pub const TF: u32 = 1 << 8;
pub const IF: u32 = 1 << 9;
pub const DF: u32 = 1 << 10;
pub const OF: u32 = 1 << 11;
pub const ID: u32 = 1 << 21;

/// Windows exception codes for CPU faults.
pub mod status {
    pub const ACCESS_VIOLATION: u32 = 0xc000_0005;
    pub const ILLEGAL_INSTRUCTION: u32 = 0xc000_001d;
    pub const PRIVILEGED_INSTRUCTION: u32 = 0xc000_0096;
    pub const INTEGER_DIVIDE_BY_ZERO: u32 = 0xc000_0094;
    pub const INTEGER_OVERFLOW: u32 = 0xc000_0095;
    pub const BREAKPOINT: u32 = 0x8000_0003;
    pub const SINGLE_STEP: u32 = 0x8000_0004;
    pub const FLT_INVALID_OPERATION: u32 = 0xc000_0090;
    pub const FLT_DIVIDE_BY_ZERO: u32 = 0xc000_008e;
    pub const FLT_STACK_CHECK: u32 = 0xc000_0092;
    pub const FLT_DENORMAL_OPERAND: u32 = 0xc000_008d;
    pub const FLT_INEXACT_RESULT: u32 = 0xc000_008f;
    pub const FLT_OVERFLOW: u32 = 0xc000_0091;
    pub const FLT_UNDERFLOW: u32 = 0xc000_0093;
    /// SSE floating-point exceptions (#XM).
    pub const FLOAT_MULTIPLE_TRAPS: u32 = 0xc000_02b5;
}

/// A CPU exception. `eip` is the faulting instruction (state is as before
/// it); `info` is [is_write, address] for access violations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub code: u32,
    pub eip: u32,
    pub info: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// EIP reached a host trap address; no instruction there was executed.
    Trap(u32),
    /// The instruction budget is used up (state is between instructions).
    Budget,
    Fault(Fault),
}

#[derive(Clone)]
pub struct Cpu {
    pub regs: [u32; 8],
    pub eip: u32,
    pub eflags: u32,
    /// Base addresses of FS and GS (the TEB for FS on Windows).
    pub fs_base: u32,
    pub gs_base: u32,
    pub fpu: fpu::Fpu,
    pub xmm: [[u8; 16]; 8],
    pub mxcsr: u32,
    /// Retired instructions, for RDTSC and budgets.
    pub instructions: u64,
}

impl Default for Cpu {
    fn default() -> Self {
        Self {
            regs: [0; 8],
            eip: 0,
            eflags: 0x202,
            fs_base: 0,
            gs_base: 0,
            fpu: fpu::Fpu::default(),
            xmm: [[0; 16]; 8],
            mxcsr: 0x1f80,
            instructions: 0,
        }
    }
}

impl Cpu {
    pub fn push(&mut self, bus: &mut dyn Bus, v: u32) -> Result<(), Fault> {
        let sp = self.regs[ESP].wrapping_sub(4);
        bus.write(sp, &v.to_le_bytes()).map_err(|_| self.access(sp, true))?;
        self.regs[ESP] = sp;
        Ok(())
    }
    pub fn pop(&mut self, bus: &mut dyn Bus) -> Result<u32, Fault> {
        let sp = self.regs[ESP];
        let mut b = [0; 4];
        bus.read(sp, &mut b).map_err(|_| self.access(sp, false))?;
        self.regs[ESP] = sp.wrapping_add(4);
        Ok(u32::from_le_bytes(b))
    }
    /// Read the stack word at ESP + offset.
    pub fn stack(&self, bus: &mut dyn Bus, offset: u32) -> Result<u32, Fault> {
        let a = self.regs[ESP].wrapping_add(offset);
        let mut b = [0; 4];
        bus.read(a, &mut b).map_err(|_| self.access(a, false))?;
        Ok(u32::from_le_bytes(b))
    }
    pub(crate) fn access(&self, address: u32, write: bool) -> Fault {
        Fault { code: status::ACCESS_VIOLATION, eip: self.eip, info: [u32::from(write), address] }
    }

    /// Run until a trap address, fault or the end of the budget.
    pub fn run(&mut self, bus: &mut dyn Bus, budget: u64, trap: &dyn Fn(u32) -> bool) -> Stop {
        let end = self.instructions.saturating_add(budget);
        while self.instructions < end {
            if trap(self.eip) {
                return Stop::Trap(self.eip);
            }
            let start = self.eip;
            let snapshot_regs = self.regs;
            let snapshot_flags = self.eflags;
            match exec::step(self, bus) {
                Ok(()) => self.instructions += 1,
                Err(mut f) => {
                    // Faults leave the architectural state of the instruction start.
                    self.eip = start;
                    if f.code != status::BREAKPOINT && f.code != status::SINGLE_STEP {
                        self.regs = snapshot_regs;
                        self.eflags = snapshot_flags;
                    }
                    f.eip = start;
                    if f.code == status::BREAKPOINT {
                        // INT3 reports the address after the instruction byte.
                        self.eip = start.wrapping_add(1);
                    }
                    return Stop::Fault(f);
                }
            }
        }
        Stop::Budget
    }
}
