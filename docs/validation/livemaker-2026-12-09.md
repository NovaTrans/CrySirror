# LiveMaker — 2026-12-09

First onboarding of `crysirror-livemaker` (adopt) and the shared
`livemaker/vf`, `livemaker/gal`, `livemaker/galx` formats. The initial pass below used synthetic data. Later retail and unit-test evidence appears at the end.

## Implementation

- `crysirror-formats-arc/src/livemaker.rs`: VF directory (v100..=102,
  LiveMaker 3 keystream), executable `lv` trailer, `.dat`/`.ext`/`.001` parts,
  storage types 0..=3 (zlib, plain, scrambled, scrambled+zlib), checksum;
  GAL 100..=107 and GaleX200 frame 0.
- `crysirror-livemaker`: LSB 103..=117 / LPB / TpWord readers, expression
  evaluator, VM, adapter. Inventory: 64 commands (26 handled, 6 partial,
  1 empty handler, 31 unsupported); 171 functions (60 handled, 111 open).
- `crysirror-launch`: `detect/livemaker.rs`, factory registration and config
  validation.

## Compilation

- `cargo build --release -p crysirror-desktop --bin crysirror`: passed (macOS).
- `cargo check --release -p crysirror-launch`: passed.

## Tests

- `cargo test --release -p crysirror-livemaker`: 12 passed. They cover LSB
  parse/version/trailing-byte rejection, 80-bit floats, TpWord, expression
  temporaries and coercion, Delphi string functions, If/Elseif/Else, While
  with Break, Call/Exit, components with SetProp/GetProp/ObjDel, TextIns page
  break and click, and the visible failure of an unimplemented command.
- `cargo test --release -p crysirror-formats-arc --lib livemaker`: 5 passed
  (VF directory with zlib entry, executable trailer, scramble permutation,
  CRC-32, GAL 24-bit with alpha).
- `cargo test --release -p crysirror-formats-arc`: the registration inventory
  test was updated for `livemaker/vf` and passes. Two QLIE tests fail in
  `tests/archives_f.rs` (`unsupported QLiE hash directory version` under
  explicit `qlie/pack` selection). This change does not touch QLIE code, and
  the failures were not re-run on a clean baseline.

## Behaviour (headless player, synthetic game)

Fixture: `python3 -I docs/validation/fixtures/livemaker_synthetic_game.py <dir>`
writes `game.exe` = `MZ` stub + obfuscated VF archive (`live.lpb`,
`00000001.lsb`, `sub.lsb`, zlib `graphics\bg.gal`) + `lv` trailer.

```sh
./target/release/crysirror play <dir> --headless --no-audio \
  --font "/System/Library/Fonts/Hiragino Sans GB.ttc" --data-dir <state> \
  --input-track <track> --frames <n> --capture <png>
```

Environment: Apple M4 Max, Metal, offscreen.

- `--detect-only`: engine `LiveMaker`, one mount `game.exe` →
  `__livemaker/game`, project `__livemaker/game/live.lpb`.
- 80 frames, no input: exit 0. The capture shows the `BoxNew` fill (TColor
  `$402010` → RGB 16,32,64), the GAL image at x=100 (moved by `SetProp` in the
  called chart) and both text lines, including CP932 Japanese, in the message
  box. The session waits at the `<PG>` click.
- 400 frames, three clicks: history 3, picture at x=300, waiting on the third
  page.
- 420 frames, four clicks: the `Jump` condition `count < 3` is false and the
  session halts at `Terminate` (`00000001.lsb:10`, 29 commands executed,
  error null).

## Not exercised in the initial pass

- Any real LiveMaker title, LiveMaker 2 (LSB < 117) data, split archives,
  `.ext` indexes on disk, scrambled entries in a real archive, GaleX, JPEG GAL
  layers, block-reference GAL images, multi-layer composition.
- Audio output (`--no-audio`), Windows/Linux, mobile, browser, consoles.
- Every command, function and event listed as unsupported/open in
  [the reference](../native-api/livemaker.md).

## Subsequent native analysis and component tests

The static census found 94 LSB 117 charts in 102 Processing and 542 in 死月妖花. Both are LiveMaker 3 projects. The executable and original assets were read locally. LiveMaker 2 retail remains unverified.

Earlier offscreen runs reached the title in 102 Processing and title navigation in 死月妖花. The latter reached the chart chain `0000001c:1011 → 00002369:8 → 00001f85:205` at DBClearTable. These runs predate the latest database, controls and history changes.

The focused implementation pass uses the following command:

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo test --release --offline --locked -p crysirror-livemaker --lib
```

The 31 passing tests include CP932 conversion, multi-key database searches and clearing, stack removal, named motion expiry, chained cinema properties, image-font atlas cells, gauge loss and decay, pointer capture and grouped buttons, Unicode multiline editing through the shared UI, read-page completion, history limits and pixel clipping, binary menu version boundaries, XML state paths, slider capture and scrollbar repeat. The original runtime was not launched for these tests. The latest build has not been replayed through the two games.

## Original-title replay and gap pass (later on 2026-12-09)

Implementation added in this pass: GameSave/GameLoad (JSON slots) and status
persistence; the LPB exit chart on Terminate and window close (0x1964B8);
Movie (WVC1 through the shared media service); the text `Menu`; LiveCinema
label and box tracks plus image rotation, clip and afterimage fields; all 39
Flip wipes (`wipe.rs`); image ZOOM/FLOATZOOM, ANGLE/FLOATANGLE, OFFSET, PLUS,
FLIP and CLIP; WaveNew. Remaining gaps are in the crate SATD.

Compilation: `cargo build --release -p crysirror-desktop --bin crysirror`
(macOS, Apple silicon). Tests: `cargo test --release -p crysirror-livemaker`
→ 46 passed (new: wipe rules and clocks, LCM label/box parsing and clip keys,
zoom/angle views and zoomed image size).

Behaviour (headless real player, audio enabled unless noted; captures and
logs in the session scratch directory, not in the repository):

- 102 Processing v1.02: start → story with voiced dialogue → staff roll →
  title, 16500 frames with clicks; error null, history 10, VOICE peak 0.815;
  44 Fade flips.
- 死月妖花 2.0.0.4, clean data dir: circle-logo WVC1 movie (960×540) → first
  boot autosave check. Clicking チェックする saves and quits through the exit
  chart (`status.json`, `初回起動チェック = TRUE`). Restarting on the same data
  dir shows 「オートセーブできることを確認しました」, i.e. the saved status was
  restored by the game's own check. After 了承する ×N the title appears; 開始
  enters the scenario navigation screen (残ポイント 0, clock). Dialogue on a
  new game has not been reached yet in this pass.
- Synthetic `--wipes` fixture (`docs/validation/fixtures/livemaker_synthetic_game.py
  <dir> --wipes`): Flip with wipe ids 0..38 and a WaveNew, 1700 frames, error
  null; every timed wipe recorded once in diagnostics. Mid-wipe captures
  checked BlindH/BlindV stripes, Clockhand sweeping clockwise from 12 o'clock,
  WFan, ScrollV, SudareH and the wave over the picture. Two defects found by
  this run were fixed: removal order of the crossfade group, and the
  crossfade endpoints (the shared crossfade's `source` is the incoming
  scene).

Not run: Linux, Android, Windows, LiveMaker 2 data, the original executable.

## Gap implementation pass (later on 2026-12-09)

Implementation: TpWord break types 2/3 (page ends, from the layout pass);
FireNew (`fire.rs`, constants decoded from 0x131254/0x131950, palette fitted
within ±1 of 0x1C51BC); ParticleNew (`particle.rs`, emitter 0x133708/0x1334C4,
motions 0x1324E4/0x1329F0, APPEARX/APPEARY/DELAY as expressions; `Calc`
text now evaluates function calls); LiveMotion (`*.lmt`, same layout as
LiveCinema under the second signature of 0x154CB4) as image sources and as
per-particle pictures; LiveCinema Tile and Wipe tracks; message decoration
(colour, ruby, font, inline images); image BRIGHTNESS (default 255) and
afterimages for images and cinema tracks; label metrics from the host; image
hit boxes with PLUS/OFFSET/zoom.

Tests: `cargo test --release -p crysirror-livemaker` → 51 passed, no crate
warnings. The synthetic `--wipes` fixture now also creates WaveNew, FireNew
and ParticleNew (sway-fall with `Random(800)`); it runs to Terminate with
error null. Both `.lmt` files of 死月妖花 parse (census `--cinema .lmt`). The
original games were not replayed in this pass.

## Remaining-gap pass (2026-12-09, night)

Implementation: window menu bar (終了 → "Do you want to exit %s?" Yes/No,
画面切替 → full screen) on the shared retained menu and dialog, `@FullScr`
synced with the host window; LiveCinema Particle and Fire tracks (readers
0x1562C4/0x1575C8, applies 0x155AB8/0x156D84; emitter record and eased
parameters mapped); whole-screen cinemas (TLiveCinema 0x13B210: opaque
background, Wipe tracks, back-screen tracks) with Wipe tracks composited
through the shared mask filter; label FONTSTYLE (bold) and HALIGN; native
per-glyph message speed (0x15E958); `<DIV>` alignment and indent; rotation
in image hit tests.

Tests: `cargo test --release -p crysirror-livemaker` → 54 passed; menu and
dialog JSON validated against `crysirror-scene` schemas. The player was not
run: the merged main (`1db4b4d1`) does not compile `crysirror-desktop`
(`Runtime::install_translation_override` / `crysirror_runtime::translation`
are referenced but absent), independent of LiveMaker.

## Italic, exact wipes, save format (2026-12-10)

Shared API: `PositionedGlyphStyle.italic` with `crysirror_text::glyph_coverage::oblique_rgba`
(fingerprint `17793302d57a54b4`, docs/api regenerated). LiveMaker applies
FONTSTYLE (bold/italic/underline/strike-out) to captions, text menus and
label tracks. Wipes made exact: White, Black, Flash, Dither, BlockRandom,
Small, Big, Zoomin. `save.dat` identified as a VF archive of named sections;
not yet read or written. Tests: 55 passed in `crysirror-livemaker`, the
oblique test in `crysirror-text`; `crysirror-wgpu` and `crysirror-qlie`
compile. No player run (main does not compile `crysirror-desktop`).

## Native status save and the remaining wipes (2026-12-10, later)

Implementation: `save.dat` read/write (`native_save`, shared
`crysirror_formats_arc::livemaker::{read_archive, write_archive}`) with the
native `STATUSSAVEDATA` stream; boot reads it before the older JSON files.
Wipes: Grid/GridH/GridV, Spot, Shadow (1:1 tiled source), ShadowWhite and
ShadowBlack as per-frame masks; Ripple and TwistH/V as layer programs;
Crack and BlurWhite/BlurBlack from scene images captured when the wipe
starts (shared presenter), the blur through the new shared
`crysirror_image::box_blur_clipped` (repeated far edge as in 0x6911C). Mask
sources decode on the CPU through `crysirror_formats_arc::livemaker::decode_image_file`.
The desktop build break was fixed with `crysirror_runtime::translation`,
which reports that translation overrides are unsupported.

Compilation: `crysirror-livemaker`, `crysirror-image`, `crysirror-formats-arc`
and `crysirror-desktop` (release) build. API reference regenerated
(fingerprint `62086bc51af8e389`; the Rust-only additions do not enter it).

Tests: `cargo test --release -p crysirror-livemaker` → 62 passed (the
pylivemaker `save.dat` sample decodes and re-encodes byte for byte; frame
mask, Crack/Blur schedule and program translation tests);
`crysirror-image` box_blur_clipped → 2 passed; `crysirror-engine` api_docs →
8 passed.

Behaviour (macOS, Apple M4 Max, Metal, `play --headless --no-audio`):
- 死月妖花: a 3000-frame scripted run wrote `save.dat` with
  `STATUSSAVEDATA` (1254 variables, read marks, pending mark, no trailing
  bytes); a restart kept the data directory and loaded it, error null.
- Synthetic wipe fixture: all 38 wipes ran to the end, error null.
  Mid-wipe captures of the 13 changed wipes show the expected shapes
  (Grid squares, Spot glow, tiled Shadow, Ripple ring, row/column Twist over
  black, Blur colour peak, Crack cells); early/late BlurWhite frames show
  the blurred outgoing and incoming captures. These are shape checks, not
  pixel comparisons with the original runtime, which was not run.
Not run: Windows/Linux, mobile, browser and console hosts.

## Binary game slots (2026-12-10)

Owner decision: game slots stay in CrySirror's own format, not native
`GAMESAVEDATA`, and not JSON. Slots are now `slotNNNNN.sav` (magic
`CSLMSAV2`, bincode 1.3 of the VM state, format `crysirror-livemaker-save-2`);
earlier `slotNNNNN.json` files are not read. Tests: 62 passed in
`crysirror-livemaker` (the fresh-VM slot round trip uses the new codec).
Behaviour (macOS headless): 死月妖花's scripted run wrote
`slot00150.sav` (14324 bytes, `CSLMSAV2` header) beside `save.dat`; a restart
with the same data directory resumed in the story chart
(`000000f2.lsb`), error null.

## LiveCinema wipe captures and image geometry (2026-12-10)

Implementation: whole-screen cinemas capture both screens when a Crack or
Blur Wipe track starts (same `WipeImages` as Flip) and clip wipe pieces to
the cinema; the shown screen now follows the native parity (a track draws
on parity(track start) XOR back, 0x154B78 from the cinema draw), so a second
wipe starts from the screen the first one revealed. Positions: the native
box (0x17451C/0x1747CC) for every control, POSZOOMED, parent box
propagation, the parent-picture grid case, hit tests on the bounds rect and
ToScreen/ToClient through it; image drawing from the 0x12AB9C anchor. The
`--cinema` mode of docs/validation/fixtures/livemaker_synthetic_game.py
builds a LiveMotion with two screens, a Crack track and a BlurWhite track.

Tests: 63 passed in `crysirror-livemaker` (new: native box positions,
POSZOOMED, flip, picture grid; cinema screen parity).

Behaviour (macOS headless): the cinema fixture ran without errors; captures
at frames 30/70/120/150/175/230 show Crack cells clipped to the cinema, the
back screen after it, then BlurWhite back to the front screen. 102
Processing (16500-frame script) ends at its title again; 死月妖花's 3000-frame
script writes `save.dat` and `slot00150.sav` and stops at the autosave
check prompt, whose menu position is unchanged by this pass.
