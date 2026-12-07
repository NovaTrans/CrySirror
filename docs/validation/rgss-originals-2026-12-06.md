# RPG Maker original-game playback on macOS

CrySirror's release desktop player ran the unmodified script packages of Knight-Blade, Legionwood Final Edition and Crysalis. Each test started a new game, advanced the original events with game input, saved to a private directory and read the slot in a new player process. The table gives the position observed in the saved file and again in the restored scene. Map IDs and coordinates come from the game's Ruby objects.

| Game | Title and new game | Original save route | Restored state and subsequent input |
| --- | --- | --- | --- |
| Knight-Blade, RPG Maker XP | Original title and MIDI, opening dialogue and transfers through maps 1, 165, 166, 163, 9 and 2 | Selected Save from the field menu on map 2. The game wrote Save1.rxdata. | Map 2, (9, 74). Stepping right reached (10, 74) and opened the original battle with two enemies and the Fight / Escape menu. The database selected 003-Blind03. The trace counted 40 masked frames. A separate run captured frame 28 with horizontal bands from both the map and battle background. |
| Legionwood, RPG Maker VX | Splash, original title, character naming, opening scenes and the house on map 4 | Interacted with the bed, accepted the rest and “Record your journey?”, and selected Quest 1. The plug-in wrote Quest1.rvdata and Quest1_ss.png. | The load panel displayed the house thumbnail, portrait and slot name. Loading restored map 4, (18, 18). Declining the bed prompt and walking right reached (19, 18). |
| Crysalis, RPG Maker VX Ace | Original title, prologue and player movement on map 19 | The Save command was disabled in the ordinary menu. The player approached the blue crystal from the south and confirmed the map event and slot. | Map 19, (11, 5). Stepping right after restarting reached (12, 5). |

A second decoder, host MRI Ruby, consumed each entire file using structural class names and recorded the same map and coordinates. The sampled slots were 121174 bytes with 12 consecutive Marshal streams (XP), 59372 bytes with 14 streams (VX), and 15993 bytes with 2 streams (Ace). Slot sizes can vary with game state and elapsed time. Loading the resulting slots in the manufacturer's Windows executable was outside this run.

## Reproduction

Start in the workspace root. The binary used on this machine is under `target/unity-memory-20261206/build/release`. The asset and save roots are separate. XP and Ace use local extractions of their respective official English RTP packages. The VX installation declares an empty RTP and supplies its own assets. MIDI uses the licensed TimGM6mb GM SoundFont. Neither the games, the RTPs nor the bank are distributed in the repository. [Official RPG Maker RTP](https://www.rpgmakerweb.com/run-time-package) · [Debian TimGM6mb package](https://packages.debian.org/sid/timgm6mb-soundfont)

```sh
export CARGO_TARGET_DIR="$PWD/target/unity-memory-20261206/build"
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
cargo build --release --locked -p crysirror-desktop --bin crysirror
cargo test --release --locked -p crysirror-rgss --lib

r="$PWD/target/rgss-original-20261206"
samples="$PWD/target/rgss-round1/original-scJ0hy"
export CRYSIRROR_RGSS1_RTP="$r/rtp/XP/app"
export CRYSIRROR_RGSS3_RTP="$r/rtp/Ace/app"
export CRYSIRROR_MIDI_SOUNDFONT="$r/rtp/usr/share/sounds/sf2/TimGM6mb.sf2"
player="$CARGO_TARGET_DIR/release/crysirror"
qa=crates/crysirror-rgss/tests/fixtures/original_replay.py
python3 "$qa" "$player" XP "$samples/XP/KN_E" "$r/reruns"
python3 "$qa" "$player" VX "$samples/VX/orig/Legionwood Tale of the Two Swords" "$r/reruns"
python3 "$qa" "$player" Ace "$samples/Ace/game" "$r/reruns"
```

The harness sends ordinary button states through `play --input-track` and uses a new QA root for each run. Tracks are expressed in host frames. Asset preparation and Ruby execution can advance at different rates across machines. Each run retains the exact input, log, capture and diagnostic JSON. On this Mac, evidence from the original investigation is in `target/rgss-original-20261206/evidence`, including `xpmission`, `battle1`, `bedsave`, `vxleave`, `crystal3` and `reload1/Ace`. The text, art, sound and map events in those runs came from the installed projects and their declared RTPs.

## Window and coverage

Legionwood's first script issued the four Alt/Enter key transitions. The RGSS adapter sent one scoped fullscreen request to the player. A separate windowed run on the M4 Max captured AppKit/Metal resize events, including 3456×2168. The desktop host now submits each change once during the asynchronous Spaces animation. With the Mac session locked, the OS returned the window to 544×416; persistent visible fullscreen and physical keyboard interaction remain unverified. Offscreen title and slot captures use the release renderer.

The release RGSS crate passed five tests, including numeric checks for every possible red mask byte across four feather widths. The authored Orchard Gate harness also ran loose and archived versions of all three generations through title, save and reload (18 launches). Regression assertions exercise typed Actor records, original class reopening, cyclic Marshal user records, the XP appearance ramp, gradient and blur pixels, scoped window identity, INI buffer lengths and rejection of unknown native signatures. The private original-game replays passed in `verified/XP-p8tu313e`, `verified/VX-m5bw9_c9` and `verified/Ace-66kobzsb`. An earlier Ace automation pressed confirm before the file UI was ready under concurrent compilation. Increasing the gap between menu actions allowed a complete fresh replay.

At this earlier checkpoint the VX slot detail panel had overlapping labels. No physical comparison with the original Windows renderer was performed. The three script packages cover a subset of RGSS1–3. The tests do not establish general Win32 plug-in support, all database defaults, complete RPG::Sprite effect parity or battle completion. VX accepts four inspected plug-in signatures. Game.ini reads, current-window identity and thumbnail capture stay within the selected game and its save capability. Other signatures report an error. The shared MIDI source renders real PCM through the mixer; hardware audio output was muted for these runs.

The next checkpoint corrected the slot labels, verified XP and Ace battle completion, and repeated the fullscreen test. [Subsequent original-game and API results](rgss-compatibility-2026-12-06.md)
