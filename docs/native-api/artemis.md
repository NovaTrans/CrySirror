# Artemis / pf8 developer reference

[All engines](README.md)

Mode: `adopt`.

Hand-maintained reference. There is no generated dispatch section here: the
tables record a static probe of one installed title plus the contract the
adapter enforces per name. An `Open` row is a contract that fails visibly, not
a behaviour claim; executed behaviour evidence lives in
`docs/validation/artemis.md`. The crate directory name `crysirror-artemis`
follows the pack format; the engine itself is Artemis (see below), and a crate
rename is proposed separately.

## ABI and host contract

The engine image is **Artemis Engine Rev.3083** by Daiju Hanaoka (Mikage); the
sample is an iMel-built Windows build. Identity strings in `启动程序.exe`:
`**** Artemis Engine Rev.3083 ****`,
`Copyright (C)2009 Daiju Hanaoka (Mikage) All rights reserved.`,
`Thu Oct 6 02:52:54 2022`, and the debug record
`C:\Users\mikage\Documents\MyDevEnv\Projects\Win32\Artemis\Release_dx9\Artemis_dx9.vs2017.pdb`.
`system/info.txt` (CP932) reads
`**** Script System (Artemis Script and Lua) **** / Copyright (c)2018 iMel Inc.`.
The title identity comes from `system/csv_android.tbl` (UTF-8):
`game_title = "夜這いする七人の孕女"`, `game_author = "Guilty"`,
`game_developer = "iMel Inc."`, `game_year = 2018`, `platform = "pc"`.

The installed title is a single x86 PE32 image beside four pack archives and a
`savedata/` directory; no separate launcher, DLL or conversion tool ships in
the game root. `system.ini` (UTF-8) is the start-up contract:
`WIDTH = 1280`, `HEIGHT = 720`, `FPS = 60`, `CHARSET = UTF-8`,
`BOOT = system/first.iet`, `SAVEPATH = savedata`, `FRAMELESS = 0`,
`RESIZABLE = 1`, `FIXED_ASPECT_RATIO = 1`, `SIDECUT = 0`, `SHADER = 0`.
A second `[ANDROID]` section keeps the same stage and boot key plus
`FONT_CACHE_SIZE = 8388608` and the comment
`/mnt/sdcard/Android/data/com.ies-net.artemis/root.pfs`.

The executable is **not packed**: 5 sections with normal names
(`.text`, `.rdata`, `.data`, `_RDATA`, `.rsrc`), entry RVA `0x29D05C` inside
`.text`, 12 imported DLLs, an `RSDS` debug record and a 10,456-byte
Authenticode certificate in the overlay. Section table (raw pointer, raw size,
Shannon entropy): `.text` 0x400/3,147,776/6.6207; `.rdata` 0x300C00/1,582,592/4.8645;
`.data` 0x483200/117,760/4.3340; `_RDATA` 0x49FE00/1,536/4.6805;
`.rsrc` 0x4A0400/424,448/6.1955. Imports: `KERNEL32`, `USER32`, `GDI32`,
`SHELL32`, `ole32`, `WINMM`, `DINPUT`, `WS2_32`, `IMM32`, `DSOUND`, `d3d9`,
`ADVAPI32`. There is no export directory.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| `pf8` archives and per-entry offsets | Shared `crysirror_resource::{ArchiveFormat, Archive, FormatRegistry}` | Read-only mount; entries addressed by stored offset, never by a cumulative walk. |
| Artemis Script `.iet`/`.asb` | Adapter `vm` over a native-script dispatcher | Tag stream with `[wait]` and label jumps; exact wait model open. |
| Lua 5.1 framework and `.ast` tables | Shared `crysirror-lua` (`compile`, `Dialect::Lua51`) plus `Host` | Native `e:*` methods dispatch through the host; no second interpreter allowed. |
| Layers, text, sprites, transitions | Shared retained Layers / GlyphRun / animation | `lyc`/`lydel`/`lyprop`/`lytween` map onto layer state; property vocabulary below. |
| `.png`/`.jpg`/`.psd` images | Shared `crysirror_image` decoders | Native `CPng`, `CJpg`, `CPsdLoader` are the reference decoders. |
| `.ogg` (Vorbis) and `.ogv` (Theora) | Shared `crysirror_audio` / `crysirror_video` | `CVorbis`/`CWave` and `CTheora` are the native decoders; `DSOUND` output is reference only. |
| `savedata/saveg.dat`, `system.dat` | Client Save mount only | `BOWG`/`BOWX` + zlib; native slot layout below. |
| 1280×720 D3D9 stage | CrySirror host window/GPU boundary | `d3d9.dll`/D3DX9 effects are native; the host owns the OS window. |

### ABI profiles

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `artemis-pf8-v1` | Magic `pf8` at 0x00; u32 @0x03 = data start − 7; u32 @0x07 = entry count; records from 0x0B = u32 name length, name bytes, u32 reserved (always 0), u32 offset, u32 size | 4 archives, 13,003 unique names, 292 patch overrides | Recognised ✅ |
| `artemis-pf8-pad20` | Every sampled payload except one `.mp4` is XOR-obfuscated by a repeating **20-byte pad** that is constant per archive; decryption yields `\x89PNG`, `\x00\x01\x00\x00` (sfnt), `OggS`, `ASB\0` and Lua source | one pad per archive; all four recovered (table below) | Recognised ✅ |
| `artemis-iet-v1` | Text script: `*label`, `[tag key="value"]`, `[lua] … [/lua]`, `//` comments, UTF-8 | `system/first.iet`, 1,912 B | Labels/tags/Lua blocks parsed ✅ (07.3); tag semantics open ❓ |
| `artemis-asb-v1` | Binary token stream beginning `41 53 42 00` (`ASB\0`) followed by length-prefixed names (`save`, `saving`, `calllua`, `sv.save`, `se_saveok`) | `system/save.asb` 333 B, `system/script.asb` 7,253 B, `system/ui.asb` 12,739 B | Grammar verified ✅ (07.3, VNTranslationTools rules); accepted command set open-ended |
| `artemis-ast-lua51` | Lua 5.1 source defining `ast = { <blocks>, [n] = { … }, label = { … } }`; LF in `root.pfs`, CRLF in the `.002` patch; inline UTF-8 message text | 277 files, 7,447,910 B | Recognised ✅; command vocabulary below |
| `artemis-lua51-luabind` | `Lua 5.1`, `Copyright (C)1994-2012 Lua.org, PUC-Rio.`, `**** luabind ****`, `__luabind_class_map`, `LuaSocket 2.0.2`, `luaopen_%s`, `LUA_PATH`/`LUA_CPATH` | `CLua` class plus 44 bound methods | Recognised ✅; full registry unknown ❓ |
| `artemis-save-bow-v1003` | `BOWG`/`BOWX` + u32 version 1003 + u32 inflated size + zlib stream (`78 DA`) | `savedata/saveg.dat`, `savedata/system.dat` | Container recognised ✅; value schema partial ❓ |
| `artemis-dx9-rev3083` | `d3d9.dll!Direct3DCreate9`, `Direct3DCreate9`, D3DX9 effect-compiler strings, `ps_`/`vs_` profiles, `is not a valid instruction in this shader version` (file 0x314485), `lyshader` tag | `启动程序.exe`, 5,285,592 B | Boundary recognised ✅; GPU path unobserved |

### Pack layout

`pf8` is a flat archive with an inline directory. Measured layout for all four
sample archives:

- 0x00: ASCII `pf8`.
- 0x03: u32 = first entry offset − 7 (29,313 / 99,162 / 525,071 / 13,418).
  The value is consistent across all four archives; its intended meaning is
  open, but it is a reliable header check.
- 0x07: u32 entry count.
- 0x0B: entry records. Each record is u32 name length, name bytes (ASCII,
  backslash separators, case preserved), u32 reserved (0 in every sampled
  record), u32 data offset, u32 data size. Records are contiguous with no
  padding; the directory ends immediately after the last record.
- After the directory: an auxiliary block of `(count + 1) * 8 + 8` bytes:
  u32 `count + 1`, u32 34 for `root.pfs`, then 8-byte records whose second u32
  begins at 70 and increases in 36-byte steps, ending at
  `directory_end − 7`. Its purpose is not established and extraction does not
  need it; it is recorded here so a later task does not mistake it for data.
- Entry offsets are absolute within the archive and the data area starts at the
  header value + 7. There is no cross-volume offset space: each volume covers
  its own tails exactly.

| Archive | Size | Entries | Σ entry sizes | Data start | Data area | Uncovered gaps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `root.pfs` | 528,535,173 | 658 | 528,505,853 | 29,320 | 528,505,853 | 0 |
| `root.pfs.000` | 1,684,407,950 | 2,234 | 1,679,047,790 | 99,169 | 1,684,308,781 | 5,260,991 |
| `root.pfs.001` | 760,654,591 | 10,111 | 760,129,513 | 525,078 | 760,129,513 | 0 |
| `root.pfs.002` | 40,011,307 | 292 | 39,997,882 | 13,425 | 39,997,882 | 0 |

The 5,260,991 uncovered bytes are only in `.000` (largest single hole
526,221 B), so readers must seek by the recorded offset rather than assume a
dense stream. Merged across the four volumes the pack holds 13,003 unique
names totalling 2,993,564,438 bytes: `.ogg` 10,232 / 808,895,664;
`.png` 1,858 / 1,648,381,909; `.ipt` 424 / 70,258; `.ast` 277 / 7,447,910;
`.ogv` 158 / 409,334,643; `.lua` 44 / 461,960; `.asb` 3 / 20,325;
`.tbl` 2 / 191,171; `.ttf` 1 / 27,462,932; `.mp4` 1 / 91,294,151;
`.ini` 1 / 2,443; `.iet` 1 / 1,912; `.txt` 1 / 160.

### Payload obfuscation

Payload bytes are XORed with one repeating 20-byte pad per archive; the pad is
the same for every entry of a volume and independent of entry offset or name.
The sample `.mp4` (`pa/movie/ed.mp4`, 91,294,151 B) is stored **plaintext** —
its raw bytes are a valid `ftyp` box while every other sampled container is
obfuscated. Pads recovered from known plaintext inside each archive (PNG IEND
trailer `00 00 00 00 49 45 4E 44 AE 42 60 82` at `size − 12`; Vorbis
identification header `\x01vorbis\x00\x00\x00\x00` for the Ogg-only volume;
`OggS` page chains used as the acceptance check):

| Archive | Pad (hex, 20 bytes) |
| --- | --- |
| `root.pfs` | `1b3f285af1ab601052d424c06eb5d3aef4d1f920` |
| `root.pfs.000` | `853a1cfa2db660a042fe9d06eaf64a6c97e40b05` |
| `root.pfs.001` | `7aacdba8c5547efc7d4bd8235f85ddeeee0622b7` |
| `root.pfs.002` | `169020cb082637d71227c0a8519cf3fe3bd9d814` |

Verification: decryption yields `\x89PNG\r\n\x1a\n` + IHDR (e.g. 1280×720),
`\x00\x01\x00\x00` sfnt and `FFTM`, `OggS\0\x02…` with sequential page numbers
(`0,1,2,…` and per-file serials 18546, 18547, …), `ASB\0`, and UTF-8 Lua
source. The engine's key material was not found in the executable as a byte
sequence; `CArtemisKeyConfig` RTTI exists, so the program carries a key
configuration. A reader must re-derive the pad from self-identifying entries and
fail visibly when no known-plaintext entry exists.

### Script containers

| Container | Form | Count | Bytes | Form evidence |
| --- | --- | ---: | ---: | --- |
| `.iet` | Artemis Script text (`*label`, `[tag …]`, `[lua]` blocks, `//` comments), UTF-8 | 1 | 1,912 | `system/first.iet` head |
| `.asb` | Binary token stream, magic `ASB\0`, length-prefixed tag/name records | 3 | 20,325 | `system/save.asb`, `script.asb`, `ui.asb` |
| `.ast` | Lua 5.1 source defining the `ast` table; block list, `label` map, inline message strings | 277 | 7,447,910 | `script/00_pro.ast` … |
| `.lua` | Lua 5.1 framework source (ADV, media, UI, extra) | 44 | 461,960 | `system/init.lua`, `system/adv/*.lua`, … |
| `.ipt` | Lua source UI tables (`ipt = { … }`) with C-ish comments | 424 | 70,258 | `pa/ui/dialog.ipt` |

No compiled Lua chunk exists in the sample: `\x1bLua`, `\x1bLua\x51`,
`\x1bLua\x53` and `\x1bLJ` occur 0 times across all 746 script files, so every
script is source text. 744 scripts decode as UTF-8; the two exceptions are
`pa/ui/dialog.ipt` and `pa/ui/save/no.ipt`, whose comments are CP932 while the
code is ASCII. `system/info.txt` is CP932; `system.ini` and the `.tbl` files are
UTF-8, matching `CHARSET = UTF-8`.

## Execution

Static boot chain (no execution observed):

1. `启动程序.exe` resolves `GameDataPath`/`ApplicationPath` and appends
   `\root.pfs` (strings `\root.pfs`, `.pfs`, `GameDataPath`).
2. The four `pf8` archives are mounted; `.002` is a pure patch volume — all 292
   of its names already exist in the other volumes, so later volumes override.
3. `system.ini` selects `BOOT = system/first.iet`. That text script defines
   `system_initlua(engine)` inside `[lua]`, assigns the luabind event object
   `e = engine`, then calls `[calllua function="system_initlua"]` and
   `system_loadinglua`, `system_dataloading`, `system_initialize`,
   `system_starting`, each followed by `[wt]`, and ends in `[stop]` with a
   `[jump label="top"]` failure return.
4. `system_loadinglua` (`system/init.lua`) `e:include`s the 42 files of its framework list under
   `system/adv`, `system/media`, `system/extend`, `system/ui`, `system/extra`,
   then reads `game.os`, `game.width`, `game.height` through the `var` tag
   (`screen_width`/`screen_height`), and optionally includes
   `debug/lua/index.lua`.
5. Scene scripts are `.ast` Lua tables: `readScript`/`readScriptFile`
   (`system/adv/mainloop.lua`) load the file, keep `scr.ip` = file/block/count
   and start native flow with `e:tag{"jump", file="system/script.asb",
   label="main"}`.
6. `.ast` commands are one-element tables whose first string is a tag name
   (`{"bg", file="bg99a", id=3, lv=3, path=":bg/", sync=1, time=1000, …}`).
   Most are Lua-side `tags.*` handlers (`system/extend/script.lua` defines 112
   of them); a subset is native, and both share one dispatch surface.
7. Save/load writes `BOWG`/`BOWX` containers; `system/adv/fileio.lua` notes
   `saveconv(true) -- pluto`, and the inflated payload is a length-prefixed
   variable record stream (`system/first.iet`, `g.config`,
   `s.engineversion = "3083"`, `s.savedataversion = "1003"`).

| Aspect | Evidence | Level |
| --- | --- | --- |
| Platform | `d3d9.dll!Direct3DCreate9`, D3DX9 effect strings, `DINPUT`, `DSOUND`, `IMM32` | ✅ |
| Canvas | `system.ini` 1280×720; `csv_android.tbl` `game_scale = {1280,720}` | ✅ |
| Boot entry | `BOOT = system/first.iet`; `[calllua]` chain above | ✅ |
| Mount order | `.002` overrides 292/292 existing names; ascending order inferred | ⚠️ |
| Waits | `[wt]` in `first.iet`; `wait`/`alreadyread`/`automode` native tags; `e:getScriptWaitReason` | ❓ |
| Message text | Inline UTF-8 strings inside `.ast` (`{"……お兄、さま……"}`), not a separate text archive | ✅ |
| Message container | `chgmsg` handler RVA 0x162590 compares only `stack` (file 0x3de4ec), `id` (0x3de38c) and `layered` (0x3de820), then publishes `s.current_message_layer`; geometry, face and text area are written by the layer and text tags, not by this handler (`/chgmsg` RVA 0x162ba0 pops the container stack) | ✅ selection / ❓ layout |
| Message transitions | `scetween` handler RVA 0x15e2c0 parses `mode` (`init`/`add`), `type` (`in`/`out`/`show`/`hide`/`backlog_*`), `param` (`left`/`top`/`alpha`/`xscale`/`yscale`/`rotate`, each with an `entire` prefix), `ease` (31 names), `diff`, `time` (falling back to `msec`), `delay` and `randomdelay`; tracks land in the per-container maps `[engine+0x3550]`..`+0x3568` (keyed by the container id `[engine+0x3450]`) and the renderer backlog vectors `[[engine+0x6c]+0x2bc]`..`+0x2e0` | ✅ parse / ❓ draw |
| Save schema | `BOWG`/`BOWX` header (version 1003) + zlib + `[name][length][value]` records; Pluto value grammar recovered and oracle-verified (64,744 B in `saveg.dat`, 0 in `system.dat`); stream header/footer open | ✅ serializer / ❓ record stream |
| Custom shaders | `lyshader` tag; D3DX9 compiler strings `ps_`/`vs_`/`is not a valid instruction in this shader version` | ✅ string / ❓ semantics |

## Shared services

Each row names the shared service the adapter calls and the boundary that stays
in the adapter; per-name state is in the implementation tables below.

| Shared capability | Used for | Boundary kept in the adapter |
| --- | --- | --- |
| `crysirror_resource` archive mount | `pf8` directories, four-volume mount and override order | Offsets are archive-local; `.000` holes forbid cumulative walking. |
| `crysirror_image` decoders | `.png`, `.jpg`, `.psd` payloads (`CPng`, `CJpg`, `CPsdLoader`) | Payload obfuscation is unpacked before decoding; native PNG comments read through `e:loadPngComments`. |
| `crysirror_audio` (Vorbis/WAV) | 10,232 `.ogg` entries (`CVorbis`, `CWave`) | Channel/volume tags (`splay`, `sfadein`, `sfadeout`, `seplay`, `span`) map to shared channel state. |
| `crysirror_video` (Theora/MPEG) | 158 `.ogv` entries (`CTheora`), one plaintext `.mp4` | `setonvideofinish`/`video` completion stays native. |
| `crysirror_text` / GlyphRun | Layer text (`CFont`, `CFontRenderer`, `CTextLayer`, `CFontProperty`, `CSystemFont`) | Property vocabulary below; native glyph cache (`restoreFontCache`, `font_cache`). |
| Retained Layers / animation | `lyc`, `lydel`, `lyrename`, `lyprop`, `lytween`, `anime`, `trans`, `flip`; `CArtemisLayer`, `CGpuLayer`, `CLayerSet` | Layer ids, clip rectangles and `layermode` blend names stay in the adapter. |
| `crysirror_lua` | the 43 loaded framework files (44 `.lua` exist; `system/adv/vita.lua` is commented out) and 277 `.ast` tables | `Dialect::Lua51`; every `CLua` method becomes a host call, not a second interpreter. |
| Input / window | `CArtemisInput`, `CMultiTouch`, `IMM32` IME, `windowmax` script | Key/mouse/touch events only; the host owns the loop. |
| Client Save mount | `savedata/saveg.dat`, `system.dat`, `autosave.dat` | `BOWG`/`BOWX` container only; game data stays read-only. |

Layer/text property vocabulary recovered from the executable (font and layer
attribute name table at file 0x3D6C00–0x3D6DF0): `left`, `top`, `width`,
`height`, `alpha`, `rotate`, `size`, `shadow`, `outline`, `rubysize`,
`rubyshadow`, `rubyoutline`, `spacetop`, `spacemiddle`, `spacebottom`,
`kerning`, `rubykerning`, `overflow`, `entirexscale`, `entireyscale`, `xscale`,
`yscale`, `color`, `shadowcolor`, `outlinecolor`, `face`, `rubyface`,
`anchorcenter`, `visible`, `vertical`, `hung`, `layermode` with `normal`,
`add`, `screen`, `multiply`, `align` with `center`, `right`, `equalize`, and
`style` with `single`, `outline_shadow`.

## Implementation tables

### Native API denominator

**未知分母 / 分母未知 (denominator unknown).** Three static avenues were tried
and none yields the complete registered surface:

1. The native script tag parser has a fixed catalogue of 146 names at file
   0x3D7058–0x3D76B3 (below), but `macroadd`/`macrodel` register caller-defined
   tags at run time and the Lua layer adds 112 `tags.*` names of its own, so the
   accepted command set is open-ended.
2. luabind builds its class and method registry at run time in `.data`. Only one
   bound-method name table is contiguous (44 `CLua` methods at 0x3E0308–0x3E05D1);
   the rest of the registry cannot be separated from the general string pool.
   RTTI gives 102 unique `artemis`-namespace classes, which is not the exposed
   subset.
3. No original binary was executed (see Evidence), so registration loops cannot
   be observed.

The engine constructor (RVA 0x148a70) registers every native tag with its
handler function pointer, and it registers **152** names: the contiguous
146-name table plus six literals pushed beside it (`var` → 0x178380, `skip` →
0x165a20, `lua` → 0xb7ee0, `print` → 0x15ccb0, `rp` → 0x15d5a0, `font` →
0x15dca0). The rows below are the static lower bounds: 220 rows = 146 + 2
native tag names + 49 `CLua` bound methods (44 static + 5 the static table
omits) + 23 `.ast` commands; the other four extra names keep no row because no
script in the corpus issues them as tags. The `Connected behaviour` and `Remaining gap` columns come from the
row's route in `crates/crysirror-artemis/src/host_map.rs` (backfilled
2026-12-05 with leaf 07.6), where each row is exactly one of:

| Adapter state | Meaning | Call behaviour |
| --- | --- | --- |
| `Handled` | The adapter implements the native semantics and forwards the capability to a shared service. | Dispatched; an attribute outside the established vocabulary fails visibly. |
| `Unsupported` | A deliberate refusal with a recorded reason (video frame, `lyshader`, network, external process, platform service, native save). | Fails visibly; opens no socket and no process. |
| `Open` | The contract is not established. | Fails visibly with file, label, item index, tag name and reason. |

Every `Open` row is registered in `crates/crysirror-artemis/SATD.md`. Two
consequences are recorded there and worth repeating here: the shared
`crysirror-lua` lexer rejects a Lua 5.1 dialect escape in
`system/adv/system.lua`, so an include that reaches that file fails with the
pack entry name in the message instead of rewriting the script; and the six
names that exist in both the native catalogue and `tags.*` dispatch by the
rule in **Duplicate names** below, not by an interim order.

The capability mapping is per route:

| Route | Shared capability |
| --- | --- |
| image/layer | `upload_encoded_image` + `HostServices::submit` scene commands; `begin_canvas_image` / `begin_layer_prefix_image` / `begin_frame_capture` for captures |
| audio | `begin_encoded_audio_resource` + `audio_resource_preparation` + `AudioRequest::PlayResource`; `audio_playing` / `audio_info` for transport |
| text | `font_library` (faces) and `text_measurement` (metrics); the adapter never shapes glyphs |
| input | `InputFrame` only |
| native save | `export_original_save` / `import_original_save`, both left at their default `Unsupported` |


| Native API id | Purpose | Profile | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- | --- |
| `backlog` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7058 | — | Fails visibly (Open) | backlog storage model not established |
| `goto` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7061 | — | Fails visibly (Open) | `goto` vs `jump` distinction not established |
| `tag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7068 | — | Fails visibly (Open) | native `tag` vs `e:tag` relationship not established |
| `stop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d706c | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `jump` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7074 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `call` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d707c | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `return` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7084 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `exit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d708c | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `calllua` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7094 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `callnative` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d709c | — | Fails visibly (Open) | native function registry lives in .data and cannot be separated statically |
| `debug` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70a8 | — | Fails visibly (Open) | debug channel semantics not established |
| `debugprint` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70b0 | — | Fails visibly (Open) | debug channel semantics not established |
| `debugreload` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70bc | — | Fails visibly (Open) | debug channel semantics not established |
| `dialog` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70c8 | — | Fails visibly (Open) | dialog host surface not established |
| `caption` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70d0 | — | Fails visibly (Open) | window caption ownership not established |
| `statusbar` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70d8 | — | Fails visibly (Open) | status-bar host surface not established |
| `openbrowser` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70e4 | — | Refused visibly | external browser process |
| `keyconfig` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70f0 | — | Fails visibly (Open) | key configuration model not established |
| `mouse` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70fc | — | Fails visibly (Open) | pointer mode model not established |
| `rclick` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7104 | — | Fails visibly (Open) | pointer mode model not established |
| `avoid` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d710c | — | Fails visibly (Open) | native input-wait grammar not established |
| `autosave` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7114 | `export_original_save` / `import_original_save` (default Unsupported) | Refused visibly | native container (`BOWG`/`BOWX` + Pluto) not implemented |
| `save` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7120 | `export_original_save` / `import_original_save` (default Unsupported) | Refused visibly | native container (`BOWG`/`BOWX` + Pluto) not implemented |
| `load` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7128 | `export_original_save` / `import_original_save` (default Unsupported) | Refused visibly | native container (`BOWG`/`BOWX` + Pluto) not implemented |
| `unison` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7130 | — | Fails visibly (Open) | native input-wait grammar not established |
| `reset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7138 | — | Fails visibly (Open) | native reset semantics not established |
| `slider` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7140 | — | Fails visibly (Open) | UI widget model not established |
| `uidel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7148 | — | Fails visibly (Open) | UI widget model not established |
| `@` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7150 | — | Fails visibly (Open) | click-wait grammar not established |
| `wait` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7154 | `InputFrame` | Dispatched | — |
| `rt` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d715c | — | Fails visibly (Open) | real-time wait grammar not established |
| `scein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7160 | — | Refused visibly | PS Vita SCE platform API |
| `sceout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7168 | — | Refused visibly | PS Vita SCE platform API |
| `fontdefault` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7170 | — | Fails visibly (Open) | default-face binding not established |
| `fontinit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d717c | `font_library` / `text_measurement` | Dispatched | — |
| `/font` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7188 | — | Fails visibly (Open) | font stack model not established |
| `scetween` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7190; handler RVA 0x15e2c0; reads `mode`/`type`/`param`/`ease`/`diff`/`time`/`msec`/`delay`/`randomdelay` only | adapter VM state: per-container transition tracks (`in`/`out`/`show`/`hide` maps `[engine+0x3550]`..`+0x3568`, keyed by the current container id) and renderer backlog tracks (`backlog_down_in`/`backlog_down_out`/`backlog_up_in`/`backlog_up_out` at `[[engine+0x6c]+0x2bc]`..`+0x2e0`) | Dispatched | the draw path that plays the tracks is Open; an absent or unknown `ease` leaves the native ordinal slot uninitialized (only written on a match), so that branch fails by name |
| `prohibit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d719c | — | Fails visibly (Open) | message-container layout policy not established |
| `indent` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71a8 | — | Fails visibly (Open) | message-container layout policy not established |
| `wordparts` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71b0 | — | Fails visibly (Open) | message-container layout policy not established |
| `ruby` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71bc | — | Fails visibly (Open) | ruby layout model not established |
| `/ruby` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71c4 | — | Fails visibly (Open) | ruby layout model not established |
| `link` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71cc | — | Fails visibly (Open) | link/hotspot model not established |
| `/link` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71d4 | — | Fails visibly (Open) | link/hotspot model not established |
| `linkreset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71dc | — | Fails visibly (Open) | link/hotspot model not established |
| `linkenable` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71e8 | — | Fails visibly (Open) | link/hotspot model not established |
| `linkdisable` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71f4 | — | Fails visibly (Open) | link/hotspot model not established |
| `chgmsg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7200; handler RVA 0x162590; reads `stack`/`id`/`layered` only | adapter VM state: current message-container id, stack and per-container draw mode (`layered`, 0x5dca30), published as `s.current_message_layer` | Dispatched | container record and layout (position, size, style, text area; default copied from `[this+0x347c]`) stay Open with the text tags; the draw path consuming `layered` and `id`-less minting (0x57ed00) stay Open |
| `/chgmsg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7208; handler RVA 0x162ba0 | adapter VM state: container stack pop and id republish | Dispatched | an empty stack is the native logged error (file 0x3de870), not a failure |
| `backloglayer` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7210 | — | Fails visibly (Open) | backlog storage model not established |
| `writebacklog` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7220 | — | Fails visibly (Open) | backlog storage model not established |
| `glyph` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7230 | — | Fails visibly (Open) | glyph cache model not established |
| `ime` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7238 | — | Fails visibly (Open) | IME session binding not established |
| `automode` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d723c | — | Fails visibly (Open) | mode flag model not established |
| `alreadyread` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7248 | — | Fails visibly (Open) | mode flag model not established |
| `hide` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7254 | — | Fails visibly (Open) | mode flag model not established |
| `exec` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d725c | — | Refused visibly | external process |
| `lyc` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7264 | `upload_encoded_image` + `HostServices::submit` | Dispatched | — |
| `lydel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7268 | `upload_encoded_image` + `HostServices::submit` | Dispatched | — |
| `lyrename` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7270 | — | Fails visibly (Open) | attribute naming the new layer id not established |
| `lyprop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d727c | — | Fails visibly (Open) | layer property vocabulary has no shared mapping yet |
| `lyshader` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7284 | — | Refused visibly | D3DX9 custom shader profile has no shared shader path |
| `lyevent` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7290 | — | Fails visibly (Open) | native editor model not established |
| `lydrag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7298 | — | Fails visibly (Open) | native editor model not established |
| `lyedit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72a0 | — | Fails visibly (Open) | native editor model not established |
| `lysave` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72a8 | `begin_canvas_image` / `begin_layer_prefix_image` family | Dispatched | — |
| `lytween` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72b0 | — | Fails visibly (Open) | tween model has no shared mapping yet |
| `lytweendel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72b8 | — | Fails visibly (Open) | tween model has no shared mapping yet |
| `tweenset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72c4 | — | Fails visibly (Open) | tween model has no shared mapping yet |
| `/tweenset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72d0 | — | Fails visibly (Open) | tween model has no shared mapping yet |
| `anime` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72dc | — | Fails visibly (Open) | animation model has no shared mapping yet |
| `animedel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72e4 | — | Fails visibly (Open) | animation model has no shared mapping yet |
| `setonclick` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72f0 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonclick` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72fc | — | Fails visibly (Open) | event-callback registration model not established |
| `setonrollover` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7308 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonrollover` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7318 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonrollout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7328 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonrollout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7338 | — | Fails visibly (Open) | event-callback registration model not established |
| `setondragin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7348 | — | Fails visibly (Open) | event-callback registration model not established |
| `delondragin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7354 | — | Fails visibly (Open) | event-callback registration model not established |
| `setondrag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7360 | — | Fails visibly (Open) | event-callback registration model not established |
| `delondrag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d736c | — | Fails visibly (Open) | event-callback registration model not established |
| `setondragout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7378 | — | Fails visibly (Open) | event-callback registration model not established |
| `delondragout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7388 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonpush` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7398 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonpush` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73a4 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonautomodein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73b0 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonautomodein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73c0 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonautomodeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73d0 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonautomodeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73e4 | — | Fails visibly (Open) | event-callback registration model not established |
| `setoncommandskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73f8 | — | Fails visibly (Open) | event-callback registration model not established |
| `deloncommandskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d740c | — | Fails visibly (Open) | event-callback registration model not established |
| `setoncommandskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7420 | — | Fails visibly (Open) | event-callback registration model not established |
| `deloncommandskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7434 | — | Fails visibly (Open) | event-callback registration model not established |
| `setoncontrolskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7448 | — | Fails visibly (Open) | event-callback registration model not established |
| `deloncontrolskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d745c | — | Fails visibly (Open) | event-callback registration model not established |
| `setoncontrolskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7470 | — | Fails visibly (Open) | event-callback registration model not established |
| `deloncontrolskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7484 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonhidein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7498 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonhidein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74a4 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonhideout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74b0 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonhideout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74c0 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonbacklogin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74d0 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonbacklogin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74e0 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonbacklogout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74f0 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonbacklogout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7500 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonwindowbutton` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7510 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonwindowbutton` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7524 | — | Fails visibly (Open) | event-callback registration model not established |
| `setondirchg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7538 | — | Fails visibly (Open) | event-callback registration model not established |
| `delondirchg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7544 | — | Fails visibly (Open) | event-callback registration model not established |
| `setonvideofinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7550 | — | Refused visibly | video completion callback has no shared decoder frame path |
| `delonvideofinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7564 | — | Refused visibly | video completion callback has no shared decoder frame path |
| `setonsoundfinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7578 | — | Fails visibly (Open) | event-callback registration model not established |
| `delonsoundfinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d758c | — | Fails visibly (Open) | event-callback registration model not established |
| `flip` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75a0; handler 0x172810 | host presents one frame at the `VmAdapter::step` boundary | Dispatched | — |
| `trans` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75a8 | — | Fails visibly (Open) | screen transition API not established |
| `takess` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75b0 | `begin_canvas_image` / `begin_layer_prefix_image` family | Dispatched | — |
| `savess` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75b8 | `begin_canvas_image` / `begin_layer_prefix_image` family | Dispatched | — |
| `splay` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75c0 | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | — |
| `sfadein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75c8 | — | Fails visibly (Open) | volume unit and fade curve not established |
| `sfadeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75d0 | — | Fails visibly (Open) | volume unit and fade curve not established |
| `sstop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75dc | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | — |
| `sxfade` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75e4 | — | Fails visibly (Open) | volume unit and fade curve not established |
| `sfade` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75ec | — | Fails visibly (Open) | volume unit and fade curve not established |
| `span` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75f4 | — | Fails visibly (Open) | pan has no shared channel property |
| `seplay` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75fc | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | — |
| `sefadein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7604 | — | Fails visibly (Open) | volume unit and fade curve not established |
| `sefadeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7610 | — | Fails visibly (Open) | volume unit and fade curve not established |
| `sestop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d761c | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | — |
| `sefade` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7624 | — | Fails visibly (Open) | volume unit and fade curve not established |
| `sepan` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d762c | — | Fails visibly (Open) | pan has no shared channel property |
| `voice` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7634 | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | — |
| `/voice` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d763c | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | — |
| `video` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7644 | — | Refused visibly | video frame presentation has no shared decoder frame path |
| `vibrate` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d764c | — | Refused visibly | device vibration outside the host contract |
| `if` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7654 | — | Fails visibly (Open) | `estimate=` expression language not established |
| `elseif` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7658 | — | Fails visibly (Open) | `estimate=` expression language not established |
| `loop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7660 | — | Fails visibly (Open) | `loop` grammar not established |
| `file` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7668 | — | Fails visibly (Open) | script-file switching by a native tag not established |
| `httpget` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7670 | — | Refused visibly | network request |
| `httppost` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7678 | — | Refused visibly | network request |
| `purchase` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7684 | — | Refused visibly | storefront platform service |
| `trophy` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7690 | — | Refused visibly | trophy platform service |
| `macroadd` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7698 | — | Fails visibly (Open) | macro registration grammar not established |
| `macrodel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d76a4 | — | Fails visibly (Open) | macro registration grammar not established |
| `EXIT` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d76b0 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
counts over 277 scripts) is Lua-side, not native, and is listed here to size the
porting work. Each one is a `tags.<name>` handler the adapter dispatches to the game's own
Lua, so its `Connected behaviour` is that dispatch, not a native route:

| Native API id | Purpose | Profile | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- | --- |
| `text` | `.ast` command | `artemis-ast-lua51` | 28,240 uses; `tags.text` in `system/extend/script.lua` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `name` | `.ast` command | `artemis-ast-lua51` | 15,518 uses; `tags.name` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `vo` | `.ast` command | `artemis-ast-lua51` | 9,997 uses; `tags.vo` (`voice`/`/voice` native tags) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `fg` | `.ast` command | `artemis-ast-lua51` | 4,443 uses; `tags.fg` (`extend/image_fg.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `rt2` | `.ast` command | `artemis-ast-lua51` | 4,408 uses; `tags.rt2` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `msgoff` | `.ast` command | `artemis-ast-lua51` | 3,311 uses; `tags.msgoff` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `bg` | `.ast` command | `artemis-ast-lua51` | 3,193 uses; `tags.bg` (`extend/image_bg.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `se` | `.ast` command | `artemis-ast-lua51` | 1,272 uses; `tags.se` (`media/se.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `ex` | `.ast` command | `artemis-ast-lua51` | 1,222 uses; `tags.ex` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `lvo` | `.ast` command | `artemis-ast-lua51` | 820 uses; `tags.lvo` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `bgm` | `.ast` command | `artemis-ast-lua51` | 799 uses; `tags.bgm` (`media/bgm.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `cgdel` | `.ast` command | `artemis-ast-lua51` | 758 uses; `tags.cgdel` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `extrans` | `.ast` command | `artemis-ast-lua51` | 679 uses; `tags.extrans` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `excall` | `.ast` command | `artemis-ast-lua51` | 405 uses; `tags.excall` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `layer_reset` | `.ast` command | `artemis-ast-lua51` | 270 uses; `tags.layer_reset` (native `lydel`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `sceneend` | `.ast` command | `artemis-ast-lua51` | 197 uses; `tags.sceneend` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `scenestart` | `.ast` command | `artemis-ast-lua51` | 191 uses; `tags.scenestart` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `eval` | `.ast` command | `artemis-ast-lua51` | 35 uses; `tags.eval` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `gotitle` | `.ast` command | `artemis-ast-lua51` | 19 uses; `tags.gotitle` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `select` | `.ast` command | `artemis-ast-lua51` | 17 uses; `tags.select` (`adv/select.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `movie` | `.ast` command | `artemis-ast-lua51` | 11 uses; `tags.movie` (`media/movie.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `quake2` | `.ast` command | `artemis-ast-lua51` | 5 uses; `tags.quake2` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `msgon` | `.ast` command | `artemis-ast-lua51` | 1 uses; `tags.msgon` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |

`CLua` bound methods: the executable's contiguous name table (44) plus the five
names the scripts call that the table omits (`var`, `tag`, `file`, `random`,
`debug`). The Lua framework calls 28 of the static names on the `e` object; the
rest exist only in the table. `Connected behaviour` and `Remaining gap` are the
enforced route in `crates/crysirror-artemis/src/host_map.rs`.

| Native API id | Purpose | Profile | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- | --- |
| `e:include` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0308 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:setHttpResponse` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0318 | — | Refused visibly | network response injection |
| `e:debugSkip` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0328 | — | Fails visibly (Open) | debug channel semantics not established |
| `e:now` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0334 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:getFrameNumber` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0338 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:isFileExists` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0348 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:convertEncoding` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0358 | — | Fails visibly (Open) | charset conversion matrix not established |
| `e:enqueueTag` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0368 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:setMagicPath` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0374 | — | Fails visibly (Open) | asset-prefix directive semantics not established |
| `e:setEventFilter` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0384 | — | Fails visibly (Open) | filter semantics not established |
| `e:setTagFilter` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0394; def 0x1bc0c5, body 0x1c1640 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:getScriptStatus` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03a4 | — | Fails visibly (Open) | script status model not established |
| `e:setLogFilter` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03b4 | — | Fails visibly (Open) | filter semantics not established |
| `e:getScriptWaitReason` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03c4 | — | Fails visibly (Open) | wait-reason vocabulary not established |
| `e:setScriptStatus` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03d8 | — | Fails visibly (Open) | script status model not established |
| `e:setScriptStack` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03e8 | — | Fails visibly (Open) | script stack model not established |
| `e:getScriptStack` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03f8 | — | Fails visibly (Open) | script stack model not established |
| `e:restoreFontCache` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0408 | — | Fails visibly (Open) | native font cache container not established |
| `e:getScriptBlock` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e041c | — | Fails visibly (Open) | script block model not established |
| `e:bindSurface` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e042c | — | Fails visibly (Open) | surface binding lifecycle not established |
| `e:setEventHandler` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0438 | — | Fails visibly (Open) | event handler model not established |
| `e:unbindSurface` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0448 | — | Fails visibly (Open) | surface binding lifecycle not established |
| `e:bindSurfaceAsync` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0458 | — | Fails visibly (Open) | surface binding lifecycle not established |
| `e:isLoadingSurface` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e046c | — | Fails visibly (Open) | surface binding lifecycle not established |
| `e:clearSurfaceLoadQueue` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0480 | — | Fails visibly (Open) | surface binding lifecycle not established |
| `e:isPush` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0498 | `InputFrame` | Dispatched | — |
| `e:loadPngComments` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04a0 | — | Fails visibly (Open) | native PNG comment container not established |
| `e:isDownEdge` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04b0 | — | Fails visibly (Open) | Artemis key-code table not established |
| `e:isDown` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04bc | — | Fails visibly (Open) | Artemis key-code table not established |
| `e:isDecide` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04c4 | `InputFrame` | Dispatched | — |
| `e:isUpEdge` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04d0 | — | Fails visibly (Open) | Artemis key-code table not established |
| `e:getTouchCount` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04dc | `InputFrame` | Dispatched | — |
| `e:getMousePoint` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04ec | `InputFrame` | Dispatched | — |
| `e:setUseMultiTouch` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04fc | `InputFrame` | Dispatched | — |
| `e:getTouchPoint` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0510 | `InputFrame` | Dispatched | — |
| `e:setFlickSensitivity` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0520 | `InputFrame` | Dispatched | — |
| `e:setUseTouchHold` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0534 | `InputFrame` | Dispatched | — |
| `e:setUseGlobalCapture` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0544 | `InputFrame` | Dispatched | — |
| `e:overrideKey` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0558 | — | Fails visibly (Open) | Artemis key-code table not established |
| `e:callShellExecute` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0564 | — | Refused visibly | external process |
| `e:initNis` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0578 | — | Refused visibly | NIS middleware |
| `e:dumpMemoryStatus` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0580 | — | Fails visibly (Open) | native memory report not established |
| `e:writeClipboard` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0594 | — | Refused visibly | host clipboard write outside the service contract |
| `e:callOeAPI` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e05c8 | — | Refused visibly | platform API |
| `e:var` | CLua bound method | `artemis-lua51-luabind` | script usage only; the static table omits it | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:tag` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3d7068 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:file` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3d7668 | — | Fails visibly (Open) | `e:file` path resolution not established |
| `e:random` | CLua bound method | `artemis-lua51-luabind` | script usage only; the static table omits it | — | Fails visibly (Open) | native random stream and range not established |
| `e:debug` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3d70a8 | — | Fails visibly (Open) | debug channel semantics not established |

### Names registered beside the 146-name table

The constructor registers these names individually, so they are native tags even
though the contiguous table does not hold them.

| Native API id | Purpose | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- |
| `var` | native tag | constructor `push` at 0x14ca36; handler RVA 0x178380; reads `name`/`data`/`system` | adapter VM state: the engine's own variable table, read back by `e:var` | Dispatched | `system=` queries other than `os`, `screen_width`, `screen_height`, `fullscreen`; `writelocal` and `var_exist` branches unread |
| `skip` | native tag | constructor 0x14c9xx family; handler RVA 0x165a20 | — | Fails visibly (Open) | native skip control semantics not established |
| `lua` | native tag | handler RVA 0xb7ee0 (the shared platform stub also used by `vibrate`/`purchase`/`trophy`) | — | Not registered | no script issues it as a tag; the `.iet` `[lua]` block is parser-level |
| `print` | native tag | handler RVA 0x15ccb0 | — | Not registered | no script issues it as a tag |
| `rp` | native tag | handler RVA 0x15d5a0 | — | Not registered | no script issues it as a tag |
| `font` | native tag | handler RVA 0x15dca0 | — | Not registered | no script issues it as a tag |

`var` is the framework's variable channel: `e:tag{"var", name="game.os",
system="os"}` stores a system answer, `e:tag{"var", name="t.exit", data=(file)}`
stores a value, and `e:var(name)` reads it back (`system/init.lua:79-85`,
`system/adv/fileio.lua:262-271`). An unset name answers the string `"0"`; that
default is read from the framework's own guards rather than observed
(`fload_pluto` loads only when `p ~= "0"`, `image_sys.lua:31` seeds
`s.clickskip = "0"`), and is recorded as a SATD question.

The `system` subquery is a comparison chain inside the handler. Four entries
have their comparison and value read from the executable
(`crates/crysirror-artemis/src/host_map.rs` `SYSTEM_QUERIES`): `os` (compare
0x17a8d6) stores the literal `windows` (file 0x3df088); `screen_width`
(0x17a94b) and `screen_height` (0x17a9be) call 0x1434d0/0x1434e0, which return
the stage extent fields `[ecx+0x90]`/`[ecx+0x94]`; `fullscreen` (0x17aa31)
calls virtual slot +0x54 of the window object (`[this+0x10]+0x80`, vtable
0x3d6668, RTTI COL 0x863e88 → `CMainWindow@artemis`), which resolves to
0x126b90 (`mov al, [ecx+0x5c]; ret`); the same vtable's +0x50 (0x1f32f0)
toggles that flag with `WS_POPUP`/`SetWindowPos` for
`exec command="fullscreen"`. The value is the host's actual window state
(`HostServices::window_fullscreen`), not a constant; a host that publishes no
observation fails the query by name instead of assuming windowed mode. The
handler's remaining comparisons (`var_exist`, `delete`, `array`, `random`, the
string transforms, `unixtime`, `minimize`, message/backlog/layer/sound
queries, file queries, `get_exe_parameter`, `get_font`, …) stay Open.

### The used surface (07.8)

The 2026-12-05 census of the installed title recorded 20 native tags and 28
`e:` methods (`native_tags_used=20`, `clua_used=28`). Every one has a decided
row; `crates/crysirror-artemis/src/host_map.rs` `USED_SURFACE` carries the
engine entry and `tests/vm.rs` freezes the state per name.

| Used native tag | Evidence (handler RVA) | State |
| --- | --- | --- |
| `@` | 0x15c320 | Open: click-wait grammar |
| `call` | 0x157ad0 | Handled |
| `calllua` | 0x158080 | Handled |
| `dialog` | 0x1590d0 | Open: dialog host surface |
| `exit` | 0x157f40 | Handled |
| `flip` | 0x172810 | Handled (host frame boundary) |
| `if` | 0x17d3f0 | Open: `estimate=` expression language |
| `jump` | 0x1577a0 | Handled |
| `load` | 0x15aa80 | Unsupported: native `BOWG`/`BOWX` container |
| `lyc` | 0x166f90 | Handled |
| `lydel` | 0x167e80 | Handled |
| `lyprop` | 0x168e50 | Open: layer property vocabulary |
| `lytweendel` | 0x16eb50 | Open: tween model |
| `reset` | 0x15afe0 | Open: native reset semantics |
| `return` | 0x157df0 | Handled |
| `seplay` | 0x175280 | Handled |
| `sestop` | 0x175fb0 | Handled |
| `stop` | 0x157690 | Handled |
| `tag` | 0x157300 | Open: native `tag` splits a textual command (separators at 0x3d5ff8 `\`, 0x3d7d60 `,`) and resolves it in the engine registry at `+0xa70` |
| `wait` | 0x15c480 | Handled |

| Used `e:` method | Evidence (name-table offset) | State |
| --- | --- | --- |
| `include` | 0x3e0308 | Handled |
| `now` | 0x3e0334 | Handled |
| `isFileExists` | 0x3e0348 | Handled |
| `enqueueTag` | 0x3e0368 | Handled |
| `setTagFilter` | 0x3e0394 | Handled |
| `getMousePoint` | 0x3e04ec | Handled |
| `getTouchCount` | 0x3e04dc | Handled |
| `setFlickSensitivity` | 0x3e0520 | Handled |
| `setUseMultiTouch` | 0x3e04fc | Handled |
| `var` | script usage only; the table omits it | Handled |
| `tag` | `exe` 0x3d7068 + script usage | Handled |
| `debugSkip` | 0x3e0328 | Open: debug channel |
| `convertEncoding` | 0x3e0358 | Open: charset matrix |
| `setMagicPath` | 0x3e0374 | Open: asset-prefix directive |
| `getScriptStatus` | 0x3e03a4 | Open: script status model |
| `getScriptWaitReason` | 0x3e03c4 | Open: wait-reason vocabulary |
| `setScriptStatus` | 0x3e03d8 | Open: script status model |
| `getScriptStack` | 0x3e03f8 | Open: script stack model |
| `restoreFontCache` | 0x3e0408 | Open: native font-cache container |
| `bindSurface` | 0x3e042c | Open: surface binding lifecycle |
| `setEventHandler` | 0x3e0438 | Open: event handler model |
| `isDown` | 0x3e04bc | Open: Artemis key-code table |
| `isDownEdge` | 0x3e04b0 | Open: Artemis key-code table |
| `isUpEdge` | 0x3e04d0 | Open: Artemis key-code table |
| `overrideKey` | 0x3e0558 | Open: Artemis key-code table |
| `file` | `exe` 0x3d7668 + script usage | Open: `e:file` path resolution |
| `random` | script usage only; the table omits it | Open: native random stream |
| `debug` | `exe` 0x3d70a8 + script usage | Open: debug channel |

### Duplicate names (07.8)

Six names own both a native handler and a `tags.<name>` function. The order is
not an interim choice any more; the framework states it:

1. `scriptMainloop` rewrites a script command whose name has a handler into
   `calllua tags.<name>` (`system/adv/mainloop.lua:186-191`), so the Lua
   handler runs first for a script-stream command.
2. The handlers return `1` to consume the command and `0` to let the native
   handler continue: `tags.jump` and `tags.call` return `0` unless `cond`
   suppresses them (`system/adv/system.lua:287-311`), `tags.stop` returns `0`
   unless `exskip` cancels a skip (`system/adv/system.lua:268-284`), and
   `tags.trans` returns `0` only when its parameters name no transition
   (`system/adv/system.lua:248-264`).
3. A queued tag (`e:tag`/`e:enqueueTag`) is a native request: `syswait` queues
   `{"wait"}` from inside `tags.wait` (`system/adv/func.lua:458-466`), so the
   queue cannot pass through the same filter without re-entering it.

| Name | Native handler | Framework handler | Decision |
| --- | --- | --- | --- |
| `call` | 0x157ad0 | `system/adv/system.lua:298` | filter first; `0` lets the native label call run |
| `goto` | 0x157230 | `system/extend/script.lua:109` | returns `1` after `gotoScript`; the native entry is unreachable from the framework path |
| `jump` | 0x1577a0 | `system/adv/system.lua:287` | filter first; `0` lets the native label jump run |
| `stop` | 0x157690 | `system/adv/system.lua:268` | filter first; `0` lets the native stop run |
| `trans` | 0x172830 | `system/adv/system.lua:248` | filter first; `0` lets the native transition run |
| `wait` | 0x15c480 | `system/adv/func.lua:466` | returns `1` after queueing `wait{time=…}`; the native wait is reached through the queue |

### Recovered `CLua` method semantics (07.5b)

The boot chain `system/first.iet` → `system/init.lua` → `system/adv/var.lua`
reaches the first `[wt]` with the methods below. Each row names the entry in the
luabind registration chain and the body, and separates what the code establishes
from what stays open.

| Method | Registration entry | Body | Established |
| --- | --- | --- | --- |
| `e:setTagFilter` | name at `exe` 0x3e0394, pushed for `def` at RVA 0x1bc0c5 together with body 0x5c1640 at RVA 0x1bc0c0 | RVA 0x1c1640 | One argument. Its Lua type must be `LUA_TTABLE` (`cmp eax, 5`; otherwise the native message at 0x3e07ac fires). The table is kept on the `CLua` object at member `+0x24` by the luabind object assignment at RVA 0x1bb8e0. `system/adv/var.lua:31-32` installs the empty table `tags` before any handler exists and the framework fills that same table afterwards, so the object keeps a reference, not a snapshot; `tags` is assigned once in the whole script corpus and never rebound. |
| `e:include` | name at `exe` 0x3e0308, pushed for `def` at RVA 0x1bc151 | RVA 0x1be150 | One string argument (`cmp eax, 4`). The entry is read from the pack and handed to the Lua loader; the body has no extension test, so `system/init.lua` can include `system/csv_windows.tbl` as Lua source. |

**Not established.** The read site of `CLua` member `+0x24` inside the tag
dispatcher was not isolated: the dispatcher keys its 146 names through a table
built in the engine constructor (RVA 0x148fba onwards) and no access to `+0x24`
appears in that region. The adapter therefore dispatches `tags.<name>` from the
installed table — the game installs and mutates one table, so this is the same
object the global `tags` names — and records the residual question here rather
than in a comment that would read as proof.

### Opcode catalogue ownership

- **Lua 5.1 bytecode opcodes** belong to the shared `crysirror-lua` profile
  documentation, not to this reference. The sample contains no compiled chunk,
  so no local opcode table is kept; if a later title ships chunks, the shared
  Lua 5.1 loader/chunk module owns the decoding and this adapter only selects
  `Dialect::Lua51`.
- **Native Artemis Script tags** (`[tag …]` in `.iet`, tag records in `.asb`,
  the 146-name catalogue) and the **luabind `CLua` methods** belong to this
  crate. The tables above are the directory of that ownership.

### Lua dialect

`Lua 5.1` plus luabind and LuaSocket 2.0.2 strings appear in the image, and the
framework sources use 5.1 forms only (`#t`, `..`, `ipairs`, `string.sub`,
`table.insert`, `--` comments, no `goto`, no `//`, no bitwise operators). The
shared `crysirror-lua` `compile` front end accepts this text and
`Dialect::Lua51` supplies the 5.1 number/`arg`/`__len` rules. `.ast` files are
plain Lua source executed to build a table; they are not a separate script
format and must not get a private interpreter.

### Pluto value serialization (07.10)

`pluto` is a static C module of the executable, not a pack member: the module
table at VA `0x89411c` registers `persist` (name VA `0x802060`, entry VA
`0x641110`) and `unpersist` (name VA `0x802054`, entry VA `0x642ac0`) under the
string `"pluto"` (VA `0x802094`), and `system/adv/fileio.lua:250-272` calls
them as a value serializer (`pluto.persist({}, tbl)` → the bytes of a string
variable). The shared VM is pure Rust, so the adapter reimplements the wire
format (`crates/crysirror-artemis/src/pluto.rs`) and installs the two globals;
no C module and no vendored source is involved.

Recovered grammar (little endian, byte packed; rules and their addresses are
in `src/pluto.rs`):

```
value  := u32 0, u32 n                     -- n = 0: nil, else a 32-bit integer
        | u32 1, u32 index, u32 kind, kind body
kind 1 := u32 0 | 1                        -- boolean
kind 2 := u32                              -- integer carried as an object
kind 3 := f64                             -- number
kind 4 := u32 len, len bytes              -- string
kind 5 := u32 0, meta:value, (key:value, value:value)*, nil
```

`index` is a per-stream counter in serialization order starting at 1; every
object (boolean, number, string, table) takes the next number when it is first
written. A table's metatable is a value before its pairs (`0x63ffad` writes,
`0x64145b` installs it); the pair list ends with a nil value. `kind` values are
the reader's dispatch table (`0x642a28`/`0x642a58`).

Not recovered, and therefore a named failure instead of a guessed encoding:
the duplicate/reference form (a non-zero table marker, a repeated or
out-of-order object index), functions (`__persist` and
`Attempt to persist a C function`), userdata (`Type not literally persistable
by default`) and threads (`Can't persist currently running thread`). Integer
zero is written as the native writer writes it (`0, 0`) and reads back as nil:
the format cannot carry integer zero.

Oracle: the shipped `savedata/saveg.dat` carries three Pluto values
(`g.config` 2,266 B, `g.system` 2,113 B, `g.script` 60,365 B — 64,744 B) and
each unpersists and re-persists byte for byte; `savedata/system.dat` holds only
the `s.*` string variables, so it carries no Pluto value. The containing
`BOWG`/`BOWX` record stream beyond the `[name][length][value]` record is still
open (stream header and footer), which is why native save/load as a whole
stays a visible refusal.

## Dynamic dispatch

Four name spaces exist and are not merged:

| Namespace | Shape | Sample | Count |
| --- | --- | --- | ---: |
| Native script tags | bare names in the parser catalogue plus the literals the constructor registers beside it | `lyprop`, `lyc`, `wait`, `voice`, `video`, `takess`, `var` | 146 + 6 |
| Lua script tags | `tags.<name>` functions loaded from `system/extend` | `bg`, `fg`, `text`, `msgoff`, `excall`, `sceneend` | 112 |
| Dynamic tags | `macroadd`/`macrodel` and `system/extend/macro.lua` maps | `map → init_map`, `load → map_start` | open-ended |
| luabind methods | `e:<method>(…)` on `CLua` | `e:tag`, `e:include`, `e:var`, `e:enqueueTag` | 44 static |

Rules that follow from the evidence:

- 6 names exist in both the native catalogue and the Lua `tags.*` set (`goto`,
  `stop`, `jump`, `call`, `wait`, `trans`). A script-stream command runs the
  Lua handler first and the native handler only on a `0` return; a queued tag
  dispatches natively. See **Duplicate names** above for the per-name
  evidence.
- Native tags take positional sub-tags as tables (`{"bg", file=…, id=…}`); the
  Lua layer receives the same table as `p`, and `e:tag{…}` queues a tag instead
  of executing it. Queue order versus immediate execution is open.
- `.asb` is label-addressed (`jump`/`call` with `label`) and carries
  `calllua`/`callnative`, so the native script can re-enter Lua; the two VMs
  share one event object `e`, and neither may own a private event loop.
- Resource lookup is case-preserving and backslash-separated in the pack; the
  Lua layer rewrites paths (`":bg/"`, `"system/"`) and chooses the `os_path`
  prefix (`pa/`, `pa/`, `psv/`, `ps4/`) per platform.

## Evidence

### Source and static evidence

Read-only probes of the owner's installed copy at
`~/Downloads/七人/解压/夜這いする七人の孕女 The Motion/`, 2026-12-05. No file
under the game root was written, moved or renamed, and no game data enters the
repository.

| Artefact | Size | SHA-256 |
| --- | ---: | --- |
| `启动程序.exe` | 5,285,592 | `6fbf51e727a3c3e3d2e70709677577eb4267200af052af1df310d0878e292777` |
| `root.pfs` | 528,535,173 | `714519ad58b2460fd88c76bd0730dcfaf551b7192a59254ec620c9588a8e28ae` |
| `root.pfs.000` | 1,684,407,950 | `3655ffe8da5d64828ee70802a6fe96f771d9494b878275d71c0147331b5888f6` |
| `root.pfs.001` | 760,654,591 | `09d47c1effe3af05bb72694608b26491b38582dad50491d4a475133ff07ba689` |
| `root.pfs.002` | 40,011,307 | `ba766305f849a274ea48e1113b32309f85221a5d084f2f32ce18a18a828c18bb` |
| `savedata/saveg.dat` | 10,413 | not hashed (user data) |
| `savedata/system.dat` | 5,684 | not hashed (user data) |

Probe methods: PE header/section/import/debug-directory walk with per-section
Shannon entropy; ASCII and UTF-16 string census; RTTI name extraction; RVA-to-
file-offset mapping for the tag and method name tables; full `pf8` directory
parse for all four volumes; per-archive pad recovery from PNG IEND trailers and
Vorbis identification headers, then signature checks on PNG, sfnt, Ogg, ASB and
Lua payloads; zlib inflate of both save files; UTF-8/CP932 decoding passes over
all 746 scripts. No original binary was executed, and no emulator, debugger or
Wine layer was involved.

An earlier reading is corrected here by the byte evidence: the archives are not
one split stream but four independent `pf8` archives with their own directories
and pads, and `.002` is a pure override volume.

### Compilation

The crate exists (`crates/crysirror-artemis`, workspace member) and its layers
are merged: `cargo test -p crysirror-artemis --release` passes 47 tests
(2026-12-05, leaf 07.8: adapter 3, bindings 5, pfs 12, readme 2, script 13,
vm 12). The
shared crates it consumes are unmodified, except the ADR 0105 Lua 5.1 escape
fix that ships with this branch as the single `crysirror-lua` commit. Runtime
behaviour beyond the synthetic boot is still unobserved.

### Behaviour

Not observed (未观察). No CrySirror run covers this engine and the original
program was not executed; dynamic analysis is not authorised by the current
task. Every `Open` row above is a contract to be implemented, not a claim about
runtime behaviour. Future behaviour evidence belongs in
`docs/validation/artemis.md` with the command and date; this file stays a
reference.

## Corrections (2026-12-05, domain planning re-check; Ω verified)

- **Pad derivation**: for every `pf8` volume the 20-byte XOR pad equals `SHA-1(index[7 : 7 + index_size])`, where `index_size` is the `u32` at offset 3 (the same rule as GARbro `ArcPFS.cs`). All four volumes match; the `.002` value equals the pad previously confirmed by decrypting a TTF to `OTTO` and a PNG to `\x89PNG`. The pad is therefore derived at run time; nothing is hard-coded.
- **Entry-name separator errata**: an earlier probe summary in this file said entry names use `/`; the byte evidence says the opposite. Entry names use `\` (backslash): 13,002 of 13,003 unique names carry it and none carries `/`; only `system.ini` has no directory (Ω 2026-12-05 byte-level recount of all four volumes). The archive reader normalizes `\` to `/` when it publishes entry ids, so scripts address `system/first.iet` while the pack stores `system\first.iet`.
- **`.ipt` is Lua 5.1 source** (424/424 parse), not a separate "Artemis script text" format.
- **`.asb`** has a published grammar (VNTranslationTools `Scripts/Artemis`, MIT); all three samples parse to their last byte with it.
