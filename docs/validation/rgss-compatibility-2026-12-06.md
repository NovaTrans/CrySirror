# Desktop RGSS compatibility checkpoint, 6 December 2026

The release player executed the original projects directly from their installations on an Apple M4 Max with Metal. QA slots, captures and input tracks are private, outside the game directories. The scoped member inventory lists the tested cases, implemented but untested members and known limitations for each edition. [Member inventory](../../crates/crysirror-rgss/COMPATIBILITY.md) · [Earlier acceptance and sample paths](rgss-originals-2026-12-06.md)

## Original games

| Original scripts | New game, actual event and fresh-process load | Battle or further progress |
| --- | --- | --- |
| Knight-Blade, XP | Title, mission, field menu, save and restore on map 2 at (9,74), then move right | The original two-enemy battle entered reward phase 5 and returned to map 2 at (10,74). The original rule produced 40 masked frames. |
| Legionwood Final Edition, VX | Title, character naming, opening events, map 4 bed, Quest 1 with a thumbnail, fresh-process load at (18,18), and a step to (19,18) | A separate excursion reached the house money event. The two overlapping pairs in the save detail panel are legible using the requested font faces. No completed original VX battle in this run. |
| Crysalis, VX Ace | Title, prologue, crystal event, save and fresh-process load on map 19 at (11,5), then move right | Entered the cave battle at (6,5) on map 20, rendered all 60 frames of the named BattleStart mask, fought through results and returned to the map with 156 gold, up from 150. |
| In Search of Immortality, VX Ace | Packed original. Two keyboard-state declarations and the LOCALAPPDATA read succeeded. On frame 7 the Online Achievements section, line 5, requested wininet!InternetOpenA with the plppl → l signature. Startup stopped before the title. | This legacy online service has no RGSS host mapping. The later connection, transfer and achievement handlers have no playback evidence. The game archive is 59,495,772 bytes and remains outside the repository. [Publisher's free project downloads](https://www.rpgmakerweb.com/additional-downloads) |

Private evidence is under `target/rgss-compat-20261206`. Full title, new game, save, fresh-process load and subsequent input runs are in `retail-checkpoint/`. They used the release with the actor constructors. The following class-constructor release exercised all three titles and reloaded copies of the earlier release-verified QA slots in `final-routes/`. The final binary also created a fresh slot from New Game for each original, then restored the saved coordinates in a separate process. The inputs come from `release-verified/` and the captures, slots and restore traces are in `final-save/{XP,VX,Ace}/`. The earlier full routes also remain in `pass-1/`. The XP victory popup is in `victory-4000/XP/frame.png`, the Ace in-progress mask in `mask/Ace/frame.png`, the Crysalis combat capture in `battle-menu/Ace/frame.png`, and the VX slot comparison in `text-before/VX/frame.png` and `text-resolved/VX/frame.png`. The fourth project's errors are retained in `extra/title/`, `extra/after/` and `extra/final/`. Each test uses ordinary game input. The harness reads map, money and battle phase from the running Ruby scene objects. The earlier independent Marshal read verifies slot structure. Loading the slots in the Windows editor or original Windows players remains unverified.

## Additional behavior checked

- XP/VX character literals and eval retain byte semantics. MRI 1.8.1 and 1.9.2 supplied separate reference results for direct and escaped characters, Japanese strings, ternary expressions, byte access and Ace Fiber execution. These checks cover the particular syntax and encodings in the fixture.
- Save plug-in file handles now support updating a header in place, append-after-seek, sparse zero fill, and bounded writes across read/write modes. The same byte fixture runs in MRI and CrySirror. Ruby 1.8.1 starts an append/update stream at EOF and can return nil for a zero-length read after a short read. Ruby 1.9.2 starts that stream at zero and returns an empty string for the same read. Both original interpreters produced the expected bytes.
- RPG::Actor construction initializes each edition’s character, equipment and level data. XP and VX have different six-stat curves. Each 600-entry table is checked by SHA-256 of the complete little-endian 16-bit payload against the result of the published constructor. Ace checks base-item state, the level limit and per-instance equipment. [XP Actor definition](https://www.rpg-maker.fr/dl/monos/aide/xp/source/rgss/gc_rpg_actor.html) · [VX Actor definition](https://www.rpg-maker.fr/dl/monos/aide/vx/source/rgss/gc_rpg_actor.html) · [Ace Actor definition](https://rpgvxace.azurewebsites.net/rgss/gc_rpg_actor.html)
- RPG::Class and its Learning record initialize the stock equipment/rank data on XP and VX. The Ace checks cover the 800-entry class parameter payload, all seven initial traits and experience at levels 1, 2, 10, 50 and 99. The expected table digest and experience values came from executing the help-file definition in a separate Ruby process. [XP Class](https://www.rpg-maker.fr/dl/monos/aide/xp/source/rgss/gc_rpg_class.html) · [VX Class](https://www.rpg-maker.fr/dl/monos/aide/vx/source/rgss/gc_rpg_class.html) · [Ace Class](https://rpgvxace.azurewebsites.net/rgss/gc_rpg_class.html)
- XP battle sprite checks cover opacity ramps, damage movement, animation sheet lifetime, screen-position duplication and timing. VX/Ace database checks exercise scope/occasion predicates and typed defaults, with additional Ace damage, recovery, drain and equipment cases.
- Table resizing preserves the intersection of the old and new extents. Raster checks cover windowskin backgrounds, Ace outlines, immediate viewport tint/flash, transparent pixels, tile highlighting and overlapping A2 table faces. The comparison to the pinned mkxp-z reference covered 48 table and 48 ordinary autotile quarter patterns. VX/Ace radial blur, signed wave amplitude, rotated bands and phase have numerical or offscreen pixel assertions. D3D sample rounding, compound color operations and arbitrary transformed bush sprites still need original-renderer comparisons.
- Mixer inspection during ME playback showed a stationary background cursor, followed by resumed playback. Sampled millisecond positions were XP 247 → 247 → 375, VX 247 → 247 → 440, Ace 1379 → 1379 → 1571. The Ace API checks use a nonzero starting position. The MIDI fixture moves its private SF2 after setup, plays MIDI from the prepared bank and measures a peak of 0.04564. A fresh client rejects an invalid bank. The ME envelope follows the implementation reference, without a Windows fade waveform comparison.
- Ace's blocking movie fixture presents a 96×64 Ogg Theora picture with black margins. Frames 25 and 150 sampled red and blue. Frame 325 sampled the restored green caller after the five-second Vorbis tail. Empty Theora hold packets advance the picture clock. Media resources are removed after playback. The shared OMV path retains its own packet policy.
- A second input fixture drove all 16 combinations of up, down, left and right through the host. Each edition returned the expected dir4/dir8 pair across 24 changes, including opposing keys, diagonals and releases. The Win32 keyboard bridge reads the client's keyboard/pointer sample and logical lock state. It consumes each asynchronous transition per key. The virtual Ruby environment exposes a case-insensitive, private LOCALAPPDATA directory. Game-originated file writes stay within the scoped save storage. Coverage is limited to the admitted keys and the documented environment operations in this adapter.
- The original Legionwood Alt/Enter sequence issued one scoped full-screen request. The macOS window reported 3456×2106 after settling. A two-toggle window fixture went from 544×416 to full screen and back to 544×416. AppKit bounds and player traces are in `window/{VX,fixture}/`. The Mac session was locked. Visible presentation on an unlocked display, physical input and speaker output have no confirmation. PCM and offscreen images were captured separately.

## Reproduction

Run from the repository root with the local installations described in the earlier acceptance. None of the project data, fonts, RTPs or SoundFonts are included in source control.

```sh
export CARGO_TARGET_DIR="$PWD/target/unity-memory-20261206/build"
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
cargo build --release --locked -p crysirror-desktop --bin crysirror
cargo test --release --locked -p crysirror-rgss --lib
cargo test --release --locked -p crysirror-runtime --lib media::tests
cargo test --release --locked -p crysirror-video --test theora_incremental

p="$CARGO_TARGET_DIR/release/crysirror"
f=crates/crysirror-rgss/tests/fixtures
out="$PWD/target/rgss-compat-20261206/reproduction"
base="$PWD/target/rgss-original-20261206/rtp"
samples="$PWD/target/rgss-round1/original-scJ0hy"
oracle="$PWD/target/rgss-round1/reference"
export CRYSIRROR_RGSS1_RTP="$base/XP/app" CRYSIRROR_RGSS3_RTP="$base/Ace/app"
export CRYSIRROR_MIDI_SOUNDFONT="$base/usr/share/sounds/sf2/TimGM6mb.sf2"
python3 "$f/original_replay.py" "$p" XP "$samples/XP/KN_E" "$out/originals" --battle
python3 "$f/original_replay.py" "$p" VX "$samples/VX/orig/Legionwood Tale of the Two Swords" "$out/originals"
python3 "$f/original_replay.py" "$p" Ace "$samples/Ace/game" "$out/originals" --battle
CRYSIRROR_OFFSCREEN_PACING_MS=2 python3 "$f/replay.py" "$p" "$out/fixture" \
  --mri18 "$oracle/ruby-1.8.1/miniruby" --mri19 "$oracle/ruby-1.9.2-p0/miniruby"
python3 "$f/directions_replay.py" "$p" "$out/directions"
python3 "$f/audio_replay.py" "$p" "$out/audio"
python3 "$f/midi_replay.py" "$p" "$CRYSIRROR_MIDI_SOUNDFONT" "$out/midi"
python3 "$f/movie_replay.py" "$p" "$out/movie" --ffmpeg /opt/homebrew/opt/ffmpeg@4/bin/ffmpeg
"$p" play "$PWD/target/rgss-compat-20261206/extra/original" --headless --no-audio \
  --frames 2600 --data-dir "$out/immortality/qa" --capture "$out/immortality/frame.png"
```

For the final binary, the title runs first published a visible draw list after 478 ms (XP), 146 ms (VX) and 916 ms (Ace), measured from RGSS adapter creation. Each capture at host frame 2600 showed Scene_Title. These are single offscreen samples rather than process cold-start benchmarks.

The authored project runs three phases in six configurations (loose and archived XP, VX and Ace). It verifies saved state, startup order, image pixels, keyboard edges and audio. The slot/scene comparison checks the blinking tile before masking its pulse for a static-image digest. Unpaced runs can finish the host frame budget while assets or Ruby are still preparing. The pacing setting above allows those workers to complete. The original-game harness retains every input track and output, including failed route assertions.

The final authored release run is in `class-final/rgss-_eh7g2tv/measurements.json`. The three state-oriented audio fixtures retain PCM inspection and movie-frame evidence in `end-audio/`, `end-midi/` and `end-movie/`.

The desktop release built. Eight RGSS unit tests passed. The media subset had 21 passes and one ignored case. The incremental video suite had one pass and one ignored original-media case. Regenerating the reflected API yielded the same fingerprint, 9f3f1a7b875494e5. The Rust MIDI preparation handle has no newly exported script command.

RPG Maker 2000/2003 requires a separate event interpreter. MV/MZ requires its JavaScript plug-in environment. Neither family was implemented or tested at this RGSS checkpoint. Earlier editions, other platforms, WinINet, broader Ruby and database compatibility, Windows render/audio parity and untested manual members remain outside the demonstrated behavior.
