# CrySirror x86 guest CPU

A portable interpreter for 32-bit x86 guest code, written for CrySirror in
Rust 2024 (MPL-2.0, no third-party source). It is a shared capability crate:
the RGSS adapter (**adopt** mode) uses it for Win32 guest code, and any other
runtime that maps i386 guest images can use it through the same `Bus` seam.

## Contract

- `Cpu::run(bus, budget, trap)` executes from guest memory through a `Bus`
  (checked reads and writes; an error is an access fault). It never produces
  host machine code and has no unsafe code.
- It stops with `Stop::Trap(eip)` before executing an address the caller
  reserves (import thunks, return sentinels), `Stop::Budget` after `budget`
  instructions, or `Stop::Fault` with a Windows status code
  (`status::ACCESS_VIOLATION`, `INTEGER_DIVIDE_BY_ZERO`, `INTEGER_OVERFLOW`,
  `ILLEGAL_INSTRUCTION`, `PRIVILEGED_INSTRUCTION`, `BREAKPOINT`,
  `SINGLE_STEP`, the x87 `FLT_*` codes, `FLOAT_MULTIPLE_TRAPS`). A faulting
  instruction leaves registers and flags as they were before it.
- `FS` is a flat base (`fs_base`) for the Win32 TEB; other segment
  registers are flat. There is no paging, privilege level or I/O port model.

## Instruction coverage

- i686 integer instructions, string operations with REP prefixes, BCD,
  bit operations, `CPUID` (a fixed family-6 identity reporting FPU, TSC,
  CX8, CMOV, MMX, FXSR, SSE and SSE2), `RDTSC` (instruction count),
  `CMOVcc`, `CMPXCHG`/`CMPXCHG8B`, `XADD`, `BSWAP`.
- x87 in software 80-bit extended precision (`f80.rs`). Registers keep the
  raw encoding, including unnormals and pseudo-denormals, which arithmetic
  treats as the x87 does (invalid operand or denormal). Every result is
  exact before one rounding to the precision-control width (24, 53 or 64
  bits, for FADD/FSUB/FMUL/FDIV/FSQRT and their forms) in the
  rounding-control mode, over the full extended exponent range. Tininess
  is detected after rounding. The status word carries C0-C3, the sticky
  flags, SF, ES/B and TOP; the tag word is derived from the registers.
  Unmasked exceptions follow the x87: the faulting instruction finishes as
  defined (including the bias-adjusted overflow/underflow results), sets
  ES/B, and the next waiting instruction or `FWAIT` faults with the Windows
  `STATUS_FLOAT_*` code. Transcendentals (`F2XM1`, `FYL2X`, `FYL2XP1`,
  `FPTAN`, `FPATAN`, `FSIN`, `FCOS`, `FSINCOS`) are computed in a 128-bit
  significand and rounded once, so they are correctly rounded. `FSIN`,
  `FCOS`, `FSINCOS` and `FPTAN` reduce by the 66-bit approximation of pi
  that the x87 uses, so large arguments follow the processor rather than
  exact reduction. Packed BCD, `FPREM`/`FPREM1`, `FXTRACT`, `FSCALE`,
  `FRNDINT`, the 14/28-byte environment and the 108-byte `FSAVE`/`FRSTOR`
  layout. Windows threads start with control word 0x027F.
- MMX: MM0-MM7 alias the significands of the physical x87 registers. An
  MMX instruction takes a pending unmasked x87 exception first, then sets
  TOP to 0 and tags all registers valid; writes set the sign/exponent word
  to all ones; `EMMS` empties the tags. All MMX instructions plus the
  SSE/SSE2 integer forms on MM registers (`PSHUFW`, `PINSRW`, `PEXTRW`,
  `PMOVMSKB`, `PMINUB`/`PMAXUB`/`PMINSW`/`PMAXSW`, `PAVGB`/`PAVGW`,
  `PMULHUW`, `PSADBW`, `PMULUDQ`, `PADDQ`/`PSUBQ`, `MOVNTQ`, `MASKMOVQ`) and
  the mixed forms (`CVTPI2PS`/`PD`, `CVT(T)PS2PI`, `CVT(T)PD2PI`,
  `MOVQ2DQ`, `MOVDQ2Q`). A faulting MMX instruction leaves the x87 state
  as it was.
- SSE/SSE2 floating point (`ssefp.rs`) on the same software core: each
  result is rounded once to single or double in the MXCSR rounding mode,
  with DAZ, FTZ, the sticky flags and masks. NaNs follow the SSE rules (the
  first NaN source returned quieted; invalid operations give the negative
  default NaN), and a NaN source, invalid operation or division by zero
  takes precedence over the denormal-operand flag (except for
  `CMPUNORD`/`CMPORD`, which report it beside a NaN as the reference
  executions do). An unmasked exception
  writes no result, records its flags and faults with
  `STATUS_FLOAT_MULTIPLE_TRAPS`, the code Windows reports for #XM; unmasked
  pre-computation exceptions (IE, DE, ZE) suppress the post-computation
  ones. `RCPPS`/`RCPSS`/`RSQRTPS`/`RSQRTSS` are approximations whose exact
  bits are implementation-specific (Intel and AMD differ); they are computed
  within the documented 1.5 * 2^-12 relative error.
- SSE/SSE2 moves, logic, shuffles, integer SIMD on XMM registers,
  `MOVMSK`, non-temporal stores (`MOVNTPS`/`PD`/`DQ`, `MOVNTI`,
  `MASKMOVDQU`), `LDMXCSR`/`STMXCSR` (reserved bits fault), fences and
  `FXSAVE`/`FXRSTOR` (the 512-byte 32-bit layout; instruction and data
  pointers are not tracked and save as zero, bytes 288-511 are left alone,
  a misaligned area faults). System instructions raise
  `PRIVILEGED_INSTRUCTION`; SSE3 and later are not provided and raise
  `ILLEGAL_INSTRUCTION`.

## Validation

- `tests/differential.rs` runs two images built from `tests/guest/suite.c`
  (an x87 build and an SSE2 build; `tests/guest/build.sh`, clang and
  ld.lld) and compares every test's checksum with the same C code compiled
  for the host (`expected.txt`).
- `tests/x87.rs` compares every x87 operation with reference vectors from
  real x87 execution (`tests/x87/gen.sh`, 24,340 vectors over all
  precision and rounding controls with special and random operands): result
  bits and status word. Transcendentals are checked against correctly
  rounded values computed at about 265 bits (`tests/x87/exact.py`,
  3,750 values), and against the reference executions within two ulps,
  since the last bit of a transcendental is implementation-specific.
- `tests/mmx.rs` compares MMX with 24,379 vectors from real execution
  (`tests/mmx/gen.sh`) and checks the register aliasing, transitions,
  mixed forms and the `FXSAVE` layout.
- `tests/sse.rs` compares scalar SSE/SSE2 arithmetic, MIN/MAX,
  conversions, compares and `COMIS`/`UCOMIS` with 35,328 vectors from real
  execution (`tests/sse/gen.sh`) in every rounding mode with DAZ and FTZ:
  result bits, EFLAGS and MXCSR. It also covers packed lanes and unmasked
  exceptions.
- The reference executions were made on this repository's development Mac
  under Rosetta 2 (x86_64 translation on Apple silicon), not on Intel or
  AMD hardware. Rosetta's `FYL2XP1` is computed at double precision, so it
  is not used as an oracle for that instruction. Where Rosetta's
  transcendental results differ from the correctly rounded value by one
  ulp, the correctly rounded value is kept.
- The RGSS fixtures `win32_guest_probe.rb` and `win32_native_probe.rb`
  exercise the CPU through Win32 guest code and a game DLL in XP, VX and
  Ace.

```sh
cargo test --release -p crysirror-x86
```
