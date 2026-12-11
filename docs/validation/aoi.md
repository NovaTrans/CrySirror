# Aoi / AGS behavior validation

Engine: Aoi / AGS, ABI profile `aoi-win32-x86-box8`.
Sample: one local retail copy, read-only, never copied into this repository.
The three evidence classes are kept apart on purpose: a green build says nothing
about the game, and a decoded draw says nothing about a playable title.

## 实现

Source implemented in this crate (nothing below is a behavior claim):

- `archive::mount_archives` over the shared `aoi/vfs` reader; `BoxArchive` with
  the XOR-`0x5F` body transform; `Script` splitting `AOIEV8` into code and
  string heap.
- `media::load_image` dispatching to the shared `aoi/iph`/`aoi/agf` decoders;
  `media::open_audio` stripping the 44-byte `AoiOgg` header through the shared
  `aoi/aog` transform.
- `vm::Machine`: all 47 opcodes the retail scripts use, decoded with the census
  operand layout, each carrying its native handler address; 24 dispatch with an
  established effect, 22 are `Open` in the captured form (advance, request in
  `Machine::unmapped()`, warned once per opcode), 1 (`0xe1`) is `Open` and
  refuses by name.
- `syscalls::INVENTORY`: 63 script-reachable `AGS.dll` exports with one status
  each; `adapter::{AoiVm, register}` and the host registration in
  `crysirror-launch`.
- `native::game_start` and `native::boot_title`: the `GameStart` and `Title`
  native tasks above the scripts; `adapter::AoiVm::step` runs the `Title` task
  once when the boot script halts and then yields `WaitForInput`, so the end of
  the script is the start of the title screen rather than the end of the session.

Not implemented, and registered as such: Indeo 5 movie frames (ADR 0105),
`dragon.sav` field layout, UI menu state (`0x60`..`0x77`, `0x80`, `0x81`),
territory composition (`0x50`/`0x51`).

## 编译

Compilation is `cargo test -p crysirror-aoi --release` on the local desktop
toolchain (macOS, arm64) and `cargo check --release -p crysirror-launch` for the
host registration. Both are pure build statements: they do not exercise the game
and grant no behavior evidence. PS Vita and Switch are **not compiled**: no
console host path exists for this adapter (see the README platform matrix).

## 行为

Every entry below names the command that produced it. Measurements are from
2026-12-05 on the copy named by `AOI_CENSUS_GAME`.

- 2026-12-05 — inventory denominators:
  `AOI_CENSUS_GAME=<copy> cargo run --release -p crysirror-aoi --example aoi_census`
  → `vfs_archives=19`, `vfs_entries=10599`, `box_scripts=352`,
  `instruction_units=81548`, `opcode_used=47`, `script_string_mismatch=0`,
  `unsegmented_scripts=0`.
- 2026-12-05 — read-only guarantee:
  `find <copy> | sort` before and after the census run compare equal, and no file
  is newer than the run stamp. No game byte enters the repository.
- 2026-12-05 — entry script runs to its end:
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test sparrow`
  → `aoi sparrow: outcome Halted, 55 executed (51 in the entry frame), 16 slots,
  0 draws, 8 recorded, 12 counters, 3 flags, 0 host commands`, and
  `0x38` opened `box.vfs/open.box/open00.txt`.
- 2026-12-05 — draw syscall on retail data: the same run prints
  `aoi sparrow: drawn ta06a00.iph 449x480 colours=65 args=[4, 5, 12]`, i.e. a
  real `.iph` from `st.vfs` decoded by the shared decoder into a scene command.
- 2026-12-05 — native title task:
  `cargo test -p crysirror-aoi --release --test adapter test_native_boot_reaches_title_task`
  → `aoi native: title drawn tit_a00.iph 640x1440` with one `PutVisual` recorded,
  and `aoi native: GameStart opened pro.box/pro00.txt, 29 title entries listed`.
- 2026-12-05 — runtime title hand-off (03.7):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter`
  → `aoi native: title tit_a00.iph 640x1440 after the entry script halted in 1
  steps`, i.e. `adapter::AoiVm` runs the retail `pro.box/pro00.txt` to its halt,
  draws the title frame through the shared decoder and yields `WaitForInput`
  instead of `Halted`; the synthetic half of the same file
  (`aoi_session_reaches_title_frame_after_script_halt`) shows one `PutVisual` and
  then no second draw, so the task runs once.
- 2026-12-06 — synthesized SE names resolve through the mount (03.10):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter
  -- --exact aoi_real_se_names_resolve_to_their_archive --nocapture`
  → `se_resolved=178 se_unbacked=822 se_ambiguous=0 example=__aoi/se/se000.wav`
  over the numbers `0x42` can spell (`se000`..`se999`). The copy carries 183
  `se*.wav` entries (178 in the three-digit spelling, five suffixed variants),
  all inside `se.vfs`, none carried by a second archive. `find <copy> | sort`
  before and after the run compare equal, and no file is newer than the run
  stamp. The synthetic half of the same file
  (`aoi_audio_paths_carry_the_host_mount_prefix`) covers the unbacked and
  two-archive cases this copy does not carry.
- 2026-12-05 — unobserved: the `.agf` image path (this copy carries no `.agf`
  file) is source implemented in the shared decoder and guarded by a synthetic
  fixture; it is **not** behavior observed. `0x07`'s wait unit, `0x52`'s three
  operands, the `AoiOgg` header fields after the magic, the `dragon.sav` layout
  and every captured or refused `Open` syscall are **not** observed either.
- 2026-12-05 — not observed: no window, GPU or audio device ever ran this
  adapter; all behavior evidence comes from the headless `RecordingHost`.
- 2026-12-10 — host input mapping (delivery control plane), headless
  synthetic: `cargo test -p crysirror-aoi --release` → the new
  `aoi_left_right_reach_the_ags_direction_bits`,
  `aoi_escape_reaches_the_ags_cancel_bit`,
  `aoi_ctrl_carries_the_cancel_and_skip_bits` and
  `aoi_template_keys_follow_the_measured_ags_table` pin the host→AGS rows of
  `docs/native-api/aoi.md` §Input bit table (`vm::ags_button_bits`): LEFT/
  RIGHT move from host bits 2/3 onto the table's bits 6/7 (UP/DOWN stay on
  4/5), ESC (host bit19) sets the Esc bit12 instead of the F4 bit19, the
  template's CTRL carries bits 12+13, and TAB/letters/page keys set nothing.
  The adapter suites now press host keys (`ENTER`, `MOUSE_LEFT`,
  `MOUSE_RIGHT`, `ESCAPE`, `CTRL`, `SHIFT`, `UP`/`DOWN`) through the
  translation. No device run was made for this change; whether the title
  itself consumes an arrow bit is engine behavior — its polls are
  pointer-driven and the only decoded arrow readers are `LogWnd`'s one-line
  keys — so the delivery control plane's arrow steps are 未观察 on device.
- 2026-12-11 — script key census + port-declared title keys, read-only over the
  retail copy plus headless synthetic: a full walk of every `*.vfs` → `AOIBOX8`
  → `AOIEV8` body (352 scripts, 81,548 instruction units, 47 opcodes, 41,386
  heap strings) decoded with `vm::layout` reports **0** heap entries naming a
  key API, **1** opcode whose handler reads the AGS key block (`0x07` →
  `0x403338` → `_CTaskWait@16(v,0x1403,0x2000,2)`) and **244** wait sites in 90
  scripts, so ENTER (bit 10) and ESC (bit 12) have script consumers and the
  direction (4..7) and page rows have none. Every numeric operand equal to a
  candidate VK value is a script slot index, a comparison value or a branch
  target (e.g. `ho1001[0x16a5]` compares `counter 0x4000` to 27;
  `pro01[0xaf]` stores into counter slot `0x1b`; `pro01[0x224]` stores the
  `0x28` random branch's value 37). The census table and the per-key owner split
  are in `docs/native-api/aoi.md` §Script key-code census. Reproduce with
  `AOI_CENSUS_GAME=<retail root> cargo test -p crysirror-aoi --release`:
  `aoi_escape_closes_the_save_window` (ESC closes the open `GameSave(0)` window
  through the engine's `_AgsKeyTrg & 0x1002`) and the pointer-priority negative
  `aoi_title_hovered_escape_keeps_the_engine_dispatch` are headless synthetic;
  `aoi_log_window_arrows_scroll_on_the_retail_scripts` and
  `aoi_page_keys_turn_the_open_log_window` run over the retail copy and press
  the keys while `0x401217` owns the frame. The title's D-pad and back key are
  **port-declared, not engine rows** (`native::PORT_TITLE_*`;
  `aoi_title_arrows_move_the_menu_selection`,
  `aoi_title_enter_runs_the_selected_entry`,
  `aoi_title_escape_dispatches_the_exit_entry`, with the negatives
  `aoi_title_selection_needs_a_confirm` and
  `aoi_title_arrows_before_the_poll_segment_do_not_select`). No device run was
  made for this change: the phone frame's key mask and the window-level
  behaviour stay 未观察 on hardware.
