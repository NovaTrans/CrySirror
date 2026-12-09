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

### Implemented opcode subset at SP.1 (static evidence per handler)

**Correction (2026-12-05, W3):** this is the SP.1 subset. The full 47-opcode
table, the resolved `0x0a`/`0x38`/`0x39` forms and the corrected `0x05`/`0x06`
handler addresses are in [the 03.4 section](#opcode-status-034).


| Opcode | Handler | Native effect |
| --- | --- | --- |
| `0x01` `0x05` `0x06` | `0x4031c1` `0x403320` `0x40332c` | advance only (accumulator/wait-flag resets; `0x05` is `0x403320`, `0x06` is `0x40332c` — corrected in 03.4) |
| `0x02` `0x0b` | `0x4031c6` `0x403686` | read u32, jump |
| `0x03` / `0x04` | `0x40321b` / `0x4032a2` | push `pc + 4` + jump / pop and jump |
| `0x07` | `0x403338` | evaluate one value, `_CTaskWait@16` (unit: unknown, ms assumed) |
| `0x20` | `0x4036ea` | `*op1 = *op2`, op1 must resolve to a slot |
| `0x40` `0x41` `0x42` | `0x40428f` `0x4042be` `0x4042c9` | `_AgsSoundBgmPlay` / `_AgsSoundBgmStop` / `_AgsSoundWavePlayFile("se%03d.wav")` |
| `0x4a` | `0x40422c` → `0x405589` | copy a 24-byte record into script slot `op1` (bound 30, table `gw+0x3204`) |
| `0x50` `0x51` | `0x404340` `0x4043c5` → `0x402c9f` | territory create/change (argument meaning unknown) |
| `0x52` `0x53` | `0x404415` `0x40454e` → `0x405fec` | `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` (draw) |
| `0x30` `0x32` `0x35` `0x81` | `0x403d7c` … → `0x405d08` | `_AgsSpriteCreatFile@16` (load a sprite by name) |

### Stop point at SP.1 (behaviour, superseded by 03.4)

**Correction (2026-12-05, W3):** the stop below is what the SP.1 subset did. `0x0a`
is now decoded from the handler and the entry script runs to its end; see
[the 03.4 section](#opcode-status-034). The paragraph is kept because it is the
record of what was observed then.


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

### Still open at SP.1 (superseded for `0x0a`, `0x38`, `0x39` and `0x07`)

The four items below were closed by 03.4; see
[the 03.4 section](#opcode-status-034). What remains open is listed in
`SATD.md`.

- ~~未知: `0x0a` conditional form~~ — resolved: two established forms.
- ~~未知: `0x38`/`0x39` script-call convention~~ — resolved for `0x38`.
- 未知: `0x38`/`0x39` script-call convention — `0x4040dc` passes an integer
  where `0x402334` dereferences a `char*`, so a slot index and a name pointer
  are both plausible.
- 未知: `0x50`/`0x51` territory operand meaning, and the three integers `0x52`
  carries (recorded verbatim, not interpreted).
- ~~未知: the unit of the `0x07` wait value~~ — 推断 (ms assumed), see 03.4.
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


## Opcode status (03.4)

Measured 2026-12-05 with `cargo test -p crysirror-aoi --release --test sparrow` over
the same read-only copy. Every opcode the 352 scripts use (47 of the 64 defined
entries; `census` histogram) is decoded with the census operand layout, which
reproduces all 352 code sections exactly. Three statuses keep a gap visible:

* **handled** — the native effect is established from the handler body and is
  dispatched (interpreter state, shared decoder or `HostServices`);
* **open** — a capability gap with no host mapping; the instruction either fails
  by name, or, where its operand layout is established, advances with the
  request captured in `Machine::unmapped()` and warned once per opcode —
  nothing is invented.

| opcode | handler | status | native effect / record |
| --- | --- | --- | --- |
| `0x01` | `0x4031c1` | handled | advance only |
| `0x02` | `0x4031c6` | handled | read u32, jump (`0x406c34`) |
| `0x03` | `0x40321b` | handled | push `pc + 4`, read u32, jump |
| `0x04` | `0x4032a2` | handled | pop the code stack and jump |
| `0x05` | `0x403320` | handled | accumulator reset (`[ebp-0x18] = 0`), advance |
| `0x06` | `0x40332c` | handled | wait-flag reset (`[ebp-0x34] = -1`), advance |
| `0x07` | `0x403338` | handled | one value → `_CTaskWait@16(v,0x1403,0x2000,2)` → `VmYield::WaitUntil` |
| `0x0a` | `0x403370` | handled | conditional branch, both established forms (below) |
| `0x0b` | `0x403686` | handled | read u32, jump |
| `0x20` | `0x4036ea` | handled | `*op1 = *op2` |
| `0x21` | `0x403762` | handled | `dest = a + b`, or `dest += a` when the third operand is absent |
| `0x23` | `0x4038c3` | handled | `dest = a * b` (`imul`), same absent form |
| `0x24` | `0x403975` | handled | `dest = a / b` (`idiv`, truncating) |
| `0x25` | `0x403a27` | handled | `dest = a % b` (the `idiv` remainder) |
| `0x26` | `0x403ad9` | handled | flag byte `= 0xff` |
| `0x27` | `0x403b02` | handled | flag byte `= 0` |
| `0x28` | `0x403b2b` | handled | `dest = _AoiRandom(a, b)` (deterministic local generator) |
| `0x30` | `0x403d7c` | open | string operand into the engine task builder (`<u>`/`\n`) |
| `0x31` | `0x403dea` | open | `0x407af0` allocates a child task from the accumulated strings |
| `0x32` | `0x403cf5` | open | string operand; second string kept for the task |
| `0x33` | `0x403ee7` | open | u32 + two strings; pushes onto the `ctx+0xf0` list (bound 10) |
| `0x38` | `0x4040dc` | handled | `0x402334(src, name, entry, 0)` opens a script frame |
| `0x39` | `0x4041e8` | open | reopen the calling script (`0x401f90` → `0x402334`) |
| `0x40` | `0x40428f` | open | `_AgsSoundBgmPlay@4` by track number; no asset path derivable |
| `0x41` | `0x4042be` | handled | `_AgsSoundBgmStop@0` → `Command::StopAudio` channel 0 |
| `0x42` | `0x4042c9` | handled | `_AgsSoundWavePlayFile@8("se%03d.wav")` → `Command::PlayAudio` channel 1; the mount resolves the name to its owning `__aoi/<stem>` |
| `0x4a` | `0x40422c` | handled | copy a record into script slot `op1` (native bound 30) |
| `0x50` | `0x404340` | open | territory create/change; operand meaning open |
| `0x52` | `0x404415` | handled | `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` through `aoi/iph` |
| `0x53` | `0x40454e` | handled | the one-value draw form |
| `0x60` | `0x404852` | open | string + four numeric operands into the text/asset calls |
| `0x61` | `0x404959` | open | `0x407264` looks a name up in the 0x70-byte record table |
| `0x62` | `0x404994` | open | `0x42354e(string, a, b)` |
| `0x66` | `0x404c32` | open | `0x407a3f(name)` sets a flag from the sprite table |
| `0x70` | `0x404c9d` | open | string + three numbers into `0x41d630` (menu task) |
| `0x72` | `0x404de8` | open | `0x41d630` with no operands |
| `0x73` | `0x404df9` | open | `0x41ebb2(string)` |
| `0x74` | `0x404e3b` | open | `0x41ecdf(string)` stores its result |
| `0x75` | `0x404ead` | open | `0x41ed84(string)` |
| `0x76` | `0x404eef` | open | `0x41eaf4(string)` |
| `0x77` | `0x404f1e` | open | string + two numbers |
| `0x80` | `0x405090` | open | `0x423809` clears the `ctx+0x46e2c` table |
| `0x81` | `0x40509a` | open | `0x423a1c(name)` stores a name in the work block |
| `0xe0` | `0x40513b` | handled | `_AgsTaskFreeChildAll@4(0)` → drop the nested script frames |
| `0xe1` | `0x40514f` | open | `_CTaskMoviePlay@16(name,0x1002,0,0)`: Indeo 5, no shared decoder (ADR 0105) |
| `0xe2` | `0x405198` | open | `0x413440(value, name)` |
| `0xe3` | `0x4051f5` | open | value form of `0x4051f5` |

Status tally: 24 handled, 23 open = 47 (22 captured in `Machine::unmapped()`,
the movie call `0xe1` refused by name). The other 17 defined opcodes
are not used by this game's scripts, so they decode only if they pass the same
layout table and otherwise fail by name.

### `0x0a` resolved (static)

`0x403370` branches on the *first operand's resolved kind*, which is what
`0x40562d` returns (not the raw tag byte):

* resolved flag (`0x40` or `0x80`/`0x82`) — `0x4033a0` reads the first flag,
  `0x4033c5` reads the second, and `0x403405` compares the two bytes; the
  branch is taken when they are equal. The following u32 is the target
  (`0x405601`).
* resolved number (`0x10`, and every counter form) — `0x4055d5` reads one
  operator byte, `0x403474` bounds it to `0..=5` and the jump table at
  `0x405559` maps it to `== != > < >= <=`; the second value is read next and
  the u32 target follows.

The three shapes in the retail copy agree with this, measured over all 352
scripts (1,365 `0x0a` instructions):

```
0x0a first tag 0x20: 1123   e.g. 0a 20 fc 00 04 10 08 00 00 00 42 01   (counter 0xfc <= 8)
0x0a first tag 0x80:  241   e.g. 0a 80 ec 00 40 00 5a 03 00 00 0a 20   (flag FG0xec == false)
0x0a first tag 0x82:    1   e.g. 0a 82 00 40 20 00 40 40 ff ca 02 00
```

The `0x40` first-operand shape (`census::ends` lays it out as a bare u32) does
not occur in this copy, and the handler disagrees with that layout, so the
machine refuses it by name instead of picking one reading.

### `0x38`/`0x39` calling convention (static + behaviour)

`0x402334(work, name, a, b)` is the shared script opener: when `name` carries
`0xffff0000` it is a numeric id resolved through `0x402472`; otherwise
`0x4024b7(work, name, a, out)` walks the BOX8 index at position `a` and returns
the script body. `0x4040dc` passes `(src, op2_name, op1_number, 0)`, so
`0x38 <entry index> <"container.box">` opens a script task. Of the 208 retail
calls, 141 carry a container name and 67 omit it; when the name is absent the
native passes the interpreter context as a `char*`, which no BOX8 open can
resolve, so those are recorded and no task starts. Behaviour evidence: the entry
script's `0x38` opens `box.vfs/open.box/open00.txt`.

`0x39` (`0x4041e8`) calls `0x401f90(src, ctx)` for the name and reopens it; one
occurrence in the whole copy, recorded.

### `0x07` wait unit (推断)

`0x403338` evaluates one value and calls `0x422def`, which is exactly
`_CTaskWait@16(value, 0x1403, 0x2000, 2)` with no conversion. The other four
call sites of that export pass `(0x1c03,0,0,-1)`, `(0,0,0,2)`, `(0,0,0,0x14)`
and `(3,0,0,0x4e20)`; no site establishes a conversion factor, so the unit is
**推断** (milliseconds assumed) and the adapter yields
`VmYield::WaitUntil(now + value)`. All 244 retail `0x07` instructions use an
immediate, so no variable wait exists in this copy.

## Syscall inventory (03.5)

`AGS.dll` exports 198 names. 63 of them are reached from the instruction
handlers in `Dragon.exe` or from the helpers those handlers call (call sites
listed below); the other 135 are not reachable from the interpreter. Statuses are
`Handled`, `Open` and `OriginalNoop` with the meanings above: captured calls
publish as `Open` with the capture noted in the CrySirror side column, and
`OriginalNoop` marks a call whose effect in the retail build is nothing
observable (debug-only output).

| syscall | native export | call site | purpose | status | CrySirror side | reached by |
| --- | --- | --- | --- | --- | --- | --- |
| `AgsDebugWindowPrintf` | `AgsDebugWindowPrintf` | `0x4040dc` | Debug-window message | OriginalNoop | debug-only output in the retail build | 0x03 0x0a 0x38 |
| `_AgsDebugIs` | `_AgsDebugIs@0` | `0x40562d` | Debug build query | OriginalNoop | the retail build is not a debug build | value dispatcher |
| `_AgsDebugWindowCreate` | `_AgsDebugWindowCreate@16` | `0x401f90` | Open the debug window | OriginalNoop | debug-only window |  |
| `_AgsDebugWindowWorkGet` | `_AgsDebugWindowWorkGet@4` | `0x402c9f` | Read the debug window work block | OriginalNoop | debug-only state | 0x50 0x51 |
| `_AgsDebugWindowWorkSet` | `_AgsDebugWindowWorkSet@8` | `0x4028a0` | Store the debug window work block | OriginalNoop | debug-only state |  |
| `_AgsFileSystemCreateFile` | `_AgsFileSystemCreateFile@8` | `0x4024b7` | Open a game file | Handled | `archive::Mount` over the shared `aoi/vfs` reader | 0x38 |
| `_AgsFileSystemFullPathGet` | `_AgsFileSystemFullPathGet@12` | `0x407af0` | Resolve a game-relative path | Open | path is recorded with the 0x31 asset task | 0x31 |
| `_AgsFreamCountGet` | `_AgsFreamCountGet@0` | `0x4051f5` | Frame counter | Open | no host clock tie-in for 0xe3 yet | 0xe3 |
| `_AgsHinstGet` | `_AgsHinstGet@0` | `0x405fec` | Instance handle | Open | window handle has no VM meaning | 0x52 0x53 |
| `_AgsHwndGet` | `_AgsHwndGet@0` | `0x405fec` | Window handle | Open | window handle has no VM meaning | 0x52 0x53 |
| `_AgsKeyCnt` | `_AgsKeyCnt@0` | `0x407af0` | Key hold count | Open | input frames are not mapped to the UI tasks yet | 0x31 |
| `_AgsKeyTrg` | `_AgsKeyTrg@0` | `0x41ed84` | Key trigger state | Open | input frames are not mapped to the UI tasks yet | 0x75 |
| `_AgsKeyWheel` | `_AgsKeyWheel@0` | `0x407af0` | Wheel delta | Open | input frames are not mapped to the UI tasks yet | 0x31 |
| `_AgsSoundBgmPlay` | `_AgsSoundBgmPlay@4` | `0x40428f` | Play a BGM track by number | Open | track number has no derivable asset path; recorded | 0x40 |
| `_AgsSoundBgmSet` | `_AgsSoundBgmSet@4` | `0x423a1c` | Set the BGM track | Open | track number has no derivable asset path | 0x81 |
| `_AgsSoundBgmStop` | `_AgsSoundBgmStop@0` | `0x4042be` | Stop BGM | Handled | `Command::StopAudio` channel 0 | 0x41 |
| `_AgsSoundBgmVolumeGet` | `_AgsSoundBgmVolumeGet@4` | `0x423a1c` | Read BGM volume | Open | volume state not modelled | 0x81 |
| `_AgsSoundBgmVolumeSet` | `_AgsSoundBgmVolumeSet@8` | `0x423a1c` | Set BGM volume | Open | `Command::SetAudioGain` exists but the operand meaning is open | 0x81 |
| `_AgsSoundWavePlayFile` | `_AgsSoundWavePlayFile@8` | `0x4042c9` | Play a wave file | Handled | `Command::PlayAudio` channel 1; a `se%03d.wav` one archive carries publishes `__aoi/<stem>/<entry>`, an unbacked name stays bare | 0x42 |
| `_AgsSoundWavePlayPermitOff` | `_AgsSoundWavePlayPermitOff@4` | `0x423a1c` | Close the wave play gate | Open | gate state not modelled | 0x81 |
| `_AgsSoundWavePlayPermitOn` | `_AgsSoundWavePlayPermitOn@4` | `0x423a1c` | Open the wave play gate | Open | gate state not modelled | 0x81 |
| `_AgsSoundWaveStop` | `_AgsSoundWaveStop@4` | `0x407af0` | Stop a wave channel | Open | channel ids of the native mixer are not mapped | 0x31 |
| `_AgsSoundWaveVolumeSet` | `_AgsSoundWaveVolumeSet@8` | `0x423a1c` | Set wave volume | Open | volume state not modelled | 0x81 |
| `_AgsSpriteCreatFile` | `_AgsSpriteCreatFile@16` | `0x405fec` | Create a sprite from a file | Handled | shared `aoi/iph` decode through `media::load_image` | 0x30 0x31 0x32 0x33 0x52 0x53 0x62 0x66 0x70 0x72 0x73 0x74 0x75 0x76 0x77 0x80 0x81 0xe2 |
| `_AgsSpriteCreatText` | `_AgsSpriteCreatText@24` | `0x405fec` | Create a sprite from text | Open | text layout belongs to the shared text service; operands open | 0x52 0x53 |
| `_AgsSpriteDelete` | `_AgsSpriteDelete@4` | `0x405fec` | Delete a sprite | Open | no retained scene node to remove yet | 0x52 0x53 |
| `_AgsSpriteDeleteLump` | `_AgsSpriteDeleteLump@8` | `0x405fec` | Delete a sprite range | Open | no retained scene node to remove yet | 0x52 0x53 |
| `_AgsSpriteFullScreen` | `_AgsSpriteFullScreen@4` | `0x423a1c` | Full-screen sprite flag | Open | flag state not modelled | 0x81 |
| `_AgsSpriteGetInfo` | `_AgsSpriteGetInfo@8` | `0x405fec` | Read sprite bounds | Handled | the shared decoder's `ImageSurface` extent | 0x52 0x53 0x62 0x74 0x75 0x76 0x77 0xe2 |
| `_AgsSpritePause` | `_AgsSpritePause@0` | `0x404608` | Pause sprite updates | Open | no sprite scheduler in this profile | 0x55 |
| `_AgsSpritePossSet` | `_AgsSpritePossSet@12` | `0x405fec` | Set sprite position | Open | the three 0x52 operands are not interpreted; the node carries the decoded extent | 0x52 0x53 |
| `_AgsSpriteRectangulChange` | `_AgsSpriteRectangulChange@16` | `0x407af0` | Change a sprite rectangle | Open | rectangle operands open | 0x31 |
| `_AgsSpriteRectangulSet` | `_AgsSpriteRectangulSet@8` | `0x408859` | Set a sprite rectangle | Open | rectangle operands open | 0x31 |
| `_AgsSpriteViewOff` | `_AgsSpriteViewOff@4` | `0x408859` | Hide a sprite | Open | no retained scene node to hide yet | 0x31 |
| `_AgsSpriteViewOn` | `_AgsSpriteViewOn@4` | `0x422def` | Show a sprite | Open | no retained scene node to show yet | 0x07 0x31 |
| `_AgsTaskAllocChild` | `_AgsTaskAllocChild@20` | `0x402334` | Allocate a child task | Handled | `vm::Machine` script frame stack | 0x38 0x39 |
| `_AgsTaskCchildMsg` | `_AgsTaskCchildMsg@0` | `0x402c9f` | Child task message | Open | task messages not modelled | 0x50 0x51 |
| `_AgsTaskChangeNext` | `_AgsTaskChangeNext@4` | `0x402c9f` | Chain the next task | Open | task chaining not modelled | 0x50 0x51 |
| `_AgsTaskChangeRetrace` | `_AgsTaskChangeRetrace@4` | `0x402c9f` | Retrace the task chain | Open | task chaining not modelled | 0x50 0x51 |
| `_AgsTaskDiscipleFree` | `_AgsTaskDiscipleFree@4` | `0x41ed84` | Free subordinate tasks | Open | task tree not modelled | 0x75 |
| `_AgsTaskFree` | `_AgsTaskFree@0` | `0x405fec` | Free the current task | Open | task tree not modelled | 0x52 0x53 |
| `_AgsTaskFreeChildAll` | `_AgsTaskFreeChildAll@4` | `0x40513b` | Free every child task | Handled | `vm::Machine` drops its nested script frames | 0xe0 |
| `_AgsTaskGroundWorkGet` | `_AgsTaskGroundWorkGet@0` | `0x406c34` | Read the ground work block | Handled | `archive::Mount` and `vm::Machine` state replace the work block | 0x02 0x03 0x0a 0x0b 0x38 0x39 |
| `_AgsTaskPearentMsg` | `_AgsTaskPearentMsg@4` | `0x420630` | Parent task message | Open | task messages not modelled |  |
| `_AgsTerritoryActiveGet` | `_AgsTerritoryActiveGet@0` | `0x405fec` | Read the territory flag | Open | territory state not modelled | 0x50 0x51 0x52 0x53 |
| `_AgsTerritoryActiveSet` | `_AgsTerritoryActiveSet@4` | `0x402c9f` | Set the territory flag | Open | territory state not modelled | 0x50 0x51 |
| `_AgsTerritoryChangeBasic` | `_AgsTerritoryChangeBasic@16` | `0x402c9f` | Change a basic territory | Open | operand meaning open (0x50/0x51) | 0x50 0x51 |
| `_AgsTerritoryChangeEffect` | `_AgsTerritoryChangeEffect@8` | `0x402c9f` | Change with a transition effect | Open | transition catalogue not modelled | 0x50 0x51 |
| `_AgsTerritoryCreat` | `_AgsTerritoryCreat@8` | `0x413440` | Create a territory | Open | operand meaning open (0x50/0x51) | 0x50 0x51 0xe2 |
| `_AgsTerritoryCreatBasic` | `_AgsTerritoryCreatBasic@0` | `0x402c9f` | Create the basic territory | Open | operand meaning open | 0x50 0x51 |
| `_AgsTerritoryDelete` | `_AgsTerritoryDelete@4` | `0x402c9f` | Delete a territory | Open | territory state not modelled | 0x50 0x51 |
| `_AgsTerritoryPaint` | `_AgsTerritoryPaint@16` | `0x405fec` | Paint into a territory | Open | territory state not modelled | 0x50 0x51 |
| `_CTaskMoviePlay` | `_CTaskMoviePlay@16` | `0x40514f` | Play a movie | Open | frames are Indeo 5; no shared decoder (ADR 0105) | 0xe1 |
| `_CTaskWait` | `_CTaskWait@16` | `0x422def` | Wait on the task clock | Handled | `crysirror_core::vm::VmYield::WaitUntil` | 0x07 |
| `_DTaskSpriteDirectionA` | `_DTaskSpriteDirectionA@20` | `0x41ed84` | Directional sprite step A | Open | animation state not modelled | 0x75 |
| `_DTaskSpriteDirectionB` | `_DTaskSpriteDirectionB@20` | `0x41ed84` | Directional sprite step B | Open | animation state not modelled | 0x75 |
| `_MTaskAgsexButtonEntrySp` | `_MTaskAgsexButtonEntrySp@8` | `0x407af0` | Button entry spacing | Open | UI menu state not modelled | 0x31 |
| `_MTaskAgsexButtonGet` | `_MTaskAgsexButtonGet@12` | `0x407af0` | Read a button | Open | UI menu state not modelled | 0x31 |
| `_MTaskAgsexButtonInit` | `_MTaskAgsexButtonInit@12` | `0x407af0` | Create a button | Open | UI menu state not modelled | 0x31 0x60 0x70 |
| `_MTaskAgsexButtonRun` | `_MTaskAgsexButtonRun@8` | `0x41ed84` | Run a button | Open | UI menu state not modelled | 0x75 |
| `_MTaskAgsexButtonRunHit` | `_MTaskAgsexButtonRunHit@8` | `0x41ed84` | Run a button hit test | Open | UI menu state not modelled | 0x75 |
| `_MTaskAgsexButtonWaitOff` | `_MTaskAgsexButtonWaitOff@8` | `0x407af0` | Close the button wait | Open | UI menu state not modelled | 0x31 |
| `_MTaskAgsexButtonWaitOn` | `_MTaskAgsexButtonWaitOn@8` | `0x407af0` | Open the button wait | Open | UI menu state not modelled | 0x31 |

Status tally: 9 handled, 49 open (48 captured, `_CTaskMoviePlay` refused by
name), 5 original-noop = 63.

<!-- BEGIN GENERATED DISPATCH TABLES -->
