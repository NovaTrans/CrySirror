# WOLF RPG Editor — known gaps

1. **Native saves.** `Save/SaveDataNN.sav` (writer `0x9B0BF0`, reader
   `0x9B20A0`) is not implemented; saves use the CrySirror JSON record of
   `src/save.rs`, which also leaves out running picture effects and
   transitions, the BGM/BGS in play and map events' positions.
   Header byte 8 selects the format: 0 is the 2.x seeded XOR (seeds at
   bytes 0/3/9, MSVC `rand() >> 12`, strides 1/2/5 from offset 20; also
   implemented by WolfSave, Sinflower, MIT, `537ceba4`), 1 adds a
   checksum (bytes 7/4, `0x9AF900`), 2–3 add compression (`0x404430`;
   3.739 writes 3), 255 is the Pro cipher `loc_5528B0`. The 1–3 cipher
   `loc_4842D0` is obfuscated (opaque predicates, junk bytes) and stays
   unsupported. Format-0 import needs the body fields (about a hundred per
   part, anonymous in WolfSave) mapped against `Game.exe` 2.2961.
2. **Encrypted text files.** 122 operations 0xC00/0xD00 fail visibly; the
   cipher is outside the decompiled branches of `0xA15850`.
3. **Movement timing.** The per-frame motion code was not recovered; the
   speed, frequency and animation-frequency frame tables in `movement.rs`
   are an inference from the documented levels.
4. **Map settings special values.** −1 keep / −2 stop / −3 file for map
   BGM, BGS and panorama are inferred from the sample maps.
5. **Fonts.** Sub fonts (`\font[n]`), antialiasing switches and font
   weight (Sys125) draw with the main font as resolved by the host.
6. **Speech and network.** Windows speech (`MS_VOICE_*`), 141 and 260
   download have no CrySirror service (logged; speech returns `Game.exe`'s
   success value silently).
7. **Pro features.** 1000 commands, masks and filters (290 target 3) and
   Pro-protected data are unsupported.
8. **Mouse.** Mouse position, clicks and wheel (Sys71–74, 123 mouse forms,
   125 mouse injection) read neutral values.
9. **Host-reported audio state.** BGM/BGS positions and lengths (124 other
   3–6) read 0; MIDI needs a configured SoundFont.
10. **2.x specifics.** 2.x and 3.06 samples boot and play their intros, but
    version-adjustment behaviours (`Game.exe` "動作バージョン調整") are not
    switched by data version.
