# Pasture (Prison / cabi) developer reference

[All engines](README.md)

Mode: **logic port** (see the [crate README](../../crates/crysirror-pasture/README.md)).
The sample `cabi` build contains no script or bytecode carrier; the complete
game behaviour is native i386 code plus literals inside `game.exe`. Supporting
the game therefore means reimplementing the original program's logic against
CrySirror shared services, not hosting a VM. Nothing here is an `adopt`
operation catalogue: there are no opcodes, no syscall IDs and no dispatch
table to enumerate.

## Engine and title archive

| Layer | Identifier | Scope |
| --- | --- | --- |
| Engine | `pasture` (crate `crysirror-pasture`, ABI profile `pasture-i386-2026-06`) | The private framework: PE32 i386 layout, `.tad` picture containers, exe-embedded UTF-16LE text pool, the 261-word `system.dat`, the HLSL shader pair |
| Title archive | `prison-i386-2026-06` (the `Prison` / `cabi` build) | The measured RVA/size tables, the day/economy/trust/outbreak rules, the save slot and `save.dat` record layout, the HUD line and the audio trigger schedule |

`Prison` is the **game's** name, not the engine's: the PDB path
`Desktop\Prison\Release\Prison.pdb` is the title's own self-built project. The
owner ruled the crate an engine-level one on 2026-12-06 and named the engine
`pasture`; the binary itself carries no engine name (no engine string, no
version resource). The binary is **not** a NekoPack title; see
[Identity](#1-abi-and-identity).

Multi-title evidence, second-hand only (⚠️ forum posts and file listings, not
re-measured here): Sodom-R ships a `system.dat`, Cyborpunk Crisis ships `.tad`
containers, and the circle's catalogue is about 41 titles. That supports a
shared format layer. It does **not** establish shared rules, RVAs or save
layouts: only the `Prison` archive is analysed and implemented, and the launch
gate refuses any other executable digest by name (see
[Title archive selection](#13-title-archive-selection)).

## Profiles

| Profile | Binary identity | Architecture | Execution boundary |
| --- | --- | --- | --- |
| `pasture-i386-2026-06` (engine ABI) / archive `prison-i386-2026-06` | `game.exe` 926,720 B, SHA-256 `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67`, PDB `C:\Users\86187\Desktop\Prison\Release\Prison.pdb` (GUID `b4e8672d…cbe1b8`, age 721) | PE32 GUI i386, image base `0x400000`, entry RVA `0x4a59f`, 6 sections | Native game logic reimplemented in Rust; window, devices and output owned by the CrySirror host |

One archive exists. A second release of the same title, or another Pasture
title, is a new archive: the measured RVA/size table below is bound to this
digest and must not be reused for another build without re-deriving it.

Native behaviour denominator: **unknown** (分母未知). The 907 entry points below
are *heuristic* function starts (call targets plus `55 8B EC` / `8B FF 55`
prologues); the compiler inlined accessors into call sites, so no static
census of native behaviours exists. The byte and RVA figures are measured; the
behaviour counts are not.

## 1. ABI and identity

### 1.1 PE facts (measured, this digest)

| Section | RVA | Virtual size | Raw size | Content |
| --- | ---: | ---: | ---: | --- |
| `.text` | `0x001000` | 303,763 | 304,128 | Native i386 code |
| `.rdata` | `0x04c000` | 184,934 | 185,344 | IAT, UTF-16LE string pool, `.tad` path table, format strings |
| `.data` | `0x07a000` | 201,676,312 | 268,800 | Initialised pointers plus a ~192 MB BSS tail for all game state |
| `.rsrc` | `0x0c0d0000` | 104,456 | 104,960 | ICON, GROUP_ICON, MANIFEST only |
| `.reloc` | `0x0c0ea000` | 51,472 | 51,712 | 25,206 `HIGHLOW` entries |
| `.trstr` | `0x0c0f7000` | 3,504 | 3,584 | Patch-added translation strings (not a linker section) |

Data directories: `import`, `resource`, `security` (7,152 B Authenticode blob),
`basereloc`, `debug`, `loadcfg`, `iat` (`0x4c000`, 476 B). **No `export`
directory and no `exception` directory** (x86 build, no `.pdata`). No
`VS_VERSIONINFO` resource: no CompanyName, ProductName or FileDescription can
be read from the binary. The application manifest is a bare `asInvoker`
assembly with no DPI-awareness entry.

Imports (14 modules, 105 named imports): `d3d11.dll` `D3D11CreateDeviceAndSwapChain`;
`d3dcompiler_47.dll` `D3DCompileFromFile`; `d2d1.dll` ordinal 1
(`D2D1CreateFactory`); `dwrite.dll` `DWriteCreateFactory`; `KERNEL32` 26
(`CreateFileW`, `ReadFile`, `SetFilePointer`, `QueryPerformanceCounter`,
`LoadLibraryExW`, `GetProcAddress`, …); `USER32` 28 (`RegisterClassExW`,
`CreateWindowExW`, `PeekMessageW`, `DispatchMessageW`, `DefWindowProcW`,
`GetAsyncKeyState`, `SetTimer`, `wsprintfW`, …); `VCRUNTIME140` 9;
`api-ms-win-crt-{heap,locale,math,runtime,stdio,utility}` 35 total (includes
`fopen_s`/`fread`/`fwrite`/`fclose` and `rand`/`srand`); `ole32` 3
(`CoInitializeEx`, `CoCreateInstance`, `PropVariantClear`).

`XAudio2Create` and `XAudio2CreateWithVersionInfo` are **absent from the import
table**; they are resolved at run time by `LoadLibraryExW("xaudio2_9.dll")` +
`GetProcAddress` in `0x6db0`. A static import-only inventory misses the entire
audio subsystem.

### 1.2 Identity conclusion

**This is not a NekoPack title.** GARbro's NekoPack openers
(`ArcFormats/Nekopack/ArcNEKO{,_2,_3}.cs`) handle the `NEKO` (`0x4F4B454E`)
archive signature with `script/*.nut` Squirrel scripts and an `image/`
directory. Measured against this binary and its installation:

| Discriminator | GARbro NekoPack | This sample |
| --- | --- | --- |
| Archive signature `NEKO` | required | absent; no archive container at all, 895 loose files |
| Script carrier | `script/*.nut` (Squirrel) | none: no `.nut`/`.lua`/`.ks`; three plain `.txt` in the package |
| `NEKO`/`squirrel`/`neko` strings | present | absent |
| Image root | `image/{actor,back,…}` | `pic/{bg,hframe,icon,menu,unit}` |
| Text location | script files | UTF-16LE literals inside `game.exe` |

The name "NekoPack" came from the `.tad` + `Shaders/*.hlsl` layout, which is not
NekoPack evidence. The program's own identity is the **title** name "Prison"
(PDB `…\Desktop\Prison\Release\Prison.pdb`; UTF-16 `Prison` literal; the patch
appends `Prison- 感谢甜族星人赞助汉化…` to a string segment). The engine name is
not carried in the binary; `pasture` is the owner's engine-level identifier for
the framework, established from the shared-file evidence above (⚠️). Toolchain:
MSVC x86 `/O2`-style output (inlined IAT loaders into `call reg`), Direct3D 11
device, Direct2D/DirectWrite text, XAudio2.

### 1.3 Title archive selection

Launch detection reads the folder, not the binary, for the engine:

| Structural fact | Why it is the engine's |
| --- | --- |
| `system/system.dat` present | the 261-word blob the analysed title reads; second-hand reports place it in other titles too (⚠️) |
| `pic/**/*.tad` present | the `.tad` picture container tree of the analysed title; reported elsewhere too (⚠️) |
| `Shaders/*.hlsl` present | the vertex/pixel shader pair the port replaces with shared rendering |
| `game.exe` present, no archive container | loose-file layout; an `xp3`/`arc`/`pck`/`pak`/`int` file means this is not that layout |

The executable's SHA-256 is then a **title selector**: `text::title_archive`
looks it up in `text::TITLE_ARCHIVES`, whose only entry is
`prison-i386-2026-06`. An unknown digest fails by name at both the launch plan
and the session boot, listing every implemented archive with its digest; no
RVA table, rule or save layout is applied to it. The digest is therefore not a
detection condition: a structurally matching folder is Pasture even when its
title is unimplemented, and the refusal says so.

### 1.4 Module table (measured bytes, heuristic entries)

`bytes` sums attributed function bodies. `span` is the min/max RVA of the
attributed entries, not a contiguous region: the linker interleaved modules.
A body can carry anchors of more than one row (window and input overlap, as do
CRT and file IO), so the column is not a partition of `.text`.

| Module | Functions | Bytes | Span | Evidence |
| --- | ---: | ---: | --- | --- |
| CRT startup / termination | 81 | 26,456 | `0x001240`–`0x04b150` | `_initterm`, `_initterm_e`, `_c_exit`, `exit`, `__CxxFrameHandler3`, `_except_handler4_common` |
| Window, message pump, WinMain | 11 | 3,087 | `0x0448a0`–`0x045160` | `RegisterClassExW` `0x44df4`, `CreateWindowExW` `0x44e61`, `PeekMessageW` `0x44fd0`, `SendMessageW(WM_TIMER)` `0x4508b`; WndProc `0x448a0` |
| D3D11 device, swap chain, COM | 5 | 1,364 | `0x0058c0`–`0x005b40` | `D3D11CreateDeviceAndSwapChain` `0x58c0`; `CoInitializeEx`/`CoCreateInstance` in the same body |
| HLSL compile and pipeline state | 3 | 718 | `0x005b40`–`0x005e00` | `D3DCompileFromFile` `0x5b40`; literals `vs_5_0`, `ps_5_0`, `Shaders\VertexShader.hlsl`, `Shaders\PixelShader.hlsl` in `0x5bf0` |
| Direct2D / DirectWrite text | 4 | 2,345 | `0x0045f4`–`0x045097` | `D2D1CreateFactory` `0x44e89`, `DWriteCreateFactory` `0x44e9b`; `SimHei` font creation `0x45f4`, `0x1ed90`, `0x3d1a0`; `Regular` weight literal |
| `.tad` container + texture upload | 8 | 1,025 | `0x006240`–`0x0064c0` | `[LoadTex2S]`/`[SetTex2S]` debug strings `0x50410`–`0x506d4`; 209 `pic\*.tad` path literals `0x5096c`–`0x0523f0`, `0x076348`–`0x0766c0` |
| Audio (XAudio2 + RIFF WAV) | 3 | 564 | `0x006db0`–`0x006f10` | `xaudio2_9.dll` loader `0x6db0`; RIFF/`WAVE` parse `0x6e60` (`0x46464952`/`0x45564157`); `SetFilePointer` `0x6f10` |
| File IO, `system.dat`, `save.dat` | 20 | 14,299 | `0x0064c0`–`0x045450` | `fopen_s`/`fwrite`/`fread` sites; `system\system.dat` `0x50954`, `system\save.dat` `0x50944` |
| Input (keyboard/mouse) | 4 | 2,082 | `0x025b20`–`0x0448a0` | `GetAsyncKeyState` `0x448a0`, `0x25b20`; `GetCursorPos`/`ScreenToClient`/`PtInRect` |
| **Game logic** (scene, rules, UI) | 876 | 294,086 | `0x001240`–`0x04b293` | Everything else; text-heavy and `rand`-bearing bodies listed in section 4 |

Total `.text` coverage: 303,763 bytes, 907 entries. Platform/engine closure
reaches 31 functions / 9,101 bytes (3.0%); the remaining 876 functions /
294,086 bytes (96.8%) are game behaviour. That ratio is the support decision:
there is no small engine core to extract, the volume is the game.

## 2. Execution

### 2.1 Process start and frame loop

`0x4a59f` (`_WinMainCRTStartup` shape) initialises the CRT and calls the user
entry `0x44d50`. That function is the whole host setup in one 839-byte body
(`/O2` inlined everything):

1. `QueryPerformanceFrequency` into `[esp+0x94]`, `QueryPerformanceCounter`
   into `[esp+0x88]`.
2. `WNDCLASSEXW` on the stack: `cbSize = 0x30`, `style = 3` (`CS_HREDRAW|CS_VREDRAW`),
   `lpfnWndProc = 0x448a0`, `lpszClassName = 0x476328`, `hIcon = LoadIconW`,
   `hCursor = LoadCursorW(0, 0x7F00)` (`IDC_ARROW`), `cbWndExtra = 0x12`;
   `RegisterClassExW` at `0x44df4`.
3. `AdjustWindowRect(client 0xCB0000)`, `CreateWindowExW` with
   `style = 0x00CB0000` (`WS_OVERLAPPEDWINDOW|WS_VISIBLE`), `0x80000000`
   position sentinels (`CW_USEDEFAULT`), title from `0xc4f7d78`.
4. `0x58c0` (D3D11 device + swap chain + COM), `D2D1CreateFactory`,
   `DWriteCreateFactory`, then `call [device+0x24]` (a vtable slot) and
   `0x6db0` (XAudio2 load).
5. `ShowWindow`, `ShowCursor(0)`, `UpdateWindow`.
6. Frame loop: `PeekMessageW` → `TranslateMessage` / `DispatchMessageW`;
   otherwise `QueryPerformanceCounter`, `0x44a610` (delta conversion, called
   twice), then `SendMessageW(hwnd, 0x113 /* WM_TIMER */, 1, 0)`.

Consequence for a port: **the game tick is a self-posted `WM_TIMER` message,
not a callback in the pump.** All simulation and drawing happen inside the
window procedure `0x448a0` and its callees, and `0x44a610` is the only pacing
arithmetic (QPC delta to seconds). A port that keeps a 60 Hz tick but drives
update and present from the host loop preserves the same ordering; the sample
uses no `Sleep`, no `WaitMessage` and no blocking present wait.

### 2.2 State machine

There is no scene enum, no scene-name table and no opcode dispatch to recover.
State is (a) two BSS blobs loaded at start, (b) a set of ~160-byte records, and
(c) a handful of scalar globals. Observed state containers:

| Container | Evidence |
| --- | --- |
| `system.dat` blob, base VA `0xc4ceaa0`, 1,044 B = 261 × `u32` | `fread(&blob, 1, 0x414, fp)` at `0x40f1b`; `fwrite(&blob, 1, 0x414, fp)` at 25 sites (`0x27d3f`, `0x28a22`, `0x2ed7c`, `0x2f531`, `0x30b21`, `0x3fb17`, `0x44170`, `0x45433`, …) |
| `save.dat` blob, base VA `0xc4beca8`, 65,016 B = 21 × `0xC18` records | `fread(&blob, 1, 0xFDF8, fp)` at `0x40f56` (`fopen_s("system\\save.dat","rb")` path push `0x40f31`, call `0x40f3b`); `fwrite` at `0x30ae6`, `0x310b1`; the save path copies the live block at `0xc4bc318` into record `n` (`imul ...,0xC18` `0x30ab0`, `rep movsd` `0x30ac9`), a load copies a record back (`0x85bc`–`0x85d7`) |
| Day counter and autosave deadline | `DAY   %d` literal in `0x24e33`; `cmp dword ptr [0xc4bc320], 0x3C` in `0x27cfb` (60-day autosave cap: `0x3C` is the day limit and the same word drives the weekly marks and the day-36 gate; no seconds timer exists — Ω 2026-12-05 byte-level review) |
| Character/patient records, 160-byte stride | loop `add esi, 0xA0; cmp esi, 0xC4BCE7C` in `0x27ce8`; per-record cooldown at `[esi-0x2C]` |
| Percentage/threshold gates | `cmp [eax+0xc4bc684], 0x64` (100) in `0x28984`; `lea eax,[eax+eax*4]` index scaling (`×5` dwords = 20-byte sub-records) |

The 261 `u32` blob is addressed both as a flat field array (18 slots are
statically referenced as `[0xc4ceaa0 + 4k]`) and as a struct view from offset
`0xB0` with a 20-slot stride (`0x3fac0` touches slots 44/64/84/104/124/144).
Neither view is a name table; field semantics come from the accessing bodies.
`save.dat` at 65,016 B is a wholesale dump of the in-memory structures with no
header, no version field and no per-record tag: **the save format carries no
schema of its own**. Its 21 records of `0xC18` bytes hold wholesale copies of
the live block at `0xc4bc318`, so a record's layout is that block's layout. The
implemented archive fixes only the day word at `+8` (`0xc4bc320`, `0x27b1b`), the 13
patient records at `+0x2f4` (`0xc4bc60c`..`0xc4bce2c`, stride `0xA0`), and
inside a record the onset word at `+0` (`0x47a8e`/`0x47ade`), the cooldown at
`+0x24` (`[esi-0x2C]` with `esi` at record `+0x50`, `0x27cdd`) and the trust
word at `+0x78` (`0xc4bc684`, `0x28984`). Every other span is unnamed; the
port carries it verbatim and keeps it `Open` (08.12).

### 2.3 Frame ordering (message routing measured; step order inferred)

1. `WM_TIMER` (`0x113`) arrives from the pump.
2. Keyboard state is polled with `GetAsyncKeyState` (16 register-indirect call
   sites) rather than read from `WM_KEYDOWN`; the message handler is used for
   activation, size and quit paths.
3. Then, by reading the tick handler's callees (not by observation): the day
   counters and record cooldowns advance, scenes draw through D2D/DWrite text
   and D3D11 sprites, and on the 60-second deadline the `system.dat` blob is
   written. The exact interleaving of update and present inside that handler is
   not separated here.

There is no `dxgi.dll` import: present goes through the `IDXGISwapChain` vtable
obtained from `D3D11CreateDeviceAndSwapChain`, so swap-chain present parameters
cannot be read from the import table and are not claimed.

## 3. Shared services

Native operation families and the CrySirror capability each maps to. A port
must route these through the shared crates rather than re-implement them
locally (ADR 0102).

| Native operation family | Native evidence | CrySirror service | Completion boundary |
| --- | --- | --- | --- |
| `.tad` container decode (`<Num> q<size> q…` + PNG streams) | `[LoadTex2S] Header parse failed (expect ' q' after Num).`, `[SetTex2S] PNG sig mismatch.`, `[SetTex2S] idx OOR` | `crysirror-image` PNG decode + `ImageSurface` | Whole container validated before any segment is published; a bad token/segment fails the load |
| Sprite/background composition, `matFinal` pass-through vertex shader | `D3DCompileFromFile` + `vs_5_0`/`ps_5_0`, `Texture.Sample` pixel shader | `crysirror-wgpu` sprite/layer composition, `crysirror-scene` layer list | Frame committed at present; no native canvas upload |
| Text layout and glyphs (`SimHei`, `Regular`, `wsprintfW` formats) | `DWriteCreateFactory`, 151 `wsprintfW` sites | `crysirror-text` shaping/layout + `crysirror-scene` text items | Text metrics come from the shared shaper; native font handle identity is not preserved |
| WAV playback (674 files, `sound\{bgm,se,voice}\%d.wav`) | RIFF/`WAVE` parse `0x6e60`, `XAudio2Create` `0x6db0` | `crysirror-audio` decode + mixing/voice management | Submit-then-acknowledge; per-voice ids and channel groups stay port-side |
| File IO and save blobs | `CreateFileW`/`ReadFile`/`fopen_s` sites; `system\{system.dat,save.dat}` | `crysirror-io` scoped readers + `HostServices::storage(ClientId)` with `write_atomic` (`crysirror-core::service`) for the writable namespace | Writes are atomic per blob; a partial read leaves the previous state live |
| Window, input, devices | `RegisterClassExW`, `PeekMessageW`, `GetAsyncKeyState` | `crysirror-host` window/event loop | Host owns the loop; the port receives press/release and focus events |
| Timing | `QueryPerformanceCounter`/`Frequency`, `0x44a610` | host frame clock | One admitted tick advances the simulation once |

Not shared, and staying in the crate: the 261-slot blob layout, the 160-byte
record layout, day/threshold constants, scene routing, and the exact save blob
serialisation.

## 4. Implementation tables

The tables below are the porting inventory. Every row is a native behaviour
group with its RVA anchor and an implementation size estimate
(S ≤ 1 day of logic work, M = a few days, L = weeks). Rows are behaviours, not
functions: thousands of inlined call sites collapse into one row.

### 4.1 Host and platform (replaceable by CrySirror services)

| Behaviour | Anchor | CrySirror target | Size |
| --- | --- | --- | --- |
| Window class, `WS_OVERLAPPEDWINDOW` at client `0xCB0000`, `ShowCursor(0)` | `0x44d50` | host window | S |
| Self-posted `WM_TIMER` tick, QPC delta clamp | `0x44d50`→`0x44a610` | host frame clock | S |
| Keyboard polling `GetAsyncKeyState` (16 sites) | `0x448a0`, `0x25b20` | host input | S |
| D3D11 device/swap chain/COM init | `0x58c0` | `crysirror-wgpu` | S |
| HLSL compile of the two shipped shaders | `0x5b40`, `0x5bf0` | `crysirror-shaders` WGSL equivalents | S |
| D2D1/DWrite factory and `SimHei` font creation | `0x44e89`, `0x44e9b`, `0x45f4` | `crysirror-text` | S |

### 4.2 Asset and audio

| Behaviour | Anchor | Size |
| --- | --- | --- |
| `.tad` header tokeniser (`<Num> q<size>…`), bounds and OOR checks, PNG signature validation per segment | `0x6240`, `0x62d2`, `0x6370`, `0x64c0`; strings `0x50410`–`0x506d4` | S |
| `.tad` texture segment selection by index and upload (`[SetTex2S] idx OOR` past the header count) | `0x6240`–`0x64c0` | S |
| 209 hard-coded `pic\*.tad` load sites (per-screen loaders, no resource table) | literals `0x5096c`–`0x0523f0`, `0x076348`–`0x0766c0` | M (mechanical) |
| RIFF WAV load and `XAudio2` source-voice playback | `0x6e60`, `0x6db0`, `0x6fd0` | S |
| 186 inlined SE/BGM/voice audio trigger sites calling the WAV loader directly (`sound\se`, `sound\bgm`, `sound\voice`); all 186 registered per call RVA, 176 resolve a file, 10 stay `Open` (section 10) | `0x1240`, `0x1d9e`, `0x26f17`, `0x28259`… `call` RVAs `0x1731`–`0x39e0d` | M (mechanical, done) |

### 4.3 Text and narrative

| Behaviour | Anchor | Size |
| --- | --- | --- |
| UTF-16 string pool addressing: 3,642 NUL-terminated segments, 3,422 reached through pointer slots in `.data`/`.rdata` | `prison_strings` census; pointer tables | S |
| Text draw with `wsprintfW` formatting (151 sites): `DAY   %d`, `Pt  x%d    ->   %d`, ` %d%%`, `%d/3`, `%d.%dK`, `DATA  %d  -AUTOSAVE-` | `0x24e33`, `0x1f910`, `0x1dfc5`, `0x24270` | S |
| Fixed-width wrapping (no `\n` or control code anywhere in the pool) and window layout | implied by the zero control-code census | M |
| Choice/option menus (`选项`, `确定`, `取消`) | `0x2b990`, `0x2f7a0`, `0x17780` | M |
| Dialogue display and per-scene text sequencing | text-heavy bodies, e.g. `0x42c9f` (8 refs), `0x10000a` (4), `0x1baa0` (4), `0xf1bd` (3), `0x421d5` (3) | L |

### 4.4 Game rules

| Behaviour | Anchor | Size |
| --- | --- | --- |
| Day/act progression, 60 s autosave, `DAY   %d` HUD | `0x24e33`, `0x27cfb`, `0x27cdd` | M |
| 160-byte patient/character records: stats, cooldowns at `-0x2C`, relation fields | `0x27ce8`, `0x2894b` | L |
| Trust/relationship screen (`信赖度`, `关系`, `普通`) | `0x42c9f`, `0x23000` | M |
| Examination flow: `检查项目`, `身份确认`, `检查部位`, `无异常`, `阴性`/`阳性`, `检查结束` | `0x10000a`, `0xf1bd`, `0x10f10`, `0x11430`, `0x11c93` | L |
| Shop/economy (`网购`, `单价`, `购买数量`, `持有数量`, `费用`, `研究经费`, `%d.%dK`) | `0x19520`, `0x1baa0`, `0x1a720`, `0x1dfc5` | M |
| Dark-web/contraband and research items (`禁制品交易`, `伪造数据`, `病毒研究`) | pool segments around `.rdata 0x4ccc8`–`0x4cdc4` | M |
| Incubation/outbreak counters (`发病天数`, `外出中……`) | `0x47b82`, `0x144a0` (`莉莉　 27岁`) | M |
| Probability and outcome rolls (`rand` at 92 call sites in 46 bodies, `srand` seeded from `GetTickCount` at `0x41017`) | `0x1240`, `0x32a5`, `0x7b88`, `0x8100`, `0x9daa`, `0x378c3`, `0x39130` | M |
| Action selection (`行动`) and map/room navigation | `0x43575`, `0x19520` | M |
| Gallery/CG unlock view (`gal`) | literals `0x76504` (`pic\menu\gal.tad`), `0x766c0` (`pic\icon\gal.tad`) | S |
| Save/load slots: `DATA  %d`, `-AUTOSAVE-`, the 1,044 B and 65,016 B blobs (25 + 2 write sites) | `0x24270`, `0x30b60`, `0x40ed0` | M (21 × `0xC18` records; the record copy is `0x85bc`–`0x85d7`) |

Aggregate: 6 S-sized host behaviours, 8 S-sized asset/text behaviours,
roughly 20 M behaviours and 3 L behaviours. **Overall: L** — 876 functions,
294 KB of native logic, with no script layer to shrink the surface.

### 4.5 Feasibility

Feasible as a logic port, with one reservation.

- Static recovery is sufficient for behaviour parity: all numeric gates,
  thresholds, dispatch and per-screen flows are ordinary `cmp`/`call` code, and
  the asset, audio and text contracts are already confirmed (`.tad` q-container,
  RIFF PCM, UTF-16 pool).
- The reservation is **save compatibility**, not gameplay: `save.dat` is a
  header-less 65,016-byte struct dump (21 × `0xC18`) and `system.dat` a
  261-slot blob of which only 18 slots are statically addressed as named
  fields. The port imports the `save.dat` image byte-for-byte (08.12); it
  cannot yet resume gameplay from it without field-by-field reconstruction of
  the unnamed spans.
- Falsification condition for the whole domain (unchanged from the plan): if a
  gameplay rule or the persistent layout cannot be recovered to a reproducible
  level, the domain is falsified. On this digest the rules are recoverable and
  the persistent layout is only partly named, so the domain is **not falsified**;
  the field mapping of the imported `save.dat` is the part that stays open.

## 5. Dynamic dispatch

The program is C++ with virtual interfaces; there is no window-message
registration table beyond the one class and no command-name namespace.

| Route | Mechanism | Evidence |
| --- | --- | --- |
| Window procedure | `WNDCLASSEXW.lpfnWndProc = 0x448a0` | `mov dword ptr [esp+0x68], 0x4448a0` at `0x44dc8` |
| Default handling | `DefWindowProcW` tail | `0x44d1e` (50 B) |
| Tick injection | `SendMessageW(hwnd, 0x113, 1, 0)` after a `PeekMessageW` miss | `0x4508b` |
| Timers | `SetTimer`/`KillTimer` | `0x44b7e` |
| Interface calls | `call dword ptr [ecx + N]` with `ecx` = object loaded from a global; offsets observed: `0x20`, `0x24`, `0x28`, `0x2C`, `0x3C` | `0x44eb5`, `0x44f2f`, `0x44f58`, `0x44f7b`, `0x2ec68`, `0x2ed49` |
| Indirect calls overall | 310 `call reg` + 295 `call [mem]` in 208 of 907 entries; 2,996 static call sites total | whole-`.text` sweep |
| Function-pointer tables | only 62 relocated function pointers in the image, in two runs (`0x49d54` ×8, `0x4c1e4` ×7) — no scene/handler table exists | `.reloc` `HIGHLOW` values into `.text` |

Because the dispatch is interface-virtual and polled, a port must reconstruct
scene routing from the object graphs and the `WM_TIMER` handler, not from a
table. That is the main reason the estimate stays L rather than M.

## 6. Evidence

Source identity (binary, this digest):

- `game.exe` 926,720 B, SHA-256 `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67`.
- PDB `C:\Users\86187\Desktop\Prison\Release\Prison.pdb`, GUID `b4e8672ddcbf5340881446a32ecbe1b8`, age 721, debug timestamp `1779179854`.
- Installation: loose files, no archive container. Re-counted here: 210 `.tad`,
  674 `.wav`, plus 4 `.ini`, 3 `.txt`, 2 `.hlsl`, 1 `.exe`, 1 `.dat` (895 files,
  1.9 GB recorded in the planning probe).
- This is a Chinese fan-translation build: a non-linker `.trstr` section holds
  97 translated segments (1,396 chars), the pool itself was rewritten in place,
  and one segment carries `Prison- 感谢甜族星人赞助汉化，请勿用于盈利用途`. Retail
  layout may differ and has not been inspected.

Compilation identity: none. There is no `VS_VERSIONINFO`, no source archive and
no published symbol file; the release configuration is inferred from the PDB
path (`\Release\`) and the import/CRT set only.

Exercised behaviour: **none**. Every figure above is static: PE parsing, an
`iced`/`capstone` linear sweep of `.text`, `.reloc` iteration, string-pool
census and literal cross-checks against the installed files. `game.exe` was not
executed, no debugger or emulator was attached, and no screen or audio output
was observed. Compilation of a port and behaviour validation are separate steps
and are not claimed here.

Measured censuses used by the tables:

- `.text`: 67,033 decoded instructions, 907 entry points, 2,996 call sites,
  605 indirect calls.
- Text pool (`.rdata` + `.trstr`): 3,642 NUL-terminated UTF-16LE segments,
  51,997 characters, 3,422 referenced through pointer slots; kana-bearing
  226 segments / 1,621 characters (130 referenced); zero control characters and
  zero embedded newlines; `%s` 21 segments, `%d` 11, `「` 82, `○` 6, `×` 1.
- Literals: 432 ASCII/UTF-16-ASCII strings, 256 of them UTF-16-ASCII; 221 of
  those are `.tad` paths or `LoadTex2S`/`SetTex2S` diagnostics.
- Resource cross-check: 209 of the 210 installed `.tad` files have a literal
  path; the only file without one is `pic\hframe\34.tad`. All three `.wav`
  patterns are `printf` forms (`sound\bgm\%d.wav`, `sound\se\%d.wav`,
  `sound\voice\%d.wav`), so no per-file `.wav` literal exists.
- `system/system.dat`: 1,044 B, 261 little-endian `u32`, values only `{0,1}`,
  slots 0–4 zero and slots 5–260 one.
- `ffmpezg.ini` and `Gam.e.ini` are replaced advertisement text in this package
  (the game's own configuration is not in the sample); `Shaders/VertexShader.hlsl`
  is a pass-through 2D vertex shader with an unused `matFinal` and
  `RedLevel`/`BlueLevel` heat tint whose results are immediately overwritten by
  `output.color = input.color`; `Shaders/PixelShader.hlsl` is
  `color * Texture.Sample(...)`.

## 7. `.tad` container decode (port evidence, 2026-12-05)

Static re-measurement of the installed containers and the port's decode
contract. No game file is stored in the repository, and nothing here is
behaviour observed from running the original program.

- Header grammar, re-measured: a decimal segment count, then one decimal byte
  size per segment, each decimal terminated by the two-byte marker ` q`, then
  that many PNG streams back to back. A one-segment example, `pic/bg/1.tad`
  (1,037,747 B), is `1 q1037735 q` followed by its PNG at offset 12; the
  shortest header is 10 B (`1 q70161 q`, `pic/hframe/187.tad`) and the longest
  1,532 B (`pic/icon/gal.tad`, 233 segments, which is also the largest segment
  count).
- Denominator over the 210 installed `.tad` files: 210/210 satisfy
  `header_len + Σsize == file_len`; header length 10–1532 B; 7,727 segments in
  total; every one of those 7,727 segments begins with the 8-byte PNG
  signature; no declared size is zero; smallest size 99 B, largest 2,734,798 B.
- Port contract: `image::decode_tad(bytes) -> Result<TadAtlas>` plus
  `TadAtlas::segment(idx)`. A header token failure carries the native
  `[LoadTex2S] Header parse failed (expect ' q' after Num).` text with the
  failing token index and offset; a segment without the PNG signature fails
  with `[SetTex2S] PNG sig mismatch.` and its index; a segment request past the
  header count fails with `[SetTex2S] idx OOR`. Header-plus-payload length
  mismatch is a port diagnostic: the native bounds check at `0x6370` has no
  documented literal to quote. The whole-container validation order stated in
  §3 is what keeps a rejected container from yielding a sound-looking prefix.
- Pixels decode per segment through `crysirror_image::decode_standard`; this
  crate carries no PNG or inflate code and depends on none.
## 8. Text table (runtime rebuild)

The pool is not distributed with the port and no extracted copy exists in the
repository. `text::title_archive` compares `game.exe` against the implemented archive's
digest above (re-measured with `shasum -a 256`; a mismatch fails by name with
the measured digest and the implemented archives), then `text::scan_pool` rebuilds a `TextTable` whose ids
are segment RVAs. A different build is a new title archive: the census below must be
re-derived, never reused.

Measured census (this digest), reproduced by `scan_pool`:

- 3,642 segments / 51,997 characters: `.rdata` 3,545 / 50,601 and `.trstr`
  97 / 1,396 (the fan patch).
- 226 kana-bearing segments / 1,621 characters; zero control characters and
  zero embedded newlines.
- `%s` in 21 segments, `%d` in 11.
- 3,422 segments are reachable through relocation-backed pointer slots.
- `.data` is excluded from the scan: the same walk over its pointer and
  constant tables yields 839 pseudo-segments (1,809 characters).

Segment definition (the census contract):

1. Only `.rdata` and `.trstr` raw data, walked as little-endian UTF-16 units.
2. A candidate opens on a unit preceded by two zero bytes (or at the section
   start) that is kana (`U+3041`–`U+30FF`) or an ideograph (`U+4E00`–`U+9FFF`,
   `U+3400`–`U+4DBF`, `U+3005`–`U+3007`).
3. It continues while units are kana, ideographs, CJK punctuation
   (`U+3000`–`U+303F`, `U+FF01`–`U+FF60`, `U+2015`, `U+2018`, `U+2019`,
   `U+201C`, `U+201D`, `U+2026`, `U+25CB`, `U+25CF`, `U+00D7`, `U+2500`,
   `U+2501`) or ASCII `U+0020`–`U+007E`; any other unit rejects the candidate.
4. It must terminate on a NUL inside the section and hold at least two
   characters.
5. Pointer slots come from `IMAGE_REL_BASED_HIGHLOW` entries of `.reloc` whose
   32-bit target, minus the image base, equals a segment RVA.
6. The id is the segment RVA (section virtual address plus byte offset), so ids
   are unique and stable across rescans of the same binary.

`examples/pasture_extract.rs` prints a `key=value` summary (`exe_sha256`,
`segments`, `kana_segments`, `format_s`, `format_d`, `pool_segments`,
`pool_chars`, `tad_files`, `tad_segments`, `system_slots`) from the directory
named by `PRISON_GAME_DIR`; an unset variable fails by name and no segment
content is printed. The picture keys come from decoding every `.tad` under
`pic` (§7) and the save key from parsing `system\system.dat` (§9), so one run
re-checks the three measured censuses against the user's own installation. The
tool only reads.
## 9. Port save notes (08.4)

- Installed `system/system.dat`: 1,044 B, every word in `{0,1}`, slots 0–4
  zero and slots 5–260 one — the §6 census re-confirmed on this digest.
- Slot naming: §2.2 records 18 statically addressed slots but no name table,
  so the port addresses slots by `u32` index and introduces no slot names.
- The port writes its own versioned snapshot (`SaveBlob`, schema 1) into the
  client's Save namespace, one file per numbered slot plus the autosave slot;
  it never writes the install directory. The original `system.dat` blob
  (`fread(..., 0x414, ...)` @ `0x40f1b`) is admitted through the bytes-only
  entry.
- Original `save.dat` import (08.12): `save::import_original` validates the
  only structural fact the file carries (65,016 B = 21 × `0xC18`, no in-file
  version) and commits the image as one `write_atomic` blob in the client Save
  namespace. The spans the archive fixes are named in
  `save::SLOT_SPANS`/`save::RECORD_SPANS`; every other span is byte-preserved
  and stays the named `Open` of `SATD-pasture-save-import`. Mapping the image
  into `GameState` is the residual scope.
- Behaviour evidence: `tests/save.rs::test_system_table_real_file_parses_261_slots`
  over `PRISON_GAME_DIR` (2026-12-05), plus the synthetic round trips and the
  import round trip in the same file (2026-12-06).

## 10. Audio trigger inventory (08.11)

One row per direct `call` into the WAV loader `0x6e60`: **186 calls**, the
count §4.2 carries, each registered in `crates/crysirror-pasture/src/audio_sites.rs`
(`TRIGGERS`) and dispatched by `audio::trigger`. The program is never executed;
every figure is a read of `game.exe` (`9c5f86d6…4bd5da67`) and of the installed
`sound\` tree.

Method, reproducible on the implemented archive's build:

1. Decode `.text` (RVA `0x1000`, 303,763 B) as 32-bit x86 and keep every direct
   `call` to `0x6e60`.
2. A linear sweep finds 186; a recursive descent from the entry point, every
   direct-call target and every `push ebp; mov ebp, esp` prologue reaches the
   same 186 addresses, so the count is not a sweep artefact.
3. Each site pushes its own path: `push <id>`, `push <form>`, `push <buffer>`,
   `call <sprintf>`, then `push <out>`, `push <buffer>`, `call 0x6e60`, then the
   player `0x6fd0`. The three UTF-16LE forms decide the group, at `0x50754`
   `sound\bgm\%d.wav`, `0x50778` `sound\se\%d.wav` and `0x50798`
   `sound\voice\%d.wav`.
4. The instruction that pushes the `%d` decides the argument class.
5. Every derived file number exists in the installation, which is the
   cross-check that the immediates are ids rather than another argument.

| Group | Sites | File number from the site's bytes | `Open` (computed at run time) |
| --- | ---: | ---: | ---: |
| `bgm` | 20 | 20 | 0 |
| `se` | 158 | 152 | 6 |
| `voice` | 8 | 4 | 4 |
| **total** | **186** | **176** | **10** |

Argument classes: 172 `push imm32`, 4 `push reg` pinned by a dominating
`cmp reg, imm` plus a guard jump past the call, 9 `push reg` whose value the
site computes, 1 call fed by two paths that push different arguments.

The 10 `Open` sites keep their RVA and fail by name when fired:

| RVA | Group | Why no file number |
| --- | --- | --- |
| `0x1731` | se | `(x % n) + 0x14`: a roll, modulus a register |
| `0x1ac1` | voice | voice id pushed from a register |
| `0x34b1` | se | two paths feed one call: `push edx` or `push 0x13` |
| `0x1563e` | se | id pushed from `ecx`, no dominating constant |
| `0x156d0` | se | same formatted buffer, id from `ecx` |
| `0x1ec81` | voice | voice id pushed from a register |
| `0x38eca` | voice | voice id pushed from a register |
| `0x39600` | se | `(x % 5) + 0x14`: one of 20–24, chosen by the roll |
| `0x399f3` | voice | voice id pushed from a register |
| `0x39e0d` | se | `(x % 5) + 0x14`: one of 20–24, chosen by the roll |

Sites collapse into **42 callers**. A caller is the greatest start at or below
the call, where the start set is the entry point, every direct-call target and
every `push ebp; mov ebp, esp` prologue (246 starts). A body reached only
through `call reg`/`call [mem]` (§5) has no call target, so one caller can hold
more than one logical function; the `call` RVA is the precise datum and the
caller only groups sites.

The four RVAs §4.2 quotes as anchors (`0x1240`, `0x1d9e`, `0x26f17`, `0x28259`)
are code addresses the planning probe named, not `call` instructions: three of
them sit inside a caller rather than at its start. They stay accepted by
`audio::play` as bookkeeping keys; a scene dispatches through the `call` RVA.

Port behaviour: `audio::trigger(site, looping, gain)` resolves the row, decodes
the named file through the shared decoder and submits one
`Command::PlayAudio` on the group's channel. A row without a file number, and
an RVA the archive does not have, both fail with the RVA instead of playing
nothing.

