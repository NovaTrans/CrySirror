# Aoi / AGS developer reference

[All engines](README.md)

Mode: `adopt`. ABI profile: `aoi-win32-x86-box8`.

## ABI and host contract

The profile is the 32-bit Windows AGS build that stores VFS version `0x0101`,
BOX8 bodies as XOR-`0x5F` ciphertext and event scripts as `AOIEV8` payloads.
Container and script facts below were measured by
[`census`](../../crates/crysirror-aoi/src/census.rs) against a local retail
copy (read-only, never stored in this repository). Nothing in this table is a
runtime behaviour claim: no game has been booted from this crate yet.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| VFS archives (`*.vfs`, version `0x0101`) | 未知 — mounting lands in `archive::mount_archives` (03.2), reusing the shared `aoi/vfs` reader | 未知 |
| BOX8 containers (`AOIBOX8\0`, 16-byte header, 24-byte index entries) | `census::read_box` reads them; adapter-level open/XOR 未知 (03.2) | 未知 |
| Event scripts (`AOIEV8`) | `census` verifies the magic and segments the code section; the VM is 未知 (03.4) | 未知 |
| Syscall surface | 未知 — mapping to `HostServices` lands in `syscalls`/`adapter` (03.5) | 未知 |
| Native save (`dragon.sav/dragon.dat`, `dragon.sav/dragon.red`) | 未知 — only size and head bytes are recorded | 未知 |

### Denominators

Counts are entries in native tables, not a completeness promise. A number that
could not be obtained statically is written as 未知.

| Denominator | Value | Evidence |
| --- | ---: | --- |
| Defined instruction opcodes | 64 | Dispatcher in `Dragon.exe`: `op - 1 <= 0xE2`, byte map at `0x405476`, 65-entry handler table at `0x405372`, default branch prints an error |
| Instruction units in this game's scripts | 81,548 | `census` segmentation, exact consumption of all 352 code sections |
| Distinct opcodes used by this game | 47 | same run |
| Named `AGS.dll` exports | 198 | PE export table (static read; arity is the `@N` decoration) |
| Syscall → `HostServices` mappings | 未知 | not yet written (03.5) |
| Script operand semantics per opcode | 未知 | operand *layout* is validated; meaning is not mapped |

### Native dispatch facts

- Opcodes `0x01..=0xE3` hold 64 defined entries and 163 undefined values;
  `0x00` and `0xE4..=0xFF` are undefined as well. Undefined bytes reach the
  dispatcher's error branch. The table is not a dense range:
  `0x08`, `0x09`, `0x0D..0x1F`, `0x2C..0x2F`, `0x36`, `0x37`, `0x3A..0x3F`,
  `0x43..0x49`, `0x4B..0x4F`, `0x54`, `0x56`, `0x57`, `0x5B..0x5F`,
  `0x67..0x6F`, `0x79..0x7F`, `0x82..0xDF` are undefined and fail visibly.
- Operands are tagged values. Tags observed in this game: `0x01` (unit, 1 byte),
  `0x04` (variable reference, u16), `0x10` (immediate, u32), `0x20`/`0x22`
  (name reference, u16), `0x40` (label reference, selector byte + u32), `0x80`
  (name reference, u16) and `0x82` (name reference plus a second tagged
  selector). Every other tag byte is rejected by the native value dispatcher.
- Opcode `0x0A` carries a comparison whose operand layout depends on the first
  operand's tag; the exact rule is recorded in `census::ends`, not assumed.
- The script header is `AOIEV8\0\0` + u32 code length + u32 string count, then
  the code section followed by a NUL-terminated Shift-JIS string heap. The
  declared string count matched the heap in 352/352 scripts.
- Message text comes from the script string heap (31,273 non-ASCII Shift-JIS
  strings; the 10,113 ASCII strings are resource names such as `ev906a0.iph`).
  A separate text file and a text table in `dragon.sav` were not found: 未知
  for any other source.

### Compilation versus behaviour

Compilation is `cargo test -p crysirror-aoi --release` on the local desktop
toolchain. Behaviour is the `census` run over one local retail copy. They are
separate claims: a green build says nothing about the game, and the census
numbers say nothing about a playable adapter. Real-device evidence: 未知.

### Unknowns

- 未知: meaning of each opcode and its native wait/return contract.
- 未知: `AGS.dll` export → CrySirror capability mapping and argument arity beyond
  the `@N` decorations.
- 未知: `dragon.dat`/`dragon.red` field layout; the `ARead8\0\0` header is the
  only recognized part.
- 未知: `iv50` (Indeo 5) frame decoding, a shared-capability gap (ADR 0105).
- 未知: BOX variants other than `OX8\0` and VFS version `0x200`.

Source/provenance: [crate](../../crates/crysirror-aoi/), static analysis of
`Dragon.exe` and `AGS.dll` from the retail copy. Generation establishes
documentation consistency, not a platform/game run.

<!-- BEGIN GENERATED DISPATCH TABLES -->
