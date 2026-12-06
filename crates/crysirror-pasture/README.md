# crysirror-pasture

Pasture: the private engine behind パスチャーソフト titles, and its first
title archive (`Prison` / `cabi`) for CrySirror.

**Onboarding mode: logic port.** Pasture ships no script or bytecode carrier:
a title is i386 code plus literals inside `game.exe`, so there is no VM to
adopt and no operation catalogue to enumerate. The implemented title archive's
logic is reimplemented in Rust here, against CrySirror's shared services. The
binary is not a NekoPack title (see
[`docs/native-api/pasture.md`](../../docs/native-api/pasture.md) §1).

## Boundary: engine format and title archive

| Layer | What it is | Where |
| --- | --- | --- |
| Engine (`pasture`) | PE32 i386 image, `.tad` picture containers, exe-embedded UTF-16LE text pool, the 261-word `system.dat`, the HLSL shader pair, `system/save.dat` record layout | recognised from the folder structure; shared by the engine's titles |
| Title archive (`prison-i386-2026-06`) | The `Prison` build's RVA tables, day/economy/trust/outbreak rules, save slot layout, HUD line and audio trigger schedule | the only implemented archive; everything under `rules`, `save`, `story`, `render` and `audio_sites` |

Only one title archive exists, so `Config::validate` accepts one ABI profile and
the executable digest selects that archive at boot. A build outside
[`text::TITLE_ARCHIVES`](src/text.rs) is refused by name with every implemented
archive listed: the port never runs another title under these RVA tables.

Second-hand evidence for the shared engine (⚠️ forum posts, not re-measured
here): other パスチャーソフト titles ship the same `system.dat` (Sodom-R) and
`.tad` (Cyborpunk Crisis) files, and the circle's catalogue is about 41 titles.
No second title was analysed, so the format layer is what those posts support;
this crate's rules and tables remain one archive's.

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
| Structural fingerprint (engine) | `system/system.dat` ∧ `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ `game.exe` ∧ no archive container |
| Title archive (digest) | SHA-256 of `game.exe` = `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67` → `prison-i386-2026-06` |
| Fingerprint matched, archive not | `unsupported Pasture title archive <digest>` with the implemented archives listed |

The structure is the engine's identity; the digest is the title selector. The
reference build has no `VS_VERSIONINFO` and no export directory to key on, and
every RVA table in this crate belongs to one archive.

## Profile

| Profile | Binary | Architecture | Boundary |
| --- | --- | --- | --- |
| `pasture-i386-2026-06` (engine ABI); title archive `prison-i386-2026-06` | `game.exe` 926,720 B, SHA-256 above, PDB `Prison.pdb` | PE32 i386, image base `0x400000` | Native logic ported to Rust; window, clock, devices and output owned by the CrySirror host |

`Config::validate` refuses any profile other than the ABI profile, because the
title archive is selected from the executable, not configured. A second build is
a second set of RVA tables and a new archive, not an option.

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `game.exe` (read only, hashed and scanned), `pic/**/*.tad`, `sound/{bgm,se,voice}/*.wav`, `system/system.dat`, `Shaders/*.hlsl` | read-only |
| `Mount::Save` (client namespace) | `prison_NNN.sav` per numbered slot, `prison_autosave.sav` | writable, one atomic blob per write |

The installation directory is never written. The text pool is not extracted to
disk: it is rebuilt in memory from the user's own executable at boot. The
`prison_` save names are the title archive's namespace and stay unchanged, so
saves written by the implemented archive keep loading.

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
archive fixes are named in `save::SLOT_SPANS`/`save::RECORD_SPANS` (day at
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
- One title archive only. The engine's other titles share the format layer, not
  the RVA tables, rules or save layout; they need their own archive.
- `Open` rows, each failing by name and RVA: `dialogue-sequencing` (the scene
  flow that supplies pool segment ids), `examination-flow` (recorded in
  [`SATD.md`](SATD.md)), and the per-record update at `0x29480`. The imported
  `save.dat` keeps its unnamed spans as the named `Open` of
  `SATD-pasture-save-import`; they are not mapped into `GameState`.
- The day path (`0x27b17`) and its guarded autosave are exposed as
  `PastureVm::begin_day`; its native caller sits inside the unrecovered screen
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
