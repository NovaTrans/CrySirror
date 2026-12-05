# Aoi / AGS

[Native reference](../../docs/native-api/aoi.md).

Mode: `adopt`. This crate keeps the Aoi-specific native surface (VFS/BOX8
containers, the `AOIEV8` event-script VM, its syscall table, the
`dragon.sav` save files). Image, audio, text and composition mechanisms stay
in the shared CrySirror services: nothing here re-implements a decoder or a
renderer.

ABI profile: `aoi-win32-x86-box8`, i.e. the 32-bit Windows AGS build whose
archives carry version `0x0101`, whose BOX8 bodies are XOR-`0x5F` ciphertext
and whose scripts are `AOIEV8` payloads.

## Status

The landed entry point is the read-only census. `archive`, `media`, `vm`,
`syscalls` and `adapter` are not part of this crate yet, so no game boots and
no adapter is registered. Current coverage is a denominator measurement, not
a playable integration.

- `census::census(&Path) -> Result<Census>` walks a game root without writing:
  `*.vfs` headers and entry-extension histogram, `.box` containers, the
  decrypted `AOIEV8` script headers, the instruction-unit histogram and the
  `dragon.sav` headers. It is the only consumer of the layout constants and
  reports them as `key=value` lines.
- `require_game_dir` turns `AOI_CENSUS_GAME` into the game directory and
  fails with a message naming the variable when it is unset, so a real-data
  run can never pass on an empty set.
- `examples/aoi_census.rs` is the real-data entry point:

  ```
  AOI_CENSUS_GAME=<game root> cargo run --release -p crysirror-aoi --example aoi_census
  ```

Game data, fonts and DLLs are never stored in this repository; the tests build
their VFS/BOX8 fixture byte by byte.

## Measured denominators (one local retail copy, 2026-12-05)

| Fact | Value |
| --- | ---: |
| `*.vfs` archives | 19 |
| VFS entries | 10,599 |
| `.box` containers / scripts | 40 / 352 |
| Decrypted bodies with `AOIEV8` | 352 / 352 |
| Script string-heap entries (SJIS text / ASCII names) | 31,273 / 10,113 |
| Instruction units segmented | 81,548 |
| Defined opcodes / opcodes used by these scripts | 64 / 47 |
| Named `AGS.dll` exports | 198 |

The instruction layout table is validated by exact consumption: all 352 code
sections segment to their declared length with no remainder, and a section
that does not segment stays visible as `unsegmented_scripts` plus an
`unknown=script does not segment: <script>` line instead of being folded into
a neighbour.

## Mounts and namespace

Archive mounting is not implemented here yet. The intended shape is that the
game directory is read-only and the only writable namespace is `dragon.sav`
(native save directory: `dragon.dat` 233 B, `dragon.red` 1548 B with the
8-byte `ARead8\0\0` header). Field meanings inside those files are still
unknown.

## Encoding

Archive entry names are Shift-JIS with a NUL terminator (19-byte field, this
profile's stride 32). Script string heaps are NUL-terminated Shift-JIS; ASCII
entries are resource names (`.iph`, `.box`), the non-ASCII majority is
dialogue text, so message text lives inside the scripts rather than in a
separate file or in `dragon.sav`.

## Platform matrix

| Platform | Builds | Starts | Behaviour | Device |
| --- | --- | --- | --- | --- |
| Desktop (macOS arm64) | yes (`cargo test/check --release`) | n/a (no adapter registered) | census only | n/a |
| Desktop (Windows/Linux) | 未知 | 未知 | 未知 | 未知 |
| Switch | 未知 | 未知 | 未知 | 未知 |
| PS Vita | 未知 | 未知 | 未知 | 未知 |

This crate is device-free and has no window/GPU/audio dependency, so a host
integration does not need platform branches; nothing beyond the local
`cargo test --release` run below has been executed.

## Remaining limits

- Opcode semantics: the operand layout is validated, the meaning of most
  opcodes is not yet mapped to host services (03.4/03.5).
- `iv50` (Indeo 5) video frame decoding has no shared decoder; the video
  syscall can only carry the control-flow contract (ADR 0105).
- BOX8 variants other than `OX8\0` (`AOIMY*`) are outside this profile and are
  rejected instead of being guessed.
- VFS `0x200` (UTF-16 name table) is outside this profile and fails visibly.
- Native save field layout is unknown; `dragon.sav` stays read-only until the
  import/export contract exists.
