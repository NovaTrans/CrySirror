# CMVS / CVNS integrated runtime — 2026-12-03

## Implementation

The default desktop and console players register `crysirror-cmvs-integrated` as
`cmvs`. Two first-class workspace crates maintain the boundary:

- [`crates/crysirror-cmvs-native`](../../crates/crysirror-cmvs-native/README.md)
  (`MIT OR Apache-2.0`): complete CMVS/CVNS runtime (VM, CPZ3/CPZ5/CPZ6/CPZ7
  archives, PS2/PS3/CVNS script executors, PB2/PB3/MGV/CMV/Theora decoders,
  text renderer, pull-mode 48 kHz stereo PCM audio mixer over `rodio = "=0.23.0"`
  with `default-features = false`, offscreen `wgpu` scene compositor, and
  portable console compositor/controls helpers), imported from
  `Shizuku-in/cmvs-rs` revision `382c9016560bfbc4726ac1d8796e92f7afdefdf9` with
  upstream revision, license, and local-change provenance recorded in
  [`crates/crysirror-cmvs-native/SOURCE.json`](../../crates/crysirror-cmvs-native/SOURCE.json).
- [`crates/crysirror-cmvs-integrated`](../../crates/crysirror-cmvs-integrated/README.md)
  (`MPL-2.0`): CrySirror `VmAdapter` (`IntegratedVm`), single session worker
  (`crysirror-cmvs-session`), scoped `ClientStorageHostFs` (`Mount::Asset`
  read-only streaming via `AssetReader`, `Mount::Save` atomic writes + leases
  under `cmvs/`), offscreen `wgpu` rendering with explicit CPU fallback,
  host-tick-synchronized pull 48 kHz PCM submission via `HostServices::submit_pcm`
  (decoupled from worker GPU readback latency so slow frames never inject
  silence gaps or buffer overflows), and Switch (`deko3d`) / PS Vita (`GXM`)
  console `console::Session` implementations.

The prior extraction crate [`crates/crysirror-cmvs`](../../crates/crysirror-cmvs/README.md)
remains preserved and compiling, inactive in the default player.

Launch detection (`crates/crysirror-launch/src/detect/cmvs.rs`) runs
`Registry::builtin().identify_game_with_fs` and
`Configuration::screen_size_for_profile` over scoped `SourcePath` (supporting
local, `nfs://`, and `smb://` sources) across the full CMVS/CVNS profile
registry. `crysirror-launch/src/nls.rs` exposes `"cmvs"` encoding overrides
(`auto`, `sjis`, `gbk`, `utf8`).

Console wiring:

- **Nintendo Switch (`deko3d`)**:
  [`platform/switch/runtime/source/cmvs_gpu.c`](../../platform/switch/runtime/source/cmvs_gpu.c)
  borrows CrySirror's shared `DkDevice` / `DkQueue` / `DkSwapchain` / `NWindow`
  and framebuffers via `siglus_gpu_dk_*` (never creating a second `DkDevice`),
  loads `romfs:/shaders/cmvs_{scene,present}_{vsh,fsh}.dksh` compiled by `uam`
  in [`platform/switch/runtime/Makefile`](../../platform/switch/runtime/Makefile),
  and is dispatched via `Session::Cmvs` in `crysirror-console-player`.
- **PlayStation Vita (`GXM`)**:
  [`crates/crysirror-cmvs-integrated/native/vita/gpu.c`](../../crates/crysirror-cmvs-integrated/native/vita/gpu.c)
  embeds pre-compiled offline GXP shaders (`scene_{v,f}.gxp`) via `build.rs`
  and `platform/psv/native_build.rs`, owns `vita2d_init_advanced` /
  `vita2d_fini` per console session, and is dispatched via `Session::Cmvs` in
  `crysirror-console-player`. `platform/psv/player/Cargo.lock` was updated for
  `--locked` VPK builds.

## Compilation and documentation

Local Linux host (`rustc 1.100.0`, no `libudev-dev` installed so `crysirror-desktop`
built without the default `gamepad` feature):

- `cargo check --release --locked -p crysirror-cmvs-native` (default,
  `--no-default-features --features std-fs,mixer`, and `--no-default-features --features mixer`):
  passed, 0 warnings in crate.
- `cargo check --release --locked -p crysirror-cmvs-integrated` (`--no-default-features`,
  `--features wgpu-renderer,nfs,smb`, `--features switch-deko3d`,
  `--features vita-gxm`, and `--all-features`): passed, 0 warnings in crate.
- `cargo build --release --locked -p crysirror-desktop --bin crysirror --no-default-features --features audio,nfs,smb`:
  passed.
- API documentation regenerated via `CRYSIRROR_BLESS=1 cargo test --release -p crysirror-engine --test api_docs`
  (8 passed); API fingerprint updated from `7fd94ad2ac7009e1` to
  `61ea933cac9a7648` and recorded in [`docs/api/CHANGES.md`](../api/CHANGES.md).

Console compilation in local Docker toolchains (`devkitA64` / `uam` and
`VitaSDK`, `rustc 1.95.0-nightly 2026-01-20`):

- **Switch C driver + UAM shaders** (`cmvs-switch-build:latest`):
  - `aarch64-none-elf-gcc -std=gnu17 -O2 -Wall -Wextra -Werror` compiled
    `platform/switch/runtime/source/cmvs_gpu.c` → `cmvs_gpu.o` (0 warnings).
  - `/opt/devkitpro/tools/bin/uam` compiled all four GLSL shaders into
    `cmvs_{scene,present}_{vsh,fsh}.dksh`.
- **PS Vita C driver + embedded GXP header** (`cmvs-vita-build:latest`):
  - `arm-vita-eabi-gcc -c -O2 -std=gnu17 -Wall -Wextra -Werror` compiled
    `crates/crysirror-cmvs-integrated/native/vita/gpu.c` with generated
    `shaders.h` → `vita_gpu.o` (0 warnings).
- **PS Vita Rust cross-check** (`cmvs-vita-build:latest`):
  - `cargo +nightly-2026-01-20 check --release --locked --offline -p crysirror-cmvs-native --no-default-features --features std-fs,mixer --target armv7-sony-vita-newlibeabihf -Zbuild-std=std,panic_abort`:
    passed, 0 errors, 0 warnings in `crysirror-cmvs-native`.
- **Full console workspace Rust link** (`crysirror-console-player` / NRO / VPK):
  - Not completed locally because local console Docker images ship
    `nightly-2026-01-20`, whereas upstream `crysirror-tasks` uses
    `Atomic*::try_update` (requiring CI's `nightly-2026-09-17`), and Switch
    requires the Makefile's patched `libc-0.2.191`. Both Switch and Vita
    console Rust modules in `crysirror-cmvs-integrated/src/console.rs` were
    type-checked on host via `--features switch-deko3d` and `--features vita-gxm`.

## Unit and synthetic tests

- `cargo test --release -p crysirror-cmvs-native --lib`: **387 passed, 0 failed, 30 ignored**
  (synthetic CPZ3/5/6/7 archives, PS2/PS3 VM execution, Ogg/Vorbis/WAV pull-mode
  mixer, MGV1/Theora codec vectors, CMV9 texture upload).
- `cargo test --release -p crysirror-cmvs-integrated --features wgpu-renderer,nfs,smb`:
  **4 passed, 0 failed** (`Config::validate`, `ClientStorageHostFs` traversal
  rejection and atomic save round-trip, `InputState` mapping, clean drop before
  first `step()`).
- `cargo test --release -p crysirror-cmvs --lib`: **17 passed, 0 failed**
  (preserved extraction crate remains intact).
- `cargo test --release -p crysirror-engine --test api_docs`: **8 passed, 0 failed**.
- `cargo test --release -p crysirror-launch --lib`: **26 passed, 1 failed, 2 ignored**
  (the single failure is pre-existing and unrelated to CMVS:
  `detect::tests::circus_recognition_selects_only_the_available_native_profile`;
  both `nls::tests::*` tests including `"cmvs"` passed).
- `python3 -m unittest discover -s tests -v`: **159 passed, 1 error**
  (the single error is pre-existing and unrelated to CMVS in
  `tests/test_vfx_schema.py`).

## Observed game paths (headless desktop)

Tested with `./target/release/crysirror play` against read-only installed
Purple Software directories, isolated `--data-dir` under `/tmp`, host font
`/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf`, `--headless --no-audio`,
and `CRYSIRROR_OFFSCREEN_PACING_MS=16` on NVIDIA GeForce RTX 5070 Ti (Vulkan
`wgpu-offscreen`). No original Windows executables were executed and no game
directories were modified.

### Detection (`--detect-only`)

| Game | Detected engine | Profile ID | Native canvas |
| --- | --- | --- | --- |
| `CVNS/2004-06-04_まじぷり -Wonder Cradle-` | `CVNS` | `cvns-20040515` | `640×480` |
| `2008-07-31_HAROUSE` | `CMVS` | `cmvs-20080719` | `800×600` |
| `2016-07-29_AMATSUTSUMI` | `CMVS` | `cmvs-20160201` | `1280×720` |
| `2021-12-24_KUNADO` | `CMVS` | `cmvs-20211006` | `1280×720` |
| `2023-05-26_HAPYMAHER_RE` | `CMVS` | `cmvs-20221105` | `1920×1080` |

### Offscreen execution, visual inspection, input & save isolation

| Game | Host frames / Native frames | Native steps | Visually inspected capture | Scoped save persistence under `--data-dir` |
| --- | --- | --- | --- | --- |
| `CVNS` (`cvns-20040515`) | 450 / 448 | 3969+ | 640×480 Purple Software ©2004 brand splash (fade-out observed) | `save/cmvs/{cvns.cfg,cvns.cfg.bak,save000.dat,save000.bak,.cmvs-system.lock}` + lease |
| `HAROUSE` (`cmvs-20080719`) | 240 / 225 | 4472 | 800×600 title screen with character art, sakura particles, and Japanese menu | Isolated `--data-dir` initialized; game dir untouched |
| `AMATSUTSUMI` (`cmvs-20160201`) | 240 / 235 | 8406 | 1280×720 animated lantern title screen, firefly particles, and glowing menu | Isolated `--data-dir` initialized; game dir untouched |
| `KUNADO` (`cmvs-20211006`) | 240 / 236 (title); 540 / 536 (New Game) | 10473+ | 1280×720 title screen → clicked `最初からはじめる` `(640, 380)` → in-game dialogue (`『人類の命運を賭けた戦いは、１００日前に、終わりました』 ▼`) with outlined Japanese glyphs and F1–F12 HUD bar; clean reboot reusing `--data-dir` (218 native frames) | `save/cmvs/{cmvs.cfg,cmvs.cfg.bak,system.dat,system.bak,.cmvs-system.lock}` + lease |
| `HAPYMAHER_RE` (`cmvs-20221105`) | 240 / 233 | 8351 | 1920×1080 HD title screen (`RE ver.`) with rose petals and Japanese menu | Isolated `--data-dir` initialized; game dir untouched |

### Interactive desktop window & audible playback

Tested interactively on Linux Wayland (`NVIDIA GeForce RTX 5070 Ti`, Vulkan
1920×1080 surface, scale 1.5, live 48 kHz `cpal` audio, isolated `--data-dir`,
host font `/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf`) against
read-only `2023-05-26_HAPYMAHER_RE`:

- Initial run exposed choppy/crackling audio caused by pulling `PcmOutput` on
  the GPU/VM worker thread (when 1920×1080 readback spanned a host redraw tick,
  CrySirror's `audio.begin_frame` emitted silent gap frames followed by
  oversized audio bursts).
- After moving `PcmOutput` to `IntegratedVm::pump_pcm` (pulling exact
  `delta_ms * 48` stereo frames with remainder carry on every host tick),
  interactive ~2.5 min playback ran smoothly with clean audio, clean exit
  (code 0), and isolated `cmvs.cfg` / `system.dat` persistence.

## Explicit scope limits and unverified items

- **Other titles & full playthroughs**: interactive window + audible playback
  was exercised on `2023-05-26_HAPYMAHER_RE`; other titles were verified only
  via headless `--no-audio` captures. Window resize/focus edge cases, custom
  cursors, and pointer warp were not exhaustively tested.
- **Desktop GPU readback**: offscreen `wgpu` composition reads RGBA8 frames
  back to CPU before submitting through `HostServices::present_surface` (known
  desktop integrated-runtime bottleneck, same boundary as Siglus integrated).
- **Desktop platforms & `gamepad`**: Linux desktop built without `gamepad`
  (`libudev-dev` absent locally). Windows and macOS desktop builds were not run
  locally.
- **Console hardware / emulators**: Switch NRO and PS Vita VPK full linking
  (on CI `nightly-2026-09-17`), Ryujinx/Vita3K runs, and physical hardware
  execution remain unverified locally.
- **Remote storage (NFS/SMB)**: `SourcePathHostFs` and `ClientStorageHostFs`
  compiled with `nfs,smb` features and passed scoped unit tests, but live
  `nfs://` / `smb://` server playback was not exercised.
- **Interactive comment-input dialog**: CMVS save-comment dialogs currently use
  the non-interactive default-text path; CrySirror UI modal text-input wiring
  is future work.
- **Mobile & Web**: iOS, Android, and Web (`wasm32`) hosts are not wired for
  `crysirror-cmvs-integrated`.

## Upstream sync — 2026-12-04 (`4f893928`)

Synced `crysirror-cmvs-native` to `Shizuku-in/cmvs-rs` revision
`4f893928b0147a3424cccb299d87a56bfbf47a32` (descender/outline vertical expansion
in `cmvs_font::font` and extended CJK kinsoku for UTF-8 and GBK in
`host::text_encoding` and `render::message`, keeping Shift-JIS behavior
unchanged; upstream `672cf162` only touched `cmvs-core` integration tests not
vendored in `crysirror-cmvs-native`). No changes were needed in
`crysirror-cmvs-integrated`, `cmvs_wgpu`, `cmvs_console`, or console C drivers.

Local Linux host validation:

- `cargo check --release --locked -p crysirror-cmvs-native` (default,
  `--no-default-features --features std-fs,mixer`, and `--no-default-features --features mixer`):
  passed, 0 warnings in crate.
- `cargo check --release --locked -p crysirror-cmvs-integrated` (`--no-default-features`,
  `--features wgpu-renderer,nfs,smb`, `--features switch-deko3d`,
  `--features vita-gxm`, and `--all-features`): passed, 0 warnings in crate.
- `cargo clippy --release --locked -p crysirror-cmvs-native --all-targets -- -D warnings`:
  passed, 0 warnings in crate.
- `cargo test --release --locked -p crysirror-cmvs-native --lib`: **391 passed, 0 failed, 31 ignored**.
- `CMVS_FONT_PATH=/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc cargo test --release --locked -p crysirror-cmvs-native --lib -- --ignored external_cjk_font_keeps_fullwidth_and_ascii_g_descenders_unclipped`:
  **1 passed, 0 failed**.
- `cargo test --release --locked -p crysirror-cmvs-integrated --features wgpu-renderer,nfs,smb`:
  **4 passed, 0 failed**.
- `cargo test --release --locked -p crysirror-engine --test api_docs`:
  **8 passed, 0 failed** (no API fingerprint change).
- Console Docker cross-compilations and live game playback were not re-run in
  this sync.
