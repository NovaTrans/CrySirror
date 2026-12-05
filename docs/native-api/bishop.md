# Bishop / BSXX developer reference

[All engines](README.md)

Mode: `adopt`.

Hand-maintained reference. There is no generated dispatch section here; the
format tables come from the static probe recorded below, not from an inventory
generator.

## ABI and host contract

The engine ships as `kkmp.exe` beside `data/Canvas.dll`, 15 `.bsa` archives,
`data/bsxx.dat` and `data/embed.bsa`. `bsxx.ini` carries the title identity as
UTF-16LE (`INGK2DL@BISHOP`, `淫獄の放課後2`, `DL版`) plus a 8-byte trailer whose
meaning is unobserved; the engine itself is title-independent.

Scripts arrive in two unrelated containers. `data/embed.bsa` holds `boot.lua`
as UTF-8 **Lua source text**; `data/bsxx.dat` is a compiled `BSXScript 3.3`
container whose payload is not a Lua chunk (no `\x1bLua` / `\x1bLJ` signature
anywhere in the 4,573,162-byte file). Native host names are reachable only
through the script call sites, because the engine binary is packed (see
`bishop-packed` below).

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| `boot.lua` source, `split`/`Store*`/`Restore*` | Shared `crysirror-lua` (`compile` front end, `Dialect::Lua51`) | Native `math`, `os`, `string` results; no host coroutine crossing. |
| `LoadExScript`, `OutputData`, `InputData` | Adapter `system` dispatch over the shared Lua VM | Argument shapes are known from call sites; returns are unobserved. |
| BSXScript label/scene flow (`boot`, `L00_001`, …) | Adapter `vm` over shared Lua, plus shared layer/animation services | 2,009 label names; waits are recorded per instruction once the stream is decoded. |
| `.layout` panels, buttons, fonts | Shared GlyphRun / retained UI / Layers | `base`, `"description font"`, `"category button"` keys; `max_state`, `pos`, `hit_region`. |
| `*_anim_sc.txt` timelines | Shared animation over Layers | `<layer fps begin end continue count>` with `<frame no opacity pos …>`. |
| `.bsg` / `.gsa` images, `BSS-Composition` layers | Shared `ImageDecoder` / `DecoderRegistry` | Decode is independent of this VM; layer spans compose through shared operations. |
| `.ogg` (Ogg Vorbis), `movie/*.mpg` | Shared `crysirror-audio` / `crysirror-video` | `ogg.dll`/`vorbis.dll` are the native decoders; `DSOUND.dll`, `WINMM.dll` the native output. |
| `save/common.dat`, `save/no###` | Client Save mount only | 32-byte ASCII hex prefix + binary body; native slot layout below. |
| Canvas and D3D9 surface | Host window/GPU boundary | `Canvas.dll` creates the surface; the engine never owns the OS window. |

### ABI profiles

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `bishop-bsa-v3` | Header `BSArc` + `c` @4, version i16 @8 = 3, index offset u32 @0xC; entries are 12 bytes (name offset u32 relative to the name area, data offset u32, size u32) and the NUL-terminated names follow the entry array | 15 sample archives (`embed.bsa` count 1, `define.bsa` 37, `sesys.bsa` 4) | Recognised ✅ |
| `bishop-bsa-v1` | Version 1 with 0x28-byte entries and fixed 0x20-byte names | GARbro `ArcFormats/Bishop/ArcBSA.cs` | Not reached by this sample; read path belongs to domain task 02.2 |
| `bishop-bsx-3.3` | Header `BSXScript 3.3\0` at 0x00; SHA-256 `2693ce5050e619f9…` | `data/bsxx.dat`, 4,573,162 B | Container decoded ✅; instruction semantics open ❓ |
| `bishop-canvas-d3d9` | `Canvas.dll` exports `?InitDIB@Canvas@@IAE_NHH@Z`, `?Render@Canvas@@QAE_NXZ`, `?ResizeScreen@Canvas@@QAEJHH@Z`; delay-load `d3d9.dll`; `Direct3DCreate9` present; GDI fallback imports `StretchDIBits`, `GetDC` | `data/Canvas.dll`, 397,312 B, PE32 x86, timestamp 1,389,172,944 | Boundary recognised ✅; pixel path unobserved |
| `bishop-packed` | 8 sections; 6 with all-zero names and characteristics `0xE0000040` (read+write+execute); entry RVA 0xbd9700 inside `.data`; whole-file entropy 7.9949; section-0 entropy 7.9996; the import table resolves one representative function per DLL (four for `kernel32.dll`); zero engine/Lua strings | `kkmp.exe` 9,737,216 B, SHA-256 `03abd735f4d2e844…`; `kkmp.exe.org` SHA-256 `107bfb99454cdcdc…` | Recognised ✅; packer identity not established |

`kkmp.exe.org` is the unpatched original and `kkmp.exe` is a copy with 8 changed
bytes: the import name string `user32.dll` becomes `Mai@KF.dll` and the function
`MessageBoxA` becomes `M0` (0x7166BD–0x7166C2 and 0x71679C–0x71679D; the
Authenticode table at 0x946600 is byte-identical in both files). `Mai@KF.dll`
carries `MaiDRMBuster.exe` strings, is imported only by the patched copy, and
redirects one native call; it is a launcher-side hook rather than engine
runtime (❓ inference from the import redirection, not from behaviour). Nothing
in the engine's own code differs between the two files.

## Execution

Startup order (static evidence, no execution observed):

1. `Startup.exe` reads `Startup.ini` (`Mutex = BISHOP_Launcher`,
   `Boot = .\boot.exe`, `Readme = manual\index.html`) and holds the UTF-16
   names `.\boot.exe`, `.\bsxxd.exe`, `.\demo.exe`, `bsxx.ini`, `disk.ini`.
2. `boot.exe` reads the registry key `Software\Bishop\` (`DataPath`, `path: [`,
   `exe: [` strings) and starts the engine image; the installed engine is
   `kkmp.exe`.
3. `kkmp.exe` imports `Canvas.dll!?ResizeScreen@Canvas@@QAEJHH@Z`, `ogg.dll`,
   `vorbis.dll`, `DSOUND.dll` and `WINMM.dll`, then mounts `data/*.bsa`.
4. `data/embed.bsa` is mounted and `boot.lua` runs: `math.randomseed(os.time())`,
   then `LoadExScript` for `ScrollBar`, `CHInfoWindow`, `territory`, `training`,
   `day_result`, `check_achievement`, then the `CommonData`/`PrivateData`
   store/restore helpers are defined.
5. `data/bsxx.dat` supplies the scene flow. Its label table begins
   `init_variable, init_position, boot, boot_end, title, opening` and continues
   through `L00_001 … L07_010`, so the first compiled entry is `boot` and
   `boot_end` closes it (❓ ordering inferred from the name table; not observed).

Execution model, recorded as far as the static data allows:

| Aspect | Evidence | Level |
| --- | --- | --- |
| Script container | One file, 4,573,162 B, header `BSXScript 3.3\0`, payload starts at 0x400 | ✅ |
| Header fields | +0x10 `0x400`, +0x14 3, +0x18 86, +0x1C 1, +0x20 `0xA8`, +0x24 0, +0x28 10, +0x2C `0x100` | ✅ values |
| Header field meaning | +0x10 matches the first payload offset; +0x20 matches the end of the two index tables; the rest are unassigned | ⚠️ |
| Directory | Table A: 10 × (offset, size) at 0x30; table B: 5 × (offset, size) at 0x80; both end at 0xA8 | ✅ |
| Directory consistency | Entries 2–14 chain with 0/4/6/8/12-byte gaps; entry 1 and entry 15 do not fit the (offset, size) reading | ✅ measured, meaning open |
| Record table @0xA8 | 2-byte tag `03 01` followed by an incrementing id, repeated to the end of the header | ✅ |
| Instruction stream | 0x400–0x169369 = 1,478,505 B; markers `00 12` ×39,476, `04 01` ×50,675, `01 01` ×49,657, `03 01` ×6,523; byte histogram dominated by `00` ×871,061 and `01` ×183,200 | ✅ counts; opcode meanings open |
| Compression / encryption | Global entropy 5.7672, opening 64 KiB blocks 2.5–3.0, closing blocks ≈6.8; strings decode directly, so the payload is neither compressed nor encrypted | ✅ |
| Bytecode dialect | `\x1bLua\x51`, `\x1bLua\x53`, `\x1bLJ` each ×0; ASCII `function`, `local `, `return` each ×0 | ✅ |
| Wait and choice model | `#select_value` / `#select_type` variables and `#result` in `is animeted #result , 1` imply a choice/settle wait | ❓ |

## Shared services

Capability mapping for the `adopt` boundary. Nothing in this section is
implemented yet; every entry names the shared service the adapter must call.

| Shared capability | Used for | Boundary kept in the adapter |
| --- | --- | --- |
| `crysirror_resource::{ArchiveFormat, Archive, FormatRegistry}` | `bishop-bsa-v3` and `bishop-bsa-v1` indexes, `.link` aliases, co-referencing entries | Archive mount order and native lookup policy (`define.bsa` maps three names to one offset, e.g. `ev01_008/009/011_3anim_sc.txt` at 0x665c). |
| `crysirror_image::{ImageDecoder, ImageSurface, DecoderRegistry}` | `.bsg` (colour × compression modes) and `.gsa` (`g01`–`g12`, `gs1`–`gs9`) | Pixel layout only; composition spans come from `BSS-Composition` and are layered by shared operations. |
| `crysirror_text` / GlyphRun | Message windows and the panel fonts in `.layout` | `fontface = ＭＳ 明朝`, `eudcfontface = bsxx.ttf`, size 17 in `bsxx.cfg`; native EUDC glyph choice stays here. |
| `crysirror_scene` retained layers and `animation::FrameSequenceClock` | `.layout` panels/buttons, the `*_anim_sc.txt` playlists | `max_state` button images, `hit_region`, `fps`/`begin`/`end`/`continue`/`count` and one `layer` index per frame; the sparse `eyecatch_*.txt` keyframes (`opacity`/`pos`, fractional `fps`) are refused by name (`SATD-bishop-layout`). |
| `crysirror_audio` (Ogg Vorbis) | `Voice*.bsa`, `bgm.bsa`, `sesys.bsa` | Native channel family per archive; `DSOUND.dll`/`WINMM.dll` are the reference output only. |
| `crysirror_video` (MPEG-1/2) | `data/movie/op.mpg`, `data/movie/staffroll.mpg` | Playback completion only. |
| `crysirror_lua` | `boot.lua` and every later `LoadExScript` unit | Dialect and library surface come from the shared VM; see the opcode ownership note. |
| Client Save mount | `save/common.dat`, `save/no000 … no026` | Native container only; game data stays read-only. |

Canvas and encoding facts used by the mapping:

- Canvas is 1024×768: `bsxx.cfg` states `width = 1024` and `height = 768`; the
  `.layout` files place buttons at `1024-(80+128)` and `pos:[696, 712]`.
- `Canvas.dll` is the only renderer boundary: it exports a `Canvas` class
  (`InitDIB`, `Draw`, `Render(RECT)`, `Render()`, `ResizeScreen`,
  `ResizeWindow`, `IsD3D`) and delay-loads `d3d9.dll` with
  `Direct3DCreate9`; GDI (`StretchDIBits`, `GetDC`) is the fallback path.
- Encoding is per resource, verified byte by byte: `bsxx.ini` UTF-16LE,
  `bsxx.cfg` and `boot.exe` string tables CP932, `boot.lua` and every
  `.layout`/`*_anim_sc.txt` UTF-8, `bsxx.dat` names and text UTF-16LE.
- Save container: `save/common.dat` is 40,123 B = a 32-byte ASCII hex prefix
  (`10cff27e7e0f930b43df201993d339ef`) plus a 40,091-byte body of entropy 0.0423
  with 118 non-zero bytes. Slot files `no000`–`no026` (55,290–57,611 B) start
  with the **same** prefix, so it is a title constant and not a body hash; a
  slot then holds a u32 at +0x20 and UTF-16LE `2026/03/27`, `13:15:36`,
  `map_base1b`, `place1_event_bar1`, `place4_event_bar2V` (a scene snapshot).
  Deeper field semantics are unobserved.

## Implementation tables

### Native API denominator

Denominator: 分母完整 — 638 rows, enumerated in
[`crates/crysirror-bishop/src/system.rs`](../../crates/crysirror-bishop/src/system.rs)
(`API`), which is the single truth; this reference does not repeat the rows.

| Namespace | Rows | Source of the row |
| --- | ---: | --- |
| `native:<rva>` | 580 | distinct `op 0x60` immediate targets in the system-script program table |
| `dynamic:<record-rva>` | 53 | `op 0x60` records whose slot 0 is a variable operand |
| `global:` | 3 | host names `boot.lua` calls: `LoadExScript`, `OutputData`, `InputData` |
| `expr:` | 2 | expression operators `random` and `is animeted` |

Status: 3 `Handled`, 0 `OriginalNoop`, 635 `Open`; every row is one of those
three — a half-implemented row is not a status here — and no row returns nil for
a value. The three `Handled` rows are the complete contracts
verified byte by byte against their bodies: `native:201abc`
(`rtl.WideStringLength`), `native:207444` (NUL-terminated length) and
`native:229a58` (`sysutils.ExtractFilePath`).

The 635 `Open` rows carry ten SATD keys: `SATD-bishop-001` win32 import layer
(148), `-002` Delphi string-header operations (222), `-003` `rtl-strscan` (4),
`-004` managed string heap (5), `-005` virtual dispatch (11), `-006` mislabelled
bodies (4), `-007` `ForceDirectories` (1), `-008` unmapped targets (182), `-009`
variable targets (53) and `-010` named host entries (5). They are registered in
[`SATD.md`](../../crates/crysirror-bishop/SATD.md).

**Provenance.** The table is static. It comes from the unpacked engine image —
the private analysis output of 02.1b/02.1c, which stays outside every
repository — not from a run: the copy carries no licence file, so the packer's
self-check ends the emulated process at 491.1 M instructions with its
"Internal Protection Error" and `ExitProcess`, before any `.bsa` open or Lua
probe. The loader that would register the Lua surface therefore never executes,
which is why the classes are code signatures rather than symbol names: two of
the two rows labelled `rtl-string-hash` are `FillChar` and the `Random` LCG.

### Lua dialect and library surface

`boot.lua` is UTF-8 source in the Lua 5.1 dialect: `#result + 1`, `..`,
`string.gmatch`, `string.sub`, `math.randomseed`, `os.time`, `--` comments, and
no `goto`, `//`, bitwise or `\x` escapes. `data/COPYING_lua` reads
"Copyright (c) 1994-2011 Lua.org, PUC-Rio.", which is the Lua 5.1 era. The
shared `crysirror-lua` `compile` front end covers this text, and the Lua 5.1
number/`arg`/`__len` rules (`Dialect::Lua51`) are the dialect the adapter must
select.

### Script opcodes

The **BSXScript instruction catalogue is owned by the shared `crysirror-lua`
profile documentation**, not by this reference; no independent opcode table is
kept here. No such profile exists yet: `crysirror-lua` has four front ends
(source text, Lua 5.3 chunks, Lua 5.1 chunks, LuaJIT bytecode) and the
`bsxx.dat` payload matches none of them, so the catalogue is empty and the gap
is registered for ADR 0105 review rather than filled locally. Until that
review closes, the instruction stream stays `Open` and any run must fail
visibly instead of decoding bytes as Lua.

## Dynamic dispatch

Native lookup is name-based in three separate namespaces; they are not merged
into one table.

| Namespace | Shape | Sample | Count |
| --- | --- | --- | --- |
| Script labels | `[A-Za-z0-9_]+`, NUL-terminated UTF-16LE | `init_variable`, `boot`, `boot_end`, `title`, `opening`, `L00_001_select`, `L07_010` | 2,009 |
| Resources and objects | NUL-terminated UTF-16LE; `bg…`, `bgm…`, `map_…`, `eyecatch_…`, `place*_bar*` | `bg01004ab`, `bgm02`, `map_base1b`, `staffroll`, `ActionType1` | 18,208 strings |
| Script variables | `#name`, plus one `@name` object | `#day`, `#time`, `#result`, `#select_value`, `#nanako.progres`, `@museum_state` | 167 `#` / 1 `@` |
| Expression operators | Infix/prefix fragments embedded as UTF-16LE strings | `random <set>`, `random #w,5`, `is animeted #result , 1` | 4 fragments |

Lookup rules that follow from the evidence:

- `.link` units are alias records, and the archive index also maps several names
  to one payload (`define.bsa`: `ev01_008_3anim_sc.txt`, `ev01_009_3anim_sc.txt`
  and `ev01_011_3anim_sc.txt` all start at 0x665C). Identity is therefore the
  path, not the offset, and a decoder must not deduplicate by offset.
- `@museum_state` is the only object instance name in the container, so object
  dispatch is keyed by (name, method) with a single observed receiver; it must
  not be generalised into a class table without further evidence.
- `#`-prefixed variables carry dotted suffixes (`#nanako.ev1`, `#kazuha.mapX`,
  `#yume.position`), so the store is a flat dotted-name map rather than nested
  tables.
- The four expression fragments are the whole dynamic-name surface observed in
  the container; `random` and `is animeted` are operators of the script
  expression evaluator, not Lua functions.

## Evidence

### Source and static evidence

All numbers above come from read-only probes of the owner's installed copy at
`~/Downloads/黑教室/解压/黒の教室/`, run on 2026-12-05. No file under the game
root was written, moved or renamed.

| Artefact | Size | SHA-256 |
| --- | ---: | --- |
| `kkmp.exe` | 9,737,216 | `03abd735f4d2e844dfc793c5ddeca2fde45b941ae2c639b7d779f527b9ceec48` |
| `kkmp.exe.org` | 9,737,216 | `107bfb99454cdcdc15f892a67d11fd7a59d2f18362770825a6dbba6c8e525876` |
| `data/Canvas.dll` | 397,312 | `78617a55b79c426deb65e9a1adf134caaaeb6b8390afbecc42cd812bfa904de2` |
| `data/bsxx.dat` | 4,573,162 | `2693ce5050e619f9c1928582ed1bebd719009a874b00639e64a04df7d9145858` |
| `data/embed.bsa` | 1,274 | `e1c81fb825d51ccf99423ddb585771bc2a866904f8d924bf000e27e72b3b7d9a` |

Probe methods: PE header/section/import-data-directory walk, per-section and
per-64 KiB Shannon entropy, ASCII and UTF-16LE string census, NUL-terminated
UTF-16LE string extraction per declared region, BSA index walk over the name
area, and byte-diff between the two engine images. No original binary was
executed, and no emulator, debugger or Wine layer was involved.

Two earlier readings are corrected here by the byte evidence: the container
payload is **not** opaque (it decodes as UTF-16LE names and text), and the
sample's Japanese `の` byte pairs are coincidence — the text is UTF-16LE Chinese,
not CP932 source.

### Compilation

This reference records no build result of its own: the crate joined the
workspace with 02.2, and every compilation statement belongs to
[`docs/validation/bishop.md`](../validation/bishop.md) §编译, where it is bound
to a command. The shared crates the mapping depends on were not modified.

### Behaviour

No gameplay observation exists for this engine, and the original engine was
never executed: the packer's self-check stops even the emulated runtime (see
Provenance above). Every `Open` row is a contract to be implemented, not a claim
about runtime behaviour. What has been run is the read-only census over one
installed copy, recorded with its command and date in
[`docs/validation/bishop.md`](../validation/bishop.md) §行为; this file stays a
reference.

## Archive and image evidence (02.2/02.3)

Second read-only pass over the same installed copy (2026-12-05). The numbers
below are the evidence behind `crates/crysirror-bishop/src/archive.rs` and
`src/image.rs`; the algorithms come from GARbro `ArcBSA.cs`, `ArcBSC.cs`,
`ImageBSG.cs` and `ImageGSA.cs` at commit
`b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0` (recorded with per-file SHA-256 in
`crates/crysirror-bishop/SOURCE.json`).

### BSA index census

All 15 `data/*.bsa` files are version 3 (`BSArc` + `c` @4, index offset @0xC at
the tail). Entry counts and name-area sizes:

| Archive | Entries (incl. markers) | Index offset | Name area | Directory markers |
| --- | ---: | ---: | ---: | ---: |
| `embed.bsa` | 1 | 1,253 | 9 B | 0 |
| `define.bsa` | 37 | 100,536 | 773 B | 0 |
| `sesys.bsa` | 4 | 34,517 | 46 B | 0 |
| `bgm.bsa` | 17 | 70,108,571 | 170 B | 0 |
| `Voice01.bsa` | 2,630 | 192,626,006 | 43,835 B | 70 |
| `Graphics.bsa` | 869 | 231,559,510 | 13,112 B | 84 |
| `GraphicsBU.bsa` | 1,358 | 494,460,658 | 21,264 B | 190 |
| `GraphicsEV1.bsa` | 1,547 | 1,611,324,307 | 29,496 B | 62 |
| `GraphicsEV2.bsa` | 1,751 | 1,456,844,874 | 33,718 B | 64 |
| `GraphicsEV3.bsa` | 804 | 732,916,361 | 15,183 B | 36 |

The name area always ends exactly at the last name's NUL
(`max(name_offset) + name length + 1 = file length - names_base`), so the
16 MiB name-area cap is two orders of magnitude above the observed maximum.
Markers nest: `Graphics.bsa` opens `>map` then `>bar` before `map/bar/*.bsg`,
and every `<` closes one level. `Graphics.bsa` record 239 is
`\x91\xce\x89\x9e\x95\\.txt`, which decodes as `対応表.txt` only under CP932.
Co-referencing extents are common, not exceptional: `define.bsa` maps
`ev01_008/009/011_3anim_sc.txt` to 0x665C, and the 108 `.link` units under
`system/strip/co/*/link/` share extents in pairs
(`co010012.link` and `co010013.link` both read `co010011`, 8 bytes each), so
entry identity must be the reconstructed path.

### BSG census

Across `Graphics.bsa`, `GraphicsEV2.bsa` and `GraphicsEV3.bsa` the eight
observed colour/compression pairs are (0,2)×4,742, (0,1)×1,321, (2,1)×810,
(1,2)×103, (1,1)×22, (2,0)×15, (0,0)×1 and (2,2)×1 — eight of the nine
combinations; (1,0) has no retail witness and is covered by a synthetic
fixture only.

- Compression 0 stores pixels interleaved. `museum_bgv_close.bsg`
  (`system/museum`, 128×120, 61,440 data bytes) decodes to a single RGB value
  under the interleaved BGRA reading (total variation 0) while a planar
  reading yields total variation 5,159,719; its alpha plane holds 9,345 zeros,
  5,262 opaque bytes and 60 anti-aliased 251s.
- Compression 1/2 store one plane at a time with pixel stride 4 (indexed:
  stride 1). For `bg/bg01001ab.bsg` the three LZ planes declare 584,422 /
  565,185 / 545,784 bytes and each consumes exactly `declared - 5` bytes after
  its control byte, which fixes the LZ header as control byte + i32 length
  covering control, length and body.
- `BSS-Composition` layer walks: `Graphics.bsa` holds 161 compositions
  (one layer ×157, two ×1, 30 ×2, 43 ×1) and `GraphicsBU.bsa` holds 704 (one
  ×582, two ×122). All 865 walks start at 0x20 and end exactly at the entry
  end, each layer spanning `0x40 + i32@+0x36`; no composition carries trailing
  bytes.
- Indexed frames: 26 of 27 in `Graphics.bsa` carry palette offset 0 (hit
  masks). The one with a palette, `system/talk/item0_hit.bsg` (682×40),
  stores 1,024 palette bytes after its 432 data bytes (64 + 432 = 496); the
  entries are BGRX with a zero fourth byte (`00 00 00 00 01 01 01 00 …`, a grey
  ramp).

### GSA

No `.gsa`, `.g01`–`.g12` or `.gs1`–`.gs9` file exists in the sample tree, and
no BSA entry uses those extensions, so GSA stays reference-only: the decoder
follows `ImageGSA.cs` (2×2 block predictor, planes alpha-first for BGRA32,
LSB-first bit stream, 5-6-5 expansion for `type & 0x80`) and is verified by
synthetic fixtures. `GsaFormat.Signature` is `0x4D428E8C` compared against a
little-endian u32, i.e. the file begins `8C 8E 42 4D`; the earlier
`8C 8E 50 4D` note in the domain design is inconsistent with the reference
and is not implemented.
