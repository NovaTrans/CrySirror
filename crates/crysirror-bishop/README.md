# crysirror-bishop

Bishop / `BSXX` engine surface for CrySirror.

Mode: `adopt`. The crate implements the engine's own semantics — archive index,
image decode, Lua start-up, native dispatch policy, save envelope — over
CrySirror's shared capabilities. It carries no second interpreter, renderer,
mixer, window or event loop.

Reference: [`docs/native-api/bishop.md`](../../docs/native-api/bishop.md)
(ABI, execution order, denominator, dynamic dispatch, evidence).
Behaviour evidence: [`docs/validation/bishop.md`](../../docs/validation/bishop.md).

## Profile

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `bishop-bsa-v3` | header `BSArc` + `c` @4, version i16 @8 = 3, index at the tail with 12-byte entries and a NUL-terminated name area | all 15 sample `data/*.bsa` | read path implemented |
| `bishop-bsa-v1` | version 1, 0x28-byte entries with fixed 0x20-byte names (GARbro `ArcBSA.cs`) | no retail archive | read path implemented, never reached |
| `bishop-bsx-3.3` | header `BSXScript 3.3\0`, payload at the declared offset | `data/bsxx.dat`, 4,573,162 B | container opens; instruction effects `Open` |
| `bishop-packed` | six all-zero section names with `0xE0000040` characteristics, entry RVA inside `.data`, entropy 7.9949 | `kkmp.exe` / `kkmp.exe.org` | recognised; the engine registry is unreadable, so the denominator comes from the unpacked image (private analysis output) |
| `bishop-canvas-d3d9` | `Canvas.dll` exports `InitDIB`/`Render`/`ResizeScreen`, delay-loads `d3d9.dll` | `data/Canvas.dll` | boundary recognised; the host owns the window and the GPU |

There is no per-title profile: `bsxx.ini` carries the title identity, and the
engine binary is title-independent. `Config::validate` therefore checks the
mount list and the canvas, not a title name.

## Entry

Launch detection reads the folder only, and never the executable name:

| Gate | Value |
| --- | --- |
| Layout | `bsxx.ini` ∧ `data/*.bsa` ∧ `data/embed.bsa` opens as `bishop/bsa` with a `boot.lua` entry |
| Container | `data/bsxx.dat` begins with `BSXScript 3.3\0` (`bootstrap::SCRIPT_SIGNATURE`) |
| Names | `bootstrap::BISHOP_SIGNATURES` = `bsxx.ini`, `data/embed.bsa`, `data/bsxx.dat` |

Boot order, as the engine performs it (`docs/native-api/bishop.md`
§Execution):

1. `data/embed.bsa` is mounted through the shared `FormatRegistry` and its one
   entry, `boot.lua`, runs on the shared `crysirror_lua` VM in `Dialect::Lua51`
   ([`vm::DIALECT`](src/vm.rs)).
2. `boot.lua` seeds `math.randomseed`, declares the key constants, `split` and
   the `CommonData`/`PrivateData` helpers, then asks for six `LoadExScript`
   units.
3. `data/bsxx.dat` supplies the scenario flow as `bishop-bsx-3.3` records.

Step 2 is where the retail boot stops: the six unit bodies are in no shipped
`data/` file, so `LoadExScript` fails with the unit's name
(`SATD-bishop-script-registry`) instead of returning nil. Step 3 decodes the
record form and refuses every effect it has not recovered
(`SATD-bishop-opcodes`, `SATD-bishop-native-calls`).

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `data/*.bsa` (opened by the shared `bishop/bsa` index reader), `data/bsxx.dat`, `data/embed.bsa`, `bsxx.ini`, `bsxx.cfg` | read-only |
| `Mount::Save` (client namespace) | `save/common.dat`, `save/no000`..`no026` | writable, one atomic blob per write |

The boot volume and the script pack are read as whole files (1,274 B and
4.6 MB); the fifteen retail archives are never read whole — an index is three
bounded reads (header, entry array, name area) and the payload is a subrange.
The installation directory is never written and no other mount is a
destination.

## Writable namespace

`HostServices::storage(ClientId)` plus `write_atomic` on `Mount::Save`
(`crysirror-core::service`), through [`save`](src/save.rs). A native save file is
a 32-byte ASCII-hex title prefix plus an opaque body; the body's field layout is
not established, so it is carried byte for byte and a field-level read fails by
name (`SATD-bishop-save-body`).

Nothing is written today: `OutputData`/`InputData` have no recovered contract,
so `export_original_save`/`import_original_save` refuse by name
(`SATD-bishop-save`) rather than writing a guessed container.
`snapshot`/`restore` refuse for the same reason one level up — the shared Lua VM
exposes no state serialisation (`SATD-bishop-snapshot`).

## Encoding policy

Per resource, byte-verified; there is no global encoding:

| Resource | Encoding |
| --- | --- |
| `bsxx.ini` | UTF-16LE (`INGK2DL@BISHOP` plus the title strings) |
| `bsxx.cfg`, `map/date/*.txt` | CP932 (the CP932-only `対応表.txt` name is the witness) |
| `boot.lua`, `*.layout`, `*_anim_sc.txt` | UTF-8 |
| BSA entry names | CP932 |
| `data/bsxx.dat` names and text | UTF-16LE inside the container |

The adapter decodes a name only where it must (`archive` entry names); layout
and animation text is parsed as UTF-8 and refused otherwise, and no Shift-JIS
fallback exists. Message text stays bytes until the shared text service shapes
it.

## Limits and remaining gaps

- **The retail boot stalls.** `LoadExScript` has no readable unit bodies in the
  shipped `data/`, so a session reaches the sixth-listed request and fails with
  its name. Nothing here is a playable title.
- **The native denominator is static.** 638 native targets: 580 distinct `op
  0x60` immediate targets, 53 variable-operand records and 5 named host
  entries. 3 are `Handled` (byte-verified complete contracts), 635 are `Open`
  under ten SATD keys, none is `Partial`. The table comes from the unpacked
  image; the copy's licence self-check stops the emulated runtime before it
  reaches the `.bsa`/Lua stage, so no row is claimed from a run.
- **Instruction effects are not decoded.** A BSXScript record decodes its form
  and fails with its program counter; the two native-call forms also name their
  target. `call_native` has no production caller until the record machine
  consumes it (`SATD-bishop-dispatch-seam`).
- **Layout panels are parsed, not published.** `.layout` documents and
  `*_anim_sc.txt` playlists are read into typed geometry and a shared
  `FrameSequenceClock`; turning a button into a layer needs the decoded `.bsg`
  extent, which arrives only when the graphics volumes are mounted
  (`SATD-bishop-layout`).
- **No behaviour over the retail copy.** No screen, frame or sound from the
  original program was observed. Anything a command has not produced is 未观察
  (not observed) in `docs/validation/bishop.md`; this README makes no behaviour
  claim of its own.
- The engine image is never executed, and the private unpacking output (image,
  OEP report, per-target tables) stays outside every repository.

## Platform matrix

States per cell: **not connected** (no host path), **source implemented** (code
exists in this crate), **release compiled** (`cargo test -p crysirror-bishop
--release` builds it), **behavior observed** (a run over the retail copy
produced it).

| Target | VM + dispatch | Shared image/layout | Host registration |
| --- | --- | --- | --- |
| Desktop (macOS, local toolchain) | release compiled | release compiled | source implemented |
| Desktop (Windows) | release compiled | release compiled | source implemented |
| Desktop (Linux) | release compiled | release compiled | source implemented |
| PS Vita | not connected | not connected | not connected |
| Switch | not connected | not connected | not connected |
| Headless replay | release compiled | release compiled | not connected |

No cell is `behavior observed`: the only retail run is the read-only census
(`examples/bishop_census.rs`), which exercises the crate's public surface
against an installed copy and is not gameplay. Behaviour, when it exists,
belongs in `docs/validation/bishop.md` with its command and date.

The adapter owns no window, device, pixel decoder, PCM decoder, shader or clock:
archives mount through `crysirror_resource`, `boot.lua` runs on
`crysirror-lua`, `.bsg`/`.gsa` frames decode through `crysirror-image`,
animation steps on `crysirror_scene::animation::FrameSequenceClock`, and text,
audio and video come from `crysirror-text`, `crysirror-audio` and
`crysirror-video`. No pixel or PCM decoder exists in this crate.
