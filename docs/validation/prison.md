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
  `examination-flow` (`SATD-prison-examination-flow`), the per-record update at
  `0x29480` (`OpenRecordHook`) and the original `save.dat` import
  (`SATD-prison-save-import`).

## 编译

2026-12-05 — local, Apple silicon (macOS), `cargo` release profile,
`RUSTC` from `rust-toolchain.toml`.

| Command | Result |
| --- | --- |
| `cargo test -p crysirror-prison --release --test adapter` | 3 passed (`test_register_adds_prison_factory_to_registry`, `test_detect_rejects_foreign_build_digest`, `test_factory_recreates_equivalent_vm`) |
| `cargo test -p crysirror-prison --release --test readme` | 3 passed (`test_readme_records_logic_port_mode_and_profile`, `test_validation_doc_separates_evidence_classes`, `test_behaviour_inventory_covers_all_profile_rows`) |
| `cargo test -p crysirror-prison --release` | 56 passed, 2 ignored (the `PRISON_GAME_DIR`-gated installation tests) across the library and the ten test binaries |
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

Not established: any comparison with the original program's screens, audio,
timing or save files; the retail (unpatched) layout; a Windows build of the
port.
