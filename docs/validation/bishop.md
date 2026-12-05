# Bishop / BSXX behavior validation

Engine: Bishop / `BSXX`. ABI profiles `bishop-bsa-v3`, `bishop-bsa-v1`,
`bishop-bsx-3.3`, `bishop-packed` (`docs/native-api/bishop.md`).

Sample: one local retail copy at `~/Downloads/黑教室/解压/黒の教室/`, read-only,
never copied into this repository. The three evidence classes are kept apart: a
green build says nothing about the game, a decoded image says nothing about a
playable title, and the retail boot does not reach gameplay at all.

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
  slot on the client Save mount.
- [`adapter`](../../crates/crysirror-bishop/src/adapter.rs): `Config`
  validation, `BishopVm` over `vm::Machine`, the `Factory`, and `register` for
  engine id `bishop`; the launch registration in
  [`crysirror-launch/src/core.rs`](../../crates/crysirror-launch/src/core.rs)
  and the detector in
  [`crysirror-launch/src/detect/bishop.rs`](../../crates/crysirror-launch/src/detect/bishop.rs).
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
  `BISHOP_CENSUS_GAME="~/Downloads/黑教室/解压/黒の教室" cargo run --release -p crysirror-bishop --example bishop_census`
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
  `find ~/Downloads/黑教室/解压/黒の教室 -newer /tmp/bishop-census-marker | wc -l`
  → `0`. No file under the game root was created, modified or renamed; the
  census reads `data/embed.bsa`, `data/bsxx.dat` and `data/define.bsa` only.
- 未观察 (not observed): any frame, screen, sound, movie or save produced from
  the original program. The engine image is never executed — the copy carries no
  licence file, and the packer's self-check ends even an emulated run before any
  `.bsa` open or Lua probe (`docs/native-api/bishop.md` §Provenance). No
  behaviour of the 635 `Open` native targets is claimed.
