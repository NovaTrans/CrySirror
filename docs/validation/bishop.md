# Bishop / BSXX behavior validation

Engine: Bishop / `BSXX`. ABI profiles `bishop-bsa-v3`, `bishop-bsa-v1`,
`bishop-bsx-3.3`, `bishop-packed` (`docs/native-api/bishop.md`).

Sample: one local retail copy at `<game-root>/`, read-only,
never copied into this repository. The three evidence classes are kept apart: a
green build says nothing about the game, a decoded image says nothing about a
playable title, and the retail boot reaches no gameplay; the declared execution
table carries the script flow to story text, which is still not a playable title.

## 实现

Source implemented in this crate (nothing below is a behavior claim):

- [`archive::BsaFormat` / `archive::BsaArchive`](../../crates/crysirror-bishop/src/archive.rs):
  the `bishop/bsa` index as three bounded reads (16-byte header, entry array,
  name area capped at 16 MiB), path-scoped entry identity, `.link` alias
  records and `BSS-Composition` layer spans over the shared `ArchiveFormat` /
  `Archive` contracts.
- [`image::decode_bsg` / `image::decode_gsa`](../../crates/crysirror-bishop/src/image.rs):
  colour modes 0–2 × compression modes 0–2 with bottom-up rows flipped to a
  top-left `ImageSurface`, GSA V3/V4 with 5-6-5 expansion, and
  `register_decoders` for `bsg`/`gsa`/`g01`–`g12`/`gs1`–`gs9`.
- [`script::open_script_pack`](../../crates/crysirror-bishop/src/script.rs):
  `BSXScript 3.3` only, with the scenario stream cut at the first directory pair.
- [`vm::Machine`](../../crates/crysirror-bishop/src/vm.rs): `boot.lua` on the
  shared `crysirror_lua` VM in `Dialect::Lua51`, the three host bindings
  (`LoadExScript`, `OutputData`, `InputData`), the per-step instruction budget,
  and the BSXScript record machine that decodes the census form and refuses
  every effect by name and program counter.
- [`system::API` / `system::call_native`](../../crates/crysirror-bishop/src/system.rs):
  the 638-row native denominator (3 `Handled`, 635 `Open`, none half-built) and
  the dispatch that fails an `Open` row with its id and SATD key.
- [`save`](../../crates/crysirror-bishop/src/save.rs): the native save envelope
  (32-byte ASCII-hex title prefix plus opaque body) with one atomic write per
  slot on the client Save mount, and the **rewritten save — not a restoration**
  (design §02.10.10): a schema-1 `SessionSnapshot`
  (`"BSXSAVE1" | schema | payload length | FNV-1a 32 | JSON`) under
  `bishop/rewrite/no000`…`no026`, written through
  `ClientStorage::write_atomic`, read fail-closed (magic/schema/length/checksum,
  variable count, instruction boundaries, label id/name) before any live state
  changes. The native `save/no###` files are never touched. Evidence anchors
  below (`SATD-bishop-save`).
- [`adapter`](../../crates/crysirror-bishop/src/adapter.rs): `Config`
  validation, `BishopVm` over `vm::Machine`, the `Factory`, and `register` for
  engine id `bishop`; the launch registration in
  [`crysirror-launch/src/core.rs`](../../crates/crysirror-launch/src/core.rs)
  and the detector in
  [`crysirror-launch/src/detect/bishop.rs`](../../crates/crysirror-launch/src/detect/bishop.rs).
- [`entry`](../../crates/crysirror-bishop/src/entry.rs) and
  [`title_scene`](../../crates/crysirror-bishop/src/title_scene.rs): the
  declared `0x37` entry-body handoff and the **rewritten title scene — not a
  restoration** (six readable `Graphics.bsa` items, adapter string-table
  captions, `title_base.bsg` through the shared sprite surface, 开始 →
  `prologue`). The layout, order, wording and input are the rewrite's own
  (`SATD-bishop-entry-rewrite`, `SATD-bishop-title-scene`).
- [`vm`](../../crates/crysirror-bishop/src/vm.rs) (design §02.10.9): the
  **rewritten game-scene execution — not a restoration**. `Machine::
  begin_game_execution` runs the declared table the Game flow meets (`0x1B`/
  `0x1C` steps, the six comparison forms, the arithmetic/logic family,
  `0x1A`/`0x3D`, the `0x33`/`0x34` select family, the conditional jumps that
  consume their condition, recorded no-ops for unread compact commands) and
  records one note per site; the script-variable file starts from the measured
  engine state (cell 0 `-1`, every other cell `0`). Outside the policy the same
  operators keep their `SATD-bishop-bsx-semantics` named stop, and an unset
  temp cell or a jump with no pending condition fails by name
  (`SATD-bishop-game-execution`, `SATD-bishop-select-family`,
  `SATD-bishop-variable-init`).
- [`bootstrap`](../../crates/crysirror-bishop/src/bootstrap.rs):
  `BISHOP_SIGNATURES`, `SCRIPT_SIGNATURE` and the bounded `probe_archive` over
  one byte source, driven by the caller's `Cancellation`.
- [`layout`](../../crates/crysirror-bishop/src/layout.rs): the `.layout`
  grammar (comments, optional commas, quoted keys, hex integers, integer
  expressions), button objects (`name` + `max_state` + `pos`, optional
  `hit_region`), and the `*_anim_sc.txt` playlist that steps on the shared
  `crysirror_scene::animation::FrameSequenceClock`.

Not implemented, and registered in [`SATD.md`](../../crates/crysirror-bishop/SATD.md):
the ten native-key groups behind the 635 `Open` rows, `snapshot`/`restore`
(`SATD-bishop-snapshot`), the `OutputData`/`InputData` save bindings
(`SATD-bishop-save`), publishing a parsed panel as a layer
(`SATD-bishop-layout`) and the sparse `eyecatch_*.txt` keyframe family
(`SATD-bishop-layout`).

## 编译

Compilation is `cargo test -p crysirror-bishop --release` (adapter, archive,
image, system, vm targets) and `cargo check --release -p crysirror-launch` for
the host registration, on the local desktop toolchain (macOS, arm64). Both are
pure build statements: they do not exercise the game and grant no behavior
evidence.

- 2026-12-06 — `cargo test -p crysirror-bishop --release --test adapter` →
  `5 passed`, the five frozen names.
- 2026-12-06 — `cargo test -p crysirror-bishop --release --lib` → `6 passed`
  (the layout and bootstrap parser edges).
- 2026-12-06 — `cargo check --release -p crysirror-launch` → `Finished`.

Not compiled: PS Vita and Switch have no console host path for this adapter (the
README platform matrix says `not connected`), and no release build for either
target exists. The original engine image is never compiled, linked or executed.

## 行为

Every entry below names the command that produced it and the copy it read. All
runs are read-only.

- 2026-12-06 — crate surface over the retail copy:
  `BISHOP_CENSUS_GAME="<game-root>" cargo run --release -p crysirror-bishop --example bishop_census`
  →
  `boot_volume_entries=1`, `boot_volume_has_boot_lua=true`,
  `script_pack_signature=true`, `canvas=1024x768`, `bsa_volumes=15`,
  `define_index_version=3`, `define_entries=37`, `layout_documents=3`,
  `layout_buttons=149`, `frame_playlists=19`, `frame_playlist_frames=1470`,
  `keyframe_documents_refused=15`.
  This exercises `bootstrap::probe_archive`, the `define.bsa` index through the
  shared registry, `layout::Document` over the 3 retail layouts and
  `layout::Animation` over the 19 playlists, plus the named refusal of the 15
  sparse keyframe documents.
- 2026-12-06 — adapter boot stop, same command:
  `boot_stop=Io("Bishop boot script `data/embed.bsa:boot.lua`: [string
  \"data/embed.bsa:boot.lua\"]:30: Bishop LoadExScript unit `ScrollBar` has no
  readable body: the engine registry is not in `data/`
  (SATD-bishop-script-registry)")`.
  The session is created by `adapter::BishopVm` and stepped once against a host
  that serves `data/embed.bsa` and `data/bsxx.dat`; `boot.lua` runs 30 lines on
  the shared Lua VM and stops at the first `LoadExScript` request. This is the
  measured shape of the retail boot: no title screen, no script record, no
  gameplay.
- 2026-12-06 — read-only guarantee, same command:
  `find <game-root> -newer /tmp/bishop-census-marker | wc -l`
  → `0`. No file under the game root was created, modified or renamed; the
  census reads `data/embed.bsa`, `data/bsxx.dat` and `data/define.bsa` only.
- 2026-12-08 — rewritten title scene — not a restoration, synthetic fixtures
  only: `cargo test -p crysirror-bishop --release --test vm` →
  `bishop_title_menu_maps_readable_items_to_scenes`,
  `bishop_title_start_enters_game_scene` and
  `bishop_title_menu_unreachable_item_is_named` pass over hand-built
  `Graphics.bsa`/`BSXScript` fixtures. This is crate behaviour under the
  declared rewrite; no retail title frame, layout or input behaviour is
  claimed and no retail run produced these anchors.
- 2026-12-09 — rewritten game-scene execution — not a restoration, read-only
  retail gate: `BISHOP_CENSUS_GAME="<game-root>"
  cargo test -p crysirror-bishop --test vm
  bishop_retail_game_flow_crosses_a_scene -- --nocapture` → `1 passed`, and the
  gate's own output `retail_game_flow=lines:8 notes:72 stop:Bishop BSXScript pc
  0x11c3: comparison 0x11 reads script variable 10 `#w`, which holds True, not
  an integer (SATD-bishop-game-execution)`. The eight lines are `L07_001` pool
  36939–36945 (texts pinned by digest in the test) then the next story segment
  `L01_022` pool 6210 — one scene
  crossing. The notes carry `main`'s timer (pc 0x111c, `#time` 0→1), the
  `#time >= 6` night branch (0x1165), `#time > 7` (0x1149), night's own
  comparisons and the post-night `#day` timer (0x1193, `#day` 1→2). Erratum to
  design §02.10.9.4's prediction: the farthest stop is not `#idea` unset but
  `#w`, written `true` by the program's own `0x12` (source kind 5) at 0x11b1
  and refused as a non-integer at 0x11c3. Synthetic anchors: the five
  `bishop_game_execution_*` tests, ten runs each (10/10 green, `5 passed` per
  run), and the whole crate `97 passed` (lib 14, adapter 5, archive 9, image
  10, system 7, vm 52) — the title anchors of the same target stay green.
- 2026-12-09（真语义勘误，先前条目作废不改写）— 上一条跨段证据（`L01_022` /
  `#w` / `notes:72`）是**定义语义 v1** 的产物；运行时取证（design §02.10.9.6：
  0x0C=`>`、0x0D=`<`、0x0E=`>=`、0x0F=`<=`、0x1C=`--`、0x13–0x19/0x3A–0x3C 算术逻辑族）
  落地后按**真语义**复跑同一门控 `bishop_retail_game_flow_crosses_a_scene`：跨段仍成立，
  但下一段为 `L02_000` pool 8808（文本以摘要钉住；8 行 / 421 注），新停点
  `pc 0x1b05: comparison 0x0c operand 1 reads script variable 163 `#idea` before any
  executed instruction wrote it`（unset≠0 严格执行）。锚名不变；`97 passed` 的计数随新锚
  变为 `107 passed`（见提交 `f9e700dc`）。
- 2026-12-09 — rewritten save — not a restoration, synthetic fixtures and the
  read-only retail gate: `BISHOP_CENSUS_GAME="<game-root>"
  cargo test -p crysirror-bishop --release` → exit 0, `102 passed` (lib 14,
  adapter 5, archive 9, image 10, system 7, vm 57), including
  `bishop_rewritten_save_round_trip_restores_variables_and_position`,
  `bishop_title_load_item_lists_and_loads_the_first_slot`,
  `bishop_rewritten_save_absent_is_named`,
  `bishop_rewritten_save_corrupt_is_refused_by_name` and
  `bishop_rewritten_save_script_binding_maps_to_store`. The five anchors pass
  ten runs each (`5 passed` per run, 10/10 green). The round trip saves at the
  `0x27` wait, drops the machine, boots a fresh `Machine`/`BishopVm` over the
  same Save mount and loads it: variables `#day=7`/`#time=3`, argument 2, pc,
  current label and the Game scene come back, and the restored point still
  executes into its `0x00` stop. The corrupt anchor covers truncated,
  mis-magicked, mis-schema'd, checksum-broken, broken-payload,
  variable-count-broken and title-cursor-out-of-range slots; each fails by name
  with the live scene/pc/label unchanged. The store is
  `bishop/rewrite/no###` on the client Save mount; no native `save/no###` file
  is written. The retail gate `bishop_retail_game_flow_crosses_a_scene` stays
  green in the same run. No retail save behaviour is claimed: the native
  container's body layout remains unread (`SATD-bishop-save-body`).
- 2026-12-10 — select family and measured variable-file start (BSXX machine
  batch), plus the mid-edit residue repair. Synthetic: the select fixture
  (`0x33` ×2 + `0x34`, alias 1000 → slot 4) registers both options, holds the
  menu, moves the highlight and writes the pick into `#select_type`; the
  variable-file anchor pins the initial `#day=-1 / #time=0 / #idea=0`, the
  `0x1B` step and the taken `#day == -1` branch; the save round trip's fresh
  boot now pins the measured initial file instead of `None`. Read-only gate,
  same copy: with `BISHOP_CENSUS_GAME` pointing at the installed game directory, `cargo
  test -p crysirror-bishop --release` → `108 passed` (lib 14, adapter 5,
  archive 9, image 10, system 7, vm 63), and the gate's own output
  `retail_game_flow=lines:8 notes:441 stop:<none>`: `main` → `morning` →
  `L07_001` (36939–36945) → `L02_000` (8808) in 8 lines / 441 notes, then the
  6,000-step continuation reaches no named stop. The 2026-12-09 `#idea` unset
  stop (pc 0x1b05) is gone under the measured initial file (`#idea = 0`,
  `0 > 0` false); the 2026-12-09 entries stay as recorded — they describe the
  unset≠0 policy. New anchors appear in `SATD-bishop-game-execution`;
  `SATD-bishop-select-family`/`SATD-bishop-variable-init` record the evidence.
- 2026-12-10 — measured continuation across the 0x00 script end (BSXX machine batch).
  Runtime evidence corrects the previous "record and halt" reading: 0x44A7CB calls
  0x449F80, which is not a plain reset. It zeroes the 168-cell variable array
  (+0x40/+0x44), the stack pointer (+0xC), 200 bytes at +0xC0..+0xC8 and +0xCC, sets
  label +0x1B0 = -1, clears the pending target/guard +0x1B4/+0x1B8, destroys the
  +0x194 record queue through 0x44C0C0, then uses 0x44B280 with the UTF-16 constant
  `boot` (0x574604) to look up the label table and write the entry back into
  [script+8]; the pc therefore returns to `boot`. Host command 0 (0x40E4E3) calls
  vtable+0x114, belonging to `CFreeSightControl` (RTTI 0x57636C -> 0x59A26C); the slot
  is the system-key handler 0x40E1B0 whose state gate ([0x5A1900]&0xF0, state in
  {1,3,4,9,8}) returns directly in the post-message states 0/2 and which is called
  without arguments — it is not a continuation point. Under the Game execution policy
  `exec_script_end` runs the reset above and resumes at `boot`; the strict surface
  keeps record-and-halt. Synthetic anchors `bishop_bsxx_game_script_end_restarts_at_boot`
  (a scene body's #day=9/#time=7 are zeroed; boot rewrites #day=42, #time stays 0,
  yields at 0x27) and the negative
  `bishop_bsxx_game_script_end_resumes_into_named_refusal` (after the reset the boot
  body's 0x39 fails by name at its own pc). The retail read-only gate
  `bishop_bsxx_retail_probe_crosses_the_script_end` on the same copy: 10,931 lines to
  the 0x00 at 0x3d34 (`map_begin`), then `boot` 0xd8c -> `boot_end` -> the `title` 0x37
  @0xf47 (staged name 2 = `title`) parks, printing
  `probe_after_end=boot:0xd8c title_handoff:0xf47 name:title`; the full suite reports
  `115 passed` (lib 14, adapter 5, archive 9, image 10, system 7, vm 70). The earlier
  save anchor ("the restored point still executes into its 0x00 stop") therefore reads
  "the restored point crosses 0x00 and reaches the title handoff"; earlier 2026-12-10
  entries stay as recorded.
- 未观察 (not observed): any frame, screen, sound, movie or save produced from
  the original program. The engine image is never executed — the copy carries no
  licence file, and the packer's self-check ends even an emulated run before any
  `.bsa` open or Lua probe (`docs/native-api/bishop.md` §Provenance). No
  behaviour of the 635 `Open` native targets is claimed.
