# Source notes and attribution

Prior work this adapter reuses, the evidence that pins it, and what remains
open. Both references are MIT-licensed; their notices are kept beside the
ported code (`src/pfs.LICENSE`, `src/script.LICENSE`) and the adopted parts are
narrower than the upstream files.

## GARbro — `pf8` archives

- Source: `GARbro` `ArcFormats/Artemis/ArcPFS.cs`, Copyright (C) 2016-2017
  morkt, MIT.
- Pinned commit: `b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0`.
- Adopted: the version-8 directory layout (magic `pf8`, `u32` at 0x03 = first
  record offset − 7, `u32` at 0x07 = entry count, records of
  `u32 name length / name / u32 reserved / u32 offset / u32 size`), the
  `key = SHA1(index)` rule where `index` is the file range `[7, 7 + u32@3)`,
  and the repeating-XOR payload transform.
- Not adopted: the version 2/4/5/6/9 branches (no sample evidence), the
  `.ipt` image decoders, and the GUI/tooling around them.
- The reader never stores a pad constant: `derive_pad` hashes the volume index
  at run time, and the magic check rejects every other `pf` version by name.

### Pad evidence: SHA-1(index) matches 4/4 volumes

The W0 probe recovered each 20-byte pad from known plaintext inside the volume
(PNG IEND trailer, Vorbis identification header, `OggS` page chains) and then
compared it with `SHA-1(index)` computed from the volume alone:

| Volume | Entries | Recovered pad = SHA-1(index) |
| --- | ---: | --- |
| `root.pfs` | 658 | yes |
| `root.pfs.000` | 2,234 | yes |
| `root.pfs.001` | 10,111 | yes |
| `root.pfs.002` | 292 | yes |

All four match byte for byte, including the patch volume whose `.002` entries
override 292 names from `root.pfs`. This is why no key material is embedded in
the adapter and why the rule also holds for a volume that contains no
self-identifying entry.

## VNTranslationTools — `.asb` containers

- Source: `VNTranslationTools`, `VNTextPatch.Shared/Scripts/Artemis/`,
  Copyright (C) arcusmaximus, MIT.
- Pinned commit: `36fbe909d02f2e9bb187443e03e2df595f56bfec`.
- Adopted: the `.asb` reading rules only (`ReadFile`/`ReadItem`/`ReadString`:
  `ASB\0\0` header, `i32` item count, `i32` type 0 = command / 1 = label,
  `i32` length + UTF-8 + NUL strings).
- Not adopted: its text extraction and patch write-back, and its `.ast`/`.art`
  parsers (the `.iet` line grammar is cross-checked against the byte evidence
  instead). The private Lua parser in that repository is deliberately not
  reused: script execution belongs to the shared `crysirror-lua`.

## Open items

- **`.mp4` plaintext exception.** `pa/movie/ed.mp4` is stored as a plaintext
  ISO-BMFF box while every other sampled payload is pad-obfuscated. The engine
  image contains no `mp4`/`ftyp`/`encrypt`/`decrypt` string, so the native rule
  is not established. The reader fails that entry visibly with both readings
  (exempt entry vs. wrong pad) instead of returning decrypted garbage.
- **Six duplicate tag names.** `goto`, `stop`, `jump`, `call`, `wait` and
  `trans` exist in both the native catalogue and `tags.*`. The interim order
  dispatches the native entry; the original precedence is recorded in
  `SATD.md` and in the reference's Dynamic dispatch section.
- **Unknown native denominator.** `macroadd`/`macrodel` and luabind register at
  run time, so the 152 native tags (146 contiguous + `var`, `skip`, `lua`,
  `print`, `rp`, `font` registered separately by constructor RVA 0x148a70) and
  49 `CLua` methods are a lower bound.
  Contract state per name is `src/host_map.rs`; gaps are `SATD.md`.
- **Native save schema.** `BOWG`/`BOWX` values (version 1003, zlib-inflated
  Pluto payload) are only partly mapped; save/load stay visible refusals.
- **`lyshader`.** D3DX9 pixel/vertex effects have no shared equivalent yet.
- **Shared Lua 5.1 escape gap (resolved elsewhere, ships with this PR).** The
  shared `crysirror-lua` lexer rejected a Lua 5.1 dialect escape (`\!`) in
  `system/adv/system.lua:84`. ADR 0105's fix
  (`lua: keep unknown string escapes in the 5.1 and LuaJIT dialects`) is part
  of this branch's one `crysirror-lua` commit; the adapter still neither
  rewrites nor normalizes script bytes.
