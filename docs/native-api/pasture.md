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

The tick body `0x25b20` dispatches by the screen-mode word `0xc4bc2ec`: mode 0
runs the boot body `0x40ed0` (`0x25df2`), mode 1 the title frame `0x44290`
(`0x25e85`) and mode 2 the game frame `0x42db80` (`0x25e91`). The title body is
**time-invariant**: it uploads/draws the `pic\title.tad` segments and the five
menu bars from the pointer-driven selection only, and reads no clock, timer,
tick counter or random source. Its menu draw order is measured: the selected
item pushes segment 2 — the 290x26 highlight ribbon (`push 2` at `0x4458a`,
quad `0x76830`/`0x76a14` = client `882..1172`, `y = 254 + 85i +- 13` from
`0x476d68`/`0x476b18`) — and then falls through into the label arm
(`push edi` at `0x44623`, segment `i + 3`, quad `0x3ed1999a`/`0x3f4ccccd` =
client `902..1152`, `y = 238 + 85i +- 30` from `0x476d48`/`0x476b54`); the
ribbon is queued first, is 20 px wider than the label on each side, and both
are drawn 1:1 (290x26 and 250x60) as straight-alpha sprites: the label segments
carry their own alpha holes (`pic/title.tad` segment 3 is 250x60 with 11
transparent columns per side, rows 0..4 and 54..59 empty and interior holes in
every covered row), so the ribbon stays visible through the label's band - 3,498
of its 3,914 alpha pixels for item 0, against 0 if the label were a filled quad -
and only a port that flattened that channel could make the selection band read
as two flanks. The only time-driven frame in the boot
chain is
the logo fade of states 1/2 (alpha `0xc4bec8c` stepped +-3/+-5 at `0x410d7`
and `0x4129c`), which ends at the terminal store `0x41341` before mode 1 is
entered. A full-frame change on an idle title screen therefore has no native
source; a frame pair that differs there comes from outside the title body
(e.g. a host/app switch), not from a scrolling background.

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

The port's own key sources sit beside that inventory rather than in it: the
delivery frame's D-pad and ESC (`input::DELIVERY_KEYS`, bits the measured 15-row
poll never reads) move the title menu's selection word `0xc4cf5a0` and feed the
screens' right-press cancel path, and a press the frame carries without its held
bit is held for that one frame so the next frame's falling edge is the key-up the
confirm mask `0x438f47`–`0x438f69` reads (`input::InputMap::sample`).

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
| Dialogue display and per-scene text sequencing | page scheduler `0x315a0`, boundary `0x38f6f`; text-heavy bodies e.g. `0x42c9f` (8 refs), `0x10000a` (4), `0x1baa0` (4), `0xf1bd` (3), `0x421d5` (3) | L |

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

## 11. Scene command stream (08.18a)

The dialogue scenes are a static array of 24-byte records inside `game.exe`
`.data`. A page is read on its own 24-byte grid from the page base; it runs to
its `0x16` boundary, and the record behind the boundary is only the next
page-base candidate. The program is never executed; every figure is a byte read
of `game.exe` (`9c5f86d6…4bd5da67`).

| Offset | Field | Meaning |
| --- | --- | --- |
| `+0x00` | kind | 0 text line, 1 speaker, 2/`0x0c`/`0x0d` command, 6–9 choice (2–5 options), `0x16` page boundary |
| `+0x04` | arg | command word for kinds 2/`0x0c`/`0x0d`; meanings unrecovered (measured `1/5/6/7/0xb/-1/-11`) |
| `+0x0c` | voice | `<= 0` silent, −101 sentinel; positive → `sound\voice\%d.wav` |
| `+0x10` | name | speaker pointer for kind 1; `0` is a measured null pointer (record `0x088c88`) |
| `+0x14` | text/label | kind 0 text pointer; kind 6–9 option label pointer (one per consecutive record) |

Evidence:

- The line index is scaled by `3*8` at RVA `0x38d9c`/`0x38da2`; the boundary
  test is `cmp [page + index*0x18 + 0x18], 0x16` at RVA `0x38f6f`, then
  `call 0x315a0` with the script object only. The page scheduler keys on the
  current page base (`[obj+0x0c]`), not on the record behind the boundary.
- Kind 1 stores `+0x10` into `obj+0x10` (RVA `0x1e953`–`0x1e95b`). Names are
  `.rdata` UTF-16 runs, e.g. `0x452424`, `0x44d7ac`, `0x44d888`; the one-unit
  runs fall below the pool's two-unit admission (§8) and are read in place.
- Kind 2 stores `+0x04` into `obj+0x30` (RVA `0x1eb4b`–`0x1eb5c`); kind `0x0c`
  sets side state and leaves the word unread (RVA `0x1e961`–`0x1e96f`); kind
  `0x0d` stores `+0x04` into `obj+0xa8` with a call (RVA `0x3761b`–`0x37686`).
- A choice of kind `k` is `k-4` consecutive records of the same kind, each
  carrying its label at its own `+0x14`: the kind-7 handler at RVA `0x387de`
  reads `[page + index*0x18 + 0x14]`, `+0x2c` and `+0x44` (a loop bound `2` at
  RVA `0x387b6`), and the measured run `0x0881d8`–`0x088208` is three kind-7
  records with one label each.
- First-scene chain (all records on the `0x088a78` grid): page `0x088a78`
  [speaker `0x452424`; lines `0x456e48`/`0x456e80`; boundary `0x088ac0`] →
  candidate `0x088ad8` [speaker; line `0x45874c`; boundary `0x088b08`] → …
  → candidate `0x088ec8` [speaker; four lines `0x458784`/`0x4587c4`/
  `0x458800`/`0x458834`; boundary `0x088f40`] → candidate `0x088f58`, a
  kind-2 record with argument 6 (a boundary is not followed by a kind-1
  record). `0x088e38` is a kind-0 page base whose first text pointer
  `0xc4f7150` is a BSS runtime buffer, not stored text; numerically the word
  also aliases into `.trstr`'s high RVA range, and the unit-repertoire check
  rejects the bytes found there, so the record fails by name either way.
- Port contract (`story::ScriptPage::rebuild`): 24-byte stepping from any base,
  the boundary is required within 64 records, kinds outside the table fail by
  name with the record RVA, and text/name/label pointers must address a
  NUL-terminated UTF-16 run inside `.rdata`/`.trstr` whose units pass the pool
  repertoire predicate. The rebuilt step keeps kind, voice, argument, speaker
  pointer and text id only — no text enters the repository.
- Page scheduler (`story::PageScheduler`, 08.18b): the dispatch key is the
  current page base (`[obj+0x0c]`), never the record behind the boundary.
  `story::PAGE_ROWS` holds the measured first-scene rows: `0x488a78` →
  `SceneEnd` (plays se 7 through the registered site `0x315e9`, stores
  transition 1 after the effect-object clear, and anchors the overlay at
  440.0/510.0 with scale 1.0), `0x488ad8` → `NextPage(0x488ec8)` (the
  `0x431120` load, then screen state 0 at `0xc4bdf5c` and hover 0 at
  `0xc4bdf88`), and `0x488ec8` → `EffectOnly` (transition `0x10`, overlay
  1207.0/299.0 with scale 1.0). `Story::advance_line` dispatches at the
  boundary: a load reopens the page from the same `game.exe` bytes and
  presents its first line, a scene-end or effect-only row clears the page and
  records the effect for the adapter. A base outside the rows is the named
  `Open` `dialogue-sequencing` (the behaviour row anchors at `0x315a0`; the
  boundary test is `0x38f6f`) carrying the page base and the boundary record.
- Presentation and input: the scripted page reads the `0x38f47` confirmation
  mask (the left press byte `0x4a3ff1` or the Ctrl key-up bytes
  `0x4a3d8a/8b`); the port presents whole lines, so the Ctrl release is a
  plain confirm. The line and speaker name draw through the native dialogue
  draw body `0x1ed90` (line boxes 122/544 and 120/542; name boxes 230/670 and
  232/672); a name or line outside the pool is read in place with the same
  predicate. The command bar draws under the native gate `0xc4bdf78 == 1 ∧
  0xc4bdf58 == 0` (`0x42e230`/`0x42e23d`/`0x42e244`), with the 08.16
  delivery bridge kept while a scripted page waits (README known difference).
- Still open ❓: the argument meanings of kinds 2/`0x0c`/`0x0d`; kinds 3–5,
  `0x0a`/`0x0b` and `0x0e`/`0x0f` occur in `.data` with no recovered handler
  (named failure); the remaining ≈200 scheduler keys of the page chain; how
  the prologue's `0x488ad8` load is reached from the intro row (the session
  circuit is not fully proven); the meanings of the effect-object words
  `0xc4bdffc`, `0xc4be048` and `0xc4be050` beyond their recording.

## 12. Delivery item matrix (08.19, 2026-12-07)

The nine remaining delivery items, each decided once against the installed
binary (read-only bytes + `objdump -d`, LLVM, PE32 i386, 926,720 B; the program
is never executed). Items 1–3 are absences with their evidence and a rerun
command, items 4–9 are present and carry the state of their recovery. `quicksave`/
`quickload` are one row because they share one finding. Code addresses below are
the objdump addresses (VA = RVA + 0x400000); the design section quotes the RVAs.

| # | Item | Verdict | Evidence |
| --- | --- | --- | --- |
| 1 | quicksave / quickload | **absent** | The window procedure (`0x4448a0`) handles only `WM_KEYDOWN`/`WM_KEYUP` for Shift/Ctrl/Alt (`VK 0x10`/`0x11`/`0x12`, physical `0xA0`–`0xA5`, `0x444a1a`–`0x444bb1`) and `WM_MOUSEWHEEL` (`0x20A`, `0x444c89`); the per-frame poll (`0x425b20`) reads only `VK_LBUTTON`/`VK_RBUTTON`/`VK_MBUTTON` (`0x425bc1`/`0x425bf9`/`0x425c2a`). No F5/F9/ESC branch or poll site exists (the 15-site inventory is `input::POLL_SITES`). The delivery steps map onto the DATA screen's save/load (item 4 of the bar). |
| 2 | backlog | **absent** | The story object `0xC4CF388` carries only the current pointers: name `+0x10`, line `+0x14` (store @ `0x43cb5f`), choice labels `+0x18`/`+0x1c`/`+0x20`/`+0x24`/`+0x28`. The line-pointer word `0xc4cf39c` has exactly 8 references (1 write, 7 reads: the two draw bodies and the story body), with no ring buffer or append. The story body (`0x436bd0`–`0x439130`) reads no wheel byte (`0x4a3ff7`/`0x4a3ff8`), no right press (`0x4a3ff2`) and no other key byte; the wheel readers are the boot/DATA/ward-screen/title bodies only. |
| 3 | auto | **absent** | The line advance is exclusively the confirm mask `0x438f47`–`0x438f69`: the Ctrl key-up bytes `0x4a3d8a`/`0x4a3d8b`, the left press byte `0x4a3ff1` and the key latch `0x4a3df5`. No mode flag, timer or per-tick counter advances the script, and the window procedure has no key or button to toggle one (rows 1/2). |
| 4 | skip | **present, implemented** | Ctrl key-up fills the revealed count to the line length (`0x438f0b`–`0x438f3f`) and the same bytes are a confirm (`0x438f47`). The port presents whole lines, so the Ctrl release is the confirm (`adapter::Stage::poll_input`, `buttons::CTRL`). |
| 5 | config | **present, implemented** | Settings body update `0x42ec50`, draw `0x42f7a0`. Entries: command-bar slot 5 (`0x42a340` tests hover word 6; `0x42a3aa` stores screen state `0x15`; erratum to 08.16's "no dispatch") and title item 3 (menu state 4 @ `0x444095`). Words: `system.dat` slot 1 two-state (`0xc4ceaa4`), slots 2–4 volume 0..=100 (`0xc4ceaa8`); reset 80; geometry and `se` feedback sites pinned in `crate::settings`. The volumes are the gain words: every source-voice creation (`0x406fd0`) reads object 0/2/4's word from `0xc4ceaa8`/`0xc4ceaac`/`0xc4ceab0` (`0x4070a0`–`0x4070e2`) and applies `word / 100` (`0x476c30` = 100.0); the boot pass `0x440ed0` applies the same words to the six object pairs (`0x440f98`–`0x440fed`), and the change path applies them to the pairs (0,1)/(2,3)/(4,5) (RVA `0x2efff`, `0x2f02e`, track `0x2f231`/`0x2f257`, reset 0.8 at `0x2f40a`/`0x2f425`), each guarded by the object pointer (`0x42f004`/`0x42f02a`). The settings entry applies no gain — it only clears the object (`0x42a3aa`–`0x42a3e8`). The installed blob carries 0 in slots 0–4 (and 1 from slot 5), so a fresh session's gains are 0 until the sliders move. Persistence difference: the native rewrites `system\system.dat` (1,044 B @ RVA `0x2ed6f`); the port keeps the words in the live `SystemTable` (snapshots carry it) and never writes the asset mount. |
| 6 | return_title | **present, implemented** | In-game settings: bottom-right button (arms @ `0x2f61c`, game mode only @ `0x2f2ee`) then the left button confirms (`0x2f4e1`–`0x2f4f9`: controller state 2, destination 0); the controller's post-fade switch stores screen mode 1 and clears the script state and title object (`0x40818f`–`0x408206`). A scripted end path exists too (game screen state `0x12`, fade `0x42b6dc`–`0x42b74c`), inside the unrecovered scene flow. The port runs the navigation through `Screens::enter_title`; the native fade is the deferred transition render. |
| 7 | choice | **present, partially implemented** | Kinds 6–9 decode as 2–5 label records (08.18a). The hit loop (`0x4387de` kind 7; `0x438c31` kind 9) tests `x in [287.5, 992.5]` (`0x76d94`/`0x477010`), rows `y = 160 + 90 i +/- 35` (`0x76c9c`/`0x76c14`/`0x76b64`), stores the 1-based hover at `obj+0x8c`, and dispatches each option through a hard-coded per-page action (`0x4897b0`, `0x48ade8`, `0x48b2b0`, `0x488100`, `0x48fe70`, `0x48ff90`, `0x492348`, `0x494bc8`, `0x493f50`, `0x496380`, `0x49d010`, `0x49f788` — loading another script page or a controller destination). The per-page action table is unrecovered and the intro chain carries no 6–9 record, so a choice step stays the named `Open` of `dialogue-sequencing` (record RVA carried). |
| 8 | page | **present, implemented** | The boundary test `0x438f6f` (`cmp …,0x16`) calls the page scheduler `0x4315a0` with the current page base; a loaded page reopens from the same bytes (08.18b). No page-back input exists: the story body reads no wheel or right press (row 2). The remaining ~200 page-base keys stay the named `Open` of `dialogue-sequencing`. |
| 9 | transition | **present, partially implemented** | Page rows write `0xC4BDF6C` (measured values 1…0x12; intro 1 and 0x10) plus the overlay quad `0xC4BE030/0x34/0x3C/0x48/0x50`; the ward screens gate input on transition 3 (`0x415284`) and 0x0f/0x10 (`0x419211`, `0x4168fd`), and the transition render body (`0x425e80` region) reads its state word `0xC4BC300`. The port records the scheduler's effect words (08.18b); the transition renderer and its fade families stay named deferred. Transitions have no trigger input — they gate or dismiss clicks. |

Rerun commands:

```
EXE="$HOME/Downloads/cabi-被隔离的人们-解压/M/07/game.exe"
objdump -d --start-address=0x4448a0 --stop-address=0x444d40 "$EXE" | grep -oE 'pushl?\s+\$0x(1|2|4|a[0-5])' | sort | uniq -c   # the only polled keys
objdump -d --start-address=0x425b20 --stop-address=0x425c60 "$EXE" | grep -oE 'pushl?\s+\$0x(1|2|4)'                                # the three mouse buttons
objdump -d --start-address=0x436bd0 --stop-address=0x439130 "$EXE" | grep -cE '4a3ff[278]'   # 0: the story body reads no wheel/right byte
objdump -d --start-address=0x436bd0 --stop-address=0x439130 "$EXE" | grep -cE '4a3d8[ab]|4a3ff1|4a3df5'  # the confirm mask only
objdump -d --start-address=0x42a330 --stop-address=0x42a3d0 "$EXE"   # slot 5 -> state 0x15 @ 0x42a3aa
objdump -d --start-address=0x408180 --stop-address=0x408210 "$EXE"   # destination 0 -> mode 1 (title)
objdump -d --start-address=0x42ec50 --stop-address=0x42f7a0 "$EXE"   # settings body
objdump -d --start-address=0x406fd0 --stop-address=0x4070f8 "$EXE"   # voice creation reads slots 2-4
objdump -d --start-address=0x440ed0 --stop-address=0x441030 "$EXE"   # boot pass applies the words
objdump -d --start-address=0x4387b0 --stop-address=0x438f80 "$EXE"   # choice hit loop + per-page actions
python3 - "$EXE" <<'PY'
import struct, sys
b = open(sys.argv[1], 'rb').read()
e = struct.unpack_from('<I', b, 0x3c)[0]
n = struct.unpack_from('<H', b, e + 6)[0]
o = e + 24 + struct.unpack_from('<H', b, e + 20)[0]
lo, hi = 0x4c000, 0x4c000 + 0x2d266
for rva in (0x76d94, 0x76c9c, 0x76c14, 0x76b64, 0x76bc4, 0x76d7c, 0x76b30, 0x76e30, 0x76ff0):
    off = 0x4a800 + (rva - lo)
    print(hex(rva), struct.unpack_from('<f', b, off)[0])
PY
cd /tmp/wt-integration && cargo test -p crysirror-pasture --release --test game 2>&1 | tee /tmp/p2a-pri-game19.log | tail -1; grep -q 'test result: ok' /tmp/p2a-pri-game19.log && grep -qE '^test pasture_settings_(volume_sliders_follow_native_geometry|confirm_returns_title|miss_changes_nothing|gain_reads_the_native_word|unknown_word_fails_by_name) \.\.\. ok' /tmp/p2a-pri-game19.log
```

The settings values (including the three gain words and their creation
conversion), the choice hit rectangles and the destination-0 switch are
established by these byte reads and by the synthetic fixtures of
`tests/game.rs`; no frame of the original program was observed.

Port correction (2026-12-08, round-4 device stop): the first in-game settings
open failed with `settings volume bgm gain: not found` — `Command::SetAudioGain`
rejects a channel with no live voice, and the port submitted all three words at
the entry, which the native does not do. The words are read at each voice
creation (`0x406fd0`) and at the boot pass (`0x440ed0`); the port now reads them
at each trigger play and applies a settings change to live channels only, under
the same non-null-object condition the native guards those calls with.

## 13. Game screen: the item box (state 5, 09.4)

Command-bar slot 1 stores game screen state 5 (`mov dword ptr [esi+4],5` @
`0x42a1d1`) and the game body dispatch routes that word to the body
`0x415280` (`pop esi; jmp 0x415280` @ `0x42b51b`), which holds the whole
screen: the hit tests, the close paths and the draws. The entry arm clears the
two words at `0xc4bd2ec` (16 zero bytes @ `0x42a1d8`) and, when the mode word
`[0xc4bdf6c] == 3`, re-initialises the label object `0xc4be030` to
(433.0, 230.0) with count 1, alpha 255 and scale 1.0.

Measured geometry (`.rdata` literals, re-read for this port):

| Part | Value | Evidence |
| --- | --- | --- |
| Cell grid | 12 cells, 6 per row | `cmp esi,0xc4bcef4` @ `0x15477`; `cmp ebx,6` @ `0x1546a` |
| First cell centre | (295, 230) | `0x476da8`, `0x476d34` |
| Cell pitch | (138, 117) | `0x476c7c`, `0x476c50` |
| Cell hit half extents | (58.5, 69.0) | `0x476bb4`, `0x476bd4` |
| Cell frame half extents | (61, 51) | `0x476bbc`, `0x476b9c` |
| Close box | x 1029..1067, y 102..140 | `0x477018`/`0x47704c`, `0x476c34`/`0x476c80` |
| Panel quad (NDC) | (-0.71, 0.75) .. (0.71, -0.73) | `0x477334`/`0x4769b4`, `0x476974`/`0x477350` |
| Title box | `float4(258, 102, 200, 40)`, 24 px | `0x477820`, `0x41c00000` @ `0x1591d` |
| Record name box | `float4(235, 415, 800, 40)`, 21 px | `0x477d20`, `0x41a80000` @ `0x15e75` |
| Description boxes | `float4(235, 447, 800, 40)`, `float4(235, 479, 800, 40)` | `0x477d30`, `0x477d40` |
| Count box | cell centre -60/+13, 40 x 40, 20 px, capped at 99 | `0x15cac`/`0x15cc9`, `0x42200000`, `0x41a00000`, `cmp eax,0x63` @ `0x15cd9` |

Records. The table base is `0x47bb58` (`dword ptr [esi*4 + 0x47bb58]` @
`0x15e7b`, `esi = record * 5`): stride 20 bytes, name `+0`, descriptions `+4`
and `+8`, id `+0xc`, price `+0x10`. Record 0 carries an empty name
(`0x44c920`) and record `n` carries id `n + 1`. The eleven named records are
`0x4cf94`, `0x4d014`, `0x4d088`, `0x4d0e0`, `0x4d144`, `0x4d1e0`, `0x4d25c`,
`0x4d2c0`, `0x4d328`, `0x4d378`, `0x4d3f4`; every id is a `#seg:` key of the
delivery pool, so the port reads the name at runtime and the source embeds no
game text. The screen title is label-table entry 1 (`0x4a348c` + 8 →
`0x475178`).

Art and text sites. The item object `0x4aa9a8` is loaded from
`pic\menu\item.tad` (`push 0x4763bc` @ `0x4519d`); the body draws its panel as
segment 0 (`push 0` @ `0x1582c`) and each cell as segment 1 or the hovered
segment 2 (`mov eax,1` @ `0x15a71`, `mov eax,2` @ `0x15a7e`, `push eax` @
`0x15a83`). The text draws are the title `0x15930`, the per-cell count
`0x15d35` (format `x%d`, pool id `0x50854`), the record name `0x15e82` and the
two descriptions `0x15ed6`, `0x15f2a`.

Close paths (`0x415485`–`0x415526`): a left press inside the close box leaves;
with no selection a right press leaves (`0x4154db`); either stores screen state
0 at `0xc4bdf5c` and hover 0 at `0xc4bdf88`. `crate::game::ItemScreen`
implements the grid, the close paths and the draws above.

Still open ❓: the writer of the twelve-cell array `0xc4bce60` (the screen
carries the cells and the caller seeds them, so a fresh box is empty), the two
action buttons (`0x415601` use / `0x415732` cancel at `0x476ce4`, `0x476fa8`),
the alternate layout the mode word `0xc4bdf6c != 3` selects
(`0x476e04`–`0x476d9c`), segment 8 (`push 8` @ `0x158c6`) drawn into the
`map.tad` quad buffer, and the global draw atlas `0x84bbdd0`, which the body
does not bind itself.
