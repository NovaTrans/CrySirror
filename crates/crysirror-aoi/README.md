# crysirror-aoi

Aoi / AGS engine surface for CrySirror in **`adopt`** mode: the crate implements
the engine's own semantics over CrySirror's shared capabilities instead of
carrying a second renderer, mixer or decoder.

ABI profile: **`aoi-win32-x86-box8`** — the 32-bit Windows AGS build that stores
VFS version `0x0101`, BOX8 bodies as XOR-`0x5F` ciphertext and event scripts as
`AOIEV8` payloads.

## Entry point

`Dragon.exe` allocates the `GameStart` task at `0x422ce0`; its body `0x422d72`
calls `0x402334(work, "pro.box", 0, 0)`, so the first executed script is
`box.vfs/pro.box`, entry `pro00.txt`. `native::game_start` opens exactly that
pair and `adapter::AoiVm` boots it from a configured game directory.

The title frame is **not** a script draw: `0x409d32` allocates a native `Title`
task whose body `0x409d74` loads `tit_a00..a05.iph`, `tit_b00..b21.iph` and
`logoani.iph` from its literal pool, and no script string heap references any of
them. `native::boot_title` reproduces that task minimally through the shared
`aoi/iph` decoder. `adapter::AoiVm::step` runs it once, on the step that ends
the boot script, and then waits for input instead of ending the session — the
title screen is the task the boot chains, not a script result.

## Mounts

* `*.vfs` archives are mounted through the shared `aoi/vfs` reader in
  `crysirror-formats-arc`; this crate only enumerates files and indexes entries.
* BOX8 containers (`AOIBOX8\0`, 16-byte header, 24-byte rows) are parsed here;
  entry bodies are XOR-`0x5F` ciphertext and are decrypted on read.
* Entries an archive carries twice (`etc.vfs` and `ev.vfs` both hold 205
  `ev*.iph` names with different bodies) are not resolved silently: `Mount::read`
  refuses and `Mount::read_in` names the archive.
* Image entries go to the shared `aoi/iph`/`aoi/agf` decoders, audio to the
  shared `aoi/aog` transform. No pixel or PCM decoder exists in this crate.
* `0x42` synthesizes `se%03d.wav` from a number rather than a string. A name one
  archive carries is published as `__aoi/<stem>/<entry>`; a name no archive
  carries stays bare for the host root lookup; a name two archives carry is
  refused like `read`.

## Writable namespace

The only native writer is the save pair `dragon.sav/dragon.dat` +
`dragon.sav/dragon.red`. `dragon.dat` carries an `ARead8` magic in the
`dragon.red` companion; the field layout is **not** established, so:

* no save file is written by this crate, and
* `VmAdapter::export_original_save`/`import_original_save` stay unsupported
  until the layout is read, rather than writing a guessed format into
  `dragon.sav`.

## Encoding policy

Script string heaps are kept as raw bytes. The retail copy is Shift-JIS for the
message text and ASCII for resource names; decoding decisions belong to the
shared text service, so this crate never transcodes a name it resolves. Names are
matched case-insensitively after `\` → `/` normalisation.

## Limits and remaining gaps

* 24 of the 47 opcodes the retail scripts use dispatch with an established
  effect; 22 are `Open` in their captured form — the operand layout is fixed and
  the request lands in `Machine::unmapped()`, the instruction advances and the
  machine warns once per opcode, with nothing invented; 1 (`0xe1`,
  `_CTaskMoviePlay`) is `Open` and refuses by name because the frames are Indeo
  5 and no shared decoder exists (ADR 0105). See `docs/native-api/aoi.md` and
  `SATD.md`.
* `0x52`/`0x53` carry three integers whose meaning is unestablished: the scene
  node uses the decoded extent and the third operand as `z`.
* The `0x07` wait unit is **推断** (milliseconds assumed): the handler passes the
  value straight to `_CTaskWait@16` with no conversion.
* `tools/native_api_inventory.py` has no `aoi` profile, so the dispatch tables in
  `docs/native-api/aoi.md` are maintained by hand and cross-checked by
  `tests/adapter.rs`. The generator itself fails on the upstream baseline
  (`CMVS no-effect routes disagree with the recorded x64 dispatcher`), so its
  `--check` is not a usable gate and the `docs/native-api/README.md` index row is
  kept in sync by hand.

## Platform matrix

States per cell: **not connected** (no host path), **source implemented** (code
exists in this crate), **release compiled** (`cargo test -p crysirror-aoi
--release` builds it), **behavior observed** (a run over the retail copy
produced it).

| Target | VM + syscalls | Shared image/audio | Host registration |
| --- | --- | --- | --- |
| Desktop (macOS, local toolchain) | release compiled, behavior observed | release compiled, behavior observed | source implemented |
| Desktop (Windows) | release compiled (same crate, no per-OS code) | release compiled | source implemented |
| Desktop (Linux) | release compiled (same crate, no per-OS code) | release compiled | source implemented |
| PS Vita | not connected | source implemented | not connected |
| Switch | not connected | source implemented | not connected |
| Headless replay (`RecordingHost`) | release compiled, behavior observed | release compiled, behavior observed | not connected |

"Behavior observed" means the `census`, the sparrow replay and the native title
task ran over one local retail copy that is read-only and never committed. It
does not mean a playable game: `crysirror play` wiring is host-side work outside
this crate.
