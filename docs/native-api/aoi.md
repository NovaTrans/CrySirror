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
| VFS archives (`*.vfs`, version `0x0101`) | `archive::mount_archives` over the shared `aoi/vfs` reader; 19 archives / 10,599 rows mounted on the retail copy | `open` returns the whole entry body, bounded by `ENTRY_LIMIT` |
| BOX8 containers (`AOIBOX8\0`, 16-byte header, 24-byte index entries) | `archive::BoxArchive`; the XOR `0x5F` also has a native witness at `0x4026b1`/`0x4026ed` | `open` returns the decrypted body; out-of-range rows fail |
| Event scripts (`AOIEV8`) | `archive::Script` splits code and string heap; `vm::Machine` executes the 21 opcodes whose handler was read | named error carries opcode, unit and pc |
| Syscall surface | `syscalls::draw_image` for `0x52`/`0x53` (shared `aoi/iph`), BGM/SE for `0x40`–`0x42`; territory `0x50`/`0x51` recorded as unmapped | draw returns a decoded `ImageSurface`; unmapped calls are listed, never dropped |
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
toolchain. Behaviour is the `census` run plus the sparrow replay over one local
retail copy (read-only; the directory is byte-identical before and after). They
are separate claims: a green build says nothing about the game, the census
numbers say nothing about a playable adapter, and one decoded draw says nothing
about a playable title screen. Real-device evidence: 未知.

### Unknowns

- 未知: meaning of each opcode and its native wait/return contract.
- 未知: `AGS.dll` export → CrySirror capability mapping and argument arity beyond
  the `@N` decorations.
- 未知: `dragon.dat`/`dragon.red` field layout; the `ARead8\0\0` header is the
  only recognized part.
- 未知: `iv50` (Indeo 5) frame decoding, a shared-capability gap (ADR 0105).
- 未知: BOX variants other than `OX8\0` and VFS version `0x200`.

## Sparrow replay: entry script, instruction subset, stop point

The first script-to-screen attempt (SP.1) ran a real directory through
`archive::mount_archives` + `vm::Machine` with a recording host. Evidence
classes are marked: **static** = read out of `Dragon.exe`/`AGS.dll`,
**behaviour** = produced by running this crate over the retail copy,
**unknown** = not established.

### The title frame is not a script draw (static)

- The title is a native task: `0x409d32` → `0x409d51` calls
  `_AgsTaskAllocChild@20(work, "Title", 0x60, 0x409d74, &out)` with a 96-byte
  work block; `0x409d74` deletes a territory and calls
  `_AgsTerritoryChangeEffect@8(0xb, 0xffff)`.
- The title images live in that routine's literal pool
  (`0x469b4`–`0x46b44`): `tit_a00.iph` … `tit_a05.iph`, `tit_b00.iph` …
  `tit_b21.iph`, `logoani.iph`, `NC0101.aog`, `se003.wav`, `se004a.wav`,
  `#FFFFFF`, `CharaRogo`, `Title`.
- Across all 352 scripts, the string heaps contain **zero** references to
  `tit_*`, `logo*` or `Title`. The only `open`-like hit is `pro00.txt` naming
  `open.box`. Scripts therefore cannot draw the title frame; the chain
  `archive → script → title` is falsified at its last step, not at its first.
- `chip.vfs` does contain `tit_a00.iph` (320,336 bytes, `RIFF…IPH\0`) and
  `logoani.iph`, so the native routine loads them by name — the assets exist,
  the script reference does not.

### Entry script (static)

- `0x422ce0` allocates a task: `_AgsTaskAllocChild@20(…, "GameStart", 4, 0x422d0e, &handle)`.
- `0x422d72` (that task's body) calls `0x402334(work, "pro.box", 0, 0)`, the
  shared script-open helper. So the first executed script is
  `box.vfs/pro.box`, entry `pro00.txt`. Recorded as **推断** for the ordering
  ("pro.box runs first because the GameStart task starts it"), not for the
  call itself, which is direct.

### Script loader shape (static, matches the census)

`0x4024b7` reads one BOX8 entry: 16-byte header (`AOIBOX8\0`, count u32, 4 zero
bytes), `count × 24`-byte rows (16-byte name XOR `0x5F`, offset u32, size u32),
body XOR `0x5F`, then `code = body + 16` (`0x40282f`), string heap from
`code + code_len`, and a `char*` table with `strcnt` entries filled at
`0x4028a0`. The XOR `0x5F` therefore has a native witness in addition to the
352/352 plaintext magic.

### Value tags (static, `0x40562d`, map `0x405c57`, table `0x405c3b`)

| Tag | Payload | Meaning | Handler |
| --- | --- | --- | --- |
| `0x01` | none | absent; the instruction substitutes its default | `0x405be3` |
| `0x04` | u16 | string table index (bound `ctx->0x28`, base `ctx->0x34`) | `0x405b6b` |
| `0x10` | u32 | immediate | `0x405b1e` |
| `0x20`, `0x22` | u16 (+index) | variable slot; `0x22` adds `value * 4` | `0x40596c` |
| `0x80`, `0x82` | u16 (+index) | variable slot, bank bits `0x8000`/`0x4000` | `0x40570c` |
| `0x40` | selector u8 | label/flag selector; a following u32 is the branch target | `0x405901` |

Every other tag reaches the dispatcher's error branch. `0x04` resolving to the
*string table* (not a variable bank) is what makes `0x52 <string>` a draw call.

### Implemented opcode subset (static evidence per handler)

| Opcode | Handler | Native effect |
| --- | --- | --- |
| `0x01` `0x05` `0x06` | `0x4031c1` `0x40332c` `0x403320` | advance only (accumulator/wait-flag resets) |
| `0x02` `0x0b` | `0x4031c6` `0x403686` | read u32, jump |
| `0x03` / `0x04` | `0x40321b` / `0x4032a2` | push `pc + 4` + jump / pop and jump |
| `0x07` | `0x403338` | evaluate one value, `_CTaskWait@16` (unit: unknown, ms assumed) |
| `0x20` | `0x4036ea` | `*op1 = *op2`, op1 must resolve to a slot |
| `0x40` `0x41` `0x42` | `0x40428f` `0x4042be` `0x4042c9` | `_AgsSoundBgmPlay` / `_AgsSoundBgmStop` / `_AgsSoundWavePlayFile("se%03d.wav")` |
| `0x4a` | `0x40422c` → `0x405589` | copy a 24-byte record into script slot `op1` (bound 30, table `gw+0x3204`) |
| `0x50` `0x51` | `0x404340` `0x4043c5` → `0x402c9f` | territory create/change (argument meaning unknown) |
| `0x52` `0x53` | `0x404415` `0x40454e` → `0x405fec` | `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` (draw) |
| `0x30` `0x32` `0x35` `0x81` | `0x403d7c` … → `0x405d08` | `_AgsSpriteCreatFile@16` (load a sprite by name) |

### Stop point (behaviour)

`pro.box/pro00.txt`, 32 instructions, stops at **opcode `0x0a`, pc `0x010d`**:

```
aoi sparrow: mounted 19 archives, 10599 rows (10394 distinct names), 40 boxes, 352 scripts
aoi sparrow: executed 32 instructions, 16 script slots, 1 unmapped syscalls
aoi sparrow: stop opcode 0x0a at unit 32 (pc 0x010d) is a conditional branch
whose operand form is not established: the handler at 0x403370 compares either
two label selectors or an immediate against a 0..=5 operator, and the bytes
here fit neither, so the machine refuses to guess
```

Before the stop the run is real work: `0x50 <string 0> 10` — the first
operand resolves to `ev901a0.iph`, so the entry script does name a real image,
for the territory/background syscall (argument meaning still unknown);
`0x40 2` (BGM track 2, recorded, no asset path derivable);
16 × `0x4a imm(slot) str(index)` registering `ev0000.box` … `ev1800.box`
(slots 0–6 and 10–18); and 11 × `0x20` slot writes (`10`, `300`–`305`, `309`–
`311`, `321` zeroed, `286 ← 8`). The two unmapped syscalls are recorded, not
dropped:

```
(0x50, "territory set: name ev901a0.iph value Immediate(10)")
(0x40, "bgm play: track 2 (asset resolution unknown)")
```

Why `0x0a` is not guessed: the handler needs either a `0x40` label first
operand (then compares two selectors) or a `0x10` immediate followed by an
operator byte in `0..=5` then a second value; here the first operand resolves
to a variable slot and the next byte is `0x40`, which is not an operator. Two
readings are possible (variable-bank index `0x3380` versus a mis-aligned
operand), and picking either would fabricate control flow for 143 scripts that
branch this way.

### Draw syscall proven on real data (behaviour)

`setu000.box/setu001.txt` starts `05 52 <string 0> 04 05 12`; string 0 is
`ta06a00.iph`. Two instructions reach a real draw:

```
aoi sparrow: drawn ta06a00.iph 449x480 colours=65 args=[4, 5, 12]
```

The bytes come from `st.vfs`, the surface from the shared `aoi/iph` decoder,
and the recording host receives one `PutVisual`. This proves
`archive → script → image decode → scene command` on retail data; it does not
prove the title, which the section above rules out for scripts.

### Still unknown

- 未知: `0x0a` conditional form (two readings, no discriminating evidence).
- 未知: `0x38`/`0x39` script-call convention — `0x4040dc` passes an integer
  where `0x402334` dereferences a `char*`, so a slot index and a name pointer
  are both plausible.
- 未知: `0x50`/`0x51` territory operand meaning, and the three integers `0x52`
  carries (recorded verbatim, not interpreted).
- 未知: the unit of the `0x07` wait value (handed straight to `CTaskWait`).
- 未知: the 24-byte script-slot record layout beyond its leading name pointer.
- 未知: text encoding of the string heap (raw bytes are preserved; Shift-JIS
  and GBK both decode the retail copy partially).

## Archive and media layer (SP.2)

Measured 2026-12-05 on the same retail copy, read-only. Classes: **behaviour**
= produced by `cargo test -p crysirror-aoi --release` with `AOI_CENSUS_GAME`
set (the tests only read the directory); **static** = read out of the container
bytes without booting the game; **未知** = not established. No game file is
copied into the repository, and no byte of the retail directory changes.

### VFS index facts (behaviour)

- Every `*.vfs` header declares its own file length and the two agree in 19/19
  archives (`vfs_len_mismatch=0`). A truncated copy therefore shows up as
  declared > on-disk, which `archive::mount_archives` uses to name the entry the
  truncation cut (`entry NAME ends at .. past the 0x..-byte file`) instead of
  mounting a short body.
- The 219 `.ln` and 219 `.pt` entries all live in `link.vfs`, paired by stem
  (`M_A000.ln`/`M_A000.pt` …), 29–330 bytes each. Their bodies are self-sized
  little tables with no name inside them, and no script in the 352 `AOIEV8`
  bodies names either extension (0 references across all string heaps). They
  are ordinary members read by name, not alias/link entries; the mount
  implements no alias resolution and invents none.
- 205 names are carried by two archives each, always `etc.vfs` and `ev.vfs`,
  always `ev*.iph`, and all 205 differ in content (`ev001a0.iph` is 12,896 B in
  `etc.vfs`, 346,812 B in `ev.vfs`). Which mount the native loader prefers is
  未知, so `Mount::read` refuses such a name and names both archives;
  `Mount::read_in(archive, name)` reads the one the caller means. Assets the
  currently proven paths use (`ta06a00.iph`, `ev901a0.iph`, `tit_a00.iph`,
  `logoani.iph`, `NC0101.aog`, `se003.wav`) are unique.
- BOX8 index names are plaintext in 40/40 containers (352/352 rows match
  `[A-Za-z0-9_]+\.txt`); only the entry *bodies* are XOR `0x5F` ciphertext. The
  earlier "16-byte name XOR `0x5F`" note for the loader at `0x4024b7` is
  superseded by this measurement. What that routine XORs before using a name
  (if anything) stays 未知; the stored row is read as it lies.

### Media dispatch (behaviour unless stated)

- Images: `media::load_image` chooses `aoi/iph` or `aoi/agf` by content. The
  retail copy carries 2,071 `.iph` and no `.agf`, so the AGF branch is
  **source implemented (shared), fixture verified, not reached by this game**
  (fixture: `AGF\0`, version 1, command 1 literal + command 2 repeat).
  `ta06a00.iph` decodes through the same entry point the draw syscall uses
  (449×480 in the sparrow run above).
- IPH frames are 16-bit Bgr555 with the `bmp ` subtype marker at `0x38`. A
  container without that marker, and one whose depth is not 16, both fail by
  name (`unknown IPH subtype`, `unsupported IPH bit depth`); neither returns a
  blank surface.
- Audio: `media::open_audio` removes the 44-byte `AoiOgg` header through the
  shared `aoi/aog` transform, which is the retail shape (`AA0001.aog` reads
  `AoiOgg\0\0` … with `OggS` at offset 44). `.ogg` and `.wav` entries pass
  through unchanged. No PCM is produced in the adapter: the stripped bytes are
  the input of the shared decoder (`crysirror-audio` `decoder::open_memory`,
  which probes the container and decodes Vorbis), so no second decoder exists
  here.
- 未知: the `AoiOgg` header fields after the magic (only the magic and the
  44-byte length are established), and whether any `.aog` payload is not
  Vorbis. 未知: native behaviour for the 205 duplicated names.

<!-- BEGIN GENERATED DISPATCH TABLES -->
