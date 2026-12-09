# crysirror-pasture

Pasture: the private engine behind パスチャーソフト titles, and its first
title archive (`Prison` / `cabi`) for CrySirror.

**Onboarding mode: logic port.** Pasture ships no script or bytecode carrier:
a title is i386 code plus literals inside `game.exe`, so there is no VM to
adopt and no operation catalogue to enumerate. The implemented title archive's
logic is reimplemented in Rust here, against CrySirror's shared services. The
binary is not a NekoPack title (see
[`docs/native-api/pasture.md`](../../docs/native-api/pasture.md) §1).

## Boundary: engine format and title archive

| Layer | What it is | Where |
| --- | --- | --- |
| Engine (`pasture`) | PE32 i386 image, `.tad` picture containers, exe-embedded UTF-16LE text pool, the 261-word `system.dat`, the HLSL shader pair, `system/save.dat` record layout | recognised from the folder structure; shared by the engine's titles |
| Title archive (`prison-i386-2026-06`) | The `Prison` build's RVA tables, day/economy/trust/outbreak rules, save slot layout, HUD line and audio trigger schedule | the only implemented archive; everything under `rules`, `save`, `story`, `render` and `audio_sites` |

Only one title archive exists, so `Config::validate` accepts one ABI profile and
the executable digest selects that archive at boot. A build outside
[`text::TITLE_ARCHIVES`](src/text.rs) is refused by name with every implemented
archive listed: the port never runs another title under these RVA tables.

Second-hand evidence for the shared engine (⚠️ forum posts, not re-measured
here): other パスチャーソフト titles ship the same `system.dat` (Sodom-R) and
`.tad` (Cyborpunk Crisis) files, and the circle's catalogue is about 41 titles.
No second title was analysed, so the format layer is what those posts support;
this crate's rules and tables remain one archive's.

The porting inventory is [`rules::BEHAVIOURS`](src/rules.rs): one row per
behaviour group of the reference's §4 tables, each with its first RVA and either
an implementation or a named `Open` failure. A row that is not implemented fails
with its name and RVA; nothing is skipped silently.

## Entry

```sh
./target/release/crysirror play "/path/to/cabi-被隔离的人们"
```

Launch detection reads the folder only:

| Gate | Value |
| --- | --- |
| Structural fingerprint (engine) | `system/system.dat` ∧ `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ `game.exe` ∧ no archive container |
| Title archive (digest) | SHA-256 of `game.exe` = `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67` → `prison-i386-2026-06` |
| Fingerprint matched, archive not | `unsupported Pasture title archive <digest>` with the implemented archives listed |

The structure is the engine's identity; the digest is the title selector. The
reference build has no `VS_VERSIONINFO` and no export directory to key on, and
every RVA table in this crate belongs to one archive.

## Profile

| Profile | Binary | Architecture | Boundary |
| --- | --- | --- | --- |
| `pasture-i386-2026-06` (engine ABI); title archive `prison-i386-2026-06` | `game.exe` 926,720 B, SHA-256 above, PDB `Prison.pdb` | PE32 i386, image base `0x400000` | Native logic ported to Rust; window, clock, devices and output owned by the CrySirror host |

`Config::validate` refuses any profile other than the ABI profile, because the
title archive is selected from the executable, not configured. A second build is
a second set of RVA tables and a new archive, not an option.

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `game.exe` (read only, hashed and scanned), `pic/**/*.tad`, `sound/{bgm,se,voice}/*.wav`, `system/system.dat`, `Shaders/*.hlsl` | read-only |
| `Mount::Save` (client namespace) | `prison_NNN.sav` per numbered slot, `prison_autosave.sav` | writable, one atomic blob per write |

The installation directory is never written. The text pool is not extracted to
disk: it is rebuilt in memory from the user's own executable at boot. The
`prison_` save names are the title archive's namespace and stay unchanged, so
saves written by the implemented archive keep loading.

## Writable namespace

`HostServices::storage(ClientId)` plus `write_atomic` on `Mount::Save`
(`crysirror-core::service`). A [`SaveBlob`](src/save.rs) is one atomic write:
magic, schema, the 1,044-byte `system.dat` blob and the port section. A partial
or foreign blob fails before any live state is replaced.

The original `system.dat` (`fread(..., 0x414, ...)` @ `0x40f1b`) is imported and
exported byte-for-byte. An original `save.dat` is imported by
`save::import_original` as its native image: 21 records of `0xC18` bytes
(`0xFDF8 = 21 x 0xC18` @ `0x40f56`, base VA `0xc4beca8`), one `write_atomic`
blob in the client Save namespace, never the installation. The spans the
archive fixes are named in `save::SLOT_SPANS`/`save::RECORD_SPANS` (day at
`+8`, 13 records at `+0x2f4`, onset/cooldown/trust words); every other span is
carried verbatim and stays the named `Open` of [`SATD.md`](SATD.md). Mapping
those bytes into the port's `GameState` is the residual scope.

## Encoding policy

- The text pool is UTF-16LE inside `game.exe`; the port reads it as UTF-16LE and
  addresses segments by RVA, never by an extracted id table.
- `wsprintfW` conversions are the pool's own set: `%d`, `%s`, `%%`.
- Native path literals use `\`; they are translated to `/` only when building a
  `VfsPath`. No code-page conversion happens anywhere: the program is a wide-char
  build and the port carries no Shift-JIS/GBK decoder.

## Limits

- Zero behavioural evidence from the original program: `game.exe` is never
  executed, and nothing here is a screen or audio observation.
- One title archive only. The engine's other titles share the format layer, not
  the RVA tables, rules or save layout; they need their own archive.
- The session starts on the native screen mode `0xc4bc2ec`: boot (0) switches
  to the title (1) on its terminal store, the title draws `pic\title.tad`
  segments 0/1, the five label segments 3–7 and, under the selected label, the
  segment-2 highlight ribbon (`push 2` at `0x4458a`, `882..1172 x 241..267`;
  the labels keep their own `902..1152 x 208..268` quad), and the game (2)
  draws the `DAY   %d` HUD. The title menu maps hits at `x in [902,1152]` and
  `y` within `+/-30` of `238 + 85i`; item 0 starts or resumes, item 1 opens the
  DATA list, item 3 opens the settings screen (menu state 4, `0x444095`) and
  item 4 halts the session. Item 2 (gallery) is a named `Open` failure: the
  screen is not recovered. The menu labels
  are bar textures (no text is stored), the `V1.01` version text is not drawn
  (its literal+colour text family is not one of the ported `wsprintfW` sites),
  and arrow keys have no native poll site, so the port binds the delivery
  frame's D-pad to the same selection word (`input::DELIVERY_KEYS`,
  `title::TitleScreen::navigate`). The new-game start is day = 1 (`0x4084c6`)
  and week = 1 (`0x4084e4`);
  "continue" resumes the autosave record when its day word is non-zero, the
  branch declaration the design's §08.14 item 6 requires.
- The DATA screen is one screen object shared by both entries
  (`0xc4bde84`): the title's item 1 opens it in the load direction
  (`0xc4bde84 = 1`, `0x44400e`) and the game's command-bar item 4 in the save
  direction (`0x42a2c2`), storing game screen state `0x14` (`0x42b2b8` region).
  It reads the 21 `0xC18` records' day word and their `DATA  %d`
  (`-AUTOSAVE-` on record 0, `0x424b95`) labels; the viewport is five rows
  (`0x423b12`) over the recovered row bands (`y = 193 + 80i +/- 40`,
  `x in [204,1076]`), the top row clamps to `0..16`, and the wheel, the
  scrollbar (`[1097,1131] x [132,580]`, step `448/17`) and its two arrows step
  the viewport. A row click enables the action bar (save is offered only on
  the game side and never on the autosave row; load and the delete strip work
  in both directions, `0x423ad0`), and every commit runs through a two-button
  confirmation (states 4 save / 5 overwrite / 6 load / 7 delete, `0x423e31`):
  save writes one slot and stores the record index in `system.dat[0]`
  (`0x430a90`, word store `0x430b07`), load copies the record back over the
  live block (controller target 2, `0x40856a`) and drops the presented script
  page (a record does not carry one), delete clears the slot and stores `-1`
  when the deleted record was the tracked one (`0x430b60`, `0x4310be`). All
  writes stay on `Mount::Save`. Still `Open` or deferred: the screen's own
  container art (`pic\menu\{sys,ward,item}.tad`), the two unnamed record
  fields (`+0` `%d` at x 225 and `+0x18` `%d%%` at x 370, not interpreted).
- The settings screen (`0x42ec50` update, `0x42f7a0` draw; `crate::settings`)
  edits the five `system.dat` words the body owns: the two-state radio word at
  slot 1 (`0xc4ceaa4`) and the three volume words at slots 2–4
  (`0xc4ceaa8`, 0..=100, reset 80). The volumes apply as shared-mixer gains
  (`value / 100` on the bgm/se/voice channels) and each control replays its
  measured `se`/voice site. A confirmed in-game return carries the
  controller's destination 0 to `Screens::enter_title` — the native
  return-to-title path (`0x40818f`–`0x408206`); the native black fade around
  that switch is the deferred transition render (known difference). The
  native writes the 1,044-byte blob back to `system\system.dat`; the port
  keeps the words in the live table (snapshots carry it) and never writes the
  asset mount — a recorded difference. The screen's container art
  (`pic\menu\{sys,item,map}.tad`) is not drawn; only the three value texts sit
  at their measured boxes (`(836, row - 20, 200, 40)`, 24 px).
- The game command bar (`0x42a0d0` update, `0x42bf10` draw; `pic\menu\map.tad`
  at RVA `0x76398`) has the six measured slots
  (`x in [1168,1246]`, `y = 135 + 82i +/- 39`, hover word `0xc4bdf88`
  1-based): the hovered slot draws highlight segment 6 and the icons are
  segments `7 + i`. Slot 0 opens the commission board (game screen state 4,
  entry `0x42a19f`; `crate::game::CommissionScreen`): the four 16-byte records
  at `0xc4bcef0`, the `x 962..1052 / y = 193 + 81i +/- 21` hit strip, the close
  box and the right-press close, the per-frame day-expiry shift at `0x426e19`,
  and the recovered draws (title, empty marker, row label/DAY/fee/execute,
  hover segments 6/7). The record writer is not located, so a fresh board is
  empty; the id→action table (1..5 person assignment, 6 skills page, 7
  page/state) stays a named `Open` at the adapter because those screens are
  not recovered. Slot 2 opens the network hub (state 6, `crate::game::
  NetworkScreen`): the eight unlock words at `0xc4bc3cc`, the five service
  labels at `0x4a2dc0`, the two in-game cell boxes gated on the page word
  `0xc4bdf6c`, and the recovered page-0 draws; the sub-pages stay `Open`.
  Slot 3 opens the skills page (state 7, `crate::game::SkillsScreen`): the
  nine static rows of `0x47bfa8`, the icon strip, the learned seam and the
  draws; the purchase path stays `Open`. Slot 4 opens the DATA screen in the
  save direction; slot 5 opens the settings screen (the sixth
  arm after the SIX-slot loop, `cmp [esi+0x30],6` @ `0x42a340`, store
  `0x42a3aa`; 08.19 corrects the earlier "no dispatch" reading of `0x42a286`,
  which is slot 4's own arm).
  Deferred art variants without a
  behaviour of their own: the hovered icon's segment `13 + i` (`0x42c27d`),
  the per-slot alert badge segment `0x2b` (`0x42c3b4`) and the hovered
  tooltip from the label table (`0x4a348c`). The design prose's `115`/`573`
  and close-button `132` do not match their own cited constants; the port
  follows the measured constants `135` (`0x476c74`), `563` (`0x476ecc`) and
  `140` (`0x476c80`).
- The new-game start loads the intro **script page** from the user's own
  `game.exe` `.data`: 24-byte records at VA `0x488a78` whose kind word is 0
  (text line), 1 (scene command) or `0x16` (page boundary), with the voice
  word at `+0x0C` and the text pointer at `+0x14` resolving into the rebuilt
  pool. The page presents its two measured lines whole; the native typewriter
  (one revealed unit per tick at `0x38f07`, Ctrl completing it) is a recorded
  known difference of the port. A left click (the native `0x4a3ff1` press
  byte) advances one line, and the line draws as the native pair: the black
  pass at box `(122,544,1080,40)` first, the white pass at box
  `(120,542,1080,40)` second, `SimHei` at 28 px.
- `Open` rows, each failing by name and RVA: `dialogue-sequencing` (the
  remaining keys of the page scheduler `0x315a0`; the measured first-scene
  rows are implemented — `0x488a78` plays se 7 and ends the scene, `0x488ad8`
  loads `0x488ec8`, `0x488ec8` stores transition `0x10` — and an unlisted page
  base fails with its page base and boundary record), `examination-flow`
  (recorded in [`SATD.md`](SATD.md)), and the per-record update at `0x29480`.
  The imported `save.dat` keeps its unnamed spans as the named `Open` of
  `SATD-pasture-save-import`; they are not mapped into `GameState`.
- The day path (`0x27b17`) and its guarded autosave are exposed as
  `PastureVm::begin_day`; its native caller sits inside the unrecovered screen
  flow, so the port does not invent a timer or an input binding for it.
- The HUD box (origin, 24 px face, wrap width) is a declared port decision: the
  native window layout is the `fixed-width-wrapping` row and is not measured.
- Delivery bridge (port decision, 08.16): the native command bar only draws
  while its gate word is 1 and the script state is 0 (`0xc4bdf78 == 1`,
  `0x42e230`; `0xc4bdf58 == 0`, `0x42e23d`/`0x42e244`), but the intro page's
  boundary hands the rest of the prologue to the unrecovered
  `dialogue-sequencing` stream, so the save step's target would be
  unreachable. The port draws the bar on every game frame (HUD, dialogue
  line, then the bar) and routes its input before the dialogue advance, so a
  click that hits the bar or the DATA screen does not consume a script line.
  The gate returns when `dialogue-sequencing` lands; the bridge is then
  deleted.
- Quick save/load: the program binds no such keys — its window procedure polls
  only the three modifiers (`0x444a1a`–`0x444b9d`) and the three mouse buttons
  (`0x425bc1`/`0x425bf9`/`0x425c2a`), and no other key-state source is
  imported. The port invents no F5/F9 binding; the delivery table's
  `quicksave`/`quickload` steps are mapped onto the DATA screen's save and
  load confirmations and are recorded as such there.
- The `sound\{bgm,se,voice}` trigger sites are inline in the unrecovered logic.
  All 186 loader calls are registered ([`audio::TRIGGERS`](src/audio_sites.rs))
  and 176 of them resolve a file number statically; the 10 whose id is computed
  at run time stay `Open` with their RVA. The three channel groups are declared
  at boot and start silent, and no gameplay scene calls
  [`audio::trigger`](src/audio.rs) yet, so nothing here claims a sound of the
  original program was heard.
- Original-save compatibility is limited to `system.dat`; no retail (unpatched)
  layout was inspected.

## Platform matrix

| Target | State | Evidence class |
| --- | --- | --- |
| Desktop (macOS, Windows, Linux; wgpu + winit) | built and unit-tested; no original-program comparison | compilation + synthetic fixtures only |
| Switch (deko3d/NVN) and PS Vita (GXM) | shared render/audio path only; this adapter adds no platform code | not built for this change |

The adapter owns no window, no device, no pixel decoder, no audio decoder and no
shader: composition, text shaping and mixing come from `crysirror-scene`,
`crysirror-wgpu`, `crysirror-text` and `crysirror-audio`.
