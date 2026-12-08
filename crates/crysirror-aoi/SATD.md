# SATD: crysirror-aoi

Deliberate, registered debt under ADR 0105. Each item names what is missing, the
evidence that it is missing, and what would retire it. None of these is a silent
gap: every one fails by name or is recorded at the instruction that needs it.

| # | Item | Evidence | Retire when |
| --- | --- | --- | --- |
| 1 | Indeo 5 (`iv50`) movie frames | `0xe1` reaches `_CTaskMoviePlay@16(name,0x1002,0,0)` (`0x40514f`); the crate has no `iv50` decoder and the syscall status is `Open` | a shared video decoder can produce frames from the `.avi` payloads (`dragon.avi`, `dragon2.avi`, `dragon3.avi`) |
| 2 | `dragon.sav` field layout | `dragon.dat` (233 bytes) and `dragon.red` (1548 bytes, `ARead8` magic) are only size- and head-identified by `census`; no export/import is implemented | the record layout is read from `AGS.dll`/`Dragon.exe` and a round-trip is validated against a copy |
| 3 | `0x52`/`0x53` draw operands | three integers are recorded verbatim; the scene node uses the decoded extent and the third operand as `z` | `_AgsSpritePossSet@12`/`_AgsSpriteRectangulSet@8` argument meaning is established |
| 4 | `0x07` wait unit | the handler passes the value straight to `_CTaskWait@16`; four other call sites pass 2, 20, 20000 and -1 with different tails, so no factor exists statically | a call site converts a known millisecond value, or a timed run is measured |
| 5 | 22 captured (`Open`) opcodes | `Machine::unmapped()` carries each one with its handler address: `0x30`..`0x33`, `0x39`, `0x40`, `0x50`, `0x60`..`0x62`, `0x66`, `0x70`, `0x72`..`0x77`, `0x80`, `0x81`, `0xe2`, `0xe3` | the native effect of each handler body is read and mapped to a shared service |
| 6 | 135 unreached `AGS.dll` exports | only 63 of the 198 exports are reachable from the instruction handlers; the rest have no script path in this profile | a script in this profile reaches one of them |
| 7 | `tools/native_api_inventory.py` has no `aoi` profile | the dispatch tables in `docs/native-api/aoi.md` are maintained by hand and cross-checked by `tests/adapter.rs::test_syscall_inventory_covers_all_profile_entries` | the generator gains an `aoi` profile |
| 8 | UI menu state (`0x60`..`0x77`, `0x80`, `0x81`) | the handlers call `0x41d630`/`0x41ebb2`/`0x41ecdf`/`0x41ed84`/`0x423809`/`0x423a1c`; that task tree is not modelled | the menu task tree is read and mapped to shared UI services |
| 9 | Console hosts | PS Vita and Switch are `not connected` in the README matrix: no host path exists for this adapter | a console host registers the factory and runs a scripted boot |
