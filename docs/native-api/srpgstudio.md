# SRPG Studio / DTS developer reference

[All engines](README.md)

Mode: `adopt`.

Status: W0 static probe, the container readers, the script host and the port.
The port registers engine id `srpgstudio`, boots the record store and the 255
script units, and parks because the native event/data driver is not implemented;
the tables below are readings of one retail copy, and the rows marked `Handled`
are backed by the readers under
[`crates/crysirror-srpgstudio/src`](../../crates/crysirror-srpgstudio/src) with
the real-copy runs in [the validation notes](../validation/srpgstudio.md).
Fields marked ✅ were read from the bytes or the loader; marked ⚠️ are the most
plausible reading and remain unverified; marked ❓ are open.

## ABI and host contract

The engine is SRPG Studio (`game.exe`, VERSIONINFO `SRPG Studio Game Engine`,
CompanyName `SapphireSoft`, FileVersion `1.316`, `Copyright (c) 2015
SapphireSoft.`, language `0411`/`04b0`). The binary is a 32-bit Windows PE with
standard sections and is not packed (see `srpg-exe-1.316` below), which is why
the host vocabulary could be read out of `.rdata` and the resource type library.

Scripts are JavaScript text, not engine bytecode: `data.dts` carries 255
UTF-16LE JavaScript sources in one plaintext store, the script host is the
Windows JScript engine (`jScript` plus two CLSIDs and embedded helper functions
in `game.exe`), and the host object is described by the embedded `MyScriptLib`
type library (interface `IRootItem`) whose members the scripts reach as `root.*`.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| `data.dts` (SDTS v1) header and stores | Adapter container reader; store walk below | Whole record bodies; record payloads are RC4 under the `system.dat` key (`bulk:decryptable`, see 06.2) |
| `runtime.rts` (SRTS v10) media pool | Shared `ImageDecoder` (PNG/JPEG) and `crysirror-audio` (Ogg Vorbis) | Address is record/offset driven; 1,308 PNG + 79 JPEG + 157 Ogg divisions in this copy, no MP3 division; an MP3 division would be a shared codec gap (`SATD-srpgstudio-mp3-pool`) |
| 255 JavaScript units (`base/`, `attack/`, `eventcommand/`, … `OT_*`) | The adapter's own `boa_engine` 0.20 context (`src/script_js.rs`), the workspace's single pinned interpreter | Units are decoded verbatim from UTF-16LE and evaluated in store order; 254 of 255 evaluate, the odd one is invalid JavaScript (see 06.4) |
| `MyScriptLib` / `IRootItem` host API | Adapter dispatch over that context (`root` proxy plus `RootDispatch`) | 101 distinct `<root>.<name>` strings in this game's scripts (98 outside comments); total declared members unknown |
| `ScriptCall_*` engine→script hooks | Adapter late-bound globals | 27 names in `game.exe`; the store defines 26 of them (`ScriptCall_Save` is engine-only) |
| Event commands (`BaseEventCommand` cycle) | Adapter event cycle over the shared script host | 32 `eventcommand-*.js` classes in this copy; parameters come from data records |
| `system.dat` (SDAT v0), `environment.evs`, `localization.dat`, `language.dat` | Adapter readers; scoped mounts | Unknown until the record transform is identified |
| Saves (`save%02d.sav`, `interruption.sav`) | Client Save mount only | Format unobserved |
| Window/GPU/input | CrySirror desktop host | The original uses GDI/USER32 + DInput8/DSound; no d3d/ddraw import |

### ABI profiles

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `srpg-exe-1.316` | PE32 i386, 5 sections (`.text/.rdata/.data/.rsrc/.reloc`), entry RVA `0x9B31E` inside `.text`, 252 imports from 14 DLLs, no exports, no CLR directory, whole-file entropy 6.4257, RT_VERSION strings above | `game.exe` 1,558,600 B, SHA-256 `af4038e9dcc53dd9fd0ef2055c4312337453060f7dfd1989327ffabb4f40d23e` | Recognised ✅ (not packed) |
| `srpg-dts-v1` | `SDTS` @0, version u32 1 @4, field table below | `data.dts` 610,358,052 B, SHA-256 `07da783eb66fdc9fcd3d9da13e4dacb238566c665b41bbeee07c85ee0bf35d38` | Header/store walk verified ✅; bulk transform recovered ✅ (RC4, 06.2) |
| `srpg-rts-v10` | `SRTS` @0, version u32 `0xA` @4, end u32 `0x378A01C` @8, 33 pool pointers `0x0C..=0x8F` in three runs | `runtime.rts` 58,236,960 B, SHA-256 `ce72039deb7b152b65900b1f44d16abaadb36b71672377ee520956a08e8b1286` | Container and index semantics verified ✅ (`0x90..=0x97` open ❓) |
| `srpg-sdat-v0` | `SDAT` @0, u32 0 @4, 16-byte digest @8 | `system.dat` 24 B, SHA-256 `da3f8d257e84005707d9502f679e4b574ff6012af3d52a875d5d2b5680ef5052` | Bytes read ✅; the 16-byte body is the `data.dts` record key material ✅ (06.2) |
| `srpg-script-store-v1` | `u32 count` then records `{u32 name_len, UTF-16 name+NUL, u32 data_len, data}`; exact end alignment at 0x230DF2B6 | 255 JS + 19 PNG records, both stores in `data.dts` | Verified ✅ |
| `srpg-js-host` | Type library `MyScriptLib` (MSFT, 162,616 B, LCID 1033, imports `stdole2.tlb`), interface `IRootItem`; `.rdata` literals `jScript`, `{F414C260-6AC0-11CF-B6D1-00AA00BBBB58}`, `{16D51579-A30B-4C8B-A276-0FF4DC41E755}`; embedded prelude functions `sys_getObjectFromString`, `sys_isCondition`, `sys_executeCode`, `sys_inputArray` | `game.exe` resources + `.rdata` | Recognised ✅; argument contracts open ❓ |

The two CLSIDs are recorded as literals. The first is the published
`CLSID_JScript` GUID (⚠️ knowledge, not verified against a registry on this
machine); the second's role is unassigned.

## Container formats

### `data.dts` (SDTS, version 1)

Header (file offsets):

| Offset | Bytes / value | Reading |
| --- | --- | --- |
| `0x00` | `SDTS` | magic ✅ |
| `0x04` | u32 `1` | version ✅ |
| `0x08` | u32 `0x524` | unassigned ⚠️ |
| `0x0C` | u32 `1` | unassigned ⚠️ |
| `0x10` | u32 `0x3F` (63) | unassigned count ⚠️ |
| `0x14` | u32 `0x2312D986` | checksum/hash candidate ⚠️ |
| `0x18` | u32 `0` | unassigned |
| `0x1C..=0xA4` | 35 × u32, strictly increasing `0x16ED6E` … `0x22B9BD20` | candidate group offsets ⚠️; the last entry lands `0xA8` bytes before the plaintext store run |
| `0xA8` | u32 `0x11` (17) | count candidate ⚠️ |
| `0xAC` | u32 `0x48` | unassigned ⚠️ |
| `0xB0..=0xEF` | 16 × u32 `0x21565` … `0x16DF2F` | candidate sub-offsets, all below the first `0x1C` entry ⚠️ |
| `0xF0` | u32 `22` | byte length of the following UTF-16 name ✅ |
| `0xF4` | UTF-16LE `genndai32W\0` | only plaintext name in the header ✅ |
| `0x10A..=0x11F` | zero padding, then `01 00 00 00`, `F3 14 02 00`, `52 3C 0B BB` | unassigned |
| `0x120..` | high-entropy payload (7.960 mean over 64 KiB probes per MiB) | opaque ⚠️ |

There is no plaintext file-name table for the bulk. The readable part of the
file is a run of stores at `0x22B9BDC8..0x2312DA2E`; the last table entry at
`0x1C..=0xA4` (`0x22B9BD20`) sits 168 bytes before that run.

Store record format (verified by walking every record and landing exactly on the
next store):

```
store  := u32 count, count × record
record := u32 name_len (bytes), UTF-16LE name + NUL, u32 data_len (bytes), data
```

| Store | Offset | Count | Payload | Bytes |
| --- | --- | ---: | --- | ---: |
| Scripts | `0x22B9BDC8` | 255 | UTF-16LE JavaScript source | 5,503,002 |
| Images | `0x230DF2B6` | 19 | PNG files (e.g. `CursorEx\カーソル.png`, `PyonPyon\number.png`) | 320,204 |

The remaining ≈583 MB before the store run and ≈20 MB after it is one RC4
keystream per record (see 06.2 below): global entropy 7.960, no PNG/Ogg/JPEG/zlib
magic, and raw-inflate decoding fails within 17 input bytes at the four offsets
tried. The first sign was one 16-byte run (`0e970ab8c4a3422fae8ea3d585a240de`)
recurring in at least 71 records between `0x2014EBA` and `0x2FDD6BF`; 06.2 shows
that it is repeated *plaintext* under a restarted stream keystream, not a block
cipher. `game.exe` imports `CryptEncrypt`, `CryptDecrypt`, `CryptDeriveKey`,
`CryptCreateHash`, `CryptHashData`, `CryptAcquireContextW` and
`CryptGetHashParam`, and ships the 24-byte `system.dat` whose body keys it.

Script sources are plain JavaScript with CRLF line endings:
`base\base-top.js` begins `\r\nif (!Array.indexOf) {`; event commands are
classes built with `defineObject(BaseEventCommand, { enterEventCommandCycle,
moveEventCommandCycle, … })`. Directory groups in this copy: `base` 4,
`attack` 7, `constants` 2, `eventcommand` 32, `executive` 6, `item` 20, `map` 8,
`scene` 8, `screen` 25, `singleton` 15, `utility` 17, `window` 13, root 76,
`OT_AddStatus` 3, `OT_ExtraConfigSkill` 10, `OT_ExtraItem` 2, `OT_NGSortie` 2,
`OT_skill` 5. The `OT_*` groups and the Japanese-named root scripts are the
title's own plugins.

### `runtime.rts` (SRTS, version 10)

The loader maps the file, compares the first four bytes with the `SRTS` literal
at `0x4E25B0` (VA `0x492EBD`) and walks three pointer runs back to back from
header `0x0C`:

| Run | Header base | Slots | Walk entry and bound |
| --- | --- | ---: | --- |
| A | `0x0C` | 16 | VA `0x492F20`, `cmp eax, 0x10` at `0x492FC0` |
| B | `0x4C` | 2 | VA `0x492A40`, `cmp ecx, 2` at `0x492B93` |
| C | `0x54` | 15 | VA `0x492BF3`, `cmp eax, 0xf` at `0x492D5A` |

Header (file offsets):

| Offset | Bytes / value | Reading |
| --- | --- | --- |
| `0x00` | `SRTS` | magic ✅ |
| `0x04` | u32 `0xA` | version; the walk above compares only the magic, so the reader's version check is adapter policy ✅ |
| `0x08` | u32 `0x378A01C` | end of the last division: the walk lands exactly here (58,236,956 = file length − 4) ✅ |
| `0x0C` | 16 × u32, strictly increasing | run A pool pointers ✅ |
| `0x4C` | 2 × u32 | run B pool pointers ✅ |
| `0x54` | 15 × u32 | run C pool pointers ✅ |
| `0x90..=0x97` | u32 `0x378A01C` twice | not read by the walk; meaning open ❓ |
| `0x98` | first run-A pool table | `u32 7`, then 7 × u32 relative offsets |

Pool and record layout, from the walk at `0x492F42` and the record arithmetic
at `0x492ABD..0x492ACA`:

```
pool   := u32 count, count × u32 relative
record := u32 name_len (bytes, terminator included), UTF-16LE name + NUL,
          12 unassigned bytes, u16 division_count, u16 pad,
          division_count × u32 length, then the divisions
```

`record offset := pool offset + relative`, and the divisions of one record
follow its length table back to back. The 33 pools tile the whole buffer: this
copy holds 628 records and 1,308 PNG + 79 JPEG + 157 Ogg divisions, and the
last division ends exactly on the `0x08` value. The four bytes after it are
zero pad.

The first run-A record sits at `0xB8`, is named `室外`, and holds one
division at `0xD2`: the 320×1408 8-bit palette PNG.

Records carry UTF-16LE names (`室外`, `室内`, `摆设`, `君主 男`, …), so a
resource is addressable by record name; the pool is not anonymous.

A whole-file signature scan finds 1,308 PNG, 122 JPEG, 1,424 `OggS` and 3 `ID3`
runs, but only the division starts are resource counts: the other 43 JPEG runs
sit inside PNG (7) and Ogg (36) payloads, all 3 `ID3` runs sit inside payloads
(2 PNG, 1 Ogg), and the 1,424 `OggS` runs are pages of the 157 Ogg streams
(9.1 pages per stream on average). No signature falls in the structural gaps
between divisions. Entropy stays 6.577–7.996 across the file, i.e. the bodies
are already-compressed media, not ciphertext.

The resource *class* of a slot is not proved: the three runs feed three
different loader consumers, and this copy's composition is A → PNG/JPEG,
B → Ogg, C → PNG only. A reader therefore classifies divisions by signature and
treats the run split as structure, not as a type tag.

### `system.dat` and the opaque text files

`system.dat` is 24 bytes: `SDAT`, u32 `0`, then
`b70ad216c0ac8360c78bc3c3ca238425`. The 16-byte body is digest-sized (MD5
width); whether it is a hash, a key or a licence ticket is unproven, so the
reader carries it verbatim and never uses it as key material.

`environment.evs` (344 B, entropy 7.318), `localization.dat` (4,998,880 B,
entropy 8.000) and `language.dat` (47,400 B, entropy 7.996) start with
ciphertext-density bytes and carry no magic. `game.exe` resolves all three by
name and the type library exposes `getLanguageCode`/`getLocalizationFolder`;
the language list in `.rdata` is `english japanese schinese spanish french
german italia tchinese thai vietnam`. `option.dat`, `gamemenu.dat`, `suser`
paths and `ISRPG`/`SAVS`/`SUPO`/`SOPT`/`SMNU` magics appear as strings; none of
those files exist in this copy.

## Execution

Recorded from static evidence only:

1. `game.exe` reads `game.ini` with `GetPrivateProfileStringW`/
   `GetPrivateProfileIntW` (keys `HighPerf`, `WindowMode`,
   `HardwareAcceleration`, `HardwareFullScreen`, `GamePadDInput`,
   `NonActiveMusicPlay`, `ResourceErrorNotify`, `ScriptErrorTerminate`,
   `NonActiveAnimationPlay`, `ConfirmGameExit`, `MemoryErrorNotify`; this copy's
   `game.ini` carries Simplified-Chinese comments and UTF-8 without BOM).
2. It then opens `system.dat`, `data.dts`, `runtime.rts` and the language files;
   the four container magics `SDTS`/`SRTS`/`SDAT`/`ISRPG` appear as UTF-16
   literals in `.rdata` and are compared with SSE 8-byte moves in `.text`
   (`0x45C748` reads `[0x4E25BC]`, the `SDTS` literal; `0x4919AA` reads the same
   address again from a second loader path).
3. Scripts are handed to the Windows Script Host: `CoCreateInstance` with the
   recorded JScript CLSID, the prelude functions installed as globals, and the
   type-library object published as `root`. Script errors are formatted with
   `%s Line %u: %s %s` and `<PATH>`/`<LINE>` tokens.
4. The event layer drives script classes: each event command is a JS object
   derived from `BaseEventCommand` with `enterEventCommandCycle` and
   `moveEventCommandCycle`; the native side calls the 27 `ScriptCall_*` globals
   (`Initialize`, `Enter`, `Move`, `Draw`, `Setup`, `Backup`, `Retry`, `Load`,
   `Save`, `Reset`, `DebugAction`, `CheckDebugAction`, `CheckInput`,
   `GetWeapon`, `CheckItem`, `isItemReused`, `GetUnitAttackRange`,
   `GetUnitMoveCource`, `GetSimulationFilterFlag`, `GetMoveCostArray`,
   `AppearEventUnit`, `TurnEnd`, `DisableTurnSkip`, `CheckGameAcceleration`,
   `NewCustomRenderer`, `GetFriendDirectoryName`, `EraseMessage`).
5. Event "execute code" commands evaluate JS through `sys_executeCode` /
   `sys_isCondition` (`eval`); the title's plugin scripts document exactly this
   usage. This game's 255 scripts contain no `eval`, `new Function`,
   `ActiveXObject` or `WScript` use of their own.
6. Arguments and results cross as `IDispatch`/VARIANT values; `oleaut32` is
   imported by ordinal only, and `root.*` returns opaque handles
   (`createResourceHandle`, `createStateInvocation`) that other members consume.
   Return shapes and pending/waits were not observed.

## Shared services

| Shared capability | Used for | Boundary kept in the adapter |
| --- | --- | --- |
| Script host (`crysirror-script-js`, ADR 0005) | Not usable as this engine's host | Its `Context` is private, its natives are internal and its hook set is fixed, so `root`/`ScriptCall_*`/`sys_*` cannot be expressed through it. The adapter builds its own context on the same workspace-pinned `boa_engine` (06.4), exactly as `crysirror-tyrano` and `crysirror-cocos2d` do. |
| `crysirror_core::service::{HostServices, FileSystem}` | The answers behind `root.*` | Member dispatch stays adapter-side; the host only supplies drawing, audio, input, files and the clock. |
| `crysirror_image::{ImageDecoder, DecoderRegistry}` | `runtime.rts` PNG/JPEG pool and the 19 `data.dts` PNGs | Decode only; frame composition stays engine-side. |
| `crysirror_audio` (Ogg Vorbis/Opus path) | 1,424 Ogg streams; 3 MP3 streams are a codec gap | Channel/cue policy stays native. |
| `crysirror_text` / GlyphRun / retained UI | Message windows, menus, 320×1408 palette atlas resources | Glyph layout only; window placement is data-driven. |
| `crysirror_resource` archives/mounts | `data.dts` and `runtime.rts` as scoped readers | Mount order and record addressing stay native. |
| Client Save mount | `save%02d.sav`, `interruption.sav` | Native container only; nothing read or written yet. |

## Adapter API table

The port itself: what the player calls, what it answers with and what stays open.
Behaviour evidence lives in [the validation notes](../validation/srpgstudio.md)
with the command and the date of each run; a row that says *not observed* has
fixtures but no run on a copy.

| Native API | Purpose | Profile | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- |
| `registry:link` | Make engine id `srpgstudio` selectable | `srpg-exe-1.316` | `crysirror_srpgstudio::adapter::register`, called from `crysirror_launch::core::adapter_registry` | Linked at player start-up; a duplicate link is refused | — |
| `detect:containers` | Recognise an installed copy | `srpg-dts-v1` + `srpg-rts-v10` | `crysirror_launch::detect::srpgstudio::detect` | Source implemented, release compiled; not observed on a copy | A copy served over `smb://`/`nfs://` is refused: the container handle is a local file |
| `config:port` | Name the copy and its game area | — | `adapter::Config` (`game_dir`, `screen`, optional `language`), unknown fields rejected | Five invalid shapes refused by name | `language` is validated and then unused until the text tables are read |
| `boot:store` | Open `data.dts` and walk its store run | `srpg-dts-v1` | `archive::sdts::{read_header, read_store_run}` in boot phase 1 | Observed on the retail copy: 274 records, exact end alignment | Bulk records are not turned into game data |
| `boot:scripts` | Evaluate every `.js` unit in definition order | `srpg-script-store-v1` | `script_js::Js` on the pinned `boa_engine`, boot phase 2 | Observed: 255 units, 254 evaluated, one named invalid unit | The JScript/ES3 edges the store needs are recorded under 06.4, not re-verified here |
| `root:surface` | Answer `root.<member>` calls | `srpg-js-host` | `host_api::ROOT_MEMBERS` with `host_api::call_root`, published by `script_js::Js` | 5 rows answer from session state (pointer, game area, random stream); the other 93 fail by name | Those 93 rows are `Open`; the drawing/text/audio members reach no host service yet (`SATD-srpgstudio-root-open`) |
| `hook:ScriptCall_*` | Call the engine→script hooks | `srpg-js-host` | `host_api::HOOKS` with `host_api::call_hook`, `script_js::Js::call_hook` | Declared and dispatchable; the port calls none of them | The driver that would call them needs a command object the `Open` rows do not answer (`SATD-srpgstudio-event-container`) |
| `data:section` | Read and decrypt the data section after the store run | `srpg-dts-v1` + `srpg-crypto-dynamic` | `archive::sdts::read_data_section`, `crypto::derive_data_schedule`, `event::DataSection` (boot phase 3) | Observed on the retail copy: 21,919,990 plaintext bytes, the section's first 16 bytes equal `system.dat[8..24]`, leading word 238, loaders at `0x14` | Nothing maps a list to its class, so no list of a copy is addressed (`SATD-srpgstudio-event-container`) |
| `event:records` | Decode a command class's records | `srpg-dts-v1` | `event::{COMMAND_CLASSES, decode_record_list}` | Five classes (`MessageErase` 1, `StillMessage` 3, `MessageScroll` 100, `MessageTitle` 101, `ChoiceShow` 103 prefix) decoded from fixtures; an unread or unknown type fails by name with its id and offset | Type `0` and every id without a read `load` (`SATD-srpgstudio-event-params`) |
| `event:BaseEventCommand` | Enter/move cycle per command | `srpg-script-store-v1` | `event::{EVENT_COMMANDS, Cycle, Machine}` | 32 classes described; `Machine` runs one cycle call per frame over a decoded list, deterministically | Only hand-built lists run: no copy's list is addressable yet (`SATD-srpgstudio-event-container`) |
| `frame:boundary` | Hand the host one frame, then park | — | `adapter::SrpgVm::step` (`BudgetExhausted` → `WaitUntil` → `WaitForInput`) | Observed through the port on the retail copy: boot decrypts the section and reaches `WaitForInput` with `data_section_bytes: 21919990` | No frame is drawn (`SATD-srpgstudio-event-container`) |
| `save:original` | Native save envelope | — | `VmAdapter::{export,import}_original_save`, client `Save` mount | Both directions report `Unsupported` | `save%02d.sav` is unread |
| `media:mp3` | Decode pooled MPEG audio | `srpg-rts-v10` | `media::open_audio` into `crysirror-audio` | Divisions are addressed and copied; no decoder accepts one | Shared codec gap (`SATD-srpgstudio-mp3-pool`) |
| `root:random` | `root.getRandomNumber` stream | `srpg-js-host` | `adapter::Session::random` | A fixed-seed session stream in `[0, 1)` | Range and seed unestablished (`SATD-srpgstudio-random-number`) |
| `screen:game-area` | Game area the host presents | — | launch plan `canvas` and `Config::screen` | A placeholder value, answered to the script layer | The project's own record is unread (`SATD-srpgstudio-game-area`) |

## Implementation tables

### Native API denominator

Denominator: 分母未知 (unknown). Three measured facts bound it, and none of them
is a complete catalogue:

1. There is no native opcode dispatcher to count. `game.exe` contains no
   bytecode loop: the script layer is JavaScript text and the event layer is 32
   JS classes; the only native numeric dispatch evidence is the `no command %d`
   error string, whose table lives in the data side.
2. The declared host surface is the `MyScriptLib` type library (162,616 B). Its
   name records are stored in the MIDL compressed form; a record scan recovered
   125 printable names (81 verb-prefixed), and a whole-file string census
   returns 1,847 printable runs whose suffix-compression artifacts are not fully
   stripped. The exact `FUNCDESC` total is therefore not asserted.
3. The exercised surface is measurable: the 255 scripts name 101 distinct
   `root.*` members by literal scan, 98 of them outside comments and string
   literals (06.4). That is game coverage, not the declared total.

The rows below are a lower bound seeded from this copy. Status vocabulary:
`Handled` (executable source branch exists), `Open` (unfinished contract),
`OriginalNoop` (confirmed empty native entry). Rows become `Handled` only when the
adapter source branch exists (06.2/06.3 delivered three of them).

| Native API id | Purpose | Evidence (RVA / file offset) | Status |
| --- | --- | --- | --- |
| `container:SDTS` | Parse header, group table, stores | `data.dts` `0x00..0x11F`, stores `0x22B9BDC8`/`0x230DF2B6`; [`src/archive/sdts.rs`](../../crates/crysirror-srpgstudio/src/archive/sdts.rs) | Handled |
| `bulk:decryptable` | Recover the per-record transform of the ≈583 MB bulk | `data.dts` `0x120..0x22B9BDC8`, `0x2312DA2E..EOF`; CryptoAPI imports; `system.dat` @`0x08`; [`src/crypto.rs`](../../crates/crysirror-srpgstudio/src/crypto.rs) | Handled: RC4 keyed by `MD5(system.dat[8..24])` (06.2) |
| `container:SRTS` | Parse index and address the media pool | `runtime.rts` `0x00..0x97`; loader VA `0x492E50`, runs at `0x492F20`/`0x492A40`/`0x492BF3`; [`src/archive/srts.rs`](../../crates/crysirror-srpgstudio/src/archive/srts.rs) | Handled |
| `container:SDAT` | Read/ignore the 24-byte system record | `system.dat` `0x00..0x17`; [`src/archive/sdat.rs`](../../crates/crysirror-srpgstudio/src/archive/sdat.rs) | Handled |
| `store:script` | Load a named UTF-16 JavaScript unit | `data.dts` `0x22B9BDC8`, 255 records; [`src/script_js.rs`](../../crates/crysirror-srpgstudio/src/script_js.rs) | Handled: decoded verbatim, evaluated in store order |
| `store:image` | Load a named PNG resource | `data.dts` `0x230DF2B6`, 19 records | Open |
| `lang:localization` | Load `localization.dat`/`language.dat` tables | `localization.dat` @`0x00`, `language.dat` @`0x00` | Open |
| `host:IRootItem.*` | 101 exercised members (`getCurrentSession`, `getMetaSession`, `queryTextUI`, `getEventCommandObject`, `queryCommand`, `getGraphicsManager`, `getExternalData`, …) | Type library @`.rsrc` file `0x1457C0`; call sites in every script | Open |
| `host:executeCode` | Evaluate script text from an event command | `.rdata` prelude `sys_executeCode`, `sys_isCondition`; [`src/script_js.rs`](../../crates/crysirror-srpgstudio/src/script_js.rs) | Handled: `eval_code` plus the prelude helpers; argument contracts unrecorded |
| `hook:ScriptCall_*` | 27 engine→script callbacks listed under Execution | `.rdata` hook names; bodies in `executive\executive-scriptcall.js` and `OT_*` | Open |
| `event:BaseEventCommand` | Per-command enter/move cycle and parameters | `eventcommand\eventcommand-*.js` (32 classes) | Open |
| `save:save%02d.sav` | Native save/load slot envelope | `.rdata` `save%02d.sav`, `save%03d.sav`, `interruption.sav` | Open |

### Opcode catalogue ownership

There is no opcode list to own. The language surface belongs to the shared
script crate: if the adapter adopts `crysirror-script-js`, the JS dialect profile
(Boa today; JScript/ES3 compatibility where the scripts need it) is documented
there, **not** in `crysirror-lua` — this is JavaScript, not Lua, and no Lua
profile applies. What stays in this reference and in `crysirror-srpgstudio` is the
title/version-specific host catalogue (`MyScriptLib`/`IRootItem`), the
`ScriptCall_*` hook set, the event-command classes shipped in this game's
script store, and the container profiles.

## Dynamic dispatch

Lookup is name-based in five separate namespaces; they are not merged:

| Namespace | Shape | Sample | Count |
| --- | --- | --- | ---: |
| Host object members | `root.<name>` resolved through `IDispatch`, CamelCase | `getCurrentSession`, `getMetaSession`, `queryTextUI`, `getEventCommandObject`, `queryCommand`, `getGameAreaWidth`, `getRandomNumber` | 101 exercised |
| Engine→script hooks | Global `ScriptCall_<Name>` functions the native side looks up | `ScriptCall_Initialize`, `ScriptCall_GetUnitMoveCource`, `ScriptCall_CheckGameAcceleration` | 27 |
| Event command classes | Global constructor per command, registered with `defineObject` | `ChoiceShowEventCommand`, `BackgroundChangeEventCommand`, `DamageHitEventCommand` | 32 |
| Script-defined data ids | Author-mode lookup by name; `OT_*` plugins re-wrap globals (`alias12 = ScriptCall_AppearEventUnit`) | `シングル`-style Japanese root scripts, `難易度.js` | 22 `OT_*` units |
| Record paths | Backslash-separated, UTF-16, per store | `base\base-top.js`, `CursorEx\カーソル.png` | 274 records |

Rules that follow from the evidence:

- `root` is a singleton host object; the scripts never construct a second one.
  `executive\executive-scriptcall.js` notes that `ScriptCall_Initialize` "cannot
  refer to the root", so the hook namespace must be callable without a host
  object bound.
- Event command behaviour is per class, not a numeric switch: any numeric
  command id in the data resolves to a class through the data records, and a
  missing class is a visible error (`no command %d`).
- The `OT_*` and Japanese-named units re-assign engine globals (`var alias12 =
  ScriptCall_AppearEventUnit; ScriptCall_AppearEventUnit = function(unit){…}`),
  so hook registration is late-bound and must keep definition order.
- `data.dts` store paths are per-store namespaces: the same basename may occur in
  two stores, and lookups must not deduplicate by name across stores.

## Evidence

### Source and static evidence

All numbers come from read-only probes of the owner's installed copy at
`~/Downloads/新说魔法少女/L2217/L2217/新説魔法少女/`, run on 2026-12-05 (host
macOS arm64, Python 3.12, capstone 5.0.9). No file under the game root was
written, moved or renamed; no original binary was executed and no debugger or
emulator was involved.

| Artefact | Size | SHA-256 |
| --- | ---: | --- |
| `game.exe` | 1,558,600 | `af4038e9dcc53dd9fd0ef2055c4312337453060f7dfd1989327ffabb4f40d23e` |
| `data.dts` | 610,358,052 | `07da783eb66fdc9fcd3d9da13e4dacb238566c665b41bbeee07c85ee0bf35d38` |
| `runtime.rts` | 58,236,960 | `ce72039deb7b152b65900b1f44d16abaadb36b71672377ee520956a08e8b1286` |
| `system.dat` | 24 | `da3f8d257e84005707d9502f679e4b574ff6012af3d52a875d5d2b5680ef5052` |
| `environment.evs` | 344 | `4bc1b6df1d3d183649cb898ee8580530ea5aabdc6fd52a3d80406057fd320909` |
| `localization.dat` | 4,998,880 | `c3c758c5153ee359cfacc00ed63a7d8915a45ed84842b90af9ff747975b1a59b` |
| `language.dat` | 47,400 | `76904e7bf37eb898787a935fa1a07c7c6de77c4ef72adc0396f9b59ebd2ad94d` |
| `game.ini` | 1,653 | `506464a91577f7adb51112dc74876b7a8437b3d091fc9e96d79f3b11ccec97f3` |

Probe methods: PE header/section/import/debug/resource walk; per-section and
per-64 KiB Shannon entropy; ASCII and UTF-16LE string census per section;
`RT_VERSION`, `RT_MANIFEST` and `RT_TYPELIB` extraction; capstone xref scan for
the container literals; container header parse; store walk with exact
end-alignment; full-file magic census for PNG/JPEG/OggS/RIFF/ID3; duplicate
16-byte block analysis; UTF-16 script extraction and `root.*` call census;
raw-deflate attempts at four opaque offsets. The typelib's MIDL name compression
was decoded partially (125 records); no claim rests on the census total of 1,847.

### Compilation

未做 (not done). This change adds documentation only: `crates/crysirror-srpgstudio/`
holds a README and no `Cargo.toml`, so the crate is not a workspace member and
nothing was built. No shared crate was modified.

### Behaviour

未观察 (not observed). No CrySirror run covers this engine and the original
engine was not executed: dynamic analysis is outside the current task's
authorisation and needs separate approval. Every `Open` row above is a contract
to implement. Behaviour evidence, when it exists, belongs in
`docs/validation/dts.md` with the command and date; this file stays a reference.

## 06.2 key derivation and the record key

Appended 2026-12-05, rewritten 2026-12-06 by task 06.2: the first pass stopped at
"falsified" because it never tested the key that the record payloads actually
use. Everything below is static evidence plus read-only plaintext checks.
`game.exe` and the data files are only read, nothing is executed or emulated, and
nothing under the game root is written. Addresses are virtual addresses (image
base `0x400000`). The Rust mirror is `crates/crysirror-srpgstudio/src/crypto.rs`.

Reproduce: `python3 ~/.pc2android/analysis/srpgstudio-crypto/bulk_stop.py`
(analysis scripts stay outside the repository by design).

### Import slots

`CryptAcquireContextW` `0x4C5018`, `CryptCreateHash` `0x4C5004`,
`CryptHashData` `0x4C500C`, `CryptDeriveKey` `0x4C5008`, `CryptDecrypt`
`0x4C5028`, `CryptEncrypt` `0x4C5000`, `CryptDestroyKey` `0x4C501C`,
`CryptDestroyHash` `0x4C5010`, `CryptReleaseContext` `0x4C5020`.

### Chain, with call sites

| Step | Address | Operands |
| --- | --- | --- |
| `CryptAcquireContextW` | `0x4912D0` (again at `0x45DC02`, `0x496B26`) | `prov = 1` (`PROV_RSA_FULL`), `flags = 0xF0000000` (`CRYPT_VERIFYCONTEXT`) |
| key from a wide string | `0x4912F0` | `CryptCreateHash(CALG_MD5 = 0x8003)` `0x49133D`, `CryptHashData(s, lstrlenW(s))` `0x491352`, derive `0x491371` |
| key from a 16-byte buffer | `0x491390` | same shape, `CryptHashData(buf, 0x10)` `0x4913E3`, derive `0x491402` |
| `CryptDeriveKey` | `0x491371`, `0x491402` | `Algid = 0x6801` (`CALG_RC4`) when the selector is `-1`, else `0x6602` (`CALG_RC2`) (`0x491358`..`0x49136C`); `dwFlags = 0` |
| `CryptDecrypt` | `0x4915F1`, `0x49164B`, `0x4916E9` | `hHash = 0`, `Final = TRUE`, `dwFlags = 0`: one call per buffer, in place, no per-record counter |

`lstrlenW` returns UTF-16 characters while `CryptHashData` takes a byte count, so
the string path hashes only the first half of a wide literal; with
`dwFlags = 0` the MD5 digest is the 128-bit key.

### Key 1: whole-file envelopes (`_dummy`, RC2)

`_dummy` (`0x4E2650`) reaches the string path from `0x495A30` (provider default),
`0x495B77` (selector `0`) and `0x495C4E` (selector `2`). The latter two also mask
the first 16 stored bytes with the `xorps` constants at `0x495B3C`
(`5494c158f44c921bade09e3a49d1c992`) and `0x495C10` (byte 12 = `48`).

`environment.evs` (344 B) decrypts under `key = MD5(5f 00 64 00 75 00) =
5d18c0f6b9d2b5f0decc1c54cac30428`, RC2-CBC, all-zero IV, PKCS#7, mask above:

```text
5355504f 24050000 00000000 07000000  SUPO, tag 0x524, 0, 7
b70ad216c0ac8360c78bc3c3ca238425      == system.dat[8..24]
...
{"isInitialStartup":false}            UTF-16 JSON
```

`environment.evs`, `language.dat` and `localization.dat` load through that helper.

### Key 2: `data.dts` record payloads (`system.dat` body, RC4)

`0x495CB0` builds a key with selector `-1` (`CALG_RC4`) from the 16 bytes at
`[0x503270]`, caches it at `0x510570`, and decrypts the buffer through the
`CryptDecrypt` wrapper. It is called from the media loaders (`0x406DE0`,
`0x41176D`, `0x495DB7`), i.e. the record path; the record parser itself never
touches the provider.

The material is the body of `system.dat` (`SDAT` + `u32` version + 16 B): the
loader at `0x45D060` reads the file through `0x496D00`, checks the `SDAT` magic
and compares the 16-byte body with an in-binary constant. ⚠️ The instruction that
stores the body into `[0x503270][0..16]` was not located; the link rests on the
plaintext below, not on that store.

Decrypting with `MD5(system.dat[8..24])` turns every non-empty offset-indexed
group into standard media — all 20 of them in this copy:

| Group | Name sample | Form |
| --- | --- | --- |
| 0 | `黒千代子` | PNG; part 0 ends with `IEND` exactly at 2,597 B |
| 1, 13 | `魔法顔グラ主役`, `鳥型` | PNG |
| 8, 9 | `都会背景`, `コンビニ前` | JPEG; part 0 ends with `FFD9` at 139,962 B |
| 30, 31 | `am_white`, `ショックビーム` | MPEG-1 Layer III frames (`FFFB`) |
| 32 | `LGBaseFont`, `萝莉体 第二版` | font data (`00 01 00 00`, `OTTO`) |

One keystream covers all parts of a record, so the part lengths slice the
plaintext exactly and `read_record` returns the concatenated payload.

### `bulk:decryptable`

`bulk:decryptable` — the ≈583 MB addressed by the 35-entry group table is RC4
under the `system.dat` body. The trailing store run stays plaintext: 274 records
(255 `.js`, 19 `.png`) end exactly at `0x2312DA2E`, which is the `u32` at `0x14`
plus `0xA8`. The ≈20 MB after that point has no header entry, so its form stays
open.

### Correction to the 06.1 reading

The 06.1 paragraph took the recurring 16-byte run for a block-cipher artifact. It
is not: the run sits at payload-relative offset 13 in 25 of the first 40 records
of group 9, whose absolute offsets cover every residue mod 8 (`0`..`7`), so no
8-byte boundary is shared. RC4 restarted per record explains the same bytes as
identical plaintext under one keystream, and the recovered plaintext confirms it.

### Compilation and behaviour

- Compilation: `cargo test -p crysirror-srpgstudio --release --test sdts --test
  crypto` builds and runs (2026-12-06, host macOS arm64).
- Behaviour, synthetic: header rejection, store walk with exact alignment across
  two stores, group parse, RC4 record round trip, named stops for a wrong or a
  missing key.
- Behaviour, real data (gate `SRPG_CENSUS_GAME`, read only): `census::census`
  reports `sdts_store_records=274`, `sdts_js_units=255`, `sdts_png_records=19`,
  `sdts_bulk=decryptable`, `sdts_bulk_probe=png`, `js_root_members=101`,
  `js_root_members_code=98`, `js_root_members_load=0`,
  `js_hooks_in_store=26`, `js_hooks=27`.

## 06.4 the script host

Appended 2026-12-05 by task 06.4. The scripts are JavaScript text handed to the
Windows script engine, so the host question is which engine runs them. ADR 0105's
registration surface was ruled toward a self-owned context: `crysirror-script-js`
keeps its `Context` private (`JsHost::context`, `lib.rs:233`), registers natives
only internally (six `__cs_*` entries: `call`, `get`, `set`, `async_start`,
`async_poll`, `async_cancel`), fixes its lifecycle hooks to eight names
(`HOOKS`, `lib.rs:221`), caps a host at 256 pending units (`lib.rs:476`) and each
unit at `crysirror_author::MAX_SOURCE_BYTES` (1 MiB), so `root`, `sys_*` and the
27 `ScriptCall_*` names cannot be expressed through it. The adapter therefore
depends on the workspace-pinned `boa_engine = "=0.20.0"` (`Cargo.lock` carries a
single `boa_engine`) and builds its own `Context`, the pattern
`crysirror-tyrano/src/js.rs` and `crysirror-cocos2d/src/js/mod.rs` already use.
The Rust mirror is `crates/crysirror-srpgstudio/src/script_js.rs`; no shared crate
changed.

### The engine's prelude

`game.exe` embeds its prelude as one UTF-16LE text run at file offsets
`0xDBF80..0xDC608` (836 characters), followed by the hook name table. Four
helpers are published as globals before any game unit:

| Helper | Contract as the engine implements it |
| --- | --- |
| `sys_getObjectFromString` | Evaluates the argument as an expression (`new Function("return " + argument)`) and returns the value |
| `sys_isCondition` | Evaluates the argument with `eval` and returns the value (callers use it as a condition) |
| `sys_executeCode` | Evaluates the argument with `eval` and returns the value; this is the event "execute code" path |
| `sys_inputArray` | Walks an object graph; each string-valued leaf takes the next element of the value array, sharing one counter stored on `array.index`, recursing into object leaves |

The same run also installs `WScript = {}` and replaces `ActiveXObject` with a shim
that only constructs XMLHTTP objects. Those are platform escapes, not script
semantics: this host does not install them, and the 255 units never name them
(0 uses of `ActiveXObject`, `WScript`, `uneval` or `@cc_on`). Event code that did
would fail by name instead of silently returning an object.

`defineObject` is **not** an engine helper (`game.exe` has 0 occurrences of the
name): `base\base-top.js` defines it as `F.prototype = base; new F()` plus a
`for in` copy of every further argument's enumerable properties, and every
`defineObject` call in the store resolves to that global. The host presets an
equivalent helper so text evaluated before that unit (event code) derives objects
the same way; the store's own unit then replaces it, and a unit that runs after
it sees its definition (asserted in
`srpg_js_loads_all_script_units_in_definition_order`).

### Dialect differences

One row per measured difference between JScript 5.8 plus that prelude and
`boa_engine` 0.20. The same table is `script_js::DIALECT` in the crate.

| Feature | Original engine | Boa 0.20 | Handling here | Measured in this copy |
| --- | --- | --- | --- | --- |
| `Array.prototype.indexOf` | Absent from the ES3 core; `base\base-top.js` installs a `for in` shim behind `if (!Array.indexOf)` | Present (ES5) | None: the guard makes both branches agree | 8 call sites, 1 guard |
| `forEach`, `map`, `filter`, `Object.keys`, `JSON`, `String.prototype.trim` | Absent | Present | None needed: never called | 0 uses each |
| `parseInt` radix | ES3: a leading zero is octal, so `parseInt('08')` is 0 | ES5: decimal, 8 | Boa's reading kept; no call passes a leading-zero string | 38 calls, 0 leading-zero literals |
| Script mode | ES3 grammar; `class`/`let` usable as names | Sloppy by default, but both words are reserved | Units run sloppy; neither word is used as a name | 51/2 occurrences, all in comments or strings |
| Regular expression literals | ES3 expressions | ES2015+ expressions | None: only ES3 syntax occurs | 61 literals |
| `try`/`catch` | JScript 5 supports it | Supported | None | 6 blocks |
| `switch`, labelled `break` | Supported | Supported | None | 47 switches, 96 labels |
| Getter/setter literals | Absent | Present | None needed: plain `function` members only | 0 uses |
| Trailing comma in an object or array literal | ES3 grammar disallows it, JScript tolerated it | Tolerated | None | 0 in code (8 textual matches sit in comments) |
| JScript conditional compilation (`@cc_on`) | Accepted | Absent | Not installed; a unit using it fails at load with its unit name | 0 uses |
| `ActiveXObject`, `WScript`, `uneval` | Prelude shims, listed beside the `sys_*` table | Absent | Not installed | 0 uses |
| `eval`, `new Function` | Prelude only | Supported | Prelude keeps the contract; `eval_code` is the event-code entry | 0 uses inside the units |
| Line endings | CRLF | CRLF and LF | None: units are decoded verbatim, never re-encoded | 107,416 CRLF pairs |

### Counts and one invalid unit

| Measure | Value | Instrument |
| --- | ---: | --- |
| `.js` records | 255 | store walk |
| Units that evaluate | 254 | `Js::load_store`, failures recorded per unit |
| `<root>.<name>` strings | 101 | literal scan of the decoded text, comments included |
| `<root>.<name>` accesses | 98 | lexical scan, comments and string literals skipped |
| Members reached outside function bodies | 0 | same scan; nothing calls `root` while loading |
| `ScriptCall_*` names in `game.exe` | 27 | UTF-16LE literal scan of the image |
| `ScriptCall_*` names the store defines | 26 | unit scan; `ScriptCall_Save` is engine-only |

The single failure is `ユニット一覧.js` (unit 219 of 255): line 673 reads
`var i、unit, dataList;`, an ideographic comma where a separator belongs. No
ECMAScript grammar accepts it, so the unit cannot load in the original engine
either; this copy sets `ScriptErrorTerminate=0` in `game.ini`, the engine formats
script errors as `%s Line %u: %s %s` and continues, and the 36 units after it in
store order define and evaluate. The loader reports `(unit, error)` per unit and
keeps going for the same reason: a broken plugin disables itself, not the game.

### Compilation and behaviour

- Compilation: `cargo test -p crysirror-srpgstudio --release --test script_js`
  builds and runs (2026-12-05, host macOS arm64).
- Behaviour, synthetic: definition order across units, the prelude present before
  the first unit, `defineObject` replaced by a later unit, a `root` answer taken
  from the lent `HostServices`, an unknown member failing with its name, a
  registered member failing without a dispatch, and a reboot reaching the same
  global state.
- Behaviour, real data (gate `SRPG_CENSUS_GAME`, read only): 254 of 255 units
  evaluate and the failure is the unit above, named with its line.

## 06.7 the data section after the store run

Appended 2026-12-06 by task 06.7. `game.exe` and the data files are only read;
nothing is executed and nothing under the game root is written. Addresses are
virtual addresses (image base `0x400000`). The read-only probes live outside the
repository (`~/.pc2android/analysis/srpgstudio-scenario/`), as the design's
"static analysis scripts stay outside the repository" ruling requires.

The ≈21.9 MB that 06.2 left as "no header entry, so its form stays open" is the
game's own data. It decrypts as one RC4 buffer and carries the project's records:
default data names, scenario text, and one record list per data class.

### Where it sits and how the loader reaches it

| Step | Evidence | Reading |
| --- | --- | --- |
| Store-run pointer | `0x45C9A2`..`0x45C9AD` | `reader+0x1C = mapped base + 0xA8 + group[34]`; the 35th header entry addresses the plaintext store run |
| Region length | `0x45CD04`..`0x45CD18` | `filesize - header[0x14] - 0xA8`: `reader+0x44` is the `GetFileSize` result (`0x45C93D`), `reader+0x60` is header `0x14` (the header copy starts at `reader+0x4C`) |
| Decision to read it | `0x45CBC8`..`0x45CBD4`, `0x45CBF7` | The section is mapped when `(flags & 0x10) != 0 || version == 1`; the length is the value above. This copy is version 1 and its flag word is `0x3F` |
| Long region path | `0x45CBF7`..`0x45CC47`, `0x45CC60` | Aligned second `MapViewOfFile` from `payload_end` to the file end; the same reader object serves the short path |
| Decryption | `0x45CD93`..`0x45CDCA` | The region is copied out and decrypted in place through the provider's `CreateKey(selector = -1, name = "_dynamic")` and `CryptDecrypt`, then the key is destroyed |
| Plaintext hand-off | `0x45CE23`..`0x45CE57` | The first 16 bytes are copied to `[0x503270]`; a `u32` record/class count follows, one more word is skipped when that value is `0xFF`, and the cursor is handed to the per-class loaders |

For this copy: `610,358,052 - 588,437,894 - 168 = 21,919,990 B` (`0x14E78F6`),
i.e. `filesize - 0x2312DA2E`.

`_dynamic` sits at `0x4DC6E4` as a UTF-16LE literal. The provider's string path
hashes `lstrlenW` *characters* as a byte count (06.2), so the key is
`MD5(5f 00 64 00 79 00 6e 00) = 004e8ec9234705fbaeb7452cab2e70e5`. The `_dummy`
envelope key obeys the same rule (`MD5(5f 00 64 00 75 00) = 5d18c0f6…`, 06.2),
which is the cross-check that the rule and not the name is what is being hashed.

### Plaintext self-proof (this copy, read only)

Decrypting `0x2312DA2E..0x24615324` with that key yields:

| Offset | Bytes / value | Reading |
| --- | --- | --- |
| `0x00` | `b70ad216c0ac8360c78bc3c3ca238425` | `system.dat[8..24]` exactly — the material that `MD5`s to the 06.2 record key ✅ |
| `0x10` | `238, 169, 149, 20, 15, 5, 0, 0` | leading record counts, one per data class ⚠️ |
| `0x0A20` | `新規マップ` | the copy's default map record ✅ |
| `0x0A7C` | `新規スイッチ` | default switch record ✅ |
| `0x0B0E` | `新規イベント` | default event record ✅ |
| `0x4366` | `！？　あれは！！` | scenario message text ✅ |
| `0x458C` | `警察官の身体は瞬く間に赤い霧へと変わった` | scenario message text ✅ |

The section is therefore not opaque and not compressed: it is a record stream in
plaintext once the `_dynamic` keystream is removed.

### Record grammar

A class list is `u32 count` followed by `count × { u32 index, <class fields> }`.
`loadDataList` at `0x48F120` reads the count, then per record reads one `u32`
into the object's `+8` (`0x48F18B`..`0x48F199`) and calls the object's vtable slot
2 = `load` (`0x48F19F`). The class is fixed for the whole list; the factory comes
from the class id through `0x45D7C0`.

Command classes are keyed by the *command type*: the script-visible factory at
`0x485690` switches on the type id and builds a per-type object with its own
vtable and its own `load`. Cases read from the switch: `0x01`, `0x02`, `0x03`,
`0x64`..`0x67`, `0xC8`..`0xCC`, `0x12C`..`0x130`, `0x190`..`0x195`,
`0x1F4`..`0x1FF`, `0x3E8`..`0x3EB`, `0x44C`..`0x44F`, `0x4B0`..`0x4B3`,
`0x514`/`0x515`, `0x578`..`0x57C`, `0x5DC`..`0x5E0`, `0x640`..`0x648`, `0x6A5`,
`0x708`. An id outside the cases leaves the factory at `0x486A1B` with the
literal `no command %d` (`0x4E0D44`) — the named failure the port already quotes.

The per-type field order is that class's `load`. Five were read in full:

| Type | Class | `load` | Fields, in read order |
| ---: | --- | --- | --- |
| 1 | `MessageErase` | `0x486B80` | three `u32`, no text |
| 3 | `StillMessage` | `0x486C50` | two `u32`, one more `u32` when `[0x503268] >= 0x40F`, then one text |
| 100 | `MessageScroll` | `0x486A60` | four `u32`, then one text |
| 101 | `MessageTitle` | `0x486AF0` | two `u32`, then one text |
| 103 | `ChoiceShow` | `0x486DC0` | see the unit body for the accessor set; the read order starts with two `u32` |

A text field is `u32 byte length` followed by that many UTF-16LE bytes
(`0x48EFD0`: it frees the previous pointer, reads the length, allocates and
copies). `[0x503268]` is the tag from header `0x08` (`0x524` in this copy), so
the third field of type 3 is version-gated, not unconditional.

### The command vocabulary comes from the store

`executive\executive-eventcommandmanager.js` declares `EventCommandType` (68
named ids, `0`..`1701`) and `_getEventCommandContainer`, which maps every id to
its script class or to `null` for the ids the EXE implements alone. ⚠️ No native
copy of the numbering was found in the image, so the numbers are the store's own;
`game.exe` is consistent with them (the factory's case ids are exactly the
store's ids for the classes it builds) but does not print them.

`executive\executive-scriptcall.js` shows the engine's own frame order:
`ScriptCall_Enter(sceneType, commandType)` → enter,
`ScriptCall_Move(sceneType, commandType)` → move, with
`root.getEventCommandType()` deciding enter versus back,
`ScriptCall_Draw(sceneType, layerNumber, commandType)` → draw at
`layerNumber > 1`, and `ScriptCall_CheckInput(reason)` → input detection with
`reason` 0 select, 1 system, 2 start.

### What stays open

- ❓ The page-level command list: how an event page orders and references command
  records. The class `load` above consumes its own fields only; the container
  that carries a type tag before each record (or an index list into per-type
  lists) was not located, so a record stream cannot be turned into a sequence.
- ❓ The field order of type `0` (`MessageShow`), the command every scenario
  starts with. The factory at `0x485690` has cases for `1`, `2`, `3`, `100`..`103`
  and the rest, but none for `0`, so `MessageShow` is built on a path that was not
  found. The bytes show the message text preceded by a `u32` byte length and
  followed by seven to ten words (e.g. the record at `0x4480`: `0x00030002`,
  `0`, `20`, the 20-byte text, then `9`, `1`, `1`, `0`, `0`…), but no boundary in
  that tail is established, and `0x486C50`'s shape is type 3, not type 0.

### Corrections to earlier readings

- Header `0x10` (`0x3F` here) is not an "unassigned count": it is the flag word
  that selects which section tables the reader parses (`test byte ptr [esi+0x10]`
  against `1`, `2`, `4`, `8`, `0x20` at `0x45CAA5`, `0x45CABB`, `0x45CB1A`,
  `0x45CB5C`, `0x45CB92`).
- The ≈20 MB after the store run is not "open": it is the data section described
  above. 06.2's statement stands only as the record of what was known then.

## 06.9 the event container and the command object

Appended 2026-12-06 by task 06.9. Same copy (`game.exe` 1.316), same read-only
rule: the image is only read, nothing is executed and nothing under the copy is
written. Addresses are virtual addresses (image base `0x400000`).

### The container: page, command record, type tag

| Step | Evidence | Reading |
| --- | --- | --- |
| Data class of a page | `0x48A760` (page `load`) | one `u32` condition flag at `+0x10`; a nonzero value loads the `0x300`-byte condition structure through `0x48B1D0`; then `loadDataList(0x1F6)` into `+0xC` (`0x48A7A8..0x48A7B2`) |
| Data class of a command record (502) | `0x4856D0` (its `load`) | `+0xC` = command type (`0x4856DB..0x4856E3`); then a `u32` flag word, a text at `+0x20` when `flags >> 16 == 1` (`0x485709`), a `u32` condition at `+0x14` (nonzero → `0x300`-byte structure via `0x48B1D0`), a `u32` into the factory object's `+8` (`0x485762..0x48576B`), then the class's `load` through `call [eax+8]` (`0x485777`) |
| List framing | `0x48F120` (`loadDataList`) | `u32 count`, then per record a `u32` into the object's `+8` (`0x48F18B..0x48F199`) and the object's `load` through vtable slot 2 (`0x48F19F`); the object comes from slot 0 |
| Per-record class | `0x4857E0` (factory) | switches on the type: type `0` is the `test ecx, ecx` branch (`0x4857F3..0x4857F5`), `cmp ecx, 1/2/3` at `0x485847`/`0x4858C0`/`0x485915`; outside every case the literal `no command %d` (`0x4E0D44`, referenced at `0x486A1B`) |
| Event record (pages at `+0x4C`) | `0x489A20` (its `load`) | `+0x20` event type and `+0x5C`; per-type payload; eight bytes at `+0x50`/`+0x54`; `loadDataList(0x1F5)` into `+0x4C` (`0x489FBB..0x489FD6`); name text at `+0x58` (`0x489FDE`); eight bytes at `+0x10`/`+0x14`; event name at `+0x18` (`0x48A003`); tail at `+0x1C` (`0x48A00D`) |

The container is therefore the **per-record type tag** form, not a page index
into per-type lists: a page owns one tagged command list and every record names
its own class. That is what lets one page mix command classes, and it is the
shape `src/event.rs` reads.

### The command object behind `root.getEventCommandObject()`

| Step | Evidence | Reading |
| --- | --- | --- |
| Gate | `0x427900..0x42792b` | unless the top scene record's type (`[0x502FB4]+idx*36+0x56FB8`) is `0x0A`, the handler writes a null out-param and answers `0` |
| Command type | `0x42792b..0x427941` | reads the scene record's `+0x56FC4` (the running command object) and its `+0xC`; a null pointer answers `-1` |
| Wrapper lookup | `0x427941..0x427951`, `0x470DB0` | `[0x503234]+0xC` is the wrapper table: type `0` → slot 0, `0x65` → `+4`, `2` → `+8`, `0x64` → `+0xC`, …; a type with no case answers `0` (null) |
| Table build | `0x46FB80` | allocates the wrappers; the type-0 entry gets vtable `0x4E012C` (`0x46FBC1`), the type-2 entry `0x4E11E8` |
| `MessageShow` wrapper | vtable `0x4E012C`, slots 7..12 = `0x429A30`, `0x429A60`, `0x429A90`, `0x429AC0`, `0x429B30`, `0x429BA0` | `getText` → command `+0xC`; `getTextPosValue` → `+0x10`; `getSpeakerType` → `+0x14`; `getUnit` → null unless the speaker type is `0`, else `+0x20` or `+0x18` through `0x429BD0`; `getNpc` → null unless the speaker type is `1`, else `+0x24` or `+0x18` through `0x429D60`; `getFacialExpressionId` → `+0x1C` |

The accessor offsets are exactly the words `MessageShow`'s `load` writes, which
is the self-proof that the record layout and the wrapper belong together.
`CommandObject` in `src/event.rs` answers those accessors and refuses the unit or
NPC object with its name, because the tables at `+0x18`/`+0x20`/`+0x24` are not
decoded.

### Corrections to 06.7

- The script-visible factory is `0x4857E0`, not `0x485690`. `0x485690` is a
  different constructor (object `+0..+0x20`, vtable `0x4E1944`) and has no
  command switch.
- Type `0` is not a missing case: it is the `test ecx, ecx` branch, and its `load`
  is `0x486A60` — four `u32` at `+0x10`, `+0x14`, `+0x18`, `+0x1C`, then one text
  at `+0xC`. Type `0x64` (`MessageScroll`) has its own vtable (`0x4E1368`) but the
  same `load`.
- Type `2` (`MessageTerop`, `0x486BC0`) reads two `u32`, then three `u32` under
  the `[0x503268] >= 0x40F` gate (`+0x1C`, `+0x20`, `+0x18`), then one text.
  Type `1` (`MessageErase`, `0x486B80`) and type `3` (`StillMessage`,
  `0x486C50`) confirm the earlier readings.

### What stays open

- The fixed sequence of data-class lists that leads to the event records
  (`0x45CE5A` onward) is not decoded; the port scans for the first structurally
  complete page list instead (`SATD-srpgstudio-event-loader-sequence`).
- The wrapper interfaces of the other types in the `0x470DB0` table; only
  `MessageShow`'s `0x4E012C` was read (`SATD-srpgstudio-event-params`).
- The `0x300`-byte condition structure loaded by `0x48B1D0`, and the tail of
  `ChoiceShow`'s `load` (`SATD-srpgstudio-event-params`).
