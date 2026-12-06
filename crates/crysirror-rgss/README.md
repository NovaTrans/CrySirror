# RPG Maker XP, VX and VX Ace

Onboarding mode is **adopt**. The adapter executes the project's Ruby sections inside the CrySirror process. CrySirror owns the window, clock, input, image resources, layer presenter, PCM mixer and per-installation save storage.

```sh
cargo build --locked --release -p crysirror-desktop --bin crysirror
./target/release/crysirror play "/path/to/project"
```

| Editor | Script extension | Archive | Default canvas and rate |
| --- | --- | --- | --- |
| XP / RGSS1 | `.rxdata` | `Game.rgssad` | 640×480 at 40 Hz |
| VX / RGSS2 | `.rvdata` | `Game.rgss2a` | 544×416 at 60 Hz |
| VX Ace / RGSS3 | `.rvdata2` | `Game.rgss3a` | 544×416 at 60 Hz |

The launcher reads the `Scripts` entry in `Game.ini` and checks the RGSS library generation when present. The shared archive mount supplies packed assets. The adapter validates Marshal 4.8 script tuples, inflates the zlib sections with size limits and executes them in file order. Scripts can inspect the section IDs, names and compressed bytes and edit later sections in `$RGSS_SCRIPTS`.

SabiRuby 0.9.0 executes bytecode compiled in process by sabiruby-compiler 0.6.0. Both publish under MIT. The compiler vendors Prism and the mruby compiler. The VM targets mruby 4.1.0-rc2. RGSS1/2 supply byte-oriented Ruby string indexing and appending. RGSS3 supplies the tested UTF-8, ASCII-8BIT and US-ASCII behavior and uses the VM's fibers. The original Ruby 1.8.1 and 1.9.2 interpreters serve as separate test oracles. [SabiRuby](https://docs.rs/sabiruby/0.9.0/sabiruby/) · [Compiler](https://docs.rs/sabiruby-compiler/0.6.0/sabiruby_compiler/)

## Host boundaries

- A per-session Ruby worker yields on graphics, audio and instruction slices. The host advances the scene clock and delivers button state and edge events.
- Bitmaps use shared image operations and font services. Sprites submit cropped, ordered layers. Windows slice a windowskin for the background, frame and cursor, then clip the contents. Tilemaps resolve editor tile IDs, select 16-pixel autotile quarters and submit the visible cells. On VX and Ace a detached host layer capture implements `Graphics.snap_to_bitmap`, including while the previous scene is frozen. On Ace the low four shadow bits select half-opacity quadrants between map layers 1 and 2.
- BGM, BGS and sound effects use the host audio preparation and playback services. Music and ambient channels loop. Concurrent effects use separate channel IDs.
- `load_data`, `save_data`, `File.open` and `Marshal` read the supported native object records and write into the client's save root. A file opened for writing commits atomically on close. A failing block discards its staged replacement. The project's own scripts determine the records in a slot.

## Compatibility scope

Knight-Blade (XP), Legionwood Final Edition (VX) and Crysalis (Ace) executed their original scripts through title, map events, saving and restarting. Desktop hosts can mount the declared standard RTP from `CRYSIRROR_RGSS1_RTP`, `CRYSIRROR_RGSS2_RTP` or `CRYSIRROR_RGSS3_RTP`, each pointing to a directory containing Graphics/Audio. MIDI synthesis reads the GM bank selected with `CRYSIRROR_MIDI_SOUNDFONT`. Scoped desktop plug-in mappings cover the fullscreen chord, INI reads, the player window, thumbnail capture and keyboard-state queries. Other native calls fail explicitly. XP and Ace also completed an original battle and returned to the map. Remaining coverage includes full Ruby-version parity, all stock RPG class defaults, further battle and effect paths and additional platforms. Browser launch requires a separate solution for the blocking Ruby worker and native compiler. [Original-game acceptance](../../docs/validation/rgss-originals-2026-12-06.md) · [Authored project tests](../../docs/validation/rgss-2026-12-06.md)

The clean-room adapter uses the pinned mkxp-z implementation as a behavioral reference for tile ordering, shapes, script tables and input timing. Its GPL engine and renderer are not distributed here. [Pinned mkxp-z reference](https://github.com/mkxp-z/mkxp-z/tree/a8f9d9ee331034b7778d0f6c3a5603de8b87388f)

[Per-edition member inventory](COMPATIBILITY.md) · [Battle, rendering, audio, input and fourth-project evidence](../../docs/validation/rgss-compatibility-2026-12-06.md)
