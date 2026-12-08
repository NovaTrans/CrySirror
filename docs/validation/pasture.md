# Pasture validation

Three evidence classes stay separate below: what the port implements at source
level, what was compiled and tested, and what was observed as behaviour. The
original program is never executed in any of them.

## 实现

2026-12-07 — dialogue-sequencing page scheduler (08.18b).

- `story::PageScheduler` implements the measured first-scene rows of the page
  scheduler `0x315a0` and the presentation cursor (page base, line index,
  boundary advance; the native revealed count is the whole line because the
  typewriter is not ported). Dispatch key = the current page base
  (`[obj+0x0c]`), never the record behind the boundary:
  `0x488a78` -> `SceneEnd` (se site `0x315e9` = `sound\se\7.wav`, transition
  word 1, overlay 440.0/510.0 scale 1.0), `0x488ad8` -> `NextPage(0x488ec8)`
  (the `0x431120` load, then screen state 0 and hover 0), `0x488ec8` ->
  `EffectOnly` (transition `0x10`, overlay 1207.0/299.0 scale 1.0). An
  unlisted base fails as the named `Open` `dialogue-sequencing` with the page
  base and the boundary record.
- `Story::advance_line` dispatches at the boundary: a loaded page is reopened
  from the same `game.exe` bytes and presents its first line; a scene-end or
  effect-only row closes the page. The adapter applies a recorded effect after
  the tick through `HostServices` (plays the se site on the shared mixer,
  stores map screen state and clears the hover). The line and speaker name
  draw through the native body `0x1ed90` (line boxes 122/544 and 120/542, name
  boxes 230/670 and 232/672); a one-unit name or line outside the pool is read
  in place with the same repertoire predicate.
- Input: the confirm mask mirrors `0x38f47` (left press byte `0x4a3ff1` or
  Ctrl key-up bytes `0x4a3d8a/8b`); whole-line presentation makes the Ctrl
  release a plain confirm. The command bar uses the native gate
  `0xc4bdf78 == 1 ∧ 0xc4bdf58 == 0`; the 08.16 delivery bridge stays while a
  scripted page waits (README known difference).
- Behaviour row erratum: `dialogue-sequencing` now anchors at `0x315a0` (the
  scheduler) instead of the `0x42c9f` probe text-density anchor, and §4.3 of
  the native reference follows.
- Deferred/`Open`: the remaining ≈200 scheduler keys, transition rendering,
  the kind 2/`0x0c`/`0x0d` argument meanings, and how the prologue's
  `0x488ad8` load is reached from the intro row.

2026-12-07 — in-game save/load screen (08.16).

- `game` is new: the six-slot command bar (`0x42a0d0` update, `0x42bf10`
  draw, `pic\menu\map.tad` at RVA `0x76398`). Hits are
  `x in [1168,1246]` and `y = 135 + 82i +/- 39`; a hit stores the 1-based
  hover word (`0x42a152`); the hovered slot draws highlight segment 6 and the
  icons are segments `7 + i`. Slot 4 stores game screen state `0x14`
  (`0x42a2b8`) and opens the DATA screen in the save direction; slots 0–3
  store states 4–7 whose screens are unrecovered and fail by name; slot 5 has
  no dispatch. `GameScreen` carries the state word (`0`, `0x14`, `0x15`).
- `title::DataScreen` upgrades the 08.14 slot list into the shared screen
  object (`0xc4bde84`): direction 0/1, five-row viewport over
  `y = 193 + 80i +/- 40`, top `0..16`, wheel, scrollbar `[1097,1131] x
  [132,580]` at `448/17` per step, its two arrows, the delete strip
  `[1043,1077]` on occupied rows, row actions (save only on the game side and
  never on the autosave row; load and delete direction-independent), the
  two-button confirmations (states 4/5/6/7) and the close button
  `[1029,1067] x [102,140]`. The label-table texts are referenced by pool id
  (`0x4a2eac`), never embedded; rows draw through the measured DATA text
  boxes and `NativeDraw::DataText`.
- `save` adds the native metadata semantics: `record_last_slot` stores the
  written record index in `system.dat[0]` (`0x430b07`), `release_last_slot`
  and `clear_slot` store `-1` when the deleted record is the tracked one
  (`0x4310be`; a missing file counts as an already empty record),
  `load_slot` copies a record back over the live rules block
  (`0x40856a`/`0x4085bc`) and returns the table it carries.
- `adapter::step_inner` routes the game's command bar and the DATA screen
  before the dialogue advance, so a left press that hits their rectangles does
  not consume a script line; the DATA confirmation outcomes run the native
  write/load/delete arms against `Mount::Save` only.
- Delivery bridge recorded in the crate README: the native bar gates
  (`0xc4bdf78 == 1`, script state 0 at `0x42e230`/`0x42e244`) are relaxed so
  the save step is reachable after the intro's first line; the bridge goes
  when `dialogue-sequencing` lands. No F5/F9 exists natively and none was
  invented; the delivery steps' `quicksave`/`quickload` map onto the DATA
  screen's save and load confirmations.
- Deferred/`Open`: the screen's sys/ward/item container art, the two unnamed
  record fields (`+0` `%d`, `+0x18` `%d%%`), the hovered-icon segment
  `13 + i`, the alert badge `0x2b`, the hover tooltip table `0x4a348c`, and
  the settings screen (state `0x15`). Design prose `115`/`573`/close `132`
  contradict their own cited constants; the port uses the measured
  `135`/`563`/`140`.

2026-12-06 — engine-level refactor (08.13).

- The crate is `crates/crysirror-pasture` (engine id `pasture`, ABI profile
  `pasture-i386-2026-06`). `Prison` is the **title's** name: the PDB
  `Desktop\Prison\Release\Prison.pdb` is the title's own self-built project.
  The owner withdrew PR #35 on 2026-12-06 and directed the engine-level
  re-presentation; the shared-framework evidence (other パスチャーソフト titles
  shipping `system.dat`/`.tad`) is second-hand and marked ⚠️ in the native
  reference.
- `text::title_archive` is the selector: `text::TITLE_ARCHIVES` holds one
  archive (`prison-i386-2026-06` with the measured digest). The rules, save,
  HUD, story and audio code is unchanged; it is now documented as
  **title-archive scope**. The engine-level layer is the format reader
  (`.tad`, `system.dat`, the exe text pool, the HLSL pair) and the structural
  fingerprint in the detector.
- Launch detection recognises the engine from `system/system.dat` ∧
  `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ `game.exe` with no archive container, then
  asks the selector for a title archive. An unknown digest is refused by name
  with every implemented archive and its digest listed, at the plan and again at
  session boot; no RVA table is applied to it.
- Docs renamed and rescaled: `docs/native-api/pasture.md` gains the engine and
  title-archive sections, `docs/validation/pasture.md`,
  `docs/NATIVE_ADAPTERS.md`, the index row and the crate `README.md` follow.
- Rename surface: crate directory and package, module paths, `PastureVm`,
  `ENGINE_ID`, `examples/pasture_extract.rs`, `src/detect/pasture.rs` and the
  `SATD-pasture-*` ids. Kept by contract: the archive name
  `prison-i386-2026-06` (the title's), `PRISON_GAME_DIR` (documented tool
  variable), the `prison_*.sav`/`prison_save_dat.orig` save namespace, the
  `PRISONSV` snapshot magic, the `Prison.pdb` evidence and the frozen test names
  that carry the title's name.

2026-12-05 — the logic port and its composition root.

- `crates/crysirror-pasture` implements the recovered logic: `image` (`.tad`
  containers over the shared PNG decoder), `text` (the UTF-16LE pool rebuilt from
  the user's executable), `data` (`system\system.dat`, 261 little-endian words),
  `save` (versioned blobs and the original-`system.dat` import), `input` (the
  `GetAsyncKeyState` poll inventory), `vm` (one admitted tick = one self-posted
  `WM_TIMER`, plus the machine snapshot), `render` (`.tad` sprites and fixed-width
  text through the shared scene commands), `audio` (the three channel groups),
  `rules` (batches A, B and C of the behaviour inventory) and `story` (pages,
  choice menus and the wait-for-input seam).
- `adapter` is the composition root: `PastureVm` (boot, tick, day path, snapshot
  and original-save entries), `Config::validate`, `Factory` and
  `register(&mut AdapterRegistry)`. `crysirror-launch` calls
  `crysirror_pasture::adapter::register` and `src/detect/pasture.rs::detect` gates
  the folder on the structural fingerprint (`system/system.dat` ∧
  `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ `game.exe` ∧ no archive container), then
  selects the title archive by the executable digest.
- Documented per `docs/native-api/pasture.md`, `crates/crysirror-pasture/README.md`
  and `crates/crysirror-pasture/SOURCE_NOTES.md`; the behaviour inventory of §4 is
  checked row by row against `rules::BEHAVIOURS` by `tests/readme.rs`.
- Rows that stay `Open` (each fails with its name and RVA): `dialogue-sequencing`,
  `examination-flow` (`SATD-pasture-examination-flow`) and the per-record update at
  `0x29480` (`OpenRecordHook`). The imported `save.dat` keeps its unnamed spans
  as the named `Open` of `SATD-pasture-save-import`.

2026-12-05 — audio trigger inventory (08.11).

- `audio_sites` holds the 186 direct `call`s into the WAV loader `0x6e60`: the
  `call` RVA, the caller it belongs to, the group its own path form proves and
  the class of its `%d` argument. 176 resolve to a file number; the other 10
  compute it at run time and stay `Open` with their RVA.
- `audio::trigger(site, looping, gain)` is the dispatch a scene calls: it
  resolves the row, decodes the named file through the shared decoder and
  submits one `Command::PlayAudio` on the group's channel. `audio::play` keeps
  answering the four probe labels the earlier leaf registered.
- The two §4.2 anchors the inventory refines are `audio-trigger-sites` (still
  `Open` as a behaviour row: 10 sites have no static file) and
  `riff-wav-playback` (unchanged). `adapter`'s diagnostics report
  `audio_trigger_sites` 186 and `audio_open_sites` 10 from the table itself.

2026-12-06 — original `save.dat` import (08.12).

- `save::import_original` validates the only structural fact the file carries
  (65,016 B = 21 × `0xC18`, `fread(..., 0xFDF8, ...)` @ `0x40f56`, base VA
  `0xc4beca8`) and commits the image as one `write_atomic` blob on `Mount::Save`
  (`prison_save_dat.orig`); `save::read_original` returns it byte-for-byte. A
  length the archive does not have is an unknown version and fails before any
  write; the installation directory is never a destination.
- Static layout, from `game.exe` `9c5f86d6…4bd5da67` (read-only, never
  executed): the save path copies the live block at `0xc4bc318` into record `n`
  (`imul ...,0xC18` `0x30ab0`, `rep movsd` `0x30ac9`) and dumps the whole array
  (`fwrite` `0x30ae6`, `0x310b1`); a load copies a record back (`0x85bc`–`0x85d7`).
  The profile fixes the day word at `+8` (`0x27b1b`), the 13 patient records at
  `+0x2f4`, and in a record the onset word (`+0`, `0x47a8e`/`0x47ade`), the
  cooldown (`+0x24`, `0x27cdd`) and the trust word (`+0x78`, `0x28984`).
- `save::SLOT_SPANS`/`RECORD_SPANS` name those anchors and keep every other
  span as a named `Open` (`SATD-pasture-save-import`). The `VmAdapter`
  original-save entry stays `system.dat`-only because it carries no host; the
  `save.dat` path needs `HostServices::storage`.

## 编译

2026-12-06 — local, Apple silicon (macOS), `cargo` release profile,
`RUSTC` from `rust-toolchain.toml`; the table records the 08.13 rerun.

| Command | Result |
| --- | --- |
| `cargo test -p crysirror-pasture --release --test adapter` | 5 passed (`test_register_adds_prison_factory_to_registry`, `test_detect_rejects_foreign_build_digest`, `test_factory_recreates_equivalent_vm`; 08.13 adds `pasture_structural_fingerprint_selects_engine` and `pasture_unknown_title_digest_is_refused_by_name`) |
| `cargo test -p crysirror-pasture --release --test audio` | 6 passed, 1 ignored (08.11: adds `prison_audio_trigger_sites_cover_all_rvas` and `prison_audio_trigger_dispatch_by_scene`) |
| `cargo test -p crysirror-pasture --release --test readme` | 3 passed (`test_readme_records_logic_port_mode_and_profile`, `test_validation_doc_separates_evidence_classes`, `test_behaviour_inventory_covers_all_profile_rows`) |
| `cargo test -p crysirror-pasture --release --test save` | 10 passed (08.12: `prison_save_dat_import_roundtrips`, `prison_save_dat_rejects_foreign_length`, `prison_save_dat_unnamed_fields_stay_named_open`) |
| `cargo test -p crysirror-pasture --release` | 62 passed, 2 ignored (the `PRISON_GAME_DIR`-gated installation tests) across the library and the ten test binaries; 60 before 08.13 |
| `cargo check --release -p crysirror-launch` | `Finished`, so the registration and the detector link |
| `cargo run --release -p crysirror-pasture --example pasture_extract` | the census lines quoted in 行为 |

The tests use synthetic fixtures only. `tests/adapter.rs` builds a folder with
the Pasture structural fingerprint and a synthetic executable to check the title
selection and its refusal; no game file is copied into the repository.

2026-12-07 — 08.18b rerun, same host and profile:
`cargo test -p crysirror-pasture --release` → 87 passed, 2 ignored across the
library and twelve test binaries; `--test story` 16 passed (including the
three scheduler anchors and the `PRISON_GAME_DIR`-gated page tests), `--test
game` 8 passed. The new scheduler tests were repeated ten times (see 行为).

## 行为

2026-12-05 — `game.exe` 未执行: no debugger, tracer, emulator, screen capture or
audio capture was used, and no frame or sound of the original program was
observed. Everything below is either a read of the installation's bytes or a
synthetic-fixture result, and nothing here is a behaviour comparison with the
original.

Read-only census of the installed build, from
`PRISON_GAME_DIR=<install> cargo run --release -p crysirror-pasture --example pasture_extract`:

```
exe_sha256=9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67
segments=3642
kana_segments=226
format_s=21
format_d=11
pool_segments=3642
pool_chars=51997
tad_files=210
tad_segments=7727
system_slots=261
```

Those numbers re-confirm the three censuses of the reference: the executable
identity (§1), the 210 `.tad` containers with 7,727 PNG segments (§7), the
3,642-segment text pool with 51,997 characters (§8) and the 261-slot
`system.dat` (§9). The picture tree and the save blob were listed before and
after the run and were identical, so the tool wrote nothing to the installation.

The 08.16 save/load screen is likewise established only by fixtures: the
command-bar hit/hover/dispatch geometry, the shared DATA screen's viewport,
scroll stepping, confirmations and delete path, and the `system.dat[0]`
tracking word are pinned by `tests/game.rs` against synthetic containers and a
client Save double; no frame of the original screen was observed.

2026-12-07 — page scheduler (08.18b), synthetic fixtures and the read-only
`PRISON_GAME_DIR` byte gate; the original program was not executed:

- `pasture_scene_scheduler_runs_intro_boundary` pins the row table and the
  intro row: page `0x488a78` through its boundary dispatches `SceneEnd`, the
  effect (se site `0x315e9`, transition 1, overlay 440/510/1.0) is recorded
  once, the record behind the boundary reopens as its own page, and a
  one-unit run outside the pool reads in place.
- `pasture_scene_scheduler_loads_next_page` walks `0x488ad8` -> boundary ->
  `NextPage(0x488ec8)`: the loaded page is rebuilt from the same bytes, its
  first line and speaker present, the row's screen-state/hover stores are
  recorded, and the loaded page's own boundary reaches the effect-only row
  (transition `0x10`, overlay 1207/299/1.0) and closes the page.
- `pasture_scene_scheduler_unknown_page_fails_by_name` drives a base outside
  the rows (and the measured `0x488f58` key) into the named `Open`
  `dialogue-sequencing` carrying the page base, the boundary record and
  `0x315a0`; the presented line survives the failed dispatch and no effect is
  recorded.
- `pasture_command_bar_follows_native_gates` pins the draw gate
  (`0xc4bdf78 == 1 ∧ 0xc4bdf58 == 0`): boot/title draw no bar, game mode with
  script state 0 opens it, states 1–3 close it, and the load row's map
  screen-state store is the only measured one.
- Each new test ran ten times with the same result. Still not established: any
  original frame, the transition render itself and the remaining page chain.

Established by fixtures rather than observation: the `.tad` decode contract and
its three named failures, the pool scan, the `system.dat` round trip, one tick
per admitted frame, the sprite command batch, WAV playback through a shared
channel, the day path with its capped autosave, the economy, trust, outbreak,
roll, action and gallery rules, the story page/menu waits, and (08.13) the
engine/title split: `pasture_structural_fingerprint_selects_engine` shows each
structural fact is required for recognition while the synthetic digest only
reaches the title gate, and `pasture_unknown_title_digest_is_refused_by_name`
shows the boot refusal names the digest and lists `prison-i386-2026-06` with its
digest while submitting no frame. No second Pasture title was analysed, so
nothing here is evidence about one.

2026-12-05 — audio trigger inventory (08.11), static read only:

- 186 direct `call`s into the WAV loader `0x6e60`, in 42 callers, registered in
  `audio_sites::TRIGGERS` with the `call` RVA, the caller, the group the site's
  own path form proves and the class of its `%d` argument. 176 resolve a file
  number (172 `push imm32`, 4 pinned by a dominating `cmp`/guard pair); 10
  compute it at run time and stay `Open` (RVAs in §10 of the reference).
- The 176 derived numbers are checked against the user's own files, not against
  the table: the gated run over `PRISON_GAME_DIR` decodes all 674 installed
  `.wav` files and then requires `sound\<group>\<id>.wav` to exist for every
  dispatched row (`cargo test -p crysirror-pasture --release --test audio -- --ignored`,
  2026-12-05).
- Dispatch: `cargo test -p crysirror-pasture --release --test audio` (2026-12-05,
  6 passed, 1 ignored) drives a scripted scene through `audio::trigger` — bgm 9,
  se 1, voice 123, an se replacement and a bgm stop — reading the shared voice
  map back after every beat, and requires an `Open` site and an unknown RVA to
  fail with their RVA and submit nothing.
- Not established here: which screens fire which site (the callers are logic the
  port has not recovered), and which member of a roll-derived se range the
  original picks at a given moment (three `Open` sites roll their id). No sound
  of the original program was heard.

2026-12-06 — original `save.dat` import (08.12), synthetic fixture only:

- `prison_save_dat_import_roundtrips` builds 21 × `0xC18` synthetic records,
  imports them through `save::import_original` on the client Save mount and
  reads the same 65,016 bytes back through `save::read_original`; the test
  double records exactly one `write_atomic` on `Mount::Save` and no owner-level
  write, so a write that bypassed the client namespace would fail.
- `prison_save_dat_rejects_foreign_length` proves the failure is transactional:
  with one port slot and one accepted image already present, lengths
  `0`, `1`, `65,015`, `65,017` and `130,032` each fail with `save.dat`,
  `version`, `65016` and `0x40f56` in the message, and the two prior files are
  byte-identical afterwards. The bytes-only entry refuses a `save.dat`-shaped
  buffer and names `import_original` instead.
- `prison_save_dat_unnamed_fields_stay_named_open` tiles both layout tables
  over their blocks and requires every unproven span to start with `Open:` and
  carry `SATD-pasture-save-import`; a filled `Open` span survives the import
  verbatim. No real save file is used, and no game save data is stored in the
  repository.

2026-12-06 — title screen, menu and DATA list (08.14), synthetic fixtures only:

- `pasture_title_menu_hit_maps_five_items` pins the recovered geometry:
  `pic\title.tad` literal RVA `0x76348`, five bar segments 3–7, hit rectangle
  `x in [902,1152]` and `y` within `+/-30` of `238 + 85i`, the 1-based
  selection store, and the bar/selected-strip draw quads (`882..1172`; strip
  centre `254 + 85i`, 26 px tall).
  > 2026-12-08 勘误：该句把两矩形写成同一范围。原生命中/标签矩形为
  > `902..1152`（250×60），选中飘带矩形为 `882..1172`（290×26、段 2）；
  > 端口曾把飘带矩形错给标签导致整条遮挡，已按原生常量改正（提交
  > `58764d0b`，详见 `docs/native-api/pasture.md` §2.1）。历史段不改写。
- `pasture_title_frame_draws_native_segments` draws the title frame through
  `NativeDraw::Frame` over a synthetic 8-segment container rebuilt from a
  synthetic PE whose literal sits at RVA `0x76348`: background across the
  canvas, logo at its 338x106 quad, five bars, and the selected item's strip
  before its bar; each segment is published once and a redraw re-addresses the
  same resources.
- `pasture_title_start_reaches_begin_day` shows the boot→title terminal store,
  the start item's route, the new-game pair day = 1 (`0x4084c6`) /
  week = 1 (`0x4084e4`), and the day path (`begin_day`, `0x27b17`) advancing
  that state to day 2 while clearing the week word (`0x427b36`) and writing
  the autosave.
- `pasture_save_slot_list_roundtrips` reads the 21-row list over the client
  Save namespace: record 0 is the `DATA  0  -AUTOSAVE-` row, an empty record
  prints `-NO DATA-` and is save-only, an occupied one prints `DAY   %d` and
  is loadable; a save and a load round-trip the same blob, an occupied-record
  overwrite is a named refusal, and every write lands on `Mount::Save` (the
  host double refuses owner-level writes, so the installation saw none).
- Negative anchors: `pasture_title_menu_unknown_item_fails_by_name` refuses an
  index the loop never produces with the loop and compare sites, and
  `pasture_title_click_outside_menu_is_ignored` shows a press outside every
  rectangle neither selects nor dispatches while a miss keeps the selection.
- The DATA screen's own containers, its per-row geometry and the overwrite
  confirmation are not recovered; no original screen was observed.

Not established: any comparison with the original program's screens, audio,
timing or save files; the retail (unpatched) layout; a Windows build of the
port.
