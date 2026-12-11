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

## Rewritten title scene

Since 02.10g/h (design §02.10.8) the four `0x37` engine-entry bodies hand off
to an adapter-owned scene manager, keyed by the staged name operand (command
28, 0x40E489, reads `arg1`; 0x44AA64 only advances the pc). The `title`
handoff shows the
**rewritten title scene — not a restoration** ([`title_scene`](src/title_scene.rs)): the
six readable `Graphics.bsa` `system/title/title_menu_*.bsg` entries name the
items, the captions are the adapter's own string table (开始/读取/设置/博物馆/
开场/退出), the background decodes from `system/title/title_base.bsg` and draws
through the shared `Visual::Sprite`, and the title confirm resumes the script at the title
handoff's recorded continuation (the `opening` body). `opening` is a named skip
that continues at its own continuation; `staffroll`/`map_main` stay named `Open`
(`SATD-bishop-entry-rewrite`, `SATD-bishop-title-scene`). The layout, order,
wording, input and behaviour are the rewrite's own; nothing here reconstructs
the retail title UI.

## Rewritten game-scene execution

Since 02.10.9 (design §02.10.9) the Game scene runs the runtime operator
semantics (`Machine::begin_game_execution`, turned on by
`SceneManager::start_game` and the declared text start):
**rewritten game-scene execution — not a restoration**. The 2026-12-09 runtime
dump recovered the interpreter (design §02.10.9.6: `CScript::Fetch` VA
0x44A090, opcode table 0x44AB14): `0x1B`/`0x1C` step their script variable by
±1 and mirror it into the three-dword temp file; the comparison forms
(`0x0C`–`0x11`) read `>` `<` `>=` `<=` `!=` `==` from the handler's setcc
bodies; the arithmetic/logic family (`0x13`–`0x19`/`0x3A`–`0x3C`) computes
into `temp[destTemp]`; `0x1A`/`0x3D` are neg/not; `0x05`/`0x06` branch on
`temp[0]`; and `0x12` source kind 5 reads the temp file. Since the
2026-12-10 batch the select family also runs: `0x33` stages one option and
`0x34` surfaces the menu and waits, the pick is written through the
container's API-variable alias table (id 1000 → `#select_type` in the
sample), and the script-variable file starts from the measured engine state
(cell 0 `#day` `-1`, every other cell `0`), so a variable the program never
writes reads as `0` (`SATD-bishop-select-family`,
`SATD-bishop-variable-init`). Each executed definition notes its site once
(`diagnostics.game_execution_notes`). The compact commands stay recorded
no-ops (the runtime command table is recovered only at the opcode→vtable
level), and every form outside the table keeps its named stop; so do unset
temp cells, null variables a restored session carries, and the native `idiv`
fault cases (`SATD-bishop-game-execution`).

Read-only retail evidence (`BISHOP_CENSUS_GAME`, re-run 2026-12-10): the flow
from `prologue` crosses `main` → `morning` → `L07_001`'s seven lines →
`L02_000`'s first line (one scene crossing, 8 lines, 441 notes), and the
6,000-step continuation reaches no named stop — the 2026-12-09 stop at
`#idea` unset (pc 0x1b05) disappeared with the measured variable-file start
(`#idea = 0 > 0` now evaluates). The seven `L07_001` lines still lead into
the next story segment, so the rewrite's execution face is pinned by the
`bishop_game_execution_*` tests and the gated
`bishop_retail_game_flow_crosses_a_scene`; the retail scene selection itself
is still not reconstructed.

## Rewritten save

Since 02.10.10 (design §02.10.10) the save face is the adapter's own:
**rewritten save — not a restoration**. The native container's body layout is
still unread (`SATD-bishop-save-body`), so a session is saved as a schema-1
`SessionSnapshot` under `bishop/rewrite/no000`..`no026` on the client Save
mount — the script-variable table, argument/engine registers, return stack,
the temp[0] condition predicate, Game-scene switch, started-text flag, displayed
line and wait flag, pc, current label, scene and title cursor. The envelope is
`magic "BSXSAVE1" | schema | payload length | FNV-1a checksum | JSON payload`;
reads validate every field before touching the session, and writes use
`ClientStorage::write_atomic` (temporary file, fsync, rename). Corrupt, absent
and wrong-schema slots fail by name (`SATD-bishop-save`) and leave the session
untouched.

The title 读取 item is implemented: it lists the first slot, a second confirm
restores the snapshot into the Game scene and removes the title layers, and a
missing save is a named diagnostic. The script surface is `boot.lua`'s own
`StoreCommonData`/`RestoreCommonData` helpers: `OutputData`/`InputData` record
one request and the adapter applies it at the tick boundary (slot = the helper's
`_out`/`_in`, integer or decimal string; the data table is not interpreted).
`VmAdapter::snapshot`/`restore` still refuse — a rewritten save is not a Lua VM
image (`SATD-bishop-snapshot`). `export_original_save`/`import_original_save`
still refuse the **native** container.

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `data/*.bsa` (opened by the shared `bishop/bsa` index reader), `data/bsxx.dat`, `data/embed.bsa`, `bsxx.ini`, `bsxx.cfg` | read-only |
| `Mount::Save` (client namespace) | native `save/common.dat`, `save/no000`..`no026` (kept opaque); rewritten `bishop/rewrite/no000`..`no026` | writable, one atomic blob per write |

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

The rewritten save writes only `bishop/rewrite/no###`; the native
`save/no###` files are never touched. The **native** original container has no
recovered body layout, so `export_original_save`/`import_original_save` still
refuse by name (`SATD-bishop-save-body`) rather than writing a guessed
container. `snapshot`/`restore` refuse one level up — the shared Lua VM exposes
no state serialisation (`SATD-bishop-snapshot`); the rewritten save is not a VM
snapshot.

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

- **The retail boot runs on rewritten units.** The six `LoadExScript` unit
  bodies are in no shipped `data/` file, so the crate serves its own rewritten
  bodies ([`units`](src/units)); the retail boot chain then reaches the title
  handoff (`bishop_rewritten_units_reach_title_frame`). These units are the
  adapter's rewrite, not the engine's scripts, and nothing here is a playable
  title.
- **The native denominator is static.** 638 native targets: 580 distinct `op
  0x60` immediate targets, 53 variable-operand records and 5 named host
  entries. 3 are `Handled` (byte-verified complete contracts), 635 are `Open`
  under ten SATD keys, none is `Partial`. The table comes from the unpacked
  image; the copy's licence self-check stops the emulated runtime before it
  reaches the `.bsa`/Lua stage, so no row is claimed from a run.
- **Native targets are unbound.** A BSXScript record decodes its form and runs
  its frozen effect (the 102-value catalogue) or fails with its program
  counter; the two native-call forms materialise their target and route it
  through `call_native`, whose every census row is still `Open`, so the call
  fails with the row id and its SATD key (`SATD-bishop-native-calls`).
- **Layout panels are parsed, not published.** `.layout` documents and
  `*_anim_sc.txt` playlists are read into typed geometry and a shared
  `FrameSequenceClock`; turning a button into a layer needs the decoded `.bsg`
  extent, which arrives only when the graphics volumes are mounted
  (`SATD-bishop-layout`).
- **The game text starts by declaration.** `0x1D` display messages execute —
  variant, message-pool index and speaker index are measured, and the line is
  the container's own UTF-16LE text (`bishop:bsxx.dat#msg:<index>`) published
  through the shared text surface while the machine waits for input. Under the
  Game-scene execution policy the retail flow out of `prologue` reaches
  `L07_001`'s seven lines and crosses into `L02_000` (2026-12-09 gate, §02.10.9.6
  semantics); outside
  the policy the Game scene's first line is a declared start at the program's
  first `0x1D` site (retail `#msg:0`) (`SATD-bishop-game-scene`).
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

No cell is `behavior observed`: the retail runs are the read-only census
(`examples/bishop_census.rs`) and the read-only script-flow gate
(`bishop_retail_game_flow_crosses_a_scene`), both against an installed copy and
neither a host/window run. Behaviour, when it exists, belongs in
`docs/validation/bishop.md` with its command and date.

The adapter owns no window, device, pixel decoder, PCM decoder, shader or clock:
archives mount through `crysirror_resource`, `boot.lua` runs on
`crysirror-lua`, `.bsg`/`.gsa` frames decode through `crysirror-image`,
animation steps on `crysirror_scene::animation::FrameSequenceClock`, and text,
audio and video come from `crysirror-text`, `crysirror-audio` and
`crysirror-video`. No pixel or PCM decoder exists in this crate.
