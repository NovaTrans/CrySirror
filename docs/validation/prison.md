# Prison validation

Three evidence classes stay separate below: what the port implements at source
level, what was compiled and tested, and what was observed as behaviour. The
original program is never executed in any of them.

## 实现

2026-12-05 — the logic port and its composition root.

- `crates/crysirror-prison` implements the recovered logic: `image` (`.tad`
  containers over the shared PNG decoder), `text` (the UTF-16LE pool rebuilt from
  the user's executable), `data` (`system\system.dat`, 261 little-endian words),
  `save` (versioned blobs and the original-`system.dat` import), `input` (the
  `GetAsyncKeyState` poll inventory), `vm` (one admitted tick = one self-posted
  `WM_TIMER`, plus the machine snapshot), `render` (`.tad` sprites and fixed-width
  text through the shared scene commands), `audio` (the three channel groups),
  `rules` (batches A, B and C of the behaviour inventory) and `story` (pages,
  choice menus and the wait-for-input seam).
- `adapter` is the composition root: `PrisonVm` (boot, tick, day path, snapshot
  and original-save entries), `Config::validate`, `Factory` and
  `register(&mut AdapterRegistry)`. `crysirror-launch` calls
  `crysirror_prison::adapter::register` and `src/detect/prison.rs::detect` gates
  the folder on `system/system.dat` ∧ `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ no
  archive container, then on the executable digest.
- Documented per `docs/native-api/prison.md`, `crates/crysirror-prison/README.md`
  and `crates/crysirror-prison/SOURCE_NOTES.md`; the behaviour inventory of §4 is
  checked row by row against `rules::BEHAVIOURS` by `tests/readme.rs`.
- Rows that stay `Open` (each fails with its name and RVA): `dialogue-sequencing`,
  `examination-flow` (`SATD-prison-examination-flow`) and the per-record update at
  `0x29480` (`OpenRecordHook`). The imported `save.dat` keeps its unnamed spans
  as the named `Open` of `SATD-prison-save-import`.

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
  length the profile does not have is an unknown version and fails before any
  write; the installation directory is never a destination.
- Static layout, from `game.exe` `9c5f86d6…4bd5da67` (read-only, never
  executed): the save path copies the live block at `0xc4bc318` into record `n`
  (`imul ...,0xC18` `0x30ab0`, `rep movsd` `0x30ac9`) and dumps the whole array
  (`fwrite` `0x30ae6`, `0x310b1`); a load copies a record back (`0x85bc`–`0x85d7`).
  The profile fixes the day word at `+8` (`0x27b1b`), the 13 patient records at
  `+0x2f4`, and in a record the onset word (`+0`, `0x47a8e`/`0x47ade`), the
  cooldown (`+0x24`, `0x27cdd`) and the trust word (`+0x78`, `0x28984`).
- `save::SLOT_SPANS`/`RECORD_SPANS` name those anchors and keep every other
  span as a named `Open` (`SATD-prison-save-import`). The `VmAdapter`
  original-save entry stays `system.dat`-only because it carries no host; the
  `save.dat` path needs `HostServices::storage`.

## 编译

2026-12-05 — local, Apple silicon (macOS), `cargo` release profile,
`RUSTC` from `rust-toolchain.toml`.

| Command | Result |
| --- | --- |
| `cargo test -p crysirror-prison --release --test adapter` | 3 passed (`test_register_adds_prison_factory_to_registry`, `test_detect_rejects_foreign_build_digest`, `test_factory_recreates_equivalent_vm`) |
| `cargo test -p crysirror-prison --release --test audio` | 6 passed, 1 ignored (08.11: adds `prison_audio_trigger_sites_cover_all_rvas` and `prison_audio_trigger_dispatch_by_scene`) |
| `cargo test -p crysirror-prison --release --test readme` | 3 passed (`test_readme_records_logic_port_mode_and_profile`, `test_validation_doc_separates_evidence_classes`, `test_behaviour_inventory_covers_all_profile_rows`) |
| `cargo test -p crysirror-prison --release --test save` | 10 passed (08.12: `prison_save_dat_import_roundtrips`, `prison_save_dat_rejects_foreign_length`, `prison_save_dat_unnamed_fields_stay_named_open`) |
| `cargo test -p crysirror-prison --release` | 60 passed, 2 ignored (the `PRISON_GAME_DIR`-gated installation tests) across the library and the ten test binaries; 58 before 08.12 |
| `cargo check --release -p crysirror-launch` | `Finished`, so the registration and the detector link |
| `cargo run --release -p crysirror-prison --example prison_extract` | the census lines quoted in 行为 |

The tests use synthetic fixtures only. `tests/adapter.rs` builds a folder with
the Prison layout and a foreign executable to check the digest refusal; no game
file is copied into the repository.

## 行为

2026-12-05 — `game.exe` 未执行: no debugger, tracer, emulator, screen capture or
audio capture was used, and no frame or sound of the original program was
observed. Everything below is either a read of the installation's bytes or a
synthetic-fixture result, and nothing here is a behaviour comparison with the
original.

Read-only census of the installed build, from
`PRISON_GAME_DIR=<install> cargo run --release -p crysirror-prison --example prison_extract`:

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

Established by fixtures rather than observation: the `.tad` decode contract and
its three named failures, the pool scan, the `system.dat` round trip, one tick
per admitted frame, the sprite command batch, WAV playback through a shared
channel, the day path with its capped autosave, the economy, trust, outbreak,
roll, action and gallery rules, and the story page/menu waits.

2026-12-05 — audio trigger inventory (08.11), static read only:

- 186 direct `call`s into the WAV loader `0x6e60`, in 42 callers, registered in
  `audio_sites::TRIGGERS` with the `call` RVA, the caller, the group the site's
  own path form proves and the class of its `%d` argument. 176 resolve a file
  number (172 `push imm32`, 4 pinned by a dominating `cmp`/guard pair); 10
  compute it at run time and stay `Open` (RVAs in §10 of the reference).
- The 176 derived numbers are checked against the user's own files, not against
  the table: the gated run over `PRISON_GAME_DIR` decodes all 674 installed
  `.wav` files and then requires `sound\<group>\<id>.wav` to exist for every
  dispatched row (`cargo test -p crysirror-prison --release --test audio -- --ignored`,
  2026-12-05).
- Dispatch: `cargo test -p crysirror-prison --release --test audio` (2026-12-05,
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
  carry `SATD-prison-save-import`; a filled `Open` span survives the import
  verbatim. No real save file is used, and no game save data is stored in the
  repository.

Not established: any comparison with the original program's screens, audio,
timing or save files; the retail (unpatched) layout; a Windows build of the
port.
