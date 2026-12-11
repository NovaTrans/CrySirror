# Bishop self-admitted technical debt

Deliberate, registered debt under ADR 0105. Every `Open` row of the
[`API`](src/system.rs) denominator points at one of the numbered keys below
through its `gap` field, and `tests/system.rs` checks the registration in both
directions, so the inventory and this file cannot drift apart. The named keys
(`SATD-bishop-save-body`, `SATD-bishop-dispatch-seam`, and the 02.10b
`SATD-bishop-subset-arrival`, `SATD-bishop-variable-store`,
`SATD-bishop-unit-bindings`, plus the 02.10c `SATD-bishop-unit-entries`,
`SATD-bishop-unit-parameters`, `SATD-bishop-unit-input`, the 02.10e
`SATD-bishop-bsx-semantics` and the 02.1c `SATD-bishop-lua-native`) cover
module seams and the six-unit subset that
no single row owns; the
pack/opcodes/native-calls/script-registry/save sections below are the VM-side
registrations from 02.4.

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

## SATD-bishop-lua-native — Lua-bound native bodies outside the three subset rows

**Scope.** The 47 `Open` rows of the Lua-bound native API denominator in
[`docs/native-api/bishop.md`](../../docs/native-api/bishop.md#native-api-denominator):
23 native API bodies, the 17 drawing bodies plus `print`, the two module tables
(`DIB`, `DIBText`) and their four member functions. The three subset rows
`lua:03e8a0` (LoadExScript), `lua:03e510` (OutputData) and `lua:03e680`
(InputData) are covered by the subset, not here.

**Evidence.** Measured in the private runtime dump only: name pool RVAs
0x177FF8–0x1788E0, `{name, impl}` arrays at RVAs 0x1782E0–0x1784A0, the
registration loop at RVA 0x3EB10 with the `lua_pushcclosure`/`lua_setglobal`
call sites 0x3EB16/0x3EB25 and the drawing loop at 0x4448F4. The static unpack
is zero across the whole pool and ciphertext at every body RVA (the binding table is virtualized
in `docs/native-api/bishop.md`), so the dump is the only readable source and
must be reproduced by the 02-10 procedure. No body is decoded: argument shapes,
return values and arrival from the six `LoadExScript` units are unobserved, and
the unit bodies are absent (`SATD-bishop-script-registry`).

**Retire when.** A reproduced dump still shows the 50 entries, at least one
unit call arrives at a `lua:` row through `Machine`/`call_native`, and that
row's body contract is decoded and served by a host implementation.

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

## SATD-bishop-dispatch-seam — `call_native` machine/host seam

**Scope.** [`system::call_native`](src/system.rs) and
[`vm::Machine::step_native`](src/vm.rs).

**Evidence.** 02.10b landed the seam: `call_native(machine, host, id, args)`
takes the record machine and the host boundary, and the record machine routes
CALLHOST (0x60) and NATIVECALL (0x231) through it after materialising the
target (VA = addend + the payload base, id = VA − 0x400000). Every census row
is still `Open`, so each call fails with the row id and its key; an unlisted
target fails as not in the inventory; a variable-slot 0x60 target keeps its
dynamic-id refusal (`SATD-bishop-009`). Three contracts stay undecoded behind
the seam: the 0x60 host continuation at the pushed token, the 0x61 host
continuation, and the 0x231 return-to-program-index use of a row's return
value. The machine passes no script values: a record's argument block is guest
memory and its translation is unproven, so an argumented row refuses on arity
rather than receiving fabricated values.

**Retire when.** A census row becomes `Handled`, the host continuation of 0x60
and the 0x231 return contract are decoded, and a record reaches a complete
native contract through the seam in `tests/vm.rs`.

## SATD-bishop-subset-arrival — minimal-path arrival set and engine entry selection

**Scope.** The boot path's arrival set in `data/bsxx.dat` and the engine's
selection of the `title`/`opening` entries (design §02.10.6).

**Evidence.** The 2,010-pair label table at 0x169470 is decoded (02.10d): an
entry is `(code offset, name offset)` into the code block
`[0x100, 0x169469)`, the name offset counts UTF-16 code units from 0x16D340,
and every entry is a `0x38 <id>` marker on an instruction boundary
(2,010/2,010). The label graph over the `0x03`/`0x07`/`0x08`/`0x09` label
operands is `boot`(2) → `boot_end`(3) as the only edge out of `boot`;
`title`(4) and `opening`(5) have **zero** label-edge references;
`opening`(5) → `L00_001`(6). So `boot → boot_end → title → first scene` is
**not** a static label chain: after `boot_end` the engine selects
`title`/`opening` itself. The selection rule (name, fixed id or external
event) is not recovered — the interpreter and its dispatch tables are not in
the readable image (design §02.10.6 ❓). The adapter therefore selects the
start/`title`/`opening` entries by their exact label names (a documented
seam, not a claim about the engine's rule). The 580 immediate + 53 variable
`op 0x60` targets are the Enigma record VM's call surface (design §02.10.6),
not a BSXScript host-call form: `data/bsxx.dat` carries no host-call shape,
so that census is not an arrival set of this program. 02.8 is final and
executes no script, so no run supplies the set.

**Retire when.** The engine's entry-selection rule and the bytecode's
opcode/operand semantics are recovered (or a licensed run observes the
minimal path), so the title/opening entries and the reached `op 0x60` ids can
be named without the adapter seam.

## SATD-bishop-variable-store — script variables and object fields

**Scope.** [`vm.rs`](src/vm.rs): the variable table at 0x204380–0x205780
(one `@` object name and the `#`-prefixed names, 167 + 1 per the 02.7
inventory) has no loader and no store. The `op 0x60` variable-operand form
(slot kinds 0x8C/0x8D, `SATD-bishop-009`) also materialises through it.

**Evidence.** The names (`#day`, `#time`, `#result`, `#select_value`,
`#select_type`, `@museum_state`, …) and dotted suffixes (`#nanako.progres`)
exist in the container, but the table's record layout and the object field
layout are unassigned; the native table route reads and writes no value yet.
The machine's own script store is separate: it starts from the measured
engine state (`SATD-bishop-variable-init`) and is written by the executed
operators (`SATD-bishop-game-execution`). The six units'
`territory`/`training`/`day_result` entries are variable-driven, so the
rewrite needs the native store before those entrances can be promised.

**Retire when.** The variable table decodes into named typed cells, an object
field access resolves against a recorded layout, and the minimal-path records
read and write them in a test.

## SATD-bishop-unit-bindings — shared text/input/audio bindings

**Scope.** 02.10c wiring for the six units: shared text (message window, name,
choices, info window, scroll bar), shared input (`crysirror_core::InputFrame`
consumption with the script wait/choice settle) and shared audio
(`crysirror_audio` BGM/SE/voice). Row 12/13/15 of [`SUBSET`](src/system.rs).

**Evidence.** The shared services exist and every image/layer capability is
already bound (`image.rs`/`layout.rs`). 02.10c landed two of the three paths
for the rewritten units: `CHInfoWindow.show/hide` publishes and removes a
shared `Visual::Text` command through `HostServices::submit` (the host routes
it to the shared text/layer services), and `Machine::step` delivers its
`InputFrame` to `ScrollBar`, which turns a primary-button drag into a
scroll-offset event. Audio is still unbound: no rewritten unit submits a
BGM/SE/voice request, and the message window/choices are not part of the
minimal rewrite. The six native unit bodies do not exist in the shipped data
(`SATD-bishop-script-registry`), so the rewrite defines the entrances and must
route them through the shared APIs; a private renderer, mixer or input loop is
not an option (adopt, D6). The wheel axis is missing from the shared frame
(`SATD-bishop-unit-input`).

**Retire when.** A rewritten unit publishes a text run through the shared text
path, consumes an `InputFrame` event into a script wait, and submits a
BGM/SE/voice request through `crysirror_audio`, with each path anchored by a
test. The text run is anchored
(`bishop_rewritten_units_reach_title_frame`); the input path only reaches a
scroll-offset event, not a script wait, and the audio path and the
wait/choice settle are not anchored.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | 02.10b registered the shared-binding gap for rows 12/13/15. | Text/input/audio bindings. |
| 2026-12-07 | 02.10c bound the shared text command path (`CHInfoWindow`) and the shared input frame (`ScrollBar` drag) with one fixture anchor. | Audio, the message-window/choice settle and the wheel axis. |

## SATD-bishop-pack-directory — container header remnants and descriptor meanings

**Scope and current location.** [`script::BsxProgram`](src/script.rs) decodes
the container: signature/version, `@0x2C` code offset, `@0x30` code length, the
14 `(offset, size)` descriptors at 0x38, the 2,010-entry label index, the
UTF-16LE name area, the instruction length table and the label mapping
(02.10d). [`script::open_script_pack`](src/script.rs) keeps the 02.4 profile
gate over the same code region.

**Remaining work.** The fields `@0x10` (`0x400`), `@0x14` (`3`), `@0x18`
(`0x56`), `@0x1C` (`1`), `@0x24` (`0`), `@0x28` (`0xA`) and descriptors 2–13
(object index/names, variable/character/message tables) have no assigned
meaning here; the last descriptor's size (`0x2E73E6`) leaves the sample file,
so its span is recorded but not enforced. `0x1D` variants beyond
`v2 ∈ {0,1,2}` and the `0x3E` payload stay under
`SATD-bishop-bsx-semantics`.

**Closure evidence.** A test that resolves a label name to its stream range in
a synthetic container, and the same resolution reproduced on the retail
container read-only with a recorded command and date.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 exposed the scenario stream (`code`) and refused every other profile by name; the stream end is taken from the first directory pair, which measures 1,478,505 bytes on the retail container. | The directory, header-field and name-table meanings above. |
| 2026-12-07 | 02.10d decoded the label index/name area, the instruction lengths and the label mapping; the code base is 0x100 (not 0x400), the header carries 14 descriptors, and the label-name offsets are UTF-16 code units. | The header-field and descriptor meanings above. |

## SATD-bishop-opcodes

**Scope and current location.** [`vm::Record::execute`](src/vm.rs) evaluates
every dispatched value exactly as the design gate froze it (design §02.10.5,
handler tables at 0x753B90/0x753C96/0x753D08 plus the comparison chain):
DEC/INC/NOP/SHLD/SHRD/BSWAP/IDIV/DIV/IMUL/MUL/NEG/NOT, the string family
`0x0D..=0x1B` with the 0xF2/0xF3 REP prefixes, STC/CLC/STD/CLD/CDQ/CMC, the
shifts and rotates `0x22..=0x29`, LOOP, JMP, Jcc `0x2C..=0x3B`, SETcc
`0x3C..=0x4B`, ADC/ADD/SBB/SUB/CMP `0x4C..=0x50`, LEA/MOV `0x51`/`0x52`,
MOVZX/MOVSX/XCHG/XOR/AND/TEST/OR `0x53..=0x59`, PUSH/POP `0x5A`/`0x5B`
(including the `args` byte-1 SEH-chain sub-form), PUSHF/POPF/PUSHSTATE/POPSTATE
`0x5C..=0x5F`, CALLHOST `0x60`, RET/YIELD `0x61`, JECXZ-16/32 `0x65`/`0x66`,
PUSHARG+JMP `0x232` and the inline NATIVECALL `0x231`, over the sixteen-dword
register file (dword 4 is ESP), the `ctx+0x50` EFLAGS word, the `ctx+0x40` SEH
head and the 53-entry accessor table. `0x5B` is dispatched through the
comparison chain's `cmp eax,0x5B; je 0x7576A1` entry (0x753CEA); the earlier
table census missed it. `0x233` has no handler — the chain's `sub eax,0x1CC;
je` covers only `0x232` — so it is not in `DISPATCH` and fails as an unknown
instruction. Every other record still fails by name with its program counter.

**Range grades (design §02.10.1 vocabulary; 02.10a).** The ten `DISPATCH`
ranges are all `已证语义`. `OPCODE_RANGES`, `OPCODE_CATALOG` and
`UNDISPATCHED_GAPS` in [`src/vm.rs`](src/vm.rs) carry the same grading value by
value; `bishop_opcode_catalog_grades_all_dispatch_ranges` pins the catalogue to
`DISPATCH` and tiles the u32 opcode space with the gaps.

| # | Range (values) | Grade | Evidence anchor | ❓ |
|---|---|---|---|---|
| 1 | `0x00–0x39` (58) | 已证语义 | table @0x753B90; handlers 0x753B36/0x753D87..0x756402; round128/130 record 0xCF342F (0x2C ZF test) | `0x00`, `0x06`, `0x07`, `0x08`, `0x2b` |
| 2 | `0x3A` (1) | 已证语义 | chain 0x753B75–0x753B7E → 0x756424 | — |
| 3 | `0x3B–0x4F` (21) | 已证语义 | table @0x753C96; round130 record 0xCC6D77 (ADD mask 0x9F) | — |
| 4 | `0x50` (1) | 已证语义 | 0x757028; round130 record 0xCF33E7 consumed by 0x2CBE | — |
| 5 | `0x51–0x5A` (10) | 已证语义 | table @0x753D08; round130 record 0xCA7967 (XOR mask 0x811A) | `0x52`, `0x55` |
| 6 | `0x5B` (1) | 已证语义 | chain 0x753CEA `cmp eax,0x5B; je 0x7576A1` | — |
| 7 | `0x5C–0x5F` (4) | 已证语义 | 0x757736/0x757751/0x75776C/0x757820; round130 pushfd/popfd | — |
| 8 | `0x60–0x61` (2) | 已证语义 | 0x7578D4/0x757979; round125 target 0x61F764 | `0x61` |
| 9 | `0x65–0x66` (2) | 已证语义 | 0x756193/0x7561B6 | — |
| 10 | `0x231–0x232` (2) | 已证语义 | inline 0x753B4D; 0x757935 (token push 0x757960–0x75796F) | — |

Outside the census: `0x62–0x64`, `0x67–0x230` and `0x233` upward stay
`未解码` (no located handler) and fail as unknown instructions.
The `0x233` row records the comparison-chain evidence: 0x753D5E–0x753D86 tests
`0x61`/`0x65`/`0x66`/`0x232` only (`sub eax,0x1CC` matches just `0x232`), then
the tail `jmp 0x753B36` loops back — the earlier "0x231–0x233 reach an engine
handler" census line is corrected.

**Named open items inside the decoded range** (registered, not guessed):

- `0x00` redispatches in place and has no observed effect model;
- BSWAP with a 16-bit operand returns 0 in the engine (helper 0x7539CC);
- 32-bit IDIV/DIV goes through the signed 64÷64 helpers 0x74D128/0x74D1A4,
  whose sign contract is unresolved;
- a `0x2B` record through a non-immediate slot exits to the host, and the host
  continuation contract is undecoded;
- the `0x55` double-slot write is named XCHG (handler 0x757360); behaviour
  acceptance is pending the two-writer census;
- a `0x61` RET/YIELD returns `slot0.addend + [0x7D98B0]` to the host; the
  continuation contract at that VM-thunk/script address is not decoded, so the
  record is refused with the value it would return;
- a `0x52` record with a non-zero `args` byte 1 loads or stores through the
  x86 VM data segment (helpers 0x752980/0x752984, `fs:[address]`), whose
  segment base is not determined; address 0 aliases the ctx+0x40 SEH head
  (handler 0x757149/0x7571CE), but every other address needs the base, so the
  sub-form is refused by name;
- reloc operand slots are refused until the VM data-segment leaf implements
  the operand path (base cell 0x7D98B0); the call and misc handlers do
  materialise their host pointers with the same base value (`0x5FD000`, see
  `PAYLOAD_BASE` and SATD-bishop-native-calls), but no operand read exists
  there;
- IMUL records with slots 1/2 populated select the handler's two/three-
  operand branches, outside the frozen one-operand catalogue;
- a SHL/SHR/SAR count above the operand width (possible because the handler
  masks to %32) reaches an x86 pre-shift the design table leaves undefined, so
  those records are refused instead of zero-filled.

**Remaining work.** The VM data-segment leaf (reloc operands and the 0x52
`args` byte-1 form) and the host-continuation contracts of `0x61` and the
`0x2B` non-immediate path. The record form is the Enigma protection shell's
statically resident start-up VM (design §02.10.6), not a loader expansion of
`data/bsxx.dat`: the bytecode program's own operand/flow semantics stay under
`SATD-bishop-bsx-semantics`, and a record stream is installed only through
`Machine::with_record_program` (no production boot feeds it).

**Closure evidence.** A synthetic record stream that advances the program
counter through each decoded class; the retail bytecode program is a different
VM (`SATD-bishop-bsx-semantics`) and supplies no record stream.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 added the record decoder, the census dispatch table and pc-carrying refusals; no instruction effect is guessed. | Every opcode effect, the loader expansion and the operand-kind table. |
| 2026-12-07 | 02.11a decoded `0x00..=0x39` from design §02.10.5: arithmetic, string+REP, flag and shift/rotate semantics, sixteen-dword registers, the EFLAGS mask grammar and the 53-entry accessor table; named refusals cover the open items above. | `0x3A..=0x5F`, `0x60`/`0x61`, `0x65`/`0x66`, `0x231`/`0x232`, the reloc base, the 0x2B host exit and the loader expansion. |
| 2026-12-07 | 02.11b decoded `0x3A..=0x5F` (Jcc/SETcc, ADC/ADD/SBB/SUB/CMP, LEA/MOV, MOVZX/MOVSX/XCHG/logic, PUSH/POP with the SEH sub-form, PUSHF/POPF and the state block) and added the missing `0x5B` POP to `DISPATCH`; the `0x52` VM data-segment sub-form is a new named refusal. | `0x60`/`0x61`, `0x65`/`0x66`, `0x231`/`0x232`, the reloc base, the 0x52 VM data segment, the 0x2B host exit and the loader expansion. |
| 2026-12-07 | 02.11c decoded the call and misc range: CALLHOST `0x60` (0x90 target materialisation, slot 1 token push), RET/YIELD `0x61` (value named, continuation refused), JECXZ-16/32 `0x65`/`0x66`, PUSHARG+JMP `0x232` (token push, raw-index jump) and the inline NATIVECALL `0x231` (target + base, args at record+8), and moved `0x233` out of `DISPATCH`. | The 0x61 host continuation, the 0x2B non-immediate exit, native/host target bindings, the reloc/data segment and the loader expansion. |
| 2026-12-07 | 02.10a graded the ten `DISPATCH` ranges (all `已证语义`) and catalogued all 102 values with handler RVA or round evidence; the eight ❓ shapes and the `未解码` gaps are pinned by `OPCODE_RANGES`/`OPCODE_CATALOG`/`UNDISPATCHED_GAPS` and the catalogue test. | The ❓ supplementary evidence (0x00, 0x06, 0x07/0x08, 0x2b, 0x52, 0x55, 0x61), the reloc/data segment, the host/native bindings and the loader expansion. |

## SATD-bishop-bsx-semantics — BSXScript bytecode operand and flow semantics

**Scope.** [`vm::Machine`](src/vm.rs) over [`script::BsxProgram`](src/script.rs):
the `BSXScript 3.3` single-byte-opcode stream (design §02.10.6, 02.10d/02.10e).
The decoder lands the container, the label table/name area, the object and
script-variable symbol tables (descriptors 2/3 and 6/7), the length table
(`0x1D = 4×v2 + v1 + 6`, `0x3E = 5 + 4×n`, the fixed lengths) and the label
mapping; the executor lands the `0x38` marker, the `0x12` mov, the `0x08`
guard, the transfers `0x03` goto / `0x09` call / `0x0A` return / `0x04`
jump (below), and the compact commands `0x1E`/`0x27`/`0x35` under the declared
mapping (below); every other opcode is refused by name with its code offset
and this key.

**Evidence.** The sample decodes 128,338 instructions over 46 opcode values
with 0 unknown and ends exactly at block end 0x169469; the label entries and
the `0x38` identity are 2,010/2,010. The `0x12` operand layout is measured
over all 53,067 instances: destination kind at +6 (2 engine register / 3
script variable / 4 argument register 1..=4), source kind at +12 (0 integer /
1 name reference / 3 variable / 5 true), ids at +8/+14, constant 1 at +7/+13.
The id ranges match the symbol tables exactly — destination/source variables
index 0..=167 against the 168 descriptor 6/7 names (`#day` … `#x_count`), name
references index 0..=18,208 against the 18,209 descriptor 2/3 names — and the
title body references object names (`icon_info_ch4_32`, `place1_event_bar2`)
through the name form. All nine `0x08` sites guard the block up to the label
they name (each block's last instruction ends exactly on that label's marker;
the blocks carry live `0x04`/`0x05`/`0x06` branches, 56 targets in the
`eyecatch` block; no other label entry or branch reaches them, and no `0x0A`
return precedes the target), so the executor enters the block on the normal
path; the engine-owned skip direction is not modelled. The transfer family is
measured over the whole stream: all 103 `0x03` operands and all 5,208 `0x09`
operands are label ids whose entries are `0x38` markers; 1,835 of the 1,924
`0x0A` sites are the last instruction of a label block (`init_variable`, the
first label `opening` calls, ends at 0xb45 exactly before the next label's
marker at 0xb46), and `0x09 0` / `0x09 1` from `opening` (0xf97) return
through those blocks; all 778 `0x04` operands are instruction boundaries (the
opening body's `0x06 0xff0; 0x09 8; 0x04 0xff5` pair is the skip shape). The
call frame's contents are measured: 0x44BD30 (from fetch handler 0x44A139)
stores the post-call pc at `[stack+sp]` and then `CScript+0x1B0` at
`[stack+sp+1]`, and 0x44B230 (from 0x44A14F) pops the label word back into
`+0x1B0` **before** the pc, so the label word follows the caller across every
call; the `0x38` handler 0x44AA76 is the only writer of `+0x1B0` inside a
body, which is why `opening`'s `0x37` at 0x108f sees `opening` after its
0xf97 calls return. The
external BSXScript_Tool names the same forms (`0x03 goto label`, `0x04 jump`,
`0x09 call`, `0x0A return`) for the same 3.0–3.3 signatures. The conditional
`0x05`/`0x06` jumps stay refused: 1,410/1,410 `0x06` sites are immediately
preceded by an 18-byte operator (`0x11` before 1,127, then `0x0D`/`0x10`/`0x0C`/
`0x0E`; e.g. `0x11` at 0xfcf before `0x06 0xff0`) and `0x05` has no site, so
the condition model belongs to the operator family, which is not decoded.

The `0x1E`–`0x32` family is the **compact engine-command family**, not the
record VM's flag/flow family: this stream's `0x1D` is display-message with
`4×v2+v1+6` operands (37,000 sites) while record `0x1D` at handler 0x754E46 is
CLC; this stream's `0x12` is the typed mov above while record `0x12` is the
string-op handler 0x754950. Every command site is immediately preceded by an
exact contiguous run `arg1..argN` of `0x12` argument-register writes with a
fixed arity per opcode (1: `0x2D`–`0x31`, `0x37`; 2: `0x1E`, `0x21`, `0x22`,
`0x26`, `0x27`, `0x2C`, `0x32`, `0x35`, `0x3F`; 3: `0x23`, `0x28`; 4: `0x1F`,
`0x2A`, `0x2B`; `0x39`/`0x40`/`0x41` have no site). The argument values are
engine resources — BGM (`0x2C` = `bgm04`), SE (`0x2E` = `se09232`), voice
(`0x30` = `03_03999_008`), scene/animation (`0x1E` = `black`, `bg01001ab`) and
expression strings (`0x37` = `is animeted #result , 1`) — so the family is a
statement language over a command table that is not in the readable image
(`BSXScript` ASCII/UTF-16, `bsxx`, the length table and the header field
constants all have 0 hits in `kkmp.final.bin`; the record VM's dispatcher
0x753B36 and tables 0x753B90/0x753C96/0x753D08 are a different opcode space).
The payload shapes stay as measured: `0x34`'s u32 is `0xFFFFFFFF` in all 43
occurrences; `0x36`'s u32 is a label-range value (0x745–0x7D7, 82 occurrences)
plus one `0xFFFFFFFF`; `0x33` is op + three u32. The remaining operator
effects (`0x0C`–`0x11`/`0x13`–`0x19`/`0x3A`–`0x3C`), `0x1A`–`0x1C`/`0x3D`, the
command table, the payload meanings, the conditional jumps and the
`0x00`–`0x02`/`0x0B`/`0x07`/`0x39` forms are not recovered: the compact
interpreter and its command table are not in the readable image (suspected
PlayDRM dark zone 0x852000–0xAF2000, ❓), and the Enigma record VM's 102-value
catalogue is a different VM (design §02.10.6) that supplies none of these
semantics. The 12-byte family's *operand field* is measured (`0x12`
destination field: kind 3 / width 1 / ids inside the 168-entry variable table at
all 219 sites; `SATD-bishop-game-scene`) while its effect is not, and `0x1D`
alone has both measured operands and a measured text source, so it executes.

**Declared mapping (`0x1E`/`0x27`/`0x35`).** Three commands execute under an
adapter decision, labelled as such in the VM module and pinned by tests, never
presented as observed engine effects. What the sample fixes: `0x1E` arg1 is a
descriptor 2/3 name at every one of 5,177 sites and arg2 an integer (`16`
×2,106, `1` ×1,879, `2` ×1,036, `11`/`17` …); `0x27`/`0x35` stage integer
pairs (`(1,5)` ×5,153, `(0,0)` ×1,513, `(1,3)` ×364, `(25,3)` ×355; `0x35`:
`(1,0)` ×13 all in `*_replay_begin`, `(0,5)` ×7, `(2,1)` ×7, `(0,150)` ×1 in
`boot`); the retail `boot` body is `0x1e(black,1) 0x27(1,5)
0x1e(warning,1) 0x27(26,20) 0x35(0,150) 0x1e(black,1) 0x27(1,10)` and
`boot_end` repeats `0x1e(black,1) 0x27(0,0)`; `black` resolves to
`eyecatch_black.txt` (fps 29.97, frames 0–150, opacity 0→100), whose 150 is
the boot body's `0x35` frame count. The declared reading: `0x1E` starts the
named object's mounted keyframe track at its first frame (an object without a
track plays no keyframes — 18,209 object names against 15 documents, a
measured state, not an error), and `0x27`/`0x35` wait their second argument in
frames of the active track's clock (the machine frame constant when none
plays). [`vm::EyecatchPlayback`](src/vm.rs) exposes the per-frame
`opacity`/`pos` samples through [`image::EyecatchTimeline`](src/image.rs);
`Machine::mount_eyecatch` is the seam because nothing in the readable program
names a `define.bsa` mount. What stays undeclared: what the leading integers
select, why two wait opcodes exist, and how the samples reach a screen (the
shared `Visual` enum has no solid/alpha rectangle, so nothing is fabricated).
`0x37` (26 sites, one name argument, the entry-body tail) has no decoded
effect. The four engine-entry-body sites (`title`@0xf47, `opening`@0x118f,
`staffroll`@0x2555, `map_main`@0x514a) hand off to the adapter scene manager
under the declared rewrite (`SATD-bishop-entry-rewrite`); the other 22 sites
(expression strings inside `eyecatch_*` blocks) stay the named stop.

**Retire when.** The compact command table and the operator result model are
proven from the interpreter (or a licensed run), the declared
`0x1E`/`0x27`/`0x35` mapping is either confirmed or replaced by the interpreter's
command table, and each named refusal becomes an evaluated effect with a
fixture anchor.

## SATD-bishop-entry-rewrite — declared 0x37 entry-body handoff and scene manager

**Scope.** [`entry`](src/entry.rs) (`EntryKind`, `EntryHandoff`,
`SceneManager`) and the `0x37` seam in [`vm::Machine`](src/vm.rs)
(`exec_entry_handoff`, `take_entry_handoff`, `suspended`,
`advance_past_handoff`).

**Evidence and the declared mapping.** The `0x37` effect is readable at the
dispatch level: fetch handler 0x44AA64 increments `[script+8]` by one and
returns `0x37`, and the host command 28 (0x40E489) reads the staged `arg1`
(the descriptor 2/3 name id), tries to activate a loaded scene through
0x418C10, and otherwise resolves the name string through 0x403EA0 and calls
the `CBSXCoreBasic` named dispatcher (vtable+0xEC, 0x40F8F0), whose readable
table registers `title`, `staffroll` and `custom map` (`title` →
0x417680). Four of the 26 sites are the last instruction of an engine-entry
body (`title`@0xf47, `opening`@0x118f, `staffroll`@0x2555, `map_main`@0x514a,
§02.10.7 site table), and they hand off to the adapter-owned scene manager
under an owner ruling (2026-12-08, design §02.10.8). **The scene manager is a
declared rewrite, not a restoration**: the scene key is the *staged name
operand* (the same value command 28 reads), the containing label is used only
to refuse a mis-staged name inside one of the four entry bodies, and nothing
here claims the retail engine would route these labels this way.
`title` suspends the machine at the site (the next instruction belongs to the
`opening` body); `opening` records a named skip of `data/movie/op.mpg` and
resumes at its own measured continuation (its body continues with `0x03 goto
prologue(17)`); `staffroll` and `map_main` record a named `Open` and never
resume (their scenes are not in the minimal rewrite). The other 22 sites keep
the `SATD-bishop-bsx-semantics` named refusal. The 02.10f negative anchor's fixture moves to a non-entry site
in the 02.10g anchor (`bishop_entry_bodies_hand_off_by_label` pins both
sides); the two historical evidence tests keep their strings
(`title:0xf47:0x37`) and only their assertion moved from "0x37 refused" to
"0x37 handoff".

**Open.** The retail engine's own entry selection at boot (which code path
picks `title`/`opening`) stays undecoded, the named dispatcher's scene bodies
beyond its table are unread, and the scene state machine
(Boot→Title→Game/Blocked) is the adapter's own: no cross-scene behaviour is
claimed. When a licensed run or a PlayDRM unpack makes the entry functions
readable, the rewrite gives way to the original bodies (design §02.10.4
priority unchanged).

**Retire when.** The engine-entry start functions or the named dispatcher's
scene bodies are recovered, the handoff becomes an observed mapping, and the
entry bodies execute natively.

## SATD-bishop-title-scene — rewritten title menu and game entry

**Scope.** [`title_scene`](src/title_scene.rs): the six-item title menu, its
drawing/input, and the Game-scene start (`SceneManager::start_game`,
`note_game_stop` in [`entry`](src/entry.rs)), plus the title-body measurement
that decides the delivery's mode
([`script::BsxProgram::label_body`](src/script.rs),
[`entry::SceneManager::title_body`](src/entry.rs)).

**Evidence and the declared rewrite.** The retail title UI's layout, order,
wording, input and behaviour are in the unreadable engine (design §02.10.8:
the title/opening start functions are not locatable in readable code
sections), so **the title scene is rewritten — not a restoration**. The `title`
body is measured (label 4, code 0xefa–0xf48: the marker, the three variable
resets `#museum_cg_rate`/`#museum_st_rate` ← 0 and `#day` ← −1, the `title` name
stage and the `0x37`) and carries no `0x33` select option, no `0x34` select end
and no `0x1d` line, so no title item is script-provided; the 86 `0x33` sites of
the program all sit in 43 story `*_select` bodies and the 2,010-entry label
table names no `config`/`save`/`backlog`/`auto`/`skip`/`menu` label. That
measurement is what makes this menu the **documented fallback**, and a title
body that did carry a `0x33`/`0x1d` site stops by name at the handoff instead of
being drawn over (⊘ silent mask). What the
shipped data supports: the six `system/title/title_menu_*.bsg` entries are in
the `Graphics.bsa` index in the menu's order (10,894–14,923 B each; the
`define.bsa` 37 entries are layout/anim/eyecatch text with no images, so the
title background is not sourced there); the background
`system/title/title_base.bsg` is a 1,597,080 B `BSS-Graphics` document; the
`bsxx.dat` text pool (37,086 strings) has zero exact matches for the six
captions, so the captions are the adapter's own string table (中文直书, the 09
overlay seam) and not script text; `title_hit.bsg` hit semantics are not
established ⚠️, so the pointer is not consumed and the button bitmaps are
item-set evidence only. The native key table beyond `boot.lua`'s
`KEY_A=0x41`/`KEY_B=0x42`/`KEY_WU=0x3c`/`KEY_WD=0x3e` is unreadable, so the
input mapping (`buttons::{UP, DOWN, ENTER, ESCAPE}`) is the adapter's own.
The Game scene starts by resuming the script at the `title` handoff's recorded
continuation (0xf48, the `opening` body) — the pc the engine's own command 28
receives — and that body then runs `black`/its `0x37 op` movie skip and
`0x03 goto prologue`; `prologue` = two `0x09` calls to blocks of `0x12`+`0x0A`
and `0x03 goto main`, so the title confirm reaches the game flow through the measured
commands. A VM stop in `Game` becomes `Scene::Blocked { message }` (drawn
through the shared text surface, recorded in `diagnostics`; the session stays
alive, ⊘ kill and ⊘ silence); missing/undecodable title assets are decorative
diagnostics and the text menu continues (⊘ silent empty panel). `Graphics.bsa`
is read through the whole-file `FileSystem::read` (the shared file seam
exposes no ranged reader to adapters) once per title prepare.

**Open.** The layout/order/wording/behaviour are the rewrite's own; no retail
screenshot comparison is a valid restoration measure (owner ruling
2026-12-08, option (b)). 读取 is implemented against the adapter's rewritten
save store (design §02.10.10, `SATD-bishop-save`); configuration, museum,
opening movie and quit stay named unreachable in the menu, each naming the
measured absence (no `config` label, museum counters only, `op.mpg` unmapped,
host-owned close). Cross-scene
gameplay is not claimed: `main`'s `0x1B`@0x121c is the Game scene's first named
stop (`SATD-bishop-bsx-semantics`), and the first display line is the declared
game-text start of `SATD-bishop-game-scene`, not a flow the retail engine was
observed to take.

**Retire when.** A licensed run or a PlayDRM unpack makes the retail title
scene readable and executable, at which point the rewrite gives way to the
original bodies (design §02.10.4 priority unchanged).

## SATD-bishop-game-scene — the 0x1b measurement and the declared game text

**Scope.** [`script::BsxProgram::message`/`message_operands`/
`first_message_site`/`unary_operand`](src/script.rs),
[`vm::Machine::exec_message`/`begin_declared_game_text`](src/vm.rs),
[`entry::SceneManager::begin_game_text`](src/entry.rs) and the `Blocked` tick in
[`adapter::BishopVm`](src/adapter.rs).

**The `0x1B` wall and what it measures.** `prologue` runs `init_variable` and
`init_position` natively and then `0x03 goto main(18)`; `main`'s first
instruction is the 12-byte unary `0x1B` at code offset 0x111c (file 0x121c), so
the Game scene stopped there by name. Read-only census of `data/bsxx.dat`
(4,573,162 B, SHA-256 `2693ce50…`): the 12-byte family (`0x1A`–`0x1C`, `0x3D`)
carries the `0x12` destination field — kind at +6 (**3**, the script-variable
kind, at all 219 sites), width byte at +7 (**1** at all sites) and the id `u32`
at +8 (always inside the 168-entry descriptor 6/7 table) — and the sample has
218 × `0x1B`, 1 × `0x1C`, 0 × `0x1A`/`0x3D`; the 22 distinct variables it names
are `#place*.number`, `#place*.information`, `#*.pts`, `#idea`, `#time`,
`#day`, `#count_*`. **No RVA exists to cite for the effect**: the BSXScript
interpreter is not in the readable image (design §02.10.6: `BSXScript`,
`bsxx`, the length table and the header constants all have 0 hits in the
dumped image; the only readable dispatcher 0x753B36 belongs to the Enigma
record VM), so the form keeps the `SATD-bishop-bsx-semantics` named stop and
the refusal now names the measured operand. A pinned offset is checked on the
sample: `main` 0x1117 → `0x1B` 0x111c → `0x11 #time = 1` 0x1128 → `0x06`
0x113a. `0x1D`'s operands and text source *are* measured, so the machine
executes that one.

**The declared game text.** The prologue label's own body carries no `0x1D`
(measured), and the `morning`/`map`/`night` selection is the undecoded 18-byte
operator family, so before 02.10.9 no retail flow from `prologue` reached a
line. The Game-scene execution table (`SATD-bishop-game-execution`) now carries
that flow to the story text; this declared start stays the `Blocked` leg's
entry. **This is a
declared rewrite, not an observed engine behaviour** (owner ruling 2026-12-08
"扩重写" extended to the Game scene): confirming the visible `Blocked` stop
starts the text at the program's **first display-message instruction in code
order** — a measured anchor, retail pc 0x37b35 inside `L00_001_replay_begin`
(label entry 0x37a9c), `bishop:bsxx.dat#msg:0`, speaker index present. The line
is published as the shared `Visual::Text` (`simple-horizontal-v1`,
`MESSAGE_VISUAL_ID`) with the container's own UTF-16LE text, the machine waits,
and confirm/space/direction/cancel advance it (the native key table beyond
`boot.lua`'s four constants is unreadable, so the mapping is the adapter's own).
An unknown variant, an index outside the 37,086-entry pool, a body that leaves
the block or is not NUL-terminated/UTF-16LE, and a second text start all fail by
name; ⊘ blank line, ⊘ fabricated caption, ⊘ silent flow guess.

**Open.** The compact command effects and the retail scene selection stay
unrecovered; the first line is a declared start, not the retail one, and the
following lines are whatever the program's own instruction order puts next
(`L00_001_replay_begin` carries 938 `0x1D` sites) until an unread form stops
the machine visibly. Under the Game-scene execution policy the runtime
semantics carry the flow to `L07_001`/`L02_000` text (that key's gate), which
is still not the retail selection.

**Retire when.** The interpreter (or a licensed run) fixes the `0x1B` and
operator semantics and the scene selection; the declared start then gives way to
the executed flow and this key closes.

## SATD-bishop-game-execution — the Game-scene execution table

**Scope.** [`vm::Machine::begin_game_execution`/`exec_game_step`/
`exec_game_compare`/`exec_game_binary`/`exec_game_unary`/`exec_game_jump`/
`exec_game_record`/`operator_operand`/`divide`](src/vm.rs),
[`entry::SceneManager::start_game`](src/entry.rs) and the
`game_execution`/`game_execution_notes` diagnostics in
[`adapter::BishopVm`](src/adapter.rs).

**The runtime evidence (2026-12-09, design §02.10.9.6).** One lldb attach to
the Wine (Rosetta) run dumped the whole 32-bit address space (807 regions,
159 MB). The decrypted interpreter is `CScript::Fetch` at VA 0x44A090
(RVA 0x4A090), its opcode table at 0x44AB14 (0x42 entries). The operator
effects are instruction-level:

| Form | Runtime evidence | Semantics |
| --- | --- | --- |
| 18-byte layout | `+0 u16 op`, `+2 u32 destTemp`, `+6 u16 kind1`, `+8 u32 v1`, `+0xC u16 kind2`, `+0xE u32 v2`; kinds 0x100 immediate / 0x102 engine / 0x103 script variable / 0x104 local stack / 0x105 temp (3 dwords at `[obj+0x20]`) / 0x106 double | result to `temp[destTemp]` |
| `0x0C`–`0x11` | opcode table 0x44AC98 → `setg`/`setl`/`setge`/`setle`/`setne`/`sete` at 0x44A264..0x44A2CB | `>` `<` `>=` `<=` `!=` `==` (the 02.10.9 definition had `0x0C`=≥, `0x0D`=>, `0x0E`=≤ and no `0x0F`: all four wrong/absent) |
| `0x13`–`0x19`/`0x3A`–`0x3C` | same table, 0x44A2D0..0x44A354 | or/and/add/sub/imul/idiv quotient/idiv remainder/xor/shl/sar; shifts use `cl & 31`; `idiv` faults #DE on zero and on `i32::MIN / -1` (the 02.10.9 definition recorded them as no-ops: wrong) |
| `0x1B`/`0x1C` | handler 0x44A513: `cmp byte [edi], 0x1b` / `add [cell], ecx` at 0x44A559, mirror to `temp[dest]` | `++var` / `--var` with 32-bit wrapping (0x1B was already +1; 0x1C was a refusal) |
| `0x1A`/`0x3D` | 0x44A451 (kind table 0x44ACFC) / 0x44A5BE (0x44AD2C) | `temp[d] = -a` / `~a`; no sample site |
| `0x05`/`0x06` | 0x44A10C/0x44A11A | branch on `temp[0] != 0` / `== 0`; the jump does not consume the cell |
| `0x12` source kind 5 | mov handler 0x44A359 reading `[temp+id*4]` at 0x44A3FB | the temp file, **not** a boolean constant: all 215 sites read temp 1 right after the arithmetic site that writes it (the 02.10.9 "true" reading is superseded) |

**What still yields to the declaration.** The compact commands
(`0x1F`–`0x26`/`0x28`–`0x32`/`0x3F`–`0x41`) are recovered only at the
opcode→vtable level (command dispatch 0x40F4E0 with the byte index 0x40F570;
the runtime carries no per-command name table), so they stay recorded no-ops
under the existing declaration. The `0x00`–`0x02`/`0x0B` control bytes, the
replay/list payloads (`0x36`/`0x3E`) and `0x39` keep their named refusal; the
select family (`0x33`/`0x34`) moved out of this set on 2026-12-10
(`SATD-bishop-select-family`).

**Policy boundary.** The switch is booted-only and idempotent; Boot, Title and
every strict VM test keep the `SATD-bishop-bsx-semantics` stop. Each executed
definition records one note per site. The script-variable file starts from
the measured engine state (cell 0 `#day` `-1`, every other cell `0`;
`SATD-bishop-variable-init`), so a variable the program never writes reads as
`0`; an unset temp cell, a null variable a restored session carries, and a
non-integer variable are refused by name (⊘ unset read as zero), and the
native `idiv` #DE cases are refused by name instead of inventing a value.
The schema-1 save's `condition` field carries `temp[0]`'s predicate; every
stop a save can be taken at refuses before consuming an operand, so the exact
cell value is not needed across a restore.

**Evidence.** Read-only gate `bishop_retail_game_flow_crosses_a_scene`
(`BISHOP_CENSUS_GAME`, 2026-12-09, re-run 2026-12-10 after the select-family
and variable-init landing): from the retail boot handoff the flow runs `main` →
`morning` → `L07_001`'s seven pool lines (36939–36945) → `L02_000`'s first
line (offset 8808), 8 lines and 441 notes
(`retail_game_flow=lines:8 notes:441 stop:<none>`); the 6,000-step
continuation reaches no named stop and no halt. The 2026-12-09 record stopped
one step after the crossing at
`pc 0x1b05: comparison 0x0c operand 1 reads script variable 163 `#idea` before any executed instruction wrote it`;
the measured variable-file start (`#idea = 0`) turns that comparison into
`0 > 0 -> temp[0] = 0` and the flow continues. The 02.10.9 definition crossed
to `L01_022` (6210) under its direction table (`0x0D` = `>`); the runtime
`0x0D` = `<` selects a different branch, and the seven `L07_001` lines now
lead to `L02_000`. Synthetic anchors:
`bishop_game_execution_advances_the_main_loop`,
`bishop_game_execution_defines_unread_operators`,
`bishop_game_execution_true_jump_consumes_the_condition`,
`bishop_game_execution_comparisons_follow_the_runtime_directions`,
`bishop_game_execution_steps_up_and_down`,
`bishop_game_execution_arithmetic_writes_the_temp_file`,
`bishop_game_execution_unary_value_forms`,
`bishop_game_execution_division_edges_fail_by_name`,
`bishop_game_execution_variable_file_starts_from_the_measured_state`,
`bishop_game_execution_select_menu_branches`,
`bishop_game_execution_unknown_operator_fails_by_name`.

**Open.** The compact command effects (beyond the opcode→vtable level) and the
retail scene selection stay unrecovered; the executed flow now runs past the
`L02_000` crossing until the 6,000-step probe ends without a named stop, so the
next stop has to be measured, not predicted.

**Retire when.** The command table's per-command names/effects (or a licensed
run) close the remaining rows; the anchors do not change.

## SATD-bishop-select-family — the 0x33/0x34 select family

**Scope.** [`vm::Machine::exec_select_option`/`exec_select_end`/
`advance_choice`/`write_selection`/`submit_choice_menu`](src/vm.rs), the
`ChoiceOption`/`choices`/`choice_wait`/`choice_focus` surface and
[`script::BsxVariableAlias`/`BsxProgram::alias`](src/script.rs).

**The sample record (2026-12-10, linear decode of `[0x100, 0x169469)`).**
128,338 instructions over 46 opcodes; `0x33` ×86 and `0x34` ×43. Every `0x33`
is `op + three u32` (13 bytes: slot at +1, value at +5, message at +9) and is
preceded by the two staged `0x12` movs — destination kind 4, ids 1 then 2,
sources integer 0 — with `arg1 = -2` and `arg2 = the value operand` at 86/86
sites; the values are `{1, 2}` and the slots run 0..85 in stream order. Every
`0x34` carries the `0xFFFFFFFF` operand at 43/43 sites.

**The runtime wiring.** `0x33` handler 0x44A680 reads the staged `arg1`/`arg2`
beside the three operands into a 24-byte record and queues it at script+0x194.
`0x34` handler 0x44A9FF stores its operand at script+0x1AC and runs the choice
handler (host command 25, 0x40F21F), whose write-back (0x44B2F0 record match,
store at 0x44B404/0x44B41D) writes the picked record's value through the
container alias table to API variable id 1000; the sample's table resolves
1000 → kind 0x103, script variable 4 (`#select_type`), which the caller
compares right after the call.

**What the machine does.** Under the Game-scene execution policy only, `0x33`
records the option (the staged pair must match the measured shape; a site
without it is refused by the handler precondition with
`SATD-bishop-bsx-semantics`) and `0x34` surfaces the menu and waits
(`WaitUntil` one frame). Directions move the highlight, a confirm writes the
picked value into the aliased script variable, removes `SELECT_VISUAL_ID` and
resumes after `0x34`; the caller's own comparison then selects its arm. The
menu rows are the adapter's declared layout (stacked text above the message
area), not the retail window. A save cannot be taken while the menu waits —
the schema carries no options (`SATD-bishop-save`).

**Evidence.** Synthetic anchor `bishop_game_execution_select_menu_branches`
(option registration, the hold on `0x33` shape and `0x34` sentinel, focus
movement, both picks, the `#select_type == 1` arms, the save refusal, the
visual lifecycle). The retail flow (`bishop_retail_game_flow_crosses_a_scene`)
runs past the `L02_000` crossing with the family in the executed table.

**Open.** The native menu presentation (window, row geometry, captions inside
the window) is not recovered; the option captions ride the message pool and
the 09.4 key face (`bishop:bsxx.dat#msg:<index>`).

**Retire when.** A licensed run or a dump of the menu window pins the
presentation; the write-back path is already at the instruction level.

## SATD-bishop-variable-init — the script-variable file's initial state

**Scope.** [`vm::initial_variables`](src/vm.rs) and every
`Machine::script` store creation.

**Evidence.** The runtime dump of the title state (`image.run1.bin` companion
regions, 02.10) reads the 168-dword CScript variable array (0x3F82EA8) as
`-1, 0, 0, …`: cell 0 (`#day`) carries the new-game sentinel `-1`, every other
cell `0`. The program corroborates the zero half: its `init_variable` body
deliberately leaves eight variables untouched (including `#idea`, which only
ever steps with `0x1B`), so the engine must define those cells before the
first read. The dump does not say whether the `-1` attaches to cell 0 or to
the name `#day`; the adapter starts cell 0 at `-1` (the descriptor 6/7 table
carries 167 `#` names and one `@` name).

**What the machine does.** `Machine::enter`/the boot path create the variable
store from that file, so a variable no executed instruction wrote reads as `0`
(cell 0 as `-1`) and a comparison over it runs. Temp cells and
argument/engine registers keep their named refusals; a null variable a
restored session carries and any non-integer value are refused by name rather
than read as zero.

**Anchor.** `bishop_game_execution_variable_file_starts_from_the_measured_state`
(the initial `-1/0/0`, the `#time == 1` comparison, the `0x1B` step, the taken
`#day == -1` branch, one note per site). The gated retail flow's 2026-12-09
`#idea` unset stop disappears under this state (`SATD-bishop-game-execution`).

**Open.** The `-1` owner (cell vs name) and any per-scene reinitialization are
unpinned; a licensed run settles both.

**Retire when.** A licensed run or a deeper dump pins the sentinel owner and
the reinitialization points.

## SATD-bishop-native-calls

**Scope and current location.** [`vm::Record::execute`](src/vm.rs) decodes
both native-call forms: op 0x231 (`target = [rec+4] + [0x7D98AC]`, `args =
record+8`, the return value becomes the next program-table index) and op 0x60
(`slot0.kind = 0x90`, `target = slot0.addend + [0x7D98B0]`; slot 1's value
plus the same base is pushed as the continuation token). Both base cells hold
`0x5FD000` in the dumped image, and the 02.8 round125 VMCALL probe confirmed
the materialisation at run time (`0x00022764 + 0x005FD000 = 0x0061F764`,
token `0x69C95E + 0x5FD000 = 0xC9995E`), so the materialised targets are
exact engine VAs (module RVA = VA − 0x400000). The record then fails by name
with the target, because no host/native procedure is bound; the 580 distinct
targets the census enumerated are engine image addresses, not adapter
bindings.

**Remaining work.** Map the denoted native procedures onto `system::call_native`
entries (02.10b wires the machine→`system::API` seam) and bind the dynamic
form (slot kinds 0x8C/0x8D, 53 of 3,382 records) through the variable store.
The binding table must name procedures (the `native:<rva>` ids), not
addresses, so a relinked or rebased image still maps.

**Closure evidence.** Each bound target reaches a listed `system::API` entry in a
test, and an unlisted one still fails by name.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 decoded both call forms and refused them with target and pc. | Binding every target, including the dynamic form, to the 02.5 inventory. |
| 2026-12-07 | 02.11c materialised the CALLHOST target/token and the NATIVECALL target with the payload base (0x7D98B0 / 0x7D98AC = 0x5FD000) and froze the refusal texts on the computed values; the CALLHOST argument push now executes before the host exit. | Binding every target, the dynamic 0x8C/0x8D form and the 0x61 host continuation. |

## SATD-bishop-script-registry

**Scope and current location.** [`vm::Bridge`](src/vm.rs) and
[`units`](src/units/mod.rs) dispatch the boot script's `LoadExScript` binding.
The retail `boot.lua` requests `ScrollBar`, `CHInfoWindow`, `territory`,
`training`, `day_result` and `check_achievement`; none of those unit bodies
exist in the shipped `data/` (no entry in any `.bsa`, no occurrence in
`data/bsxx.dat` in ASCII or UTF-16LE), so only the engine's own registry could
supply them and the packed engine never exposes it. The six names are matched
verbatim (capital `B` in `ScrollBar`); the native bodies remain unrecovered.

**Landed shape (02.10c).** The binding no longer refuses every unit: each of
the six names loads the rewritten module from [`src/units`](src/units/mod.rs)
into the machine registry and returns its entry table (a shared-VM Lua table
of host functions with a metatable `__index` that fails by name). A second
load is idempotent (same table, same state) because `Machine::boot` only flags
`booted` on success, so a re-run of `boot.lua` after a mid-boot failure must
not be poisoned by its own earlier `LoadExScript` calls. An unknown unit name
fails naming the request and the six names. The retail-native unit bodies are
still absent; the rewrite is design §02.10.3's own contract, not a recovery.

**Remaining work.** The original native unit bodies (engine image, an
undiscovered container, or a run-time injection) so the retail entry interface
can replace the rewritten one and the per-unit open entries
(`SATD-bishop-unit-entries`) can be served. Until then the rewrite defines the
entry surface.

**Closure evidence.** A boot of `data/embed.bsa` that reaches the end of
`boot.lua` with all six units loaded, plus the same through the normal entry
point: the first half is now pinned by
`bishop_rewritten_units_reach_title_frame` on the synthetic fixture (the
retail `data/bsxx.dat` program's operand semantics stay undecoded,
`SATD-bishop-bsx-semantics`); the retail `data/embed.bsa` boot and the entry
tables' native equivalents stay open.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 ran the retail `boot.lua` on the shared Lua VM: the script reaches line 30 and fails on `LoadExScript( "ScrollBar" )` with the unit named. | Unit bodies and the registry that owns them. |
| 2026-12-07 | 02.10c rewrote the six units and their registry: verbatim names, idempotent second load, entry tables with a named unknown-entry fallback, and the two fixture anchors. | The original native bodies, the four all-`Open` unit entry tables and the shared-binding gaps. |

## SATD-bishop-unit-entries — rewritten unit entry surface

**Scope.** [`units`](src/units/mod.rs): the declared entry tables of the six
rewritten units and their unknown/Open-entry refusals.

**Evidence.** The retail bodies are gone (`SATD-bishop-script-registry`), so
the entry shape is the adapter's minimal contract from design §02.10.3:
`ScrollBar` (`show`, `place`, `set_range`, `scroll`, `offset`) and
`CHInfoWindow` (`show`, `hide`) are `Implemented`; `territory` (`enter`,
`select`), `training` (`open`, `select`), `day_result` (`show`) and
`check_achievement` (`check`) declare `Open` entries only, because the minimal
path never reaches them and their variable source
(`SATD-bishop-variable-store`) and panel geometry are undecoded. An unknown
entry name is refused through the table's `__index` with the unit, the entry
and the declared names; a declared `Open` entry is refused with its purpose.
Nothing returns nil, an empty table or a blank panel. The interface itself is
provisional: the design row marks the responsibilities as tentative until the
bytecode arrival set and the engine's entry-selection rule are decoded
(`SATD-bishop-subset-arrival`).

**Retire when.** The original bodies or the record-level arrival set fix the
real entry names and signatures, and every declared entry is either served by
a shared capability or proven absent from the minimal path.

## SATD-bishop-unit-parameters — rewritten unit arguments and text decoding

**Scope.** [`units`](src/units/mod.rs) argument parsing and
[`ch_info_window::decode_utf16le`](src/units/ch_info_window.rs).

**Evidence.** No retail call sites of the unit entries survive, so argument
shapes are the declaration's own: `ScrollBar` takes integers/booleans, the
info window takes the engine's UTF-16LE text bytes plus a millisecond
duration. A wrong count or type, a negative duration, a non-positive track
extent, an odd UTF-16LE byte count, an unpaired surrogate or an empty body is
refused by name before any state changes or any shared command is submitted
(the info window is not shown, ⊘ silent empty window). Lua number coercions
(`Value::as_i64`, integral floats) follow the shared VM's own rule. The
published `TextRun.font` is empty because no font asset is mounted: font
resolution stays with the host text service, and the retail font choice is
unproven.

**Retire when.** The original bodies or a licensed observation fix the entry
signatures and the text encoding contract, and the refusals can be replaced by
the proven conversions.

## SATD-bishop-unit-input — pointer and wheel input for the rewritten units

**Scope.** [`units::scroll_bar::ScrollBar::tick`](src/units/scroll_bar.rs) and
the `InputFrame` consumption in [`vm::Machine::step`](src/vm.rs).

**Evidence.** The design row asks for drag **and wheel** paging, but the
shared `crysirror_core::service::InputFrame` carries `buttons_down`,
`buttons_pressed`, `pointer_x`, `pointer_y` only — there is no wheel axis.
The rewrite consumes a primary-button drag inside the placed track (integer
height ratio onto the range) into a scroll-offset event; wheel paging is not
modelled rather than faked from key repeats. A unit never builds a private
event loop or a second input queue.

**Retire when.** The shared input frame grows a wheel axis (or an ADR 0105
decision places one elsewhere), the scroll bar consumes it, and the path is
anchored by a test.

## SATD-bishop-save

**Scope and current location.** [`vm::Bridge`](src/vm.rs) dispatches the boot
script's `OutputData`/`InputData` bindings; the adapter runs the script's own
`StoreCommonData`/`RestoreCommonData` helpers and applies their requests at the
tick boundary ([`adapter::BishopVm::save_session`/`load_session`](src/adapter.rs),
[`save`](src/save.rs)). That store is the adapter's own
**rewritten save — not a restoration** (design §02.10.10). The native save container
(`save/common.dat`, `save/no000`…`no026`) stays unopened: its body layout is
not established (`SATD-bishop-save-body`), and the rewritten save writes a
different path (`bishop/rewrite/no###` on the client Save mount), never
`save/no###`.

**What is implemented.** Each binding records one request (first argument =
slot, integer or decimal string 0–26; the helper's `_out`/`_in` handle is
defined as that slot; second = the script's data table, recorded and not
interpreted). A schema-1 `SessionSnapshot`
(`magic "BSXSAVE1" | schema | payload length | FNV-1a 32 | JSON`) carries the
descriptor 6/7 variable table (validated against the loaded program's count),
argument/engine registers, return stack, the temp[0] condition, Game execution
switch, started-text flag, displayed `0x1d` line, pc, current label and title
cursor. Writes go through `ClientStorage::write_atomic`; reads validate the
whole envelope, the variable count, every instruction boundary and the label
id/name pair before touching live state, and fail by name otherwise. Only the
Game scene is savable; the title 读取 item lists the first slot, confirms into
Game and shows a named diagnostic when the save is absent, corrupt or
unreadable.

**Remaining work.** The **native** container only: recover the field layout and
the two native stream shapes, then design §02.10.10.4 gives the native files
priority. The 32-byte ASCII hex prefix is a title constant, not a body hash.

**Closure evidence.** A native save written and read by the original engine,
field-level validated; the rewritten save's own evidence is the five
`bishop_rewritten_save_*`/`bishop_title_load_item_*` anchors in
`docs/validation/bishop.md`.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 refused both bindings by name instead of writing a partial file. | The container format, both bindings and the commit path. |
| 2026-12-09 | Owner ruling: the rewritten save (design §02.10.10) landed over the Game session — schema-1 `SessionSnapshot` under `bishop/rewrite/no###`, title 读取 enabled, bindings mapped to the store. Not a restoration of the native stream. | The native container's field layout and stream shapes (`SATD-bishop-save-body`). |


## SATD-bishop-snapshot — no state serialisation

**Scope.** [`adapter::BishopVm::snapshot`](src/adapter.rs) and `restore`: both
refuse by name.

**Evidence.** The machine's script state lives in the shared
`crysirror_lua::Lua` arenas (tables, functions, cells, threads, the global
table) and the shared VM exposes no serialisation of them. A snapshot built from
the machine's own fields (`pc`, the `LoadExScript` chain, the boot flags) would
restore a session that has lost its script state, which is a save file that
silently drops the game; the refusal is the honest shape until the shared VM
grows that capability or an ADR 0105 decision places it elsewhere.

**Retire when.** The shared Lua VM serialises and restores its arenas with a
schema tag, and a session restored from bytes reaches the same diagnostics as a
fresh boot.

## SATD-bishop-layout — panels and keyframe animations

**Scope.** [`src/layout.rs`](src/layout.rs): the `.layout` documents and the
`*_anim_sc.txt` playlists are parsed; the `.layout` parser refuses
`eyecatch_*.txt` because its grammar is the playlist grammar.
[`src/image.rs`](src/image.rs) decodes and samples the keyframe family as
[`image::EyecatchTimeline`](src/image.rs).

**Evidence.** 02.1's census found three text families in `define.bsa`:
3 `.layout` documents (brace/colon grammar, 149 button objects in total),
19 `*_anim_sc.txt` playlists (`<layer fps begin end continue count>` with one
`<frame no layer/>` per frame, 1,470 frames) and 15 `eyecatch_*.txt` documents
(sparse `<frame no opacity pos/>` keyframes, `fps="29.97"`, no `count`). Two gaps
remain:

1. A button drawn as a shared layer needs its image's decoded extent, and the
   `.bsg` sizes live in `Graphics*.bsa`, whose mount is not wired: the panel is
   parsed and typed, but no layer is published.
2. The keyframe family's interpolation between `opacity`/`pos` keys is not
   observed. The family is decoded outside the layout parser
   ([`image::EyecatchTimeline`](src/image.rs), 15 documents, sparse
   `opacity`/`pos` keys, channel-specific key sets, `fps` in thousandths) and
   sampled through the shared `sample_integer_line`; the in-segment curve is a
   declared mapping, not an observed one. The layout parser keeps refusing the
   documents because its grammar is the `*_anim_sc.txt` playlist grammar.

**Retire when.** The graphics volumes mount, a panel becomes a layer whose rect
is its decoded image size, and a licensed run or a decoded evaluator confirms
or replaces the declared keyframe interpolation.

## Changelog

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | Initial registration: 638-row denominator (3 `Handled`), envelope-only save policy, dispatch seam. | The twelve items above. |
| 2026-12-05 | 02.4 added the script-pack, opcode, native-call, script-registry and save-binding registrations (five items above). | The seventeen items in total. |
| 2026-12-06 | 02.6 registered the snapshot seam and the layout/keyframe gaps (two items above). | The nineteen items in total. |
| 2026-12-07 | 02.10b landed the dispatch seam (`call_native` takes the machine and host; the record machine routes 0x60/0x231 through it), registered the six-unit subset's arrival, variable-store and shared-binding gaps, and re-scoped the dispatch-seam item to the host continuation and return-to-index contracts. | The host/native bindings, the dynamic targets, the subset arrival set and the six-unit rewrite. |
| 2026-12-07 | 02.10c rewrote the six units and the registry (verbatim names, idempotent second load, named unknown-entry `__index`, shared text command path and shared input consumption), registered the `unit-entries`/`unit-parameters`/`unit-input` keys and re-scoped the script-registry and shared-binding items. | The original native unit bodies, the four all-`Open` entry tables, audio, the message-window settle and the wheel axis. |
| 2026-12-07 | 02.10d decoded the `BSXScript 3.3` program (`BsxProgram`: 14 descriptors, label index/name area, instruction lengths, 0x38 marker mapping) and corrected the code base to 0x100; re-scoped `SATD-bishop-pack-directory` to the unassigned header fields/descriptors and re-scoped `SATD-bishop-subset-arrival` to the engine entry-selection rule (the boot path reaches `boot_end`; title/opening have zero label edges; the 580+53 record census is the Enigma VM's call surface). | The unassigned header fields/descriptor meanings and the entry-selection rule. |
| 2026-12-07 | 02.10e landed the bytecode executor's proven form (the `0x38` marker, label/offset graph facts, entry selection by name) and registered `SATD-bishop-bsx-semantics` for the 18-byte operator family, the single-byte flow family, the payload families and the label/offset transfer semantics. | Every non-marker opcode effect and the engine's own entry-selection rule. |
| 2026-12-08 | Measured the `0x12` mov operand layout over all 53,067 instances and landed it with the descriptor 2/3 (18,209 names) and 6/7 (168 variables) tables; the `0x08` guard now enters its block on the normal path. The retail-shaped anchors advance `boot` to the first single-byte command at 0xdcc (`bishop_bsx_boot_reaches=boot:0xdcc:0x1e`) and the title body to 0xf47 (`bishop_bsx_title_reaches=title:0xf47:0x37`). | The other 18-byte operators, the `0x1E`–`0x32` command table, the payload meanings, the `0x03`/`0x07`/`0x09`/`0x04`–`0x06` transfers and the `0x08` skip direction. |
| 2026-12-08 | Landed the transfer family from the sample's whole-stream measurements plus the external BSXScript_Tool form names: `0x03` goto, `0x09` call with a bounded return stack, `0x0A` return (5,208 calls all target label markers; 1,835/1,924 returns end a label block) and `0x04` jump (778 boundary-validated offsets). Re-scoped the `0x1E`–`0x32` family to the compact engine-command family with measured argument runs (1–4 registers per opcode) and resource-valued arguments; the record VM's handler table is a different opcode space. | The compact command table, the 18-byte operator result model (which produces the `0x05`/`0x06` conditions), the payload meanings, and the `0x00`–`0x02`/`0x07`/`0x0B`/`0x39` forms. |
| 2026-12-08 | Decoded the 15 `eyecatch_*.txt` sparse keyframe documents as [`image::EyecatchTimeline`](src/image.rs): root `fps`/`begin`/`end`/`continue` and per-frame `no`/`opacity`/`pos`, fractional `fps` in thousandths, channel-specific key sets, per-channel hold-before-first/after-last and shared `sample_integer_line` between keys; unknown attributes and malformed shapes are refused by name. The `.layout` parser still refuses the family (playlist grammar). | The in-segment interpolation curve and the engine's use of `continue` stay declared/unobserved. |
| 2026-12-08 | Executed the compact commands `0x1E`/`0x27`/`0x35` under the declared mapping (named track start; frame waits on the active track's clock) with `Machine::mount_eyecatch` as the `define.bsa` seam; `0x37` stays the named stop with its 26-site name-operand evidence. The retail boot anchor advances to the `title` body's tail: `bishop_bsx_boot_reaches=title:0xf47:0x37`. | The compact command table, the leading-integer meanings, why two wait opcodes exist, and how sampled opacity/position reach a screen. |
