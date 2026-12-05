# crysirror-prison

Prison / `cabi` native business-simulation SLG for CrySirror.

**Onboarding mode: logic port.** Prison ships no script or bytecode carrier: the
whole game is i386 code plus literals inside `game.exe`, so there is no VM to
adopt and no operation catalogue to enumerate. The original program's logic is
reimplemented in Rust here, against CrySirror's shared services. The name
`prison` is the frozen crate/engine id; the binary is not a NekoPack title (see
[`docs/native-api/prison.md`](../../docs/native-api/prison.md) §1).

The porting inventory is [`rules::BEHAVIOURS`](src/rules.rs): one row per
behaviour group of the reference's §4 tables, each with its first RVA and either
an implementation or a named `Open` failure. A row that is not implemented fails
with its name and RVA; nothing is skipped silently.

## Entry

```sh
./target/release/crysirror play "/path/to/cabi-被隔离的人们"
```

Launch detection reads the folder only:

| Gate | Value |
| --- | --- |
| Layout | `system/system.dat` ∧ `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ no archive container |
| Identity | SHA-256 of `game.exe` = `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67` |
| Layout matched, digest not | `unsupported Prison build <digest>` |

The digest is the identity: the reference build has no `VS_VERSIONINFO` and no
export directory, and every RVA table in this crate is bound to that digest.

## Profile

| Profile | Binary | Architecture | Boundary |
| --- | --- | --- | --- |
| `prison-i386-2026-06` | `game.exe` 926,720 B, SHA-256 above, PDB `Prison.pdb` | PE32 i386, image base `0x400000` | Native logic ported to Rust; window, clock, devices and output owned by the CrySirror host |

One profile exists. `Config::validate` refuses any other profile name, because a
second build is a second set of RVA tables, not an option.

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `game.exe` (read only, hashed and scanned), `pic/**/*.tad`, `sound/{bgm,se,voice}/*.wav`, `system/system.dat`, `Shaders/*.hlsl` | read-only |
| `Mount::Save` (client namespace) | `prison_NNN.sav` per numbered slot, `prison_autosave.sav` | writable, one atomic blob per write |

The installation directory is never written. The text pool is not extracted to
disk: it is rebuilt in memory from the user's own executable at boot.

## Writable namespace

`HostServices::storage(ClientId)` plus `write_atomic` on `Mount::Save`
(`crysirror-core::service`). A [`SaveBlob`](src/save.rs) is one atomic write:
magic, schema, the 1,044-byte `system.dat` blob and the port section. A partial
or foreign blob fails before any live state is replaced.

The original `system.dat` (`fread(..., 0x414, ...)` @ `0x40f1b`) is imported and
exported byte-for-byte. An original `save.dat` is imported by
`save::import_original` as its native image: 21 records of `0xC18` bytes
(`0xFDF8 = 21 x 0xC18` @ `0x40f56`, base VA `0xc4beca8`), one `write_atomic`
blob in the client Save namespace, never the installation. The spans the
profile fixes are named in `save::SLOT_SPANS`/`save::RECORD_SPANS` (day at
`+8`, 13 records at `+0x2f4`, onset/cooldown/trust words); every other span is
carried verbatim and stays the named `Open` of [`SATD.md`](SATD.md). Mapping
those bytes into the port's `GameState` is the residual scope.

## Encoding policy

- The text pool is UTF-16LE inside `game.exe`; the port reads it as UTF-16LE and
  addresses segments by RVA, never by an extracted id table.
- `wsprintfW` conversions are the pool's own set: `%d`, `%s`, `%%`.
- Native path literals use `\`; they are translated to `/` only when building a
  `VfsPath`. No code-page conversion happens anywhere: the program is a wide-char
  build and the port carries no Shift-JIS/GBK decoder.

## Limits

- Zero behavioural evidence from the original program: `game.exe` is never
  executed, and nothing here is a screen or audio observation.
- `Open` rows, each failing by name and RVA: `dialogue-sequencing` (the scene
  flow that supplies pool segment ids), `examination-flow` (recorded in
  [`SATD.md`](SATD.md)), and the per-record update at `0x29480`. The imported
  `save.dat` keeps its unnamed spans as the named `Open` of
  `SATD-prison-save-import`; they are not mapped into `GameState`.
- The day path (`0x27b17`) and its guarded autosave are exposed as
  `PrisonVm::begin_day`; its native caller sits inside the unrecovered screen
  flow, so the port does not invent a timer or an input binding for it.
- The HUD box (origin, 24 px face, wrap width) is a declared port decision: the
  native window layout is the `fixed-width-wrapping` row and is not measured.
- The `sound\{bgm,se,voice}` trigger sites are inline in the unrecovered logic.
  All 186 loader calls are registered ([`audio::TRIGGERS`](src/audio_sites.rs))
  and 176 of them resolve a file number statically; the 10 whose id is computed
  at run time stay `Open` with their RVA. The three channel groups are declared
  at boot and start silent, and no gameplay scene calls
  [`audio::trigger`](src/audio.rs) yet, so nothing here claims a sound of the
  original program was heard.
- Original-save compatibility is limited to `system.dat`; no retail (unpatched)
  layout was inspected.

## Platform matrix

| Target | State | Evidence class |
| --- | --- | --- |
| Desktop (macOS, Windows, Linux; wgpu + winit) | built and unit-tested; no original-program comparison | compilation + synthetic fixtures only |
| Switch (deko3d/NVN) and PS Vita (GXM) | shared render/audio path only; this adapter adds no platform code | not built for this change |

The adapter owns no window, no device, no pixel decoder, no audio decoder and no
shader: composition, text shaping and mixing come from `crysirror-scene`,
`crysirror-wgpu`, `crysirror-text` and `crysirror-audio`.
