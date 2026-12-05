# Bishop self-admitted technical debt

Deliberate, registered debt under ADR 0105. Every `Open` row of the
[`API`](src/system.rs) denominator points at one of the numbered keys below
through its `gap` field, and `tests/system.rs` checks the registration in both
directions, so the inventory and this file cannot drift apart. The named keys
(`SATD-bishop-save-body`, `SATD-bishop-dispatch-seam`) cover module seams that
no single row owns; the pack/opcodes/native-calls/script-registry/save
sections below are the VM-side registrations from 02.4.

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

## SATD-bishop-pack-directory

**Scope and current location.** [`script::open_script_pack`](src/script.rs)
reads the magic, the table header and the scenario stream of a `BSXScript 3.3`
container. The two directory tables (10 pairs at 0x30, 5 at 0x80, ending at the
header's 0xA8) and the name tables are **not** decoded.

**Remaining work.** Decode the directory. In the retail `data/bsxx.dat` the
first pair is `(0x169369, 0x90DE)` — the stream end and the 37,086 instruction
offsets of the table at 0x205AC0 — while the last pair `(0x229E40, 0x2E73E6)`
leaves the 4,573,162-byte file, so the pairs are not all `(offset, size)` spans.
Assign a meaning to each of the 15 pairs and to the header fields 0x14/0x18/
0x1C/0x24/0x28/0x2C. Link the 2,010 label names (pairs at 0x169470, UTF-16 pool
at 0x16D340) and the 18,209 object-name offsets (0x17CC80) to stream ranges.

**Closure evidence.** A test that resolves a label name to its stream range in a
synthetic container, and the same resolution reproduced on the retail container
read-only with a recorded command and date.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 exposed the scenario stream (`code`) and refused every other profile by name; the stream end is taken from the first directory pair, which measures 1,478,505 bytes on the retail container. | The directory, header-field and name-table meanings above. |

## SATD-bishop-opcodes

**Scope and current location.** [`vm::Record::execute`](src/vm.rs) decodes the
materialised record form (0xC header plus three 0x14-byte slots) and refuses
every opcode with its program counter. The engine's four jump tables and the
comparison chain (census E21-6) prove which opcodes reach a handler; not one
handler effect is decoded.

**Remaining work.** Decode the effect and operand use of the dispatched opcodes
(0x00..0x39, 0x3A, 0x3B..0x4F, 0x50, 0x51..0x5A, 0x5C..0x5F, 0x60, 0x61,
0x65, 0x66, 0x231..0x233), including the `reloc` flag (relocation delta
0x7D98B0), the operand widths (8/16/32/64 bits) and the 53-entry kind table at
0x752AE2. The static stream is a compact form the engine's loader expands into
0x48 records; that expansion is also undecoded, so the retail
`data/bsxx.dat` cannot run until it lands.

**Closure evidence.** A synthetic stream that advances the program counter
through each decoded class, with the retail container's first scene reaching a
wait through the normal entry point.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 added the record decoder, the census dispatch table and pc-carrying refusals; no instruction effect is guessed. | Every opcode effect, the loader expansion and the operand-kind table. |

## SATD-bishop-native-calls

**Scope and current location.** [`vm::Record::execute`](src/vm.rs) recognises
both native-call forms — op 0x231 (`target = [rec+4] + base`, `args = rec+8`)
and op 0x60 (`slot0.kind = 0x90`, `target = slot0.addend + base`) — and fails by
name with the target. The 580 distinct targets the census enumerated are engine
image addresses, not adapter bindings.

**Remaining work.** Map the denoted native procedures onto `system::call_native`
entries and bind the dynamic form (slot kinds 0x8C/0x8D, 53 of 3,382 records)
through the variable store. The image base that the runtime tables add is not
part of a container, so the binding table must name procedures, not addresses.

**Closure evidence.** Each bound target reaches a listed `system::API` entry in a
test, and an unlisted one still fails by name.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 decoded both call forms and refused them with target and pc. | Binding every target, including the dynamic form, to the 02.5 inventory. |

## SATD-bishop-script-registry

**Scope and current location.** [`vm::Bridge`](src/vm.rs) dispatches the boot
script's `LoadExScript` binding. The retail `boot.lua` requests `ScrollBar`,
`CHInfoWindow`, `territory`, `training`, `day_result` and `check_achievement`;
none of those unit bodies exist in the shipped `data/` (no entry in any `.bsa`,
no occurrence in `data/bsxx.dat` in ASCII or UTF-16LE), so only the engine's own
registry could supply them and the packed engine never exposes it.

**Remaining work.** Locate the unit bodies (engine image, an undiscovered
container, or an ARX/hook the census has not reached) or establish that the
retail build injects them at run time. Until then `LoadExScript` fails by name
and the start-up script stops at its call site instead of defining the two save
tables.

**Closure evidence.** A boot of `data/embed.bsa` that reaches the end of
`boot.lua` with all six units loaded, plus the same through the normal entry
point.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 ran the retail `boot.lua` on the shared Lua VM: the script reaches line 30 and fails on `LoadExScript( "ScrollBar" )` with the unit named. | Unit bodies and the registry that owns them. |

## SATD-bishop-save

**Scope and current location.** [`vm::Bridge`](src/vm.rs) dispatches the boot
script's `OutputData`/`InputData` bindings and fails by name. The native save
container (`save/common.dat`, `save/no000`…`no026`) is described in
`docs/native-api/bishop.md` but not implemented.

**Remaining work.** Implement the native container and the two bindings on the
client Save mount only, with the transactional commit the storage contract
requires. The 32-byte ASCII hex prefix is a title constant, not a body hash.

**Closure evidence.** A save written and restored through the boot script's own
`StoreCommonData`/`RestoreCommonData` path, with the original file untouched.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 refused both bindings by name instead of writing a partial file. | The container format, both bindings and the commit path. |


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
`*_anim_sc.txt` playlists are parsed, and `eyecatch_*.txt` is refused.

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
   observed, so those 15 documents are refused with this key instead of being
   sampled with a guessed curve.

**Retire when.** The graphics volumes mount, a panel becomes a layer whose rect
is its decoded image size, and a licensed run or a decoded evaluator establishes
the keyframe interpolation.

## Changelog

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | Initial registration: 638-row denominator (3 `Handled`), envelope-only save policy, dispatch seam. | The twelve items above. |
| 2026-12-05 | 02.4 added the script-pack, opcode, native-call, script-registry and save-binding registrations (five items above). | The seventeen items in total. |
| 2026-12-06 | 02.6 registered the snapshot seam and the layout/keyframe gaps (two items above). | The nineteen items in total. |
