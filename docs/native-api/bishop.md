# Bishop / BSXX developer reference

[All engines](README.md)

Mode: `adopt`.

Hand-maintained reference. There is no generated dispatch section here; the
format tables come from the static probe recorded below, not from an inventory
generator.

## ABI and host contract

The engine ships as `kkmp.exe` beside `data/Canvas.dll`, 15 `.bsa` archives,
`data/bsxx.dat` and `data/embed.bsa`. `bsxx.ini` carries the title identity as
UTF-16LE (a product id, the title name and an edition tag) plus an 8-byte
trailer whose meaning is unobserved; the engine itself is title-independent.

Scripts arrive in two unrelated containers. `data/embed.bsa` holds `boot.lua`
as UTF-8 **Lua source text**; `data/bsxx.dat` is a compiled `BSXScript 3.3`
container whose payload is not a Lua chunk (no `\x1bLua` / `\x1bLJ` signature
anywhere in the 4,573,162-byte file). In the packed binary the native host
names are reachable only through the script call sites; the measured names and
bodies come from the runtime dump (02.1c, §Native API denominator).

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| `boot.lua` source, `split`/`Store*`/`Restore*` | Shared `crysirror-lua` (`compile` front end, `Dialect::Lua51`) | Native `math`, `os`, `string` results; no host coroutine crossing. |
| `LoadExScript`, `OutputData`, `InputData` | Adapter `system` dispatch over the shared Lua VM | Argument shapes are known from call sites; returns are unobserved. Since 02.10.10 the two save bindings map the script's own `Store*`/`Restore*` helpers onto the rewritten session store (§Rewritten save); this is not the native stream. |
| BSXScript label/scene flow (`boot`, `L00_001`, …) | Adapter `vm` over shared Lua, plus shared layer/animation services | 2,010 labels decoded (02.10d); the executor lands the `0x38` marker, the `0x12` mov, the `0x08` guard and the `0x03`/`0x09`/`0x0A`/`0x04` transfers; `0x1E`/`0x27`/`0x35` run a keyframe-start / frame-wait declared mapping; the rest of the compact engine commands (`0x1F–0x32`/`0x37`/`0x3F–0x41`) and the conditional jumps stay ❓ (02.10e). |
| `.layout` panels, buttons, fonts | Shared GlyphRun / retained UI / Layers | `base`, `"description font"`, `"category button"` keys; `max_state`, `pos`, `hit_region`. |
| `*_anim_sc.txt` timelines | Shared animation over Layers | `<layer fps begin end continue count>` with `<frame no opacity pos …>`. |
| `.bsg` / `.gsa` images, `BSS-Composition` layers | Shared `ImageDecoder` / `DecoderRegistry` | Decode is independent of this VM; layer spans compose through shared operations. |
| `.ogg` (Ogg Vorbis), `movie/*.mpg` | Shared `crysirror-audio` / `crysirror-video` | `ogg.dll`/`vorbis.dll` are the native decoders; `DSOUND.dll`, `WINMM.dll` the native output. |
| `save/common.dat`, `save/no###` | Client Save mount only | 32-byte ASCII hex prefix + binary body; native slot layout below. The rewritten save (02.10.10) writes `bishop/rewrite/no###` beside it and never touches these files. |
| Canvas and D3D9 surface | Host window/GPU boundary | `Canvas.dll` creates the surface; the engine never owns the OS window. |

### ABI profiles

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `bishop-bsa-v3` | Header `BSArc` + `c` @4, version i16 @8 = 3, index offset u32 @0xC; entries are 12 bytes (name offset u32 relative to the name area, data offset u32, size u32) and the NUL-terminated names follow the entry array | 15 sample archives (`embed.bsa` count 1, `define.bsa` 37, `sesys.bsa` 4) | Recognised ✅ |
| `bishop-bsa-v1` | Version 1 with 0x28-byte entries and fixed 0x20-byte names | GARbro `ArcFormats/Bishop/ArcBSA.cs` | Not reached by this sample; read path belongs to domain task 02.2 |
| `bishop-bsx-3.3` | Header `BSXScript 3.3\0` at 0x00; SHA-256 `2693ce5050e619f9…` | `data/bsxx.dat`, 4,573,162 B | Container, label table and instruction lengths decoded ✅ (02.10d); operand/flow semantics open ❓ (02.10e) |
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
5. `data/bsxx.dat` supplies the scene flow as a **single-byte-opcode bytecode**
   program (design §02.10.6). Its label table begins `init_variable`(0),
   `init_position`(1), `boot`(2), `boot_end`(3), `title`(4), `opening`(5),
   `L00_001`(6) and continues through `L07_010` (2,010 names, no duplicates).
   The label graph is `boot`(2) → `boot_end`(3) as the only edge out of boot,
   `title`(4)/`opening`(5) with **zero** label-edge references, and
   `opening`(5) → `L00_001`(6); `prologue`(17) → `main`(18) with `main`'s
   self-loop. `boot → boot_end → title → first scene` is therefore not a
   static chain: the engine selects `title`/`opening` itself, and that
   selection rule (name / fixed id / external event) is not recovered ❓
   (`SATD-bishop-subset-arrival`).

Execution model, recorded as far as the static data allows (02.10d/02.10e):

| Aspect | Evidence | Level |
| --- | --- | --- |
| Script container | One file, 4,573,162 B, header `BSXScript 3.3\0`; `@0x2C` code offset `0x100`, `@0x30` code length `0x169369`; code block `[0x100, 0x169469)` | ✅ |
| Header fields | +0x10 `0x400` ❓, +0x14 3, +0x18 `0x56`, +0x1C 1, +0x20 alias-table offset `0xA8`, +0x24 0, +0x28 alias count `0xA`, +0x2C `0x100`, +0x30 `0x169369`, +0x34 `0x90DE` | ✅ values; `@0x10`/`@0x34` meanings ⚠️; `@0x20`/`@0x28` = the API-variable alias table (next row) |
| API-variable aliases | `0xA8`: 10 × `(u16 id, u16 kind, u32 slot)`; kinds 0x102 engine cell / 0x103 script variable; `0 → 0`, `1 → 1`, `2 → 2`, `10 → 3`, `1000 → 4`, `100..104 → 5..9`; the runtime CScript keeps the table pointer/count at +0x50/+0x54 (dump 0x57E00C8 / 10) and resolves ids through it (0x44B7A0) | ✅ read from the copy's `data/bsxx.dat`; ✅ dump pointer/count |
| Descriptors | 14 × (u32 offset, u32 size) at 0x38..0xA8; [0] label index `(0x169470, 0x3ED0 = 2,010×8)`, [1] label names `(0x16D340, 0xF934)`; descriptors 2–13 are the object/variable/message tables | ✅ measured; last size `0x2E73E6` leaves the file ❓ |
| Label table | 2,010 × (u32 code offset, u32 name offset); name offsets count UTF-16 code units from 0x16D340; every entry is a `0x38 <id>` marker on an instruction boundary (2,010/2,010, identity) | ✅ |
| Instruction stream | Linear decode of `[0x100, 0x169469)`: 128,338 instructions, 46 opcode values, 0 unknown, end exactly 0x169469 | ✅ |
| Instruction lengths | `0x00/0x01/0x02/0x0A/0x0B` 1; `0x03–0x09` 5; `0x0C–0x19` 18; `0x1A–0x1C`/`0x3D` 12; `0x1D = 4×v2+v1+6`; `0x1E–0x32`/`0x3F–0x41` 1; `0x33` 13; `0x34/0x36/0x38` 5; `0x35/0x37/0x39` 1; `0x3A–0x3C` 18; `0x3E = 5 + 4×n` | ✅ lengths (tool cross-check); operand semantics mostly ❓ |
| Operand shapes | `0x34`'s u32 is `0xFFFFFFFF` in 43/43 sample occurrences; `0x36`'s u32 is a label-range value (0x745–0x7D7, 82 occurrences) plus one `0xFFFFFFFF`; `0x33` is op + three u32 (slot, value, message; 86 sites, values {1,2}, slots 0..85); `0x1D` v2 ∈ {0,1,2} | ✅ measured; the select-family meanings are recovered (§Rewritten game-scene execution), the rest ❓ |
| Compression / encryption | Global entropy 5.7672, opening 64 KiB blocks 2.5–3.0, closing blocks ≈6.8; strings decode directly, so the payload is neither compressed nor encrypted | ✅ |
| Bytecode dialect | `\x1bLua\x51`, `\x1bLua\x53`, `\x1bLJ` each ×0; ASCII `function`, `local `, `return` each ×0 | ✅ |
| Wait and choice model | the select family is recovered (§Rewritten game-scene execution): `0x33`/`0x34` raise the menu and the pick lands in `#select_type` through alias id 1000 | ✅ select family; the `#select_value` writer and the `#result` settle wait stay ❓ |

## Shared services

Capability mapping for the `adopt` boundary. Nothing in this section is
implemented yet; every entry names the shared service the adapter must call.

| Shared capability | Used for | Boundary kept in the adapter |
| --- | --- | --- |
| `crysirror_resource::{ArchiveFormat, Archive, FormatRegistry}` | `bishop-bsa-v3` and `bishop-bsa-v1` indexes, `.link` aliases, co-referencing entries | Archive mount order and native lookup policy (`define.bsa` maps three names to one offset, e.g. `ev01_008/009/011_3anim_sc.txt` at 0x665c). |
| `crysirror_image::{ImageDecoder, ImageSurface, DecoderRegistry}` | `.bsg` (colour × compression modes) and `.gsa` (`g01`–`g12`, `gs1`–`gs9`) | Pixel layout only; composition spans come from `BSS-Composition` and are layered by shared operations. |
| `crysirror_text` / GlyphRun | Message windows and the panel fonts in `.layout` | `fontface = ＭＳ 明朝`, `eudcfontface = bsxx.ttf`, size 17 in `bsxx.cfg`; native EUDC glyph choice stays here. |
| `crysirror_scene` retained layers and `animation::{FrameSequenceClock, sample_integer_line}` | `.layout` panels/buttons, the `*_anim_sc.txt` playlists, the `eyecatch_*.txt` sparse keyframe tracks | `max_state` button images, `hit_region`, `fps`/`begin`/`end`/`continue`/`count` and one `layer` index per frame; [`image::EyecatchTimeline`](../../crates/crysirror-bishop/src/image.rs) decodes the 15 sparse `opacity`/`pos` keyframe documents (fractional `fps` in thousandths) and samples them through the shared `sample_integer_line`; the `.layout` parser still refuses that family by name (`SATD-bishop-layout`). |
| `crysirror_audio` (Ogg Vorbis) | `Voice*.bsa`, `bgm.bsa`, `sesys.bsa` | Native channel family per archive; `DSOUND.dll`/`WINMM.dll` are the reference output only. |
| `crysirror_video` (MPEG-1/2) | `data/movie/op.mpg`, `data/movie/staffroll.mpg` | Playback completion only. |
| `crysirror_lua` | `boot.lua` and every later `LoadExScript` unit | Dialect and library surface come from the shared VM; see the opcode ownership note. |
| Client Save mount | `save/common.dat`, `save/no000 … no026`; `bishop/rewrite/no000 … no026` | Native container kept read-only; the rewritten session save is the adapter's own schema-1 file (design §02.10.10). Game data stays read-only. |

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
- Text face: `bsxx.cfg` `[default font]` declares `size = 17`,
  `fontface = ＭＳ 明朝` and `eudcfontface = bsxx.ttf`. The shipped
  `data/bsxx.ttf` is the EUDC face only — 11 glyphs, 10 cmap entries
  (`あいうえ`, `♪`, `＠`, `U+E000`–`U+E003`), no kanji — so it cannot set the
  message text; the Mincho face is a Windows system font the install does not
  ship and no host alias carries that name. Every `Visual::Text` therefore
  names the host's registered face `"default"`
  ([`vm::TEXT_FACE`](../../crates/crysirror-bishop/src/vm.rs)), the alias
  `crysirror-launch` `load_fonts` installs for every engine. The retail *title*
  face stays unproven (`SATD-bishop-text-face`); an empty face is refused by
  the shared state (`invalid: text style`) and is never submitted
  (`bishop_text_layers_name_the_host_face`).
- Save container: `save/common.dat` is 40,123 B = a 32-byte ASCII hex prefix
  (`10cff27e7e0f930b43df201993d339ef`) plus a 40,091-byte body of entropy 0.0423
  with 118 non-zero bytes. Slot files `no000`–`no026` (55,290–57,611 B) start
  with the **same** prefix, so it is a title constant and not a body hash; a
  slot then holds a u32 at +0x20 and UTF-16LE `2026/03/27`, `13:15:36`,
  `map_base1b`, `place1_event_bar1`, `place4_event_bar2V` (a scene snapshot).
  Deeper field semantics are unobserved. The rewritten save (design §02.10.10)
  is a separate adapter-defined file under `bishop/rewrite/no###`; it does not
  parse, rewrite or overwrite this native container.

## Implementation tables

### Native API denominator

Denominator: complete — two measured surfaces; each is fully counted below or
in code, and neither counts the other's rows.

| Surface | Rows | Where the rows live |
| --- | ---: | --- |
| Lua-bound native API (engine → script host surface) | 50 | this section, table below |
| System-script record program (`op 0x60` call surface) | 638 | [`API`](../../crates/crysirror-bishop/src/system.rs), the single truth |

#### Lua-bound native API (02.1c)

The engine builds one Lua state, opens the bundled standard libraries and
registers its own host functions, all inside the state builder at RVA 0x3EAF0
(one caller, RVA 0x44D1EC). The registry is table-driven: each entry is a
`{name, impl}` pair and the loop walks until the impl dword is zero.

```
03eb0f  90                nop
03eb10  6a 00             push 0                    ; nup = 0
03eb12  50                push eax                  ; entry.impl
03eb13  8b 07             mov eax,[edi]             ; L
03eb15  50                push eax
03eb16  e8 a5 1b 0f 00    call 0x5306c0             ; lua_pushcclosure(L, impl, 0)
03eb1b  8b 8e d0 83 57 00 mov ecx,[esi+0x5783d0]   ; entry.name
03eb21  8b 17             mov edx,[edi]
03eb23  51                push ecx
03eb24  52                push edx
03eb25  e8 56 1f 0f 00    call 0x530a80             ; lua_setglobal(L, name)
03eb2a  43                inc ebx
03eb2b  8d 34 dd 00 00 00 00  lea esi,[ebx*8]
03eb32  8b 86 d4 83 57 00 mov eax,[esi+0x5783d4]   ; next impl
03eb38  83 c4 14          add esp,0x14
03eb3b  85 c0             test eax,eax
03eb3d  75 d1             jne 0x43eb10             ; until impl == 0
```

The helper shapes are the Lua 5.2 ABI measured in the same dump: the setter
0x530A80 indexes pseudo-index 2 (`push 2` → `LUA_RIDX_GLOBALS`) before the
table write, the getter 0x5307C0 mirrors it, and 0x5306C0 stores an 8-byte
value with tag `0x7FF7A516` (light C function) at `L->top` and advances it by
8 for the `nup = 0` path. The runtime carries
`$LuaVersion: Lua 5.2.0  Copyright (C) 1994-2011 Lua.org, PUC-Rio $` at RVA
0x165240 and opens the 5.2 library list (`_G`, `package`, `coroutine`, `table`,
`io`, `os`, `string`, `bit32`, `math`, `debug`; openers at RVA 0x165578).

**Completeness anchor.** A `{name, impl}` pair binds nothing by itself, so the
enumeration is anchored on the registration code: the engine reaches the global
namespace only through the five `lua_setglobal` call sites (RVAs 0x3EB25,
0x3EB56, 0x4479D, 0x4484D, 0x44905) and the four `luaL_Reg` arrays handed to
the register helper (call site 0x444792 with array 0x1782F8, 0x4447D5 with
0x1782E0, 0x444842 with 0x178330, 0x444885 with 0x178318). Every set site lies
in the 0x3EAF0 tree; the remaining `luaL_Reg` call sites are the bundled Lua
library openers (RVA ≥ 0x13B8B0). A read-only scan of every name/code pair in
the image (`bishop_lua_bindings.py`, private) returns no other engine array.

**Denominator.** 50 named entries: 44 global functions (26 native API + 1
`print` + 17 drawing), 2 global module tables (`DIB`, `DIBText`) and 4 module
member functions. The two module tables also carry the object protocol
(`__gc`/`__tostring` bodies at RVAs 0x444640/0x4446A0 and 0x4446D0/0x444750,
`__index`/`__metatable` names at RVAs 0x17894C/0x178954); those are
metamethods, not named script entries, and are not counted.

The purpose column restates the verbatim name, which is the surface the script
sees; no argument or return semantics are claimed for a body that is recorded
but not decoded.

**Native API table.** 26 entries at RVA 0x1783D0, terminator at RVA 0x1784A0,
registered by the loop above.

| id | name | role | dump evidence (name RVA / implementation RVA / first instruction) | status |
| --- | --- | --- | --- | --- |
| `lua:03d850` | GetCFGKey | config key lookup | 0x17819C / 0x03D850 `sub esp,0x20c; mov eax,[0x598384]` | Open（SATD-bishop-lua-native） |
| `lua:03d8f0` | GetCFGString | config string read | 0x17818C / 0x03D8F0 `push -1; push 0x55e69b` | Open（SATD-bishop-lua-native） |
| `lua:03da40` | GetScenarioValue | scenario value read | 0x178178 / 0x03DA40 `push -1; push 0x55e6db` | Open（SATD-bishop-lua-native） |
| `lua:03db70` | SetScenarioValue | scenario value write | 0x178164 / 0x03DB70 `push -1; push 0x55e6db` | Open（SATD-bishop-lua-native） |
| `lua:03dc80` | ScenarioLabelJump | scenario label jump | 0x178150 / 0x03DC80 `push -1; push 0x55e69b` | Open（SATD-bishop-lua-native） |
| `lua:03dd80` | ScenarioLabelCall | scenario label call | 0x17813C / 0x03DD80 `push -1; push 0x55e69b` | Open（SATD-bishop-lua-native） |
| `lua:03de80` | ScenarioLabelReturn | scenario label return | 0x178128 / 0x03DE80 `call 0x44cf80; mov ecx,[eax+0xcc]` | Open（SATD-bishop-lua-native） |
| `lua:03dee0` | GetDB | game database read | 0x178120 / 0x03DEE0 `push esi; mov esi,[esp+8]` | Open（SATD-bishop-lua-native） |
| `lua:03df10` | SetDB | game database write | 0x178118 / 0x03DF10 `sub esp,8; push esi` | Open（SATD-bishop-lua-native） |
| `lua:03dfc0` | AddDB | database accumulate | 0x178110 / 0x03DFC0 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |
| `lua:03e070` | GetDBItemName | database item name | 0x178100 / 0x03E070 `push ebx; mov ebx,[esp+8]` | Open（SATD-bishop-lua-native） |
| `lua:03e0f0` | GetAchievementID | achievement id | 0x1780EC / 0x03E0F0 `push esi; push edi` | Open（SATD-bishop-lua-native） |
| `lua:03e130` | GetAchievementInfo | achievement info | 0x1780D8 / 0x03E130 `push esi; mov esi,[esp+8]` | Open（SATD-bishop-lua-native） |
| `lua:03e180` | CheckAchievement | achievement check | 0x1780C4 / 0x03E180 `push esi; mov esi,[esp+8]` | Open（SATD-bishop-lua-native） |
| `lua:03e1f0` | UnlockAchievement | achievement unlock | 0x1780B0 / 0x03E1F0 `mov eax,[esp+4]; push 0` | Open（SATD-bishop-lua-native） |
| `lua:03e210` | GetMuseumAchievementRate | museum completion rate | 0x178094 / 0x03E210 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |
| `lua:03e330` | OpenCSVDB | open a CSV database | 0x178088 / 0x03E330 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |
| `lua:03e510` | OutputData | save write | 0x17807C / 0x03E510 `push ebp; mov ebp,esp` | pending (subset 16; the rewritten save covers it) |
| `lua:03e680` | InputData | save read | 0x178070 / 0x03E680 `push -1; push 0x55e668` | pending (subset 16; the rewritten save covers it) |
| `lua:03e820` | PlaySystemSE | system sound effect | 0x178060 / 0x03E820 `sub esp,0x20c; mov eax,[0x598384]` | Open（SATD-bishop-lua-native） |
| `lua:03e8a0` | LoadExScript | load a script unit | 0x178050 / 0x03E8A0 `sub esp,0x20c; mov eax,[0x598384]` | implemented (subset-1 binding; native body not decoded) |
| `lua:03e930` | IsHitDecisionKey | decision-key hit test | 0x17803C / 0x03E930 `call 0x48f620; call 0x430f60` | Open（SATD-bishop-lua-native） |
| `lua:03e960` | PushKey | key push | 0x178034 / 0x03E960 `mov eax,[esp+4]; push 0` | Open（SATD-bishop-lua-native） |
| `lua:03ea00` | SetSysButtonShortcut | system button shortcut set | 0x17801C / 0x03EA00 `mov eax,[esp+4]; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:03ea30` | GetSysButtonShortcut | system button shortcut read | 0x178004 / 0x03EA30 `call 0x44cf80; mov edx,[esp+4]` | Open（SATD-bishop-lua-native） |
| `lua:03ea60` | RecReplay | replay recording | 0x177FF8 / 0x03EA60 `sub esp,0x204; mov eax,[0x598384]` | Open（SATD-bishop-lua-native） |

**Drawing and `print`.** 17 entries at RVA 0x178340, terminator at RVA
0x1783C8, registered by the loop at RVA 0x4448F4; `print` (name RVA 0x1784A8)
is pushed and set directly at RVAs 0x3EB49/0x3EB56, and the same body
0x43CFD0 is also installed as the state panic hook through RVA 0x52FD00 at
0x3EB63.

| id | name | role | dump evidence (name RVA / implementation RVA / first instruction) | status |
| --- | --- | --- | --- | --- |
| `lua:043980` | DIBInit | DIB initialise | 0x178868 / 0x043980 `sub esp,8; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:043a20` | DIBCopy | DIB copy | 0x178860 / 0x043A20 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |
| `lua:043b90` | DIBFill | DIB fill | 0x178858 / 0x043B90 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |
| `lua:043c60` | DIBReverseColor | DIB colour inversion | 0x178848 / 0x043C60 `sub esp,0x14; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:043db0` | DIBGradationRect | DIB gradient rectangle | 0x178834 / 0x043DB0 `sub esp,0x1c; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:043ec0` | DIBGetWidth | DIB width | 0x178828 / 0x043EC0 `push esi; mov esi,[esp+8]` | Open（SATD-bishop-lua-native） |
| `lua:043ef0` | DIBGetHeight | DIB height | 0x178818 / 0x043EF0 `push esi; mov esi,[esp+8]` | Open（SATD-bishop-lua-native） |
| `lua:043f20` | DIBIsHit | DIB hit test | 0x17880C / 0x043F20 `push ebx; push esi` | Open（SATD-bishop-lua-native） |
| `lua:043f80` | DIBSetState | DIB state set | 0x178800 / 0x043F80 `push esi; push edi` | Open（SATD-bishop-lua-native） |
| `lua:043fd0` | DIBSetView | DIB view set | 0x1787F4 / 0x043FD0 `push ecx; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:044040` | DIBIfHitThenSetState | conditional DIB state | 0x1787DC / 0x044040 `push ebx; push ebp` | Open（SATD-bishop-lua-native） |
| `lua:0440d0` | RGBA | colour pack | 0x1787D4 / 0x0440D0 `sub esp,8; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:044150` | DrawLine | line draw | 0x1787C8 / 0x044150 `sub esp,0x30; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:0443d0` | DrawText | text draw | 0x1787BC / 0x0443D0 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |
| `lua:044520` | DrawAsciiText | ASCII text draw | 0x1787AC / 0x044520 `sub esp,8; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:0445c0` | UpdateObject | object update | 0x17879C / 0x0445C0 `push ecx; call 0x44cf80` | Open（SATD-bishop-lua-native） |
| `lua:044600` | DrawObject | object draw | 0x178790 / 0x044600 `mov eax,[esp+4]; push esi` | Open（SATD-bishop-lua-native） |
| `lua:03cfd0` | print | engine print | 0x1784A8 / 0x03CFD0 `push ebp; mov ebp,esp` | Open（SATD-bishop-lua-native） |

**Module members.** `DIB` (name RVA 0x1788AC) and `DIBText` (0x1788CC) are
created and set as globals at RVAs 0x4479D and 0x4484D; both tables are
`Open` under the same key, and their members come from the `luaL_Reg` arrays
at RVAs 0x1782F8 and 0x178330.

| id | name | role | dump evidence (name RVA / implementation RVA / first instruction) | status |
| --- | --- | --- | --- | --- |
| `lua:0436e0` | New | DIB object constructor | 0x178890 / 0x0436E0 `mov ecx,[esp+4]; call 0x443570` | Open（SATD-bishop-lua-native） |
| `lua:0436f0` | Create | DIB object create | 0x178888 / 0x0436F0 `sub esp,0xc; push ebx` | Open（SATD-bishop-lua-native） |
| `lua:0437a0` | CreatePlane | DIB plane create | 0x17887C / 0x0437A0 `push ebx; push ebp` | Open（SATD-bishop-lua-native） |
| `lua:043810` | CreateFont | font object create | 0x178870 / 0x043810 `sub esp,0x210; mov eax,[0x598384]` | Open（SATD-bishop-lua-native） |

**Status.** 1 is implemented (the subset-1 binding; the native body of `lua:03e8a0` LoadExScript is not decoded), 2
are pending (native container; the rewritten save covers them) (`lua:03e510` OutputData, `lua:03e680`
InputData, subset row 16), 47 `Open` under `SATD-bishop-lua-native`;
1 + 2 + 47 = 50. The `global:` rows of `API` are the same three names at the
record program's call sites; the rows above are their native bodies.

**Address space.** Every number in this subsection is a module RVA
(VA − 0x400000). Both dumps are flat images from base 0x400000, so the same
number is also the file offset in either file; these rows cite
`image.run1.bin` (runtime dump). The static unpack `kkmp.unpacked.bin` is zero
across the whole name pool (RVAs 0x177FF8–0x1788E0, checked as one all-zero
range) and ciphertext at every implementation RVA in the tables: the binding table is virtualized
— neither the names nor the bodies exist in the packed image, both are readable
only in the runtime dump, so a static-only analysis cannot name this surface.
The runtime dump (dump1, Wine 11.0, one attach) is the only readable source and
stays outside every repository; `bishop_lua_bindings.py` (private) reproduces
the census and `disasm_at.py <va> <len>` reproduces any excerpt above.

#### System-script record program (02.1d)

Denominator: complete — 638 rows, enumerated in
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

**Provenance.** The record-program table is static. It comes from the unpacked
engine image (the private output of 02.1b and 02.1d, outside every repository),
not from a run: the copy carries no licence file, so the packer's self-check
ends the emulated process at 491.1 M instructions with its "Internal Protection
Error" and `ExitProcess`, before any `.bsa` open or Lua probe. The classes are
code signatures rather than symbol names: two of the two rows labelled
`rtl-string-hash` are `FillChar` and the `Random` LCG. This surface is
independent of the Lua binding tables above; neither count moves with the
other.

### 六单元原生 API subset (02.10b)

Mode: `adopt`; design gate §02.10.2. The subset is the native API surface the
six `LoadExScript` units (`ScrollBar`, `CHInfoWindow`, `territory`, `training`,
`day_result`, `check_achievement`) may rely on, enumerated by three criteria
and held as a table in
[`SUBSET`](../../crates/crysirror-bishop/src/system.rs). A reachable sample
subset is never passed off as the whole inventory (D3).

**Enumeration criteria.**

1. ① `boot.lua` call surface: lines 30–35 request the six units by bare string
   literal (no concatenation, no table lookup); lines 42–54 wrap
   `OutputData`/`InputData` in the two save helpers (private read-only probe
   `six_units_probe.py` / `six-units-probe.log`).
2. ② Record-level census: the 3,382 `op 0x60` records of the 33,987-entry
   program table give 580 distinct immediate targets and 53 records whose
   slot 0 is a variable operand; with the 5 named host/expression rows they
   form the 638-row `API` denominator (02.1d, `native-targets.tsv`).
3. ③ Minimal path: label entries `boot` (0xd8c), `boot_end` (0xeab), `title`
   (0xefa), `opening` (0xf48) and the first scene label `L00_001` (0x37a97)
   in the 2,010-pair label table at 0x169470 (names at 0x16D340, offsets in
   UTF-16 code units).

**Arrival verdict.** The label pairs are offsets into the 1,478,505-byte code
block `0x100–0x169469`, which is a **single-byte-opcode bytecode** stream, not
the source of the 0x48-byte records (design §02.10.6: the record program is the
Enigma protection shell's statically resident start-up VM). The boot path's
label-edge arrival set is `{boot, boot_end}`; `title`/`opening` carry zero
label-edge references and are selected by the engine, whose rule is ❓
(`SATD-bishop-subset-arrival`). The 580 immediate + 53 variable `op 0x60`
targets are that Enigma VM's call surface, not a BSXScript host-call form —
`data/bsxx.dat` carries no host-call shape — so per-target arrival on this
program is unproven for every census id: this leaf promotes none of the 580
immediate + 53 variable rows, and no census row changes status — the three
complete string contracts stay `Handled`, the other 630 stay `Open` under
their existing keys. What the shipped data does prove is the ① call surface,
the record form and the 102-value catalogue (02.11a–c), which are the
implemented rows below.

**Subset table.** Status: implemented = adapter or shared code serves the row;
pending = the six units need it and the rewrite (02.10c) owns it; `Open` = not
reached (or arrival unproven), nothing implemented or promised.

| # | subset项 | 枚举来源 | status | 落位 | 共享能力 / adopt 边界 | SATD |
|---|---|---|---|---|---|---|
| 1 | LoadExScript binding (six unit names recorded in call order; a body-less unit fails by name) | ① boot.lua 30-35 | implemented | vm.rs#Bridge | crysirror_lua host functions | — |
| 2 | LoadExScript unit registry (six names to entry table, names verbatim) | ① boot.lua 30-35 | pending | vm.rs (02.10c) | adapter-only unit policy | SATD-bishop-script-registry |
| 3 | BSXScript record decode (0x48-byte form, slot width check) | ② container | implemented | vm.rs#Record::decode | adapter-only record form | — |
| 4 | Record execution (102-value catalogue over 10 dispatch ranges) | ② census | implemented | vm.rs#Record::execute | adapter-only opcode semantics | — |
| 5 | Native dispatch seam (0x60/0x231 to call_native, machine and host) | ② census | implemented | system.rs#call_native, vm.rs#Machine::step_native | crysirror_core HostServices | — |
| 6 | Complete Delphi string leaves (WideStringLength, NUL length, ExtractFilePath) | ② census | implemented | system.rs | crysirror_lua string values | — |
| 7 | Remaining Delphi string-header operations | ② census; ③ arrival unproven | Open | system.rs | crysirror_lua string values | SATD-bishop-002 |
| 8 | Managed string heap, refcount and container clear | ② census; ③ arrival unproven | Open | system.rs | adapter-only string-cell policy | SATD-bishop-004 |
| 9 | VMT slot dispatch | ② census; ③ arrival unproven | Open | system.rs | adapter-only object model | SATD-bishop-005 |
| 10 | Random LCG and the expression operators (random, is animeted) | ② census; bsxx.dat expressions | pending | system.rs (expression evaluator) | adapter-only seed policy, crysirror_core session seeds | SATD-bishop-006 |
| 11 | Script variables and object fields (#day, #result, #select_*, @museum_state) | ② variable table; ③ arrival unproven | pending | vm.rs (02.10c) | adapter-only variable store | SATD-bishop-variable-store |
| 12 | Text and UI (message window, name, choices, info window, scroll bar) | ③ minimal path title/enter | pending | crysirror_text binding (02.10c) | crysirror_text and crysirror_scene layers | SATD-bishop-unit-bindings |
| 13 | Input consumption (click, wheel, key to script wait) | ③ minimal path title/enter | pending | vm.rs (02.10c) | crysirror_core InputFrame | SATD-bishop-unit-bindings |
| 14 | Image, composition and layers (backgrounds, panels, buttons) | ③ minimal path title/first scene | implemented | image.rs/layout.rs | crysirror_image and crysirror_scene | — |
| 15 | Audio (BGM, SE, voice) | ③ minimal path first scene | pending | crysirror_audio binding (02.10c) | crysirror_audio | SATD-bishop-unit-bindings |
| 16 | Save OutputData and InputData | ① boot.lua 42-54 | pending（原生容器）；the rewritten save covers it (implemented)（§Rewritten save） | vm.rs + save.rs | crysirror_core Save mount | SATD-bishop-save |
| 17 | Variable-operand call targets (53 op 0x60 records) | ② census | Open | system.rs | adapter-only variable store | SATD-bishop-009 |

Rows 1–16 are the design §02.10.2 entries in order (row 6 is its item 6 split
into the three complete leaves and the remaining `rtl-string-op` rows); row 17
adds the dynamic half of criterion ②. Counts: 6 implemented, 7 pending, 4 `Open`.

**Attribution (02.10d, design §02.10.6).** Rows 3–4's "0x48-byte record" is
the Enigma protection-shell VM's statically resident record program, **not**
`data/bsxx.dat`: the container is a single-byte-opcode bytecode stream whose
decode/execution is the `### BSXScript program` table above. Rows 3–4 stay
`implemented` for that record VM (installed through `Machine::with_record_program`);
the bytecode program lands the label/marker decode, the marker execution and
the entry seam, and refuses every unproven opcode
(`SATD-bishop-bsx-semantics`).

**共享能力映射（adopt 边界）.** Every unit binds through a shared API; the
engine's policy stays in the adapter. The table rows above carry the same
boundary token in their last-but-one column.

| Capability | Shared API | Engine policy kept in the adapter |
|---|---|---|
| Text | `crysirror_text` and `crysirror_scene` layers | Message-window geometry, EUDC glyph choice, UTF-16LE source decoding, wait/settle policy |
| Layer | `crysirror_scene` retained layers and composition | Unit panel/button layer policy, `hit_region`, scroll-bar range and paging |
| Image | `crysirror_image` decoders over `crysirror_scene` composition | `BSS-Composition` span order and resource lookup only |
| Audio | `crysirror_audio` (Ogg Vorbis) | Native archive/channel family assignment and BGM/SE/voice policy |
| Input | `crysirror_core InputFrame` | Click/wheel/key to script wait and choice settle; no private event loop |
| Save | `crysirror_core Save mount` | Native container layout stays unread; the rewritten session snapshot (schema 1, `bishop/rewrite/no###`) and its transactional commit are the adapter's own (design §02.10.10); game assets stay read-only |

**Dispatch seam.** `call_native(machine, host, id, args)` carries the design's
machine/host parameters; the record machine's CALLHOST (0x60) and NATIVECALL
(0x231) forms materialise their target, map it through `target_id` (`VA −
0x400000`) to its `native:<rva>` row and dispatch here. An unlisted id fails as
not in the inventory; an `Open` row fails with its id and SATD key; a
variable-slot 0x60 target keeps the dynamic-id refusal (`SATD-bishop-009`). The
machine passes no script values yet — a record's argument block is guest
memory (record+8 for 0x231, the pushed token for 0x60) and its translation is
unproven, so an argumented row refuses on arity instead of receiving
fabricated values. `SATD-bishop-dispatch-seam` records the remaining host
continuation and return-to-index gaps.

### 六单元最小重写与视觉可用验收（02.10c）

Mode: `adopt`; design gate §02.10.3. `LoadExScript` now registers the six
units as rewritten native modules in
[`units`](../../crates/crysirror-bishop/src/units/mod.rs); the retail bodies
are in no shipped `data/` file, so this is a rewrite with its own minimal
entry contract, not a recovery (`SATD-bishop-script-registry`).

**Status: the six rewritten units are pending replacement.** They are
adapter-owned rewrites, not the retail bodies; each row below stays listed as a
rewrite that the native-API subset extraction replaces when the original unit
bodies or their entry interface are recovered. Nothing here counts as a
restoration, and the implemented column describes the rewrite's own entries only.

**Registry.** The six names are matched verbatim, in `boot.lua` order
(`ScrollBar` with capital `B`, `CHInfoWindow`, `territory`, `training`,
`day_result`, `check_achievement`). Each call returns the unit's entry table:
a shared-VM Lua table of host functions (one id per entry) whose metatable
`__index` is a host function that fails naming the unit, the unknown entry and
the declared entries — an unknown entry never resolves to nil. A second
`LoadExScript` of the same unit is **idempotent** (same table, same state):
`Machine::boot` only flags `booted` on success, so a boot script that re-runs
after a mid-boot failure must not be poisoned by its own earlier loads;
`bishop_rewritten_units_reach_title_frame` pins it (`a == b` across two loads).
An unknown unit name fails with the six names (`SATD-bishop-script-registry`).

**Unit table.** implemented = the minimal rewrite serves the entry; `Open` = the
design row is not reached by the minimal path (or its variable source/geometry
is undecoded), the entry is declared and fails by name.

| Unit | Responsibility (minimal rewrite) | Input → output | Shared boundary | Entry state | Visible failure |
|---|---|---|---|---|---|
| `ScrollBar` | message/dialogue scroll bar: range, position, drag/paging | range/position + `InputFrame` → scroll-offset event | shared text layout + shared input; ⊘ private scroll rendering | `show`, `place`, `set_range`, `scroll`, `offset` implemented; wheel 待共享输入轴 | unknown parameter/method → named error, message window stays on its page |
| `CHInfoWindow` | chapter info window: timed static text show/hide | UTF-16LE text + duration → shared text layer | shared text/layer commands | `show`, `hide` implemented | decode failure, empty body or unknown parameter → named error, window not shown (⊘ silent empty window) |
| `territory` | territory/map panel | map variable + selection → panel layer + variable write | shared image/layer/input | `enter`, `select` `Open` | entering fails by name, ⊘ blank panel |
| `training` | training menu | item table + selection → panel + variable write | shared text/input | `open`, `select` `Open` | ditto |
| `day_result` | day-result screen | `#day`/`#result` → result panel | shared text/layer | `show` `Open` | ditto |
| `check_achievement` | achievement check (no UI) | variable snapshot → boolean/event | adapter variable store | `check` `Open`; ⊘ `OriginalNoop` | unknown condition/entry → named `Open` |

**Delivery path and its limit.** The shared command stream is the observable
frame: `CHInfoWindow.show` submits `Command::PutVisual` with a shared
`Visual::Text` (UTF-16LE decoded, `simple-horizontal-v1`), `hide`/timer expiry
submits `RemoveVisual`, and `Machine::step` feeds its `InputFrame` to
`ScrollBar` (primary-button drag over the placed track → integer offset
event). The positive anchor drives this path on a synthetic fixture:
`boot.lua` requests the six units (retail order), the fixture keeps the entry
tables and calls the two implemented units, the boot tick ends at the title
frame boundary (`VmYield::WaitUntil`) with one text command as the title
frame, then a wait-loop record yields per tick and a drag moves the offset.
The **retail** `boot.lua` only loads the units and never calls an entry, and
the retail title composition sits in the `data/bsxx.dat` bytecode whose
operand and flow semantics are undecoded (`SATD-bishop-bsx-semantics`) with
every CALLHOST row `Open`, so no retail title frame is claimed. The game text
after 开始 is the declared start of the next section (`enter` is reached, the
first line is `#msg:0`).

**Failure keys.** Unknown/Open entry names →
`SATD-bishop-unit-entries`; argument shapes, empty text and UTF-16LE decode →
`SATD-bishop-unit-parameters`; wheel paging (the shared `InputFrame` has no
wheel axis) → `SATD-bishop-unit-input`. The negative anchor
`bishop_rewritten_units_unknown_entry_fails_by_name` pins every refusal.

**Subset-table relation.** The 02.10b table above measures the *native* subset
(five rows still `pending`); 02.10c lands the adapter side of row 2 and the
shared text/input paths of rows 12/13 for the rewrite's own entry surface, but
the original unit bodies and their exact entry interface remain absent, so the
native rows keep their status and the gaps stay registered.

### Lua dialect and library surface

`boot.lua` is UTF-8 source in the Lua 5.1 source dialect: `#result + 1`, `..`,
`string.gmatch`, `string.sub`, `math.randomseed`, `os.time`, `--` comments, and
no `goto`, `//`, bitwise or `\x` escapes. `data/COPYING_lua` reads
"Copyright (c) 1994-2011 Lua.org, PUC-Rio.", a notice shared by Lua 5.1 and
5.2.0; the measured runtime is Lua 5.2.0 (the `$LuaVersion` resource at RVA
0x165240, the 5.2 library list at RVA 0x165578 with `bit32`, and the
`LUA_RIDX_GLOBALS` = 2 pseudo-index in the binding setter, 02.1c). The
shared `crysirror-lua` `compile` front end covers this text, and
`Dialect::Lua51` stays the selected front end because `boot.lua` uses no
5.2-only construct; a unit that does would have to revisit the dialect, and
the unit bodies are absent (`SATD-bishop-script-registry`).

### BSXScript program (02.10d/02.10e)

The `data/bsxx.dat` program is a **single-byte-opcode bytecode** (design
§02.10.6), decoded by [`script::BsxProgram`](../../crates/crysirror-bishop/src/script.rs)
and executed by [`vm::Machine`](../../crates/crysirror-bishop/src/vm.rs):

| Aspect | Fact | Level |
| --- | --- | --- |
| Container | signature `BSXScript 3.3\0`; `@0x2C` code offset `0x100`, `@0x30` code length `0x169369`; 14 descriptors at 0x38 | ✅ |
| Label table | 2,010 × `(code offset, name offset)` at 0x169470; names at 0x16D340 in UTF-16 **code units**; entry = `0x38 <id>` on a boundary | ✅ (2,010/2,010) |
| Instruction decode | length table per the execution table above; 128,338 instructions, 46 values, 0 unknown, end 0x169469 exact | ✅ |
| Label graph | `boot`(2)→`boot_end`(3) only edge out of boot; `title`(4)/`opening`(5) zero in-edges; `opening`(5)→`L00_001`(6); `prologue`(17)→`main`(18) self-loop | ✅ |
| Executed | `0x38` marker (identity, one per label); `0x12` mov (typed destination 2 engine / 3 variable / 4 argument register, source 0 integer / 1 name / 3 variable / 5 true; ids range-checked against the symbol tables); `0x08` guard (enters the block it precedes); `0x03` goto, `0x09` call and `0x0A` return (bounded return stack), `0x04` jump to the validated offset operand; the compact commands `0x1E` (start the named object's mounted keyframe track), `0x27`/`0x35` (wait their second argument in frames of the active track's clock) under the declared mapping below; `0x1D` display message (variant + message-pool index + speaker index, the pool's own UTF-16LE text through the shared text surface; see the game-text section) | 已落地 |
| Refused | the other 18-byte operators (`0x0C–0x11`/`0x13–0x19`/`0x3A–0x3C`), `0x1A–0x1C`/`0x3D` (operand field measured — the `0x12` destination field — but the effect is not in the shipped data), the compact engine commands `0x1F–0x32`/`0x37`/`0x3F–0x41` (named with their measured argument registers; the four `0x37` engine-entry-body sites hand off to the scene manager instead — next section), the select family `0x33`/`0x34` (executed only under the Game-scene policy — §Rewritten game-scene execution), the `0x36/0x3E` payloads, `0x01/0x02/0x0B`, `0x05/0x06` conditional jumps, `0x07/0x39` (no sample site); `0x00` runs the measured reset to label `boot` under the Game policy and keeps the recorded halt on the strict face (§BSXScript opcode table) | ❓ `SATD-bishop-bsx-semantics` |
| Symbol tables | descriptors 2/3 = 18,209 object names (`black`, `warning`, `title`, …); 6/7 = 168 script variables (`#day` … `#x_count`); `0x12` operand ranges match both counts exactly | ✅ |
| Machine anchor | `bishop_bsx_boot_reaches=title:0xf47:0x37` (the retail `boot` body executes its five commands, falls through `boot_end` into the `title` body, and reaches the `0x37` handoff); `bishop_bsx_title_reaches=title:0xf47:0x37` (four title movs, `0x37` handoff). 02.10g refroze both assertions from "0x37 refused" to "0x37 handoff"; the strings are unchanged | ✅ tests |
| Engine entries | `title`/`opening` are selected by the engine (rule ❓); the adapter exposes them, and the start label, by exact name (`Machine::entry`/`enter`); the four entry-body `0x37` sites hand off to the scene manager keyed by the **staged name operand** — command 28 (0x40E489) reads `arg1`, and 0x44AA64 only advances the pc by one — with the containing label used only to refuse a mis-staged name (`entry::SceneManager`, design §02.10.8) | ❓ `SATD-bishop-subset-arrival`, `SATD-bishop-entry-rewrite` |
| Record seam | the Enigma 0x48-byte record program is not `data/bsxx.dat`; it is installed through `Machine::with_record_program`, and no production boot feeds it | ✅ two-VM split (design §02.10.6) |

The label/offset operands are decoded, validated and exposed as graph facts
(`BsxProgram::label_edges`, `label_closure`; a may-reach closure over label
operands only). The transfer family is now executed with the evidence the
sample fixes: all 5,208 `0x09` sites name a label whose entry is a `0x38`
marker, 1,835 of the 1,924 `0x0A` sites end a label block (including
`init_variable`, the first label `opening` calls, whose block ends exactly on
the next label's marker), all 103 `0x03` sites and all 778 `0x04` sites land
on label entries / instruction boundaries, and the external `BSXScript_Tool`
names the same forms (`0x03 goto`, `0x04 jump`, `0x09 call`, `0x0A return`).
The `0x08` guard keeps its entered-block reading (its skip direction stays
undecoded), and the conditional `0x05`/`0x06` jumps stay refused because their
condition is produced by the preceding 18-byte operator, whose result model is
not decoded. The retail boot path now runs from `boot`(0xd8c) through
`0x12`(0xd91), `0x08`(0xda3), the first `0x1e`(0xdcc) command block, the
`boot_end` body into `title`(0xefa), and stops at the entry-body tail
`0x37`(0xf47): `bishop_bsx_boot_reaches=title:0xf47:0x37`.

**The `0x1E`–`0x32` family is the compact engine-command family, not the
record VM's flag/flow family.** Two independent facts separate the opcode
spaces: this stream's `0x1D` is display-message with `4×v2+v1+6` operands
(37,000 sites) while record `0x1D` at handler 0x754E46 is CLC; this stream's
`0x12` is the typed mov above while record `0x12` is the string-op handler
0x754950. The command operand layout is measured over every site: each opcode
is immediately preceded by an exact contiguous run of `arg1..argN` register
writes (`0x12` destination kind 4), with a fixed arity per opcode —

| Command arity | Opcodes (sample sites) |
| --- | --- |
| 1 argument | `0x2D` (213), `0x2E` (811), `0x2F` (474), `0x30` (1,432), `0x31` (1,220), `0x37` (26) |
| 2 arguments | `0x1E` (5,177), `0x21` (2,336), `0x22` (165), `0x26` (312), `0x27` (7,036), `0x2C` (452), `0x32` (1,959), `0x35` (28), `0x3F` (37) |
| 3 arguments | `0x23` (25), `0x28` (227) |
| 4 arguments | `0x1F` (1,885), `0x2A` (344), `0x2B` (412) |
| unmeasured | `0x39`/`0x40`/`0x41` (no sample site) |

The argument values are engine resources — BGM names (`0x2C` = `bgm04`), SE
names (`0x2E` = `se09232`), voice names (`0x30` = `03_03999_008`), scene names
(`0x1E` = `black`, `bg01001ab`) and expression strings (`0x37` =
`is animeted #result , 1`) — so the family is a statement language over the
engine command table. That table is not in the readable image (`BSXScript`
ASCII/UTF-16, `bsxx`, the length table and the header field constants all have
0 hits in `kkmp.final.bin`; the only readable dispatcher 0x753B36 and its
tables 0x753B90/0x753C96/0x753D08 belong to the record VM). The commands
outside the declared mapping below are therefore refused by name with their
measured arguments and the `SATD-bishop-bsx-semantics` key: the block is the
**named stop that needs the undecoded command table**, not a guessed effect.

**Compact command mapping (declared).** Two readings are fixed by the shipped
data without the command table, and are landed as an adapter decision labelled
as such — pinned by tests, never presented as an observed engine effect
(`SATD-bishop-bsx-semantics`):

| Fact | Measure |
| --- | --- |
| `0x1E` arg1 | a descriptor 2/3 name at every one of 5,177 sites |
| `0x1E` arg2 | integer; `16` ×2,106, `1` ×1,879, `2` ×1,036, `11`/`17` … |
| `0x27` args | integer pairs; `(1,5)` ×5,153, `(0,0)` ×1,513, `(1,3)` ×364, `(25,3)` ×355, `(26,20)` ×1, `(1,10)` ×5 |
| `0x35` args | integer pairs; `(1,0)` ×13 (all `*_replay_begin`), `(0,5)` ×7, `(2,1)` ×7, `(0,150)` ×1 (`boot`) |
| `0x37` arg1 | a descriptor 2/3 name at all 26 sites; the engine-entry bodies end on it (`title`→`title`, `opening`→`op`, `staffroll`→`staffroll`, `map_main`→`custom map`); the `eyecatch_*` blocks stage expression strings instead |
| `boot` sequence | `0x1e(black,1) 0x27(1,5) 0x1e(warning,1) 0x27(26,20) 0x35(0,150) 0x1e(black,1) 0x27(1,10)`; `boot_end` `0x1e(black,1) 0x27(0,0)` |
| `black` cross-reference | `eyecatch_black.txt`: fps 29.97, frames 0–150, opacity 0→100 |

The declared reading: `0x1E` starts the named object's animation track at the
track's first frame (objects without a mounted track play nothing — the corpus
names 18,209 objects but `define.bsa` carries 15 `eyecatch_*.txt` tracks, so
"no track" is a measured state, not an error); `0x27`/`0x35` wait their second
argument in frames of the active track's clock (the machine frame constant when
none plays). `boot`'s `0x35(0,150)` therefore waits exactly the black
timeline's 150 frames. The machine exposes the per-frame `opacity`/`pos`
samples ([`vm::EyecatchPlayback`](../../crates/crysirror-bishop/src/vm.rs)) and
mounts the decoded tracks through `Machine::mount_eyecatch`; no visual is
fabricated (the shared `Visual` enum has no solid/alpha rectangle). `0x37`
keeps no decoded effect: the command table that would tell the engine what to
do with it remains outside the readable image. The four engine-entry-body
sites hand off to the adapter scene manager as a declared rewrite (next
section, `SATD-bishop-entry-rewrite`); the other 22 sites stay the named stop.
What stays undeclared: what the leading integers select, why two wait opcodes
exist, and how the sampled opacity/position reach a screen — all under
`SATD-bishop-bsx-semantics`.

The retail `boot` body (0xd8c–0xeab) is: `mov engine,-1`; the
`0x08 boot_end` guard; `0x1e(name[0] black, 1); 0x27(1, 5);
0x1e(name[1] warning, 1); 0x27(26, 20); 0x35(0, 150); 0x1e(name[0], 1);
0x27(1, 10)`. `boot_end` (0xeab) repeats `0x1e(black, 1); 0x27(0, 0)`, and
`title` (0xefa) resets three script variables, stages name 2 `title` and ends on
`0x37` (§The title body census). Cross-reference: the
`black` argument resolves to the `eyecatch_black.txt` timeline in `define.bsa`
(fps 29.97, frames 0–150, opacity 0 → 100), which is where the boot body's
`150` also appears — the declared mapping acts on that pointer: `0x35(0,150)`
waits the same 150 frames on the mounted track's clock.

### Engine entry handoff (declared rewrite, 02.10g)

The `0x37` engine effect is unreadable, so the four entry-body sites hand off
to the adapter-owned scene manager under a **declared rewrite**
(`SATD-bishop-entry-rewrite`): the handoff key is the **staged name operand**
(command 28 at 0x40E489 reads `arg1`; Fetch handler 0x44AA64 only advances the
pc by one), the containing label gates which sites are entry bodies, and nothing
here is an observed engine behaviour.

| Entry-body site | Site shape | Scene-manager action |
| --- | --- | --- |
| `title`@0xf47 | last instruction of the body; next is the `opening` marker | the body is measured first (its `0x33`/`0x1d` counts, §The title body census); a body carrying either stops the handoff by name, otherwise the machine suspends at the site (pc does not advance, suspended steps are frame waits) and the scene becomes `title` |
| `opening`@0x118f | followed by `0x03 goto prologue(17)` | named skip; the machine advances past the one-byte command and continues |
| `staffroll`@0x2555 | last instruction of the body | named `Open`; the machine stays suspended |
| `map_main`@0x514a | followed by an 18-byte operator and a branch | named `Open`; the machine stays suspended |

The other 22 `0x37` sites (expression strings in `eyecatch_*` blocks) keep
the named stop. The seams are `entry::{EntryKind, EntryHandoff, Scene,
SceneManager}` and `Machine::{take_entry_handoff, suspended,
advance_past_handoff}`; the scene state machine is `Boot → Title → Game →
Blocked { message }`. 开始 (the title menu's start item) resumes the recorded
continuation 0xf48 — the `opening` body — which stages `black`, waits twice,
calls `init_variable`/`init_position`, reaches its own `0x37 op` movie site (a
named skip) and ends in `0x03 goto prologue(17)`. `prologue` runs implemented
operations up to `0x03 goto main(18)`, whose first `0x1B` runs the declared
timer inside the Game-scene execution policy (§Rewritten game-scene execution
below) and keeps the `SATD-bishop-bsx-semantics` named stop outside it. The
entry-rewrite state machine is an engine-entry controller, not a script unit: it
adds no `LoadExScript` registry entry and changes neither the boot chain nor
`units()`.

### The title body census (02.10i)

Read-only census of the retail `data/bsxx.dat` (4,573,162 B, SHA-256
`2693ce50…`) through the crate's decoder; `code` offsets index the code block
(`@0x2C` = 0x100, so file offset = code + 0x100).

**The `title` body.** Label id 4, name `title`, entry code 0xefa (file 0xffa);
the body runs to the next label entry, `opening` (id 5) at 0xf48, so it is six
instructions and 78 bytes:

| Code | File | Instruction | Operand |
| --- | --- | --- | --- |
| 0xefa | 0xffa | `0x38` marker | label 4 |
| 0xeff | 0xfff | `0x12` mov | script variable 161 `#museum_cg_rate` ← 0 |
| 0xf11 | 0x1011 | `0x12` mov | script variable 162 `#museum_st_rate` ← 0 |
| 0xf23 | 0x1023 | `0x12` mov | script variable 0 `#day` ← −1 (the new-game sentinel) |
| 0xf35 | 0x1035 | `0x12` mov | argument register 1 ← descriptor 2/3 name 2 `title` |
| 0xf47 | 0x1047 | `0x37` | one byte; the entry command |

**The body draws nothing and presents no menu.** It carries zero `0x33`
select-option sites, zero `0x34` select-end sites and zero `0x1d`
display-message sites, so no title item, caption or line is script-provided.
The title UI is the engine's: command 28 (0x40E489) hands the staged name
`title` and the post-site pc 0xf48 to the named dispatcher, and the `title`
entry runs 0x417680, which is inside the packed image and not readable. The
same census over the whole program: 86 `0x33` sites and 43 `0x34` sites, and
every one of the 86 sits inside one of 43 story `*_select` bodies (two options
each; the first is `L00_001_select`, id 7 at 0x39bed, sites 0x39c16/0x39c47,
slots 0/1, values 1/2, message-pool entries 271/272) — none in `title`. The
2,010-entry label table names no `config`, `save`, `backlog`, `auto`, `skip` or
`menu` label, so no title item could `0x03` into one.

**What that settles.** The delivery runs the adapter's rewritten title menu
(§next) **as the documented fallback**, and that mode is recorded, not assumed:
[`entry::SceneManager::on_handoff`](../../crates/crysirror-bishop/src/entry.rs)
measures the body through
[`script::BsxProgram::label_body`](../../crates/crysirror-bishop/src/script.rs)
first and refuses a body that carries a `0x33`/`0x1d` site of its own by name,
so a copy whose title had a script surface is never drawn over. The true-VM
half of the title is the body itself: the three resets and the `0x37` run
through the machine on the boot chain (`boot` → `boot_end` 0xeab–0xefa falls
through into the `title` marker), and 開始 resumes the measured continuation
0xf48 (`opening`). Re-run: `PC2A_BISHOP_GAME=<installed copy> cargo test -p
crysirror-bishop --release --test vm bishop_bsxx_title_menu` re-derives every
row above, and
`bishop_bsxx_title_menu_script_surface_stops_by_name` pins the refusal.

### Rewritten title scene (02.10h)

**rewritten title scene — not a restoration, and the delivery's documented
fallback.** The retail `title` body carries no player surface (§The title body
census: zero `0x33`/`0x34`/`0x1d` sites), so no title menu can come from the
script, and the retail title UI's layout, order, wording, input and behaviour
all sit in the unreadable engine (the title/opening start functions are not
locatable in readable code sections), so the title scene below is defined by
this adapter, not reconstructed (`SATD-bishop-title-scene`). The delivery's
mode is recorded beside the body it was measured from
(`adapter::diagnostics().title_menu = {"mode": "rewritten-fallback", …}`). What
the shipped data supports:

| Item | Asset (`Graphics.bsa`) | Caption (adapter string table) | Behaviour | State |
| --- | --- | --- | --- | --- |
| 1 | `system/title/title_menu_start.bsg` | 开始 | `SceneManager::start_game` resumes the measured continuation 0xf48 (`opening`) and switches to the Game scene | implemented |
| 2 | `system/title/title_menu_load.bsg` | 读取 | lists the first rewritten save slot, a second confirm loads it into the Game scene; no save is a named diagnostic. **rewritten save — not a restoration** (§Rewritten save, `SATD-bishop-save`) | implemented |
| 3 | `system/title/title_menu_config.bsg` | 设置 | named diagnostic: the body has no option site and the label table names no `config` label | disabled |
| 4 | `system/title/title_menu_museum.bsg` | 博物馆 | named diagnostic: the script keeps museum counters only (`#museum_cg_rate`/`#museum_st_rate`) and the museum engine is undecoded | disabled |
| 5 | `system/title/title_menu_opening.bsg` | 开场 | named diagnostic (`data/movie/op.mpg` exists, the playback mapping is not landed) | disabled |
| 6 | `system/title/title_menu_quit.bsg` | 退出 | named diagnostic (session close belongs to the host) | disabled |

The item set is the readable `Graphics.bsa` index (the six entries are
present in the retail index in exactly this order; the `bsxx.dat` text pool has
zero exact matches for the captions, so the captions are not passed off as
script text). The background is `system/title/title_base.bsg` decoded with
`decode_bsg` (`BSS-Composition` layers split by `composition_parts`),
published through `HostServices::publish_image_resource` and drawn as a shared
`Visual::Sprite` on the 1024×768 canvas; the menu is six shared `TextRun`s
with `SIMPLE_TEXT_LAYOUT`, each naming the host face (`vm::TEXT_FACE`), the
selected item highlighted with a leading `▶` cursor. Input is the shared `InputFrame` with `buttons::{UP, DOWN, ENTER,
ESCAPE}` — the native key table beyond `boot.lua`'s four key constants is
unreadable, so the mapping is the adapter's own: directions move the cursor
cyclically, confirm activates, cancel resets the cursor and clears the
diagnostic line. `title_hit.bsg` hit semantics are not established ⚠️, so the
pointer is not consumed and the button bitmaps are item-set evidence only. 开始
switches to the Game scene: the machine resumes the `opening` body, follows its
`0x03 goto prologue(17)` and runs `prologue`/`main` under the Game-scene
execution policy (below), and an operator outside the execution table becomes a
visible `Blocked` diagnostic drawn through the shared text surface and kept in
`diagnostics` — the session stays alive, and confirming a stop opens the
declared game text (next section).
Missing or undecodable title assets are decorative diagnostics and the text
menu continues (⊘ silent empty panel).

### Game text and the 0x1b unary form (02.10c)

**The `0x1B` measurement.** `prologue` executes natively (`0x1e`/`0x27`,
`init_variable`, `init_position`, `0x03 goto main`) and `main`'s first
instruction is the 12-byte unary `0x1B` at code offset 0x111c (file 0x121c):
`main` 0x1117 → `0x1B #time` 0x111c → `0x11 #time = 1` 0x1128 → `0x06` 0x113a.
Read-only census of the installed `data/bsxx.dat` (4,573,162 B, SHA-256
`2693ce50…`):

| Fact | Measure |
| --- | --- |
| 12-byte family length | `0x1A`–`0x1C` and `0x3D` = 12 (length table ✅) |
| Operand field | the `0x12` destination field: kind at +6 = **3** (script variable) at all 219 sites, width at +7 = **1** at all sites, id `u32` at +8 always inside the 168-entry descriptor 6/7 table |
| Sites | 218 × `0x1B`, 1 × `0x1C`, 0 × `0x1A`, 0 × `0x3D` |
| Variables named | `#place*.number` (50/38/14/13/8/4), `#place*.information`, `#*.pts`, `#idea` (13), `#time` (11), `#day` (2), `#count_virgin`/`#count_dorei` |
| Effect / handler RVA | recovered 2026-12-09 (§02.10.9.6): step handler 0x44A513, `cmp byte [edi], 0x1b` / `add [cell], ecx` at 0x44A559 — ±1 by opcode, mirrored into `temp[dest]`; the record VM's `0x1B` = SCAS at 0x754950 is a different opcode space |
| Independent cross-check ⚠️ | `crskycode/BSXScript_Tool` names `0x1A` `neg` and `0x3D` `not` (both 12-byte) and leaves `0x1B`/`0x1C` `?`; format cross-check only, no code taken |
| Re-run | `BISHOP_CENSUS_GAME=<installed copy> cargo test -p crysirror-bishop --release --test vm bishop_retail_first_message` re-derives every row above from the copy (read-only) |

The effect is recovered from the runtime interpreter (design §02.10.9.6), so
outside the Game-scene execution policy the machine still keeps the
`SATD-bishop-bsx-semantics` named stop and the refusal names that measured
operand (`kind 3`, `width 1`, the variable name) instead of saying the layout
is undecoded (`SATD-bishop-game-scene`,
`bishop_message_line_reaches_shared_text`). Inside the policy the `0x1B`/`0x1C`
run the recovered step semantics (next section).

**The executed message carrier (`0x1D`).** This is the one command whose
operands *and* text source are both measured: variant at +1 (`0..=2` in this
sample; the tool also handles 3), message-pool index `u32` at +2, speaker-name
index `u32` at +6 for a variant `>= 1` site, and 37,000 sites indexing the
37,086-entry message pool (`0x205AC0` offset table → `0x229E40`–EOF UTF-16LE
block, the 09.1e extraction). The machine executes it: the pool string is
published as a shared `Visual::Text` (`simple-horizontal-v1`,
`MESSAGE_VISUAL_ID`), the machine waits, and confirm/space/direction/cancel
advance the line (the native key table beyond `boot.lua`'s four constants is
unreadable, so the mapping is the adapter's own). An unknown variant, an index
outside the pool, an offset that leaves the block, a non-terminated or
non-UTF-16LE body, and an out-of-table speaker index all fail by name.

What follows the declared start in code order is measured: nine `0x1D` sites
run consecutively from 0x37b35 (pool entries 0–8, four of them carrying a
speaker), then two `0x12` movs and `0x2C`@0x37bd7 — a compact command whose
argument domain carries BGM names (`bgm04`); under the Game-scene execution
policy it is a recorded no-op (its per-command effect is not recovered, design
§02.10.9.6).
The `0x3E` list form has **zero** sites in the retail code block (`0x3E` ×0 of
128,338 instructions and absent from the 46 measured opcode values), so its
refusal is unreachable on this corpus and nothing waits on it.

**The declared game-text start.** `prologue` carries no `0x1D` (measured), and
before 02.10.9 the `main` `morning`/`map`/`night` selection was the undecoded
18-byte operator family, so no retail flow from `prologue` reached a line. The
Game-scene execution policy (next section) now carries that flow to the story
text; this declared start stays the Blocked leg's entry — the first
display-message instruction in code order — and the retail gate is the 02.10.9
anchor.
**This is a declared rewrite, not an observed engine behaviour**: confirming the
visible `Blocked` stop starts the text at the program's **first display-message
instruction in code order** — retail pc 0x37b35 inside `L00_001_replay_begin`
(label entry 0x37a9c), `bishop:bsxx.dat#msg:0`, speaker index present. The
anchor is the same site the message pool's first entry belongs to; the 09.4
translation face for the game's opening line is therefore
`bishop:bsxx.dat#msg:0`. The following lines are whatever the program's own
instruction order puts next (that label carries 938 `0x1D` sites) until an
undecoded form stops the machine visibly again. Anchors:
`bishop_game_scene_first_line_reaches_shared_text` (the Game scene's first line
reaches the shared text surface after 开始 → `Blocked` → confirm) and
`bishop_message_line_reaches_shared_text` (the line, its key, the wait, the
declared timer advance and the outside-table stop), with the read-only retail evidence
`bishop_retail_first_message_is_message_pool_entry_zero` gated by
`BISHOP_CENSUS_GAME`.

### Rewritten game-scene execution (02.10.9)

**rewritten game-scene execution — not a restoration.** Since the 2026-12-09
runtime dump (design §02.10.9.6) the Game scene runs the recovered interpreter
semantics instead of stopping at every unread operator: `CScript::Fetch` at VA
0x44A090, opcode table 0x44AB14, shared operator handler 0x44A166. The switch
is `Machine::begin_game_execution` (booted only, idempotent);
`SceneManager::start_game` and `Machine::begin_declared_game_text` turn it on.
Outside it — Boot, Title, every strict VM test — the same operators keep their
`SATD-bishop-bsx-semantics` named stop (`SATD-bishop-game-execution`).

| Operator | Form | Runtime semantics (RVA) |
| --- | --- | --- |
| `0x1B`/`0x1C` | 12-byte unary, kind 0x103 at every site | step the script variable ±1 with 32-bit wrapping and mirror it into `temp[destTemp]` (handler 0x44A513, `add [cell], ecx` at 0x44A559); one note per site |
| `0x0C`/`0x0D`/`0x0E`/`0x0F` | 18-byte | `>` `<` `>=` `<=` (opcode table 0x44AC98 → `setg`/`setl`/`setge`/`setle`, 0x44A264..0x44A29A) |
| `0x10`/`0x11` | 18-byte | `!=` / `==` (`setne`/`sete`, 0x44A2AC/0x44A2BE) |
| `0x13`–`0x19`/`0x3A`–`0x3C` | 18-byte | or/and/add/sub/imul/idiv quotient/idiv remainder/xor/shl/sar into `temp[destTemp]` (0x44A2D0..0x44A354); shifts use `cl & 31`; `idiv` faults #DE on zero and `i32::MIN / -1`, both refused by name |
| `0x1A`/`0x3D` | 12-byte | `temp[d] = -a` / `~a` (0x44A451/0x44A5BE); no sample site |
| `0x05`/`0x06` | 5-byte offset | branch on `temp[0] != 0` / `== 0` (0x44A10C/0x44A11A); an unwritten `temp[0]` fails by name |
| `0x12` source kind 5 | 18-byte mov | reads `temp[id]` (mov handler 0x44A359 at 0x44A3FB) — the temp file, not a boolean constant |
| `0x33`/`0x34` | 13-byte / 5-byte | select family: `0x33` stages one option (handler 0x44A680; 86 sites, the two preceding movs stage arg1 -2 / arg2 = the value operand), `0x34` surfaces the menu and waits (0x44A9FF → host command 25, 0x40F21F; operand -1 at 43/43); the pick is written through the container alias table, id 1000 → script variable 4 `#select_type` (0x44B2F0 → 0x44B404/0x44B41D) (`SATD-bishop-select-family`) |
| compact commands `0x1F`–`0x32`/`0x3F`–`0x41` and non-entry `0x37` | 1 byte + staged argument writes | recorded no-op: one note with the measured arity, no resource starts (the command table is recovered only at the opcode→vtable level, 0x40F4E0/0x40F570) |
| control bytes, replay/list payloads, `0x39` | — | the named refusal stays |

The 18-byte operand layout is `u16 op | u32 destTemp | u16 kind1 | u32 v1 |
u16 kind2 | u32 v2` (runtime kinds 0x100 integer, 0x103 script variable, 0x105
temp at every operator site the corpus carries; the adapter models those three
and refuses the rest by name). The script-variable file starts from the
measured engine state (cell 0 `#day` `-1`, every other cell `0`;
`SATD-bishop-variable-init`), so a variable the program never writes reads as
`0`; an unset temp cell, a null variable a restored session carries, and a
non-integer variable are refused — the rewrite does not read unset as zero.
Each executed definition records one note
per site in `Machine::execution_notes`; the adapter publishes
`game_execution` and `game_execution_notes` in `diagnostics`.

Anchors: `bishop_game_execution_advances_the_main_loop`,
`bishop_game_execution_defines_unread_operators`,
`bishop_game_execution_true_jump_consumes_the_condition`,
`bishop_game_execution_comparisons_follow_the_runtime_directions`,
`bishop_game_execution_steps_up_and_down`,
`bishop_game_execution_arithmetic_writes_the_temp_file`,
`bishop_game_execution_unary_value_forms`,
`bishop_game_execution_division_edges_fail_by_name`,
`bishop_game_execution_variable_file_starts_from_the_measured_state`,
`bishop_game_execution_select_menu_branches`, the negative
`bishop_game_execution_unknown_operator_fails_by_name`, and the gated
`bishop_retail_game_flow_crosses_a_scene`; the 02.10c `0x1B` stop becomes the
recovered step inside the policy only.

**Retail evidence (2026-12-09, re-run 2026-12-10, read-only gate
`bishop_retail_game_flow_crosses_a_scene`).** Re-run:
`BISHOP_CENSUS_GAME=<game-root> cargo test -p
crysirror-bishop --test vm bishop_retail_game_flow_crosses_a_scene --
--nocapture`. From the retail boot handoff, `prologue` runs
`main` → `morning` → `L07_001`'s seven lines (pool entries 36939–36945, the
texts pinned by digest) → the next story segment `L02_000`'s first line (pool
8808): one scene crossing, 8 lines, 441 notes, and the 6,000-step continuation
reaches no named stop (`retail_game_flow=lines:8 notes:441 stop:<none>`). The
2026-12-09 record stopped one step after the crossing at

```text
Bishop BSXScript pc 0x1b05: comparison 0x0c operand 1 reads script variable 163 `#idea` before any executed instruction wrote it (SATD-bishop-game-execution)
```

— the stop the unset≠0 policy produced; the measured variable-file start
(`SATD-bishop-variable-init`) reads `#idea = 0`, the `0 > 0` comparison
evaluates false, and the flow continues past the former stop. The 02.10.9
definition crossed to `L01_022` (6210) under its direction table (`0x0D` =
`>`); the runtime `0x0D` = `<` selects a different branch, and the same seven
`L07_001` lines now lead to `L02_000`. The anchor name is unchanged; the
crossing evidence is the new first line (refrozen 2026-12-09, re-pinned
2026-12-10; `docs/validation/bishop.md` carries the dated notes and is not
rewritten here).

### BSXScript opcode table and the 02.12 control batch

**Source.** The unpacked engine's runtime dump (design §02.10.9.6, private
analysis output; evidence tables `bsx-runtime-opcodes.tsv` and
`bsx-runtime-commands.tsv`): `CScript::Fetch` at VA 0x44A090, the dispatch
table at 0x44AB14 (0x42 entries, `cmp ecx,0x41; ja` at 0x44A0C8 → the
unknown-instruction error at 0x44AAE5, format string 0x578F44), and the host
command loop 0x40E400 with its byte index table 0x40F570 and 36-entry handler
table 0x40F4E0. A Fetch handler that returns the opcode ends the inner loop;
the host loop maps that opcode through 0x40F570 to a command handler. The
handler addresses below are the original program's VAs, not adapter code.

| Opcode | Length | Rewrite execution | Evidence (Fetch handler → command handler) |
|---|---|---|---|
| `0x00` | 1 | **script end**: the Game policy runs the measured reset (variable array zeroed, stack pointer 0, label `-1`, pending/guard 0, select records destroyed) and resumes the pc at label `boot`; the strict face records `ScriptEnd { label, pc }` and halts | 0x44A7CB → 0x449F80 (memset `+0x40`/`+0x44`, `+0xC` = 0, `+0xC0..+0xC8`, 200×`0xFF` at `+0xCC`, `+0x1B0` = `-1`, `+0x1B4`/`+0x1B8` = 0, 0x44C0C0 destroys `+0x194`) → 0x44B280(0x574604 = UTF-16 `boot`) → `[script+8]` = label entry; command 0, 0x40E4E3 calls `CFreeSightControl` slot +0x114 = 0x40E1B0 (system-key handler, no continuation) |
| `0x01` | 1 | refused: debug print, no site | 0x44A7DE (pc += 1) → command 1, 0x40E4F1 (`[0x562380]`) |
| `0x02` | 1 | refused: debug print, pc does not advance, no site | 0x44A7F0 (returns 2) → command 2, 0x40E507 |
| `0x03` | 5 | goto label (operand = label id) | 0x44A0F8 |
| `0x04` | 5 | jump to a code offset | 0x44A105 |
| `0x05`/`0x06` | 5 | `temp[0] != 0` / `== 0` branch (Game policy) | 0x44A10C / 0x44A11A |
| `0x07`/`0x08` | 5 | guard: advance 5; no skip modelled | 0x44A0D8 for both; writes the target to +0x1B4 and `op == 8` to +0x1B8, 0x38 clears both (0x44AA89), nothing in 0x44A000–0x44AC00 reads +0x1B8 |
| `0x09`/`0x0A` | 5 / 1 | call label / return; the frame carries the post-call pc **and** the caller's label word (`CScript+0x1B0`), and the return restores the label before the pc | 0x44A139 → 0x44BD30 (stores pc at `[stack+sp]`, `+0x1B0` at `[stack+sp+1]`, then pc = label entry); 0x44A14F → 0x44B230 (pops `+0x1B0`, then the pc; fewer than two slots is the stack error) |
| `0x0B` | 1 | refused: frame-base clear, no site | 0x44A15B writes 0 to `script+0xC` (kind 0x104 indexes it) |
| `0x0C`–`0x11` | 18 | compare `>` `<` `>=` `<=` `!=` `==` into `temp[d]` (Game policy) | 0x44A166 |
| `0x12` | 18 | typed mov (`u16 kind`/`u32` at +6/+8 and +0xC/+0xE) | 0x44A359 (temp read 0x44A3FB) |
| `0x13`–`0x19` | 18 | or/and/add/sub/imul/idiv quotient/idiv remainder (Game policy) | 0x44A166 |
| `0x1A` | 12 | neg into `temp[d]` (Game policy) | 0x44A451 |
| `0x1B`/`0x1C` | 12 | step the script variable ±1 into `temp[d]` (Game policy) | 0x44A513 (`add [cell], ecx` at 0x44A559) |
| `0x1D` | 6+4·v2+v1 | display message; waits for input | 0x44A825 → command 3, 0x40F428 |
| `0x1E`–`0x32` | 1 + staged `0x12` arg run | compact commands: recorded no-op (Game policy) except the declared `0x1E`/`0x27`/`0x35` mapping | 0x44A873…0x44A9ED → commands 4–24 (0x40E561…0x40F16E) |
| `0x33` | 13 | stage one select option | 0x44A680 (not a host command) |
| `0x34` | 5 | surface the menu and wait; the pick writes the alias variable | 0x44A9FF → command 25, 0x40F21F |
| `0x35` | 1 | declared frame wait | 0x44AA1B → command 26, 0x40F2CA |
| `0x36` | 5 | **replay host command**: records the operand and the resolved label, advances 5 (Game policy) | 0x44AA2D → command 27, 0x40F354; operand ≥ 0 is a label id resolved by 0x403EC0 and passed to `(scene+0x558)`'s `vtable+0x10` (0x40F36C), operand < 0 calls the scene's `vtable+0x34` (0x40F35E) |
| `0x37` | 1 | entry-body handoff (`SATD-bishop-entry-rewrite`) or recorded no-op (Game policy) | 0x44AA64 → command 28, 0x40E489 (name id → 0x418C10) |
| `0x38` | 5 | label marker: sets the current label; clears the pending target and guard byte when the marker is that target | 0x44AA76 → command 29, 0x40E4C3 (label log) |
| `0x39` | 1 | refused: stub host command, no site | 0x44AAD3 (pc += 1) → command 30, 0x40E5F4 |
| `0x3A`–`0x3C` | 18 | xor/shl/sar (Game policy) | 0x44A166 |
| `0x3D` | 12 | not into `temp[d]` (Game policy) | 0x44A5BE |
| `0x3E` | 5+4·n | refused: list payload, no site | 0x44A858 → command 31, 0x40F1A7 |
| `0x3F`–`0x41` | 1 | compact commands: recorded no-op (Game policy) | 0x44A8F1 / 0x44AA40 / 0x44AA52 → commands 32–34, 0x40E8BA / 0x40F38F / 0x40F3B2 |
| `0x42`+ | — | decoder refusal (`not in the length table`) | Fetch bounds the table at 0x41 (`ja 0x44AAE5`) |

**The practical set of this copy.** The code block decodes 128,338
instructions over 46 opcode values. Of the forms the 02.10.9 table left
refused, exactly two occur: `0x00` (12 sites) and `0x36` (83 sites). The
`0x00` sites are the last instruction of a scene body — `morning` ×4
(0x175c, 0x17f5, 0x188e, 0x1927) and one each in `map_begin` 0x3d34,
`map_nanako` 0x5abe, `map_kazuha` 0x63c7, `map_mahiru` 0x6df8, `map_yume`
0x7865, `map_saeka` 0x7d98, `map_harem` 0x7e1e, `map_home` 0x854a. The `0x36`
sites sit one per `*_replay_*`/`*_03` body; 82 carry a label id in
0x745–0x7D7 (all inside the 2,010-entry label table) and one,
`scene_replay_end`@0x36cb4, carries `0xFFFFFFFF`. `0x01`, `0x02`, `0x07`,
`0x0B`, `0x39` and `0x3E` have **zero** sites in this copy; they keep their
named refusals with the handler evidence above, and `0x07` executes because
the dispatch table names the same handler as `0x08`.

**The script end and the scene seam.** `0x00` is not a control byte: Fetch
handler 0x44A7CB calls 0x449F80, which resets the script object and **resumes**
it. 0x449F80 zeroes the 168-cell variable array (`[script+0x40]`, count
`[script+0x44]`), the stack pointer (`+0xC`), `+0xC0..+0xC8` and 200 bytes at
`+0xCC`, sets the label field (`+0x1B0`) to `-1` and the pending target/guard
(`+0x1B4`/`+0x1B8`) to 0, destroys the `+0x194` record vector through 0x44C0C0,
then calls 0x44B280 with the UTF-16 constant `boot` (0x574604; the lookup
compares against the `[script+0x60]` label entries and their `[script+0x64]`
names) and writes the resolved entry to `[script+8]`. The host loop's command 0
(0x40E4E3) calls `[esi vtable+0x114]`; that vtable is `CFreeSightControl`
(RTTI 0x57636C → 0x59A26C `.?AVCFreeSightControl@@`) and the slot is its
system-key handler 0x40E1B0, whose state gate (`[0x5A1900] & 0xF0`, game state
in {1,3,4,9,8}) returns for the post-message state 0/2 — the call passes no
argument and is **not** the continuation. Under the Game policy
`Machine::exec_script_end` runs the measured reset and resumes at `boot`; the
boot open path already requires that label, so the strict face (outside the
policy) keeps the recorded halt instead. The retail walk executes 0x3d34
(`map_begin`) → `boot` 0xd8c → `boot_end` → `title`'s 0x37 at 0xf47 (staged
name 2 = `title`) and suspends there (`SATD-bishop-bsx-semantics`).

**Anchors.** `bishop_bsxx_retail_probe_crosses_the_script_end` (retail gate:
walks the copy past the former `0x00` refusal, 10,931 lines, to the script
end at 0x3d34 in `map_begin`, then `boot` 0xd8c → `title` handoff 0xf47, 12/83
site census), `bishop_bsxx_game_script_end_restarts_at_boot`,
`bishop_bsxx_game_script_end_resumes_into_named_refusal`,
`bishop_bsxx_script_end_records_and_halts` (strict face),
`bishop_bsxx_guard_alias_advances_like_the_guard`,
`bishop_bsxx_replay_command_records_operand_and_advances`,
`bishop_bsxx_unknown_opcode_fails_by_name_with_offset`, and the refrozen
`bishop_message_line_reaches_shared_text` / `bishop_game_execution_unknown_operator_fails_by_name`
(the `0x00` refusal moved to `0x39`). Re-run:
`PC2A_BISHOP_GAME=<installed copy> cargo test -p crysirror-bishop --release --test vm bishop_bsxx -- --nocapture`.

### Rewritten save (02.10.10)

**rewritten save — not a restoration.** The native container's body layout is
not in the readable data (`SATD-bishop-save-body`), so the save face is the
adapter's own, defined by design §02.10.10. The native `save/common.dat` and
`save/no###` files keep their existing opaque envelope behaviour; the
rewritten save writes a different path and is not loadable by the original
engine.

**Scope.** A schema-1 snapshot carries the live session: the descriptor 6/7
script-variable table (168 entries in the retail program, validated against the
loaded program's own count), argument registers 1–4, the engine register, the
return stack, the temp[0] condition predicate, the Game-scene execution
switch, the started-text flag, the displayed `0x1d` line
(index/variant/speaker/text/pc) with its wait flag, the program counter, the
current label (id and name), the scene and the title menu cursor. Saves are
taken in the Game scene only; Boot/Title/Blocked carry no game progress and
fail by name.

**Storage and format.** The client Save mount (`HostServices::storage`, the
host `state_dir`) under `bishop/rewrite/no000`–`no026`:

```text
magic 8 B "BSXSAVE1" | schema u32 LE (=1) | payload_len u32 LE | checksum u32 LE | payload
```

`payload` is the `serde_json` `SessionSnapshot` (`deny_unknown_fields`);
`checksum` is FNV-1a 32 over the payload. Writes use
`ClientStorage::write_atomic` (temporary file, fsync, rename), so a failed
write leaves the previous slot intact. Reads validate the magic, schema,
length, checksum and payload before any live state changes; loading also
checks the variable count, every instruction boundary, and the label id/name
pair against the freshly booted program. A truncated, mis-magicked,
mis-schema'd, checksum-broken, unknown-field or wrong-arity slot fails by name
(`Bishop rewritten save … (SATD-bishop-save)`) and leaves the session
untouched.

**Menu and script surface.** The title 读取 item is implemented: confirming it
lists the first existing rewritten slot (a corrupt slot is still listed so the
load can name the failure); a second confirm restores the snapshot and hands
the scene to Game, removing the title layers. A missing save is a visible named
diagnostic and cancel returns to the menu. No in-game menu is added (owner
minimal scope). The script surface is `boot.lua`'s own
`StoreCommonData`/`RestoreCommonData` helpers: the adapter calls the helper on
the shared Lua VM, the helper calls `OutputData`/`InputData`, and the binding
records one request that the adapter consumes at the machine tick boundary.
The first argument is the slot (integer or decimal string, 0–26; the helper's
`_out`/`_in` is defined as the slot), the second must be the script's data
table (recorded, not interpreted). A boot script that calls the binding before
the session booted, a non-slot argument or a missing helper fails by name; no
request is dropped silently.

**Not the VM snapshot.** `VmAdapter::snapshot`/`restore` still refuse: the
shared Lua VM has no arena serialisation (`SATD-bishop-snapshot`). The rewritten
save is a session snapshot of the BSXScript machine and the scene state, not a
Lua VM image.

Anchors: `bishop_rewritten_save_round_trip_restores_variables_and_position`,
`bishop_title_load_item_lists_and_loads_the_first_slot`,
`bishop_rewritten_save_absent_is_named`,
`bishop_rewritten_save_corrupt_is_refused_by_name`,
`bishop_rewritten_save_script_binding_maps_to_store`.

### Script opcodes

**Ownership correction (design §02.10.6).** The 102-value catalogue below is
the **Enigma protection-shell record VM** — its 0x48-byte record program is
statically resident in the packed engine, not decoded from `data/bsxx.dat`.
BSXScript's own opcode space is the single-byte table above. The 02.11a–c
implementation stays valid for the record VM; it does not describe the
bytecode program.

The instruction catalogue is the design gate's freeze in
`openspec/changes/unsupported-engines/changes/02-bishop-adapter/design.md`
§02.10.5: 102 reachable values decoded from the three jump tables (0x753B90
with 58 entries, 0x753C96 with 21, 0x753D08 with 10) plus the comparison
chain. BSXScript is still not a Lua format — none of the four shared
`crysirror-lua` front ends accepts the payload — so the catalogue lives in the
adapter, not in a shared profile.

The `DISPATCH` census is ten ranges (10 区间); each carries the design
§02.10.1 grade (`已证语义` proven semantics, `仅形态` form only, `not decoded`
undecoded), every value its handler RVA or a 02.8 round record. All ten ranges
are `已证语义`; the eight local ❓ shapes stay named refusals.

| # | Range | Grade | Per-value evidence (handler RVA / round record) | ❓ |
|---|---|---|---|---|
| 1 | `0x00–0x39` | 已证语义 | `0x00` 0x753b36 (loop top; 2 samples never executed) · `0x01` 0x756d1b · `0x02` 0x756c71 · `0x03` 0x753d87 · `0x04` 0x753d8d · `0x05` 0x753e15 · `0x06` 0x753e9d · `0x07` 0x753eff · `0x08` 0x754098 · `0x09` 0x754239 · `0x0a` 0x7545d8 · `0x0b` 0x754829 · `0x0c` 0x7548d0 · `0x0d`–`0x1b` 0x754950 · `0x1c` 0x754e2e · `0x1d` 0x754e46 · `0x1e` 0x754e5e · `0x1f` 0x754e76 · `0x20` 0x754e8e · `0x21` 0x754eb1 · `0x22` 0x754edc · `0x23` 0x755167 · `0x24` 0x7553de · `0x25` 0x755657 · `0x26` 0x75592f · `0x27` 0x755bf1 · `0x28` 0x7553de (SHL alias) · `0x29` 0x755eb2 · `0x2a` 0x756136 · `0x2b` 0x756153 · `0x2c` 0x7561d8 (round128/130 record 0xcf342f) · `0x2d` 0x7561fa · `0x2e` 0x75621c · `0x2f` 0x75623e · `0x30` 0x756260 · `0x31` 0x756282 · `0x32` 0x7562a4 · `0x33` 0x7562c6 · `0x34` 0x7562e8 · `0x35` 0x75631c · `0x36` 0x756350 · `0x37` 0x756398 · `0x38` 0x7563e0 · `0x39` 0x756402 | `0x00`, `0x06`, `0x07`, `0x08`, `0x2b` |
| 2 | `0x3a` | 已证语义 | `0x3a` 0x756424 (chain `je 0x753b7e`) | — |
| 3 | `0x3b–0x4f` | 已证语义 | `0x3b` 0x75645a · `0x3c` 0x756490 · `0x3d` 0x7564de · `0x3e` 0x75652c · `0x3f` 0x75657a · `0x40` 0x7565c8 · `0x41` 0x756616 · `0x42` 0x756664 · `0x43` 0x7566b2 · `0x44` 0x756700 · `0x45` 0x756760 · `0x46` 0x7567c0 · `0x47` 0x756834 · `0x48` 0x7568a8 · `0x49` 0x7568f6 · `0x4a` 0x756944 · `0x4b` 0x7569a6 · `0x4c` 0x756a08 · `0x4d` 0x756bcf (round130 record 0xcc6d77) · `0x4e` 0x756dc5 · `0x4f` 0x756f86 | — |
| 4 | `0x50` | 已证语义 | `0x50` 0x757028 (round130 record 0xcf33e7) | — |
| 5 | `0x51–0x5a` | 已证语义 | `0x51` 0x7570a0 · `0x52` 0x7570fa · `0x53` 0x757240 · `0x54` 0x7572d1 · `0x55` 0x757360 · `0x56` 0x7573b4 (round130 record 0xca7967) · `0x57` 0x757456 · `0x58` 0x7574f8 · `0x59` 0x757570 · `0x5a` 0x757612 | `0x52`, `0x55` |
| 6 | `0x5b` | 已证语义 | `0x5b` 0x7576a1 (chain `cmp eax,0x5b; je 0x7576a1` at 0x753cea; 2,042 samples) | — |
| 7 | `0x5c–0x5f` | 已证语义 | `0x5c` 0x757736 · `0x5d` 0x757751 (round130 pushfd/popfd) · `0x5e` 0x75776c · `0x5f` 0x757820 (base-relative push order, errata) | — |
| 8 | `0x60–0x61` | 已证语义 | `0x60` 0x7578d4 (round125 `0x00022764 + 0x5FD000 = 0x61F764`) · `0x61` 0x757979 (974 samples) | `0x61` |
| 9 | `0x65–0x66` | 已证语义 | `0x65` 0x756193 · `0x66` 0x7561b6 | — |
| 10 | `0x231–0x232` | 已证语义 | `0x231` inline 0x753b4d (target `[rec+4] + [0x7d98ac]`, args rec+8) · `0x232` 0x757935 (token push 0x757960–0x75796f; chain `sub eax,0x1cc`) | — |

❓ Supplementary-evidence list — read-only static evidence only (disassembly,
dumps, existing emulation logs; 02.8 is final and adds no original-runtime
probes):

- `0x00` — redispatches in place; 2 samples, never observed executing. Prove
  the halt/placeholder meaning from the loop top 0x753b36 and a loader trace.
- `0x06` — a 16-bit BSWAP returns 0 through helper 0x7539cc (original gap).
  Prove the helper branch; the width is refused until then.
- `0x07` — 32-bit IDIV divides through 0x74d128; prove the signed 64÷64 sign
  contract before admitting the width.
- `0x08` — 32-bit DIV shares 0x74d128 and may deviate from x86 DIV for a
  dividend ≥ 2^31; prove the helper before admitting the width.
- `0x2b` — a non-immediate slot exits to the host; prove the continuation from
  the exit path 0x757985→0x7579b2 and the thunk page.
- `0x52` — `args` byte 1 loads or stores through `fs:[address]`
  (0x752980/0x752984); the segment base is undetermined (address 0 aliases
  ctx+0x40). Prove the base from the fs-selector writes.
- `0x55` — the double-slot write is named XCHG (0x757360); behaviour
  acceptance is pending the two-writer census.
- `0x61` — RET/YIELD returns a VM-thunk address (0x757979); prove the host
  continuation contract at that thunk.

⊘ No value may gain semantics from generic x86/VM-family common sense; a shape
outside the proven model stays a named refusal in `Record::execute`.

Values the chain never reaches stay `not decoded`: `0x62–0x64`, `0x67–0x230` and
`0x233` upward have no located handler. Together with the ten dispatch ranges
they tile the whole u32 opcode space (`UNDISPATCHED_GAPS` pins the spans). In
particular `0x233` is not dispatched:
the chain 0x753D5E–0x753D86 tests `0x61`/`0x65`/`0x66`/`0x232` only and its
tail `jmp 0x753B36` loops back, so the earlier "0x231–0x233 reach an engine
handler" census line is corrected.

[`crates/crysirror-bishop/src/vm.rs`](../../crates/crysirror-bishop/src/vm.rs)
evaluates every dispatched value from that table (`DISPATCH` pins the census):

| Range | Opcodes | State |
| --- | --- | --- |
| 0x01/0x02/0x03 | DEC/INC/NOP (0x756D1B, 0x756C71, 0x753D87) | Evaluated; flag mask from the record target (INC/DEC 0x9E in the samples) |
| 0x04/0x05 | SHLD/SHRD (0x753D8D, 0x753E15) | Evaluated; (v1:v0) pair shifted by `v2 & 0x1F`, 16-bit halves only for a 16-bit slot |
| 0x06 | BSWAP (0x753E9D) | Evaluated except a 16-bit operand, which the engine returns as 0 (original gap, refused by name) |
| 0x07/0x08 | IDIV/DIV (0x753EFF, 0x754098) | 8- and 16-bit widths evaluated (AX / DX:AX dividend); the 32-bit path through 0x74D128/0x74D1A4 is refused by name |
| 0x09/0x0A | IMUL/MUL (0x754239, 0x7545D8) | One-operand form evaluated (AL/AX/EAX × slot 0, CF/OF on overflow); the two/three-operand IMUL branches are refused by name |
| 0x0B/0x0C | NEG/NOT (0x754829, 0x7548D0) | Evaluated; NEG sets flags, NOT touches none |
| 0x0D–0x1B | MOVS/STOS/LODS/CMPS/SCAS at byte/word/dword (0x754950) | Evaluated; cursors in r10/r11, 0xF2/0xF3 REP counted by ECX, CMPS/SCAS stop on ZF |
| 0x1C–0x1F | STC/CLC/STD/CLD (0x754E2E/46/5E/76) | Evaluated on the `ctx+0x50` EFLAGS word |
| 0x20/0x21 | CDQ/CMC (0x754E8E, 0x754EB1) | Evaluated |
| 0x22–0x29 | RCR/RCL/SHL/SAR/ROL/ROR and the SHL alias (0x754EDC…0x755EB2) | Evaluated; count `(v1 & 0xFF) % 32`, CF/OF through the loop, SHL/SHR/SAR finish with the record's flag mask; a count above the operand width is refused (the handler's x86 pre-shift is undefined there) |
| 0x2A/0x2B | LOOP/JMP (0x756136, 0x756153) | Evaluated for immediate targets (slot 0 addend is the record index); a 0x2B host exit is refused by name |
| 0x2C–0x3B | JZ/JNZ/JS/JNS/JP/JNP/JO/JNO/JL/JGE/JLE/JG/JB/JAE/JBE/JA (0x7561D8…0x75645A) | Evaluated from the EFLAGS word |
| 0x3C–0x4B | SETZ…SETA, sixteen conditions (0x756490…0x7569A6) | Evaluated; slot 0 receives 1 when the condition holds, 0 otherwise, at its own width |
| 0x4C–0x50 | ADC/ADD/SBB/SUB/CMP (0x756A08, 0x756BCF, 0x756DC5, 0x756F86, 0x757028) | Evaluated; `v0 ± v1 ± CF` at slot 0's width, written back except CMP, flags through the record mask (samples 0x9F; CMP-before-branch 0x8) |
| 0x51/0x52 | LEA/MOV (0x7570A0, 0x7570FA) | LEA evaluated (slot 0 ← slot 1's `0x8D` address, no read; resolver 0x75334D); MOV's plain sub-form evaluated; a non-zero `args` byte 1 (0x49 in the samples) loads or stores through the x86 VM data segment and is refused by name |
| 0x53/0x54 | MOVZX/MOVSX (0x757240, 0x7572D1) | Evaluated; 16-bit destination extends an 8-bit source, 32-bit extends 8/16-bit; other width pairs pass the source through, and a 16-bit destination keeps its upper half zero (the handler's word store) |
| 0x55 | XCHG (0x757360) | Evaluated; slot 0 ↔ slot 1, each at its own width |
| 0x56–0x59 | XOR/AND/TEST/OR (0x7573B4, 0x757456, 0x7574F8, 0x757570) | Evaluated; written back except TEST, sample mask 0x811A force-clears CF/OF and selects PF/ZF/SF |
| 0x5A/0x5B | PUSH/POP (0x757612, 0x7576A1) | Evaluated; ESP (dword 4) moves by the slot width over the guest memory; `args` byte 1 (0x49) moves the ctx+0x40 SEH chain head instead of a slot. 0x5B is the comparison chain's `cmp eax,0x5B; je 0x7576A1` entry (0x753CEA) |
| 0x5C–0x5F | PUSHF/POPF/PUSHSTATE/POPSTATE (0x757736, 0x757751, 0x75776C, 0x757820) | Evaluated; PUSHF/POPF move the EFLAGS word, the state block saves EAX, ECX, EDX, EBX, the saved SP, EBP, ESI and EDI and restores them with SP |
| 0x60 | CALLHOST (0x7578D4) | Evaluated form: a `0x90` slot 0 materialises `addend + [0x7D98B0]` (variable kinds 0x8C/0x8D use their value), slot 1's value plus the same base is pushed as the continuation token, then the materialised target maps to its `native:<rva>` row and the host exit is refused by name with the target, the token and the row's SATD key (no row is `Handled`) |
| 0x61 | RET/YIELD (0x757979) | Slot 0's raw addend plus `[0x7D98B0]` is the value returned to the host; the continuation contract at that VM-thunk address is not decoded, refused by name with the value |
| 0x65/0x66 | JECXZ-16/32 (0x756193, 0x7561B6) | Evaluated; jump to slot 0's record index when CX (`test ax,ax`) or the full ECX is zero |
| 0x231 | NATIVECALL (inline 0x753B4D) | `target = record+4 value + [0x7D98AC]`, argument block at record+8, the return value is the next program-table index; the materialised target maps to its `native:<rva>` row and the call is refused by name with target, args and the row's SATD key |
| 0x232 | PUSHARG+JMP (0x757935, `sub eax,0x1cc; je`) | Evaluated; slot 1's value plus `[0x7D98B0]` is pushed as the continuation token, then the stream continues at slot 0's raw record index |

The payload base the call and misc handlers add is `0x5FD000` in the dumped
image (`[0x7D98B0]` for 0x60/0x61/0x232, `[0x7D98AC]` for the inline 0x231);
the 02.8 round125 VMCALL probe confirmed the materialisation at run time
(`0x00022764 + 0x005FD000 = 0x0061F764`, token `0x69C95E + 0x5FD000 =
0xC9995E`). The census's `native:<rva>` ids are those VAs minus the 0x400000
module base, so a handled target maps to an inventory row. Reloc *operand*
slots do not use this materialisation: their data-segment path (and the 0x52
`args` byte-1 form, whose `fs:` base is undetermined) still belongs to the
data-segment leaf.

Note on the state block: the design row lists the pushed slots as
"ESP、EBP、ESI、EDI、保存 SP、r9、r10、r11", reading the handler's
base-relative offsets as context-relative ones. The handlers read the block
base from `[ebp+0xc]`, and that base sits at ctx−0x10, so 0x75776C pushes
base+0x10/0x14/0x18/0x1C then the saved SP then base+0x24/0x28/0x2C — that is
EAX, ECX, EDX, EBX, the saved SP, EBP, ESI and EDI. The implementation and
`bishop_flag_and_data_forms_evaluate` follow the handler bytes.

The register model is the engine's: sixteen dwords at `ctx+0x00..0x3C`
accessed through the 53-entry getter/setter tables (0x752AE2, 0x752E04 —
0 is nil, 1–4 AL/CL/DL/BL, 5–8 AH/CH/DH/BH, 9–20 low bytes of dwords 4–15,
21–36 low words, 37–52 full dwords), dwords 0–3 are EAX/ECX/EDX/EBX, dword 4
is the stack pointer, dwords 5–7 are EBP/ESI/EDI, and the string instructions
use dwords 10/11 (r10/r11) as their ESI/EDI cursors. The flags word at
`ctx+0x50` follows the helper 0x75358C grammar: select bits 0x1 CF, 0x2 PF,
0x4 AF, 0x8 ZF, 0x10 SF, 0x80 OF; force-clear 0x100..0x8000; force-set
0x10000..0x800000. Slots carrying `reloc` are refused until the data-segment
leaf implements the operand path (base cell 0x7D98B0); the same leaf owns the
`0x52` VM data-segment sub-form (helpers 0x752980/0x752984, `fs:[address]`),
whose segment base is not determined, with address 0 noted as the ctx+0x40
alias. The call and misc handlers materialise their host pointers with that
same base cell's value (0x5FD000, see above), which is not an operand read.

Every value the Enigma record VM dispatches is decoded and graded `已证语义`
(design §02.10.5, 102 reachable values). The local ❓ shapes — the `0x00`
placeholder, the 16-bit BSWAP gap, the 32-bit divides, the `0x2B`
non-immediate host exit, the `0x52` data segment, the `0x55` XCHG naming and
the `0x61` host continuation — stay named refusals until their
supplementary-evidence items land. The wider gaps are the host/native target
bindings (`SATD-bishop-native-calls`), the reloc/data segment and — a
different VM — the `data/bsxx.dat` bytecode semantics
(`SATD-bishop-bsx-semantics`). `0x233` has no handler: the
chain 0x753D5E–0x753D86's `sub eax,0x1CC` covers only `0x232` and the tail
`jmp 0x753B36` loops back, so a `0x233` record is refused as an unknown
instruction.

## Dynamic dispatch

Native lookup is name-based in three separate namespaces; they are not merged
into one table.

| Namespace | Shape | Sample | Count |
| --- | --- | --- | --- |
| Script labels | `[A-Za-z0-9_]+`, NUL-terminated UTF-16LE | `init_variable`, `boot`, `boot_end`, `title`, `opening`, `L00_001_select`, `L07_010` | 2,010 |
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
`<game-root>/`, run on 2026-12-05. No file under the game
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
executed by these static probes, and no emulator, debugger or Wine layer was
involved in them. The exception is the Lua-bound native API table (02.1c): it
is measured from the private runtime memory dump recorded by 02-10 on
2026-12-09 (Wine 11.0, one lldb attach to a clone of the installed tree; no
game file was modified), because the static unpack carries no materialised
binding table (virtualized).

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

No gameplay observation exists for this engine. The emulated unpack never
reaches the engine: the packer's self-check stops it (see Provenance above).
The private 02-10 runtime dump started a cracked copy under Wine and reached
the title screen only — no scene was entered — and it is the source of the
binding names and bodies alone, not of any behaviour. Every `Open` row is a
contract to be implemented, not a claim about runtime behaviour. What has been
run is the read-only census over one installed copy, recorded with its command
and date in [`docs/validation/bishop.md`](../validation/bishop.md) §行为; this
file stays a reference.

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

> 2026-12-09 勘误：上述八组计数之和 7,015 是**全部 15 个卷**的聚合
> （独立帧 2,122 + 容器内层帧 4,893、层全为色型 0：comp1 1,061 +
> comp2 3,832）；这三卷的独立帧仅 1,475。八组计数本身不变。口径由
> 社区工具独立走查复核（其索引与 GARbro/arc_unpacker 逐条一致，见
> `residue/external/bishop-community-assessment.md` §3.4）。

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
