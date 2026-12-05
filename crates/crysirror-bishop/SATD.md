# Bishop self-admitted technical debt

Deliberate, registered debt under ADR 0105. Every `Open` row of the
[`API`](src/system.rs) denominator points at one of the numbered keys below
through its `gap` field, and `tests/system.rs` checks the registration in both
directions, so the inventory and this file cannot drift apart. The named keys
(`SATD-bishop-save-body`, `SATD-bishop-dispatch-seam`) cover module seams that
no single row owns.

Denominator: 638 rows — 580 distinct native targets from `op 0x60` immediate
operands, 53 `op 0x60` records with a variable operand, and 5 host names or
expression operators. 3 are `Handled`, none is `OriginalNoop`, 635 are `Open`.
The class names are deterministic code signatures, not symbol names: two of the
two rows the pass labelled `rtl-string-hash` are `FillChar` and the `Random`
LCG, so a class is not a contract and no row is dispatched on its class alone.

## SATD-bishop-001 — win32 import layer (148 targets)

**Scope.** 85 `win32-iat-thunk` and 63 `win32-api-wrapper` rows in
[`src/system.rs`](src/system.rs).

**Evidence.** All 85 thunks begin with `jmp dword ptr [0x72c2xx]`; a wrapper
body reaches the same gate with `call dword ptr [iat]` (visible in 8 of the 63
recorded windows, slots `0x70f0xx` and `0x71dxxx`). The slot cannot be named:
twelve import descriptors parse in the dumped inner PE (`kernel32` …
`shlwapi`), every one carries `OriginalFirstThunk = 0`, and the packed outer
image keeps one representative function per DLL. The strings recorded beside
these bodies are RTL data (`kernel32.dll`-adjacent version tables), not names.
Even a named slot needs a host implementation before it can run.

**Retire when.** A slot-to-name binding is recovered (a licensed run, or the
loader's gate table) and the calls are mapped onto host services.

## SATD-bishop-002 — Delphi string-header operations (222 targets)

**Scope.** The 222 `rtl-string-op` rows.

**Evidence.** The class covers three shapes (length at `[reg-4]`, refcount at
`[reg-8]`, or the `shr 1` form) and the bodies are heterogeneous: `0x201148`
drops `[eax]`, `lock dec [edx-8]` and calls `0x5ff744`; `0x202878` adjusts its
own return address and tail-calls `0x6026ec`. No per-row argument or return
convention is recovered, and the header offsets assume native heap cells the
shared VM does not allocate.

**Retire when.** Each body is read to its `ret`, its argument and return
contract is stated, and the observable effect is mapped onto shared string
values.

## SATD-bishop-003 — `rtl-strscan` family beyond the length leaf (4 targets)

**Scope.** `0x1ff93c`, `0x207544`, `0x207584`, `0x2075ac`. `0x207444` is the
one complete leaf (NUL-scan length) and is `Handled`.

**Evidence.** `0x1ff93c` is a `rep movsd`/`rep movsb` block copy with no
signature work at all, `0x207544` scans for NUL and then `repe cmpsb`-compares
with case folding (`cmp al, 0x61`), and `0x207584`/`0x2075ac` scan with an
explicit count before copying. The pass labelled the copy `rtl-strscan` from a
`f2 ae`-family byte pattern, so the label is not a contract here either.

**Retire when.** The destination and overlap semantics of the copy and the
bounded forms are established and mapped to shared operations.

## SATD-bishop-004 — managed string heap operations (5 targets)

**Scope.** `0x201564`, `0x201608`, `0x201618`, `0x202878`, `0x202884`.

**Evidence.** `0x201564` compares lengths through `[reg-4]`; `0x201608` is
`lock inc [eax-8]`; `0x201618` is `test eax,eax; je` into the middle of a
following `mov eax, imm32`, so it is not a clean no-op and `OriginalNoop` is
not claimed; `0x202878` shifts its return address and tail-calls `0x6026ec`;
`0x202884` clears a container then `lock dec [ecx-8]`. All but the compare
mutate a native string header that has no counterpart here.

**Retire when.** A mapped string-cell model exists so a refcount or free has a
defined observable effect.

## SATD-bishop-005 — virtual dispatch (11 targets)

**Scope.** The 11 `rtl-vmt-call` rows.

**Evidence.** Each body calls through a vtable slot of its receiver
(`call dword ptr [ecx-4]`, `[edx-8]`, `[eax-0xc]`). The container names exactly
one object (`@museum_state`), so the receiver set and therefore the target set
cannot be enumerated statically.

**Retire when.** The script object model is recovered and each receiver type's
vtable is known.

## SATD-bishop-006 — bodies the class pass mislabelled (4 targets)

**Scope.** `0x1ffbd0`, `0x1ffbf0` (labelled `rtl-string-hash`) and `0x215930`,
`0x215ab0` (labelled `rtl-helper`).

**Evidence.** `0x1ffbd0` is `FillChar` (`rep stosd`/`rep stosb`); `0x1ffbf0` is
an LCG state update at `[0x70f008]` with multiplier `0x8088405` (Delphi
`Random`), labelled a hash from that constant alone; `0x215930` returns
`(f(eax) - eax) / 2` over a call to `0x615948`; `0x215ab0` pushes `1` and
tail-calls `0x615a40`.

**Retire when.** The two helpers are read to their `ret` and the pass records
`FillChar`/`Random` instead of the hash signature.

## SATD-bishop-007 — `sysutils.ForceDirectories` (1 target)

**Scope.** `0x229d28`.

**Evidence.** The contract is established (E24-1, E25-3): `len == 0` raises,
`len < 3` or an existing directory succeeds, otherwise `ExtractFilePath`
recursion and `CreateDirectory` (`0x62aa8c`). It needs a filesystem, and the
adapter owns only the client Save mount ([`src/save.rs`](src/save.rs)), while
the licence chain passes an absolute Windows path (E26-3) that has no mapping
there.

**Retire when.** A host filesystem capability other than the save mount exists,
or evidence shows the call never carries an absolute path.

## SATD-bishop-008 — unmapped targets (182 targets)

**Scope.** The 182 rows whose `purpose` is `unmapped`.

**Evidence.** The classifier found neither a named anchor nor the
`ff 25`/`call [iat]`/`call [reg]` signature in the recorded window. Per-row RVAs
are the row ids; the disassembly windows stay in the private analysis output.

**Retire when.** Each body is read and either classified or mapped.

## SATD-bishop-009 — variable targets (53 records)

**Scope.** The 53 `dynamic:<record-rva>` rows.

**Evidence.** Each is an `op 0x60` record whose slot 0 type is `0x8c` (8) or
`0x8d` (45), so the target is `variable@refA + addend` and is materialised at
run time. The record RVA, slot type, `refA` and `addend` are in the row text.
The container's loader never ran on this copy, so no materialised record was
observed.

**Retire when.** The loader's materialisation is recovered and the 53 targets
resolve to native RVAs.

## SATD-bishop-010 — host names and expression operators (5 targets)

**Scope.** `global:LoadExScript`, `global:OutputData`, `global:InputData`,
`expr:random`, `expr:is animeted`.

**Evidence.** The three globals are `boot.lua` call sites
(`LoadExScript("ScrollBar")` … `OutputData(_out, CommonData)`); argument shapes
are known from the call sites and returns are unobserved. The two operators
appear only as `bsxx.dat` expression fragments (`random #w,5`,
`is animeted #result , 1` — spelling native); the evaluator is not recovered.

**Retire when.** A licensed run or a decoded evaluator fixes the returns and
operator semantics.

## SATD-bishop-save-body — native save body layout

**Scope.** [`src/save.rs`](src/save.rs): `SaveImage` keeps the established
envelope and `field_layout` refuses to read a body.

**Evidence.** `save/common.dat` (40,123 B) is a 32-byte ASCII hex title
constant plus a 40,091-byte body of entropy 0.0423 with 118 non-zero bytes.
`save/no000`–`no026` share that prefix, then carry a `u32` at `+0x20` and
UTF-16LE `2026/03/27`, `13:15:36`, `map_base1b`, `place1_event_bar1`,
`place4_event_bar2V`. Nothing deeper is established, so a slot is copied byte
for byte and a field read fails by name instead of inventing offsets.

**Retire when.** A field-level reconstruction is validated by an original slot
round trip recorded in `docs/validation/bishop.md`.

## SATD-bishop-dispatch-seam — `call_native` signature

**Scope.** [`src/system.rs`](src/system.rs): `call_native(id, args)`.

**Evidence.** The domain design's signature carries `machine: &mut Machine` and
`host: &mut dyn HostServices`. `Machine` is 02.4's deliverable and does not
exist at this base, and no row that is dispatchable today touches VM or host
state. The parameters are therefore absent rather than accepted and ignored;
adding them later changes this signature, not the rows.

**Retire when.** 02.4 lands `Machine` and 02.6 wires the adapter, so
host-needing rows can take the seam.

## Changelog

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | Initial registration: 638-row denominator (3 `Handled`), envelope-only save policy, dispatch seam. | The twelve items above. |
