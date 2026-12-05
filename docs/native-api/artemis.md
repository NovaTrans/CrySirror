# Artemis / pf8 developer reference

[All engines](README.md)

Mode: `adopt`.

Hand-maintained reference. There is no generated dispatch section here: this
file records a W0 static probe of one installed title and the adapter has no
source yet. Nothing below is a behaviour claim from execution; every `Open` row
is a contract to be implemented. The crate directory name `crysirror-artemis`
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
| Save schema | `BOWG`/`BOWX` header + zlib + length-prefixed variables; full field order open | ❓ |
| Custom shaders | `lyshader` tag; D3DX9 compiler strings `ps_`/`vs_`/`is not a valid instruction in this shader version` | ✅ string / ❓ semantics |

## Shared services

Nothing is implemented yet; every row names the shared service the adapter must
call, and the boundary that stays in the adapter.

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

The rows below are the static lower bounds, and their `Status` column records
that W0 probe state, not an implementation claim. The per-name contract the
adapter enforces lives in `crates/crysirror-artemis/src/host_map.rs`, where each
row is exactly one of:

| Adapter state | Meaning | Call behaviour |
| --- | --- | --- |
| `Handled` | The adapter implements the native semantics and forwards the capability to a shared service. | Dispatched; an attribute outside the established vocabulary fails visibly. |
| `Unsupported` | A deliberate refusal with a recorded reason (video frame, `lyshader`, network, external process, platform service, native save). | Fails visibly; opens no socket and no process. |
| `Open` | The contract is not established. | Fails visibly with file, label, item index, tag name and reason. |

Every `Open` row is registered in `crates/crysirror-artemis/SATD.md`. Two
consequences are recorded there and worth repeating here: the six names that
exist in both the native catalogue and `tags.*` (`goto`, `stop`, `jump`, `call`,
`wait`, `trans`) currently dispatch the native entry first as a declared interim
order, and the shared `crysirror-lua` lexer rejects a Lua 5.1 dialect escape in
`system/adv/system.lua`, so an include that reaches that file fails with the
pack entry name in the message instead of rewriting the script.

The capability mapping is per route:

| Route | Shared capability |
| --- | --- |
| image/layer | `upload_encoded_image` + `HostServices::submit` scene commands; `begin_canvas_image` / `begin_layer_prefix_image` / `begin_frame_capture` for captures |
| audio | `begin_encoded_audio_resource` + `audio_resource_preparation` + `AudioRequest::PlayResource`; `audio_playing` / `audio_info` for transport |
| text | `font_library` (faces) and `text_measurement` (metrics); the adapter never shapes glyphs |
| input | `InputFrame` only |
| native save | `export_original_save` / `import_original_save`, both left at their default `Unsupported` |


| Native API id | Purpose | Evidence (file offset) | Status |
| --- | --- | --- | --- |
| `backlog` | native tag | `exe` 0x3d7058 | Open |
| `goto` | native tag | `exe` 0x3d7061 | Open |
| `tag` | native tag | `exe` 0x3d7068 | Open |
| `stop` | native tag | `exe` 0x3d706c | Open |
| `jump` | native tag | `exe` 0x3d7074 | Open |
| `call` | native tag | `exe` 0x3d707c | Open |
| `return` | native tag | `exe` 0x3d7084 | Open |
| `exit` | native tag | `exe` 0x3d708c | Open |
| `calllua` | native tag | `exe` 0x3d7094 | Open |
| `callnative` | native tag | `exe` 0x3d709c | Open |
| `debug` | native tag | `exe` 0x3d70a8 | Open |
| `debugprint` | native tag | `exe` 0x3d70b0 | Open |
| `debugreload` | native tag | `exe` 0x3d70bc | Open |
| `dialog` | native tag | `exe` 0x3d70c8 | Open |
| `caption` | native tag | `exe` 0x3d70d0 | Open |
| `statusbar` | native tag | `exe` 0x3d70d8 | Open |
| `openbrowser` | native tag | `exe` 0x3d70e4 | Open |
| `keyconfig` | native tag | `exe` 0x3d70f0 | Open |
| `mouse` | native tag | `exe` 0x3d70fc | Open |
| `rclick` | native tag | `exe` 0x3d7104 | Open |
| `avoid` | native tag | `exe` 0x3d710c | Open |
| `autosave` | native tag | `exe` 0x3d7114 | Open |
| `save` | native tag | `exe` 0x3d7120 | Open |
| `load` | native tag | `exe` 0x3d7128 | Open |
| `unison` | native tag | `exe` 0x3d7130 | Open |
| `reset` | native tag | `exe` 0x3d7138 | Open |
| `slider` | native tag | `exe` 0x3d7140 | Open |
| `uidel` | native tag | `exe` 0x3d7148 | Open |
| `@` | native tag | `exe` 0x3d7150 | Open |
| `wait` | native tag | `exe` 0x3d7154 | Open |
| `rt` | native tag | `exe` 0x3d715c | Open |
| `scein` | native tag | `exe` 0x3d7160 | Open |
| `sceout` | native tag | `exe` 0x3d7168 | Open |
| `fontdefault` | native tag | `exe` 0x3d7170 | Open |
| `fontinit` | native tag | `exe` 0x3d717c | Open |
| `/font` | native tag | `exe` 0x3d7188 | Open |
| `scetween` | native tag | `exe` 0x3d7190 | Open |
| `prohibit` | native tag | `exe` 0x3d719c | Open |
| `indent` | native tag | `exe` 0x3d71a8 | Open |
| `wordparts` | native tag | `exe` 0x3d71b0 | Open |
| `ruby` | native tag | `exe` 0x3d71bc | Open |
| `/ruby` | native tag | `exe` 0x3d71c4 | Open |
| `link` | native tag | `exe` 0x3d71cc | Open |
| `/link` | native tag | `exe` 0x3d71d4 | Open |
| `linkreset` | native tag | `exe` 0x3d71dc | Open |
| `linkenable` | native tag | `exe` 0x3d71e8 | Open |
| `linkdisable` | native tag | `exe` 0x3d71f4 | Open |
| `chgmsg` | native tag | `exe` 0x3d7200 | Open |
| `/chgmsg` | native tag | `exe` 0x3d7208 | Open |
| `backloglayer` | native tag | `exe` 0x3d7210 | Open |
| `writebacklog` | native tag | `exe` 0x3d7220 | Open |
| `glyph` | native tag | `exe` 0x3d7230 | Open |
| `ime` | native tag | `exe` 0x3d7238 | Open |
| `automode` | native tag | `exe` 0x3d723c | Open |
| `alreadyread` | native tag | `exe` 0x3d7248 | Open |
| `hide` | native tag | `exe` 0x3d7254 | Open |
| `exec` | native tag | `exe` 0x3d725c | Open |
| `lyc` | native tag | `exe` 0x3d7264 | Open |
| `lydel` | native tag | `exe` 0x3d7268 | Open |
| `lyrename` | native tag | `exe` 0x3d7270 | Open |
| `lyprop` | native tag | `exe` 0x3d727c | Open |
| `lyshader` | native tag | `exe` 0x3d7284 | Open |
| `lyevent` | native tag | `exe` 0x3d7290 | Open |
| `lydrag` | native tag | `exe` 0x3d7298 | Open |
| `lyedit` | native tag | `exe` 0x3d72a0 | Open |
| `lysave` | native tag | `exe` 0x3d72a8 | Open |
| `lytween` | native tag | `exe` 0x3d72b0 | Open |
| `lytweendel` | native tag | `exe` 0x3d72b8 | Open |
| `tweenset` | native tag | `exe` 0x3d72c4 | Open |
| `/tweenset` | native tag | `exe` 0x3d72d0 | Open |
| `anime` | native tag | `exe` 0x3d72dc | Open |
| `animedel` | native tag | `exe` 0x3d72e4 | Open |
| `setonclick` | native tag | `exe` 0x3d72f0 | Open |
| `delonclick` | native tag | `exe` 0x3d72fc | Open |
| `setonrollover` | native tag | `exe` 0x3d7308 | Open |
| `delonrollover` | native tag | `exe` 0x3d7318 | Open |
| `setonrollout` | native tag | `exe` 0x3d7328 | Open |
| `delonrollout` | native tag | `exe` 0x3d7338 | Open |
| `setondragin` | native tag | `exe` 0x3d7348 | Open |
| `delondragin` | native tag | `exe` 0x3d7354 | Open |
| `setondrag` | native tag | `exe` 0x3d7360 | Open |
| `delondrag` | native tag | `exe` 0x3d736c | Open |
| `setondragout` | native tag | `exe` 0x3d7378 | Open |
| `delondragout` | native tag | `exe` 0x3d7388 | Open |
| `setonpush` | native tag | `exe` 0x3d7398 | Open |
| `delonpush` | native tag | `exe` 0x3d73a4 | Open |
| `setonautomodein` | native tag | `exe` 0x3d73b0 | Open |
| `delonautomodein` | native tag | `exe` 0x3d73c0 | Open |
| `setonautomodeout` | native tag | `exe` 0x3d73d0 | Open |
| `delonautomodeout` | native tag | `exe` 0x3d73e4 | Open |
| `setoncommandskipin` | native tag | `exe` 0x3d73f8 | Open |
| `deloncommandskipin` | native tag | `exe` 0x3d740c | Open |
| `setoncommandskipout` | native tag | `exe` 0x3d7420 | Open |
| `deloncommandskipout` | native tag | `exe` 0x3d7434 | Open |
| `setoncontrolskipin` | native tag | `exe` 0x3d7448 | Open |
| `deloncontrolskipin` | native tag | `exe` 0x3d745c | Open |
| `setoncontrolskipout` | native tag | `exe` 0x3d7470 | Open |
| `deloncontrolskipout` | native tag | `exe` 0x3d7484 | Open |
| `setonhidein` | native tag | `exe` 0x3d7498 | Open |
| `delonhidein` | native tag | `exe` 0x3d74a4 | Open |
| `setonhideout` | native tag | `exe` 0x3d74b0 | Open |
| `delonhideout` | native tag | `exe` 0x3d74c0 | Open |
| `setonbacklogin` | native tag | `exe` 0x3d74d0 | Open |
| `delonbacklogin` | native tag | `exe` 0x3d74e0 | Open |
| `setonbacklogout` | native tag | `exe` 0x3d74f0 | Open |
| `delonbacklogout` | native tag | `exe` 0x3d7500 | Open |
| `setonwindowbutton` | native tag | `exe` 0x3d7510 | Open |
| `delonwindowbutton` | native tag | `exe` 0x3d7524 | Open |
| `setondirchg` | native tag | `exe` 0x3d7538 | Open |
| `delondirchg` | native tag | `exe` 0x3d7544 | Open |
| `setonvideofinish` | native tag | `exe` 0x3d7550 | Open |
| `delonvideofinish` | native tag | `exe` 0x3d7564 | Open |
| `setonsoundfinish` | native tag | `exe` 0x3d7578 | Open |
| `delonsoundfinish` | native tag | `exe` 0x3d758c | Open |
| `flip` | native tag | `exe` 0x3d75a0 | Open |
| `trans` | native tag | `exe` 0x3d75a8 | Open |
| `takess` | native tag | `exe` 0x3d75b0 | Open |
| `savess` | native tag | `exe` 0x3d75b8 | Open |
| `splay` | native tag | `exe` 0x3d75c0 | Open |
| `sfadein` | native tag | `exe` 0x3d75c8 | Open |
| `sfadeout` | native tag | `exe` 0x3d75d0 | Open |
| `sstop` | native tag | `exe` 0x3d75dc | Open |
| `sxfade` | native tag | `exe` 0x3d75e4 | Open |
| `sfade` | native tag | `exe` 0x3d75ec | Open |
| `span` | native tag | `exe` 0x3d75f4 | Open |
| `seplay` | native tag | `exe` 0x3d75fc | Open |
| `sefadein` | native tag | `exe` 0x3d7604 | Open |
| `sefadeout` | native tag | `exe` 0x3d7610 | Open |
| `sestop` | native tag | `exe` 0x3d761c | Open |
| `sefade` | native tag | `exe` 0x3d7624 | Open |
| `sepan` | native tag | `exe` 0x3d762c | Open |
| `voice` | native tag | `exe` 0x3d7634 | Open |
| `/voice` | native tag | `exe` 0x3d763c | Open |
| `video` | native tag | `exe` 0x3d7644 | Open |
| `vibrate` | native tag | `exe` 0x3d764c | Open |
| `if` | native tag | `exe` 0x3d7654 | Open |
| `elseif` | native tag | `exe` 0x3d7658 | Open |
| `loop` | native tag | `exe` 0x3d7660 | Open |
| `file` | native tag | `exe` 0x3d7668 | Open |
| `httpget` | native tag | `exe` 0x3d7670 | Open |
| `httppost` | native tag | `exe` 0x3d7678 | Open |
| `purchase` | native tag | `exe` 0x3d7684 | Open |
| `trophy` | native tag | `exe` 0x3d7690 | Open |
| `macroadd` | native tag | `exe` 0x3d7698 | Open |
| `macrodel` | native tag | `exe` 0x3d76a4 | Open |
| `EXIT` | native tag | `exe` 0x3d76b0 | Open |

The `.ast` command vocabulary the sample actually exercises (23 distinct names,
counts over 277 scripts) is Lua-side, not native, and is listed here to size the
porting work. Each one is a `tags.<name>` handler the adapter dispatches to the
game's own Lua, so the `Status` column below is the handler's native backing,
not an adapter route:

| Command | Occurrences | Handler evidence | Status |
| --- | ---: | --- | --- |
| `text` | 28,240 | `tags.text` in `system/extend/script.lua` | Open |
| `name` | 15,518 | `tags.name` | Open |
| `vo` | 9,997 | `tags.vo` (`voice`/`/voice` native tags) | Open |
| `fg` | 4,443 | `tags.fg` (`extend/image_fg.lua`) | Open |
| `rt2` | 4,408 | `tags.rt2` | Open |
| `msgoff` | 3,311 | `tags.msgoff` | Open |
| `bg` | 3,193 | `tags.bg` (`extend/image_bg.lua`) | Open |
| `se` | 1,272 | `tags.se` (`media/se.lua`) | Open |
| `ex` | 1,222 | `tags.ex` | Open |
| `lvo` | 820 | `tags.lvo` | Open |
| `bgm` | 799 | `tags.bgm` (`media/bgm.lua`) | Open |
| `cgdel` | 758 | `tags.cgdel` | Open |
| `extrans` | 679 | `tags.extrans` | Open |
| `excall` | 405 | `tags.excall` | Open |
| `layer_reset` | 270 | `tags.layer_reset` (native `lydel`) | Open |
| `sceneend` | 197 | `tags.sceneend` | Open |
| `scenestart` | 191 | `tags.scenestart` | Open |
| `eval` | 35 | `tags.eval` | Open |
| `gotitle` | 19 | `tags.gotitle` | Open |
| `select` | 17 | `tags.select` (`adv/select.lua`) | Open |
| `movie` | 11 | `tags.movie` (`media/movie.lua`) | Open |
| `quake2` | 5 | `tags.quake2` | Open |
| `msgon` | 1 | `tags.msgon` | Open |

`CLua` bound methods seen in the executable's contiguous name table (44). The
Lua framework calls 28 of these on the `e` object; the rest exist only in the
table. The `Status` column is the W0 probe state; the enforced contract per name
is in `crates/crysirror-artemis/src/host_map.rs`.

| Native API id | Purpose | Evidence (file offset) | Status |
| --- | --- | --- | --- |
| `e:include` | CLua bound method | `exe` 0x3e0308 | Open |
| `e:setHttpResponse` | CLua bound method | `exe` 0x3e0318 | Open |
| `e:debugSkip` | CLua bound method | `exe` 0x3e0328 | Open |
| `e:now` | CLua bound method | `exe` 0x3e0334 | Open |
| `e:getFrameNumber` | CLua bound method | `exe` 0x3e0338 | Open |
| `e:isFileExists` | CLua bound method | `exe` 0x3e0348 | Open |
| `e:convertEncoding` | CLua bound method | `exe` 0x3e0358 | Open |
| `e:enqueueTag` | CLua bound method | `exe` 0x3e0368 | Open |
| `e:setMagicPath` | CLua bound method | `exe` 0x3e0374 | Open |
| `e:setEventFilter` | CLua bound method | `exe` 0x3e0384 | Open |
| `e:setTagFilter` | CLua bound method | `exe` 0x3e0394 | Open |
| `e:getScriptStatus` | CLua bound method | `exe` 0x3e03a4 | Open |
| `e:setLogFilter` | CLua bound method | `exe` 0x3e03b4 | Open |
| `e:getScriptWaitReason` | CLua bound method | `exe` 0x3e03c4 | Open |
| `e:setScriptStatus` | CLua bound method | `exe` 0x3e03d8 | Open |
| `e:setScriptStack` | CLua bound method | `exe` 0x3e03e8 | Open |
| `e:getScriptStack` | CLua bound method | `exe` 0x3e03f8 | Open |
| `e:restoreFontCache` | CLua bound method | `exe` 0x3e0408 | Open |
| `e:getScriptBlock` | CLua bound method | `exe` 0x3e041c | Open |
| `e:bindSurface` | CLua bound method | `exe` 0x3e042c | Open |
| `e:setEventHandler` | CLua bound method | `exe` 0x3e0438 | Open |
| `e:unbindSurface` | CLua bound method | `exe` 0x3e0448 | Open |
| `e:bindSurfaceAsync` | CLua bound method | `exe` 0x3e0458 | Open |
| `e:isLoadingSurface` | CLua bound method | `exe` 0x3e046c | Open |
| `e:clearSurfaceLoadQueue` | CLua bound method | `exe` 0x3e0480 | Open |
| `e:isPush` | CLua bound method | `exe` 0x3e0498 | Open |
| `e:loadPngComments` | CLua bound method | `exe` 0x3e04a0 | Open |
| `e:isDownEdge` | CLua bound method | `exe` 0x3e04b0 | Open |
| `e:isDown` | CLua bound method | `exe` 0x3e04bc | Open |
| `e:isDecide` | CLua bound method | `exe` 0x3e04c4 | Open |
| `e:isUpEdge` | CLua bound method | `exe` 0x3e04d0 | Open |
| `e:getTouchCount` | CLua bound method | `exe` 0x3e04dc | Open |
| `e:getMousePoint` | CLua bound method | `exe` 0x3e04ec | Open |
| `e:setUseMultiTouch` | CLua bound method | `exe` 0x3e04fc | Open |
| `e:getTouchPoint` | CLua bound method | `exe` 0x3e0510 | Open |
| `e:setFlickSensitivity` | CLua bound method | `exe` 0x3e0520 | Open |
| `e:setUseTouchHold` | CLua bound method | `exe` 0x3e0534 | Open |
| `e:setUseGlobalCapture` | CLua bound method | `exe` 0x3e0544 | Open |
| `e:overrideKey` | CLua bound method | `exe` 0x3e0558 | Open |
| `e:callShellExecute` | CLua bound method | `exe` 0x3e0564 | Open |
| `e:initNis` | CLua bound method | `exe` 0x3e0578 | Open |
| `e:dumpMemoryStatus` | CLua bound method | `exe` 0x3e0580 | Open |
| `e:writeClipboard` | CLua bound method | `exe` 0x3e0594 | Open |
| `e:callOeAPI` | CLua bound method | `exe` 0x3e05c8 | Open |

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

## Dynamic dispatch

Four name spaces exist and are not merged:

| Namespace | Shape | Sample | Count |
| --- | --- | --- | ---: |
| Native script tags | bare names in the parser catalogue | `lyprop`, `lyc`, `wait`, `voice`, `video`, `takess` | 146 |
| Lua script tags | `tags.<name>` functions loaded from `system/extend` | `bg`, `fg`, `text`, `msgoff`, `excall`, `sceneend` | 112 |
| Dynamic tags | `macroadd`/`macrodel` and `system/extend/macro.lua` maps | `map → init_map`, `load → map_start` | open-ended |
| luabind methods | `e:<method>(…)` on `CLua` | `e:tag`, `e:include`, `e:var`, `e:enqueueTag` | 44 static |

Rules that follow from the evidence:

- 6 names exist in both the native catalogue and the Lua `tags.*` set (`goto`,
  `stop`, `jump`, `call`, `wait`, `trans`); which one runs is not established,
  so the adapter must resolve them with the original precedence before
  implementing either.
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

The crate exists (`crates/crysirror-artemis`, workspace member) and its W2
layers are merged: `cargo test -p crysirror-artemis --release` passes 25 tests
(2026-12-05, pf8 12 + script 13). The shared crates it consumes
(`crysirror-lua` in particular) are unmodified. Runtime behaviour is still
unobserved.

### Behaviour

Not observed (未观察). No CrySirror run covers this engine and the original
program was not executed; dynamic analysis is not authorised by the current
task. Every `Open` row above is a contract to be implemented, not a claim about
runtime behaviour. Future behaviour evidence belongs in
`docs/validation/pfs.md` with the command and date; this file stays a reference.

## Corrections (2026-12-05, domain planning re-check; Ω verified)

- **Pad derivation**: for every `pf8` volume the 20-byte XOR pad equals `SHA-1(index[7 : 7 + index_size])`, where `index_size` is the `u32` at offset 3 (the same rule as GARbro `ArcPFS.cs`). All four volumes match; the `.002` value equals the pad previously confirmed by decrypting a TTF to `OTTO` and a PNG to `\x89PNG`. The pad is therefore derived at run time; nothing is hard-coded.
- **`.ipt` is Lua 5.1 source** (424/424 parse), not a separate "Artemis script text" format. Entry names use `\` (backslash) as the separator: 13,002 of 13,003 unique names carry it and none carries `/`; only `system.ini` has no directory (Ω 2026-12-05 byte-level recount of all four volumes). The archive reader normalizes `\` to `/` when it publishes entry ids.
- **`.asb`** has a published grammar (VNTranslationTools `Scripts/Artemis`, MIT); all three samples parse to their last byte with it.
