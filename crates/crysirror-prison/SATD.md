# Prison self-admitted technical debt

## SATD-prison-save-import

**Scope and current location.** [`src/save.rs`](src/save.rs): `import_save_dat`
and `import_original_save` refuse the original `system\save.dat`
(`fread(..., 0xFDF8, ...)` @ `0x40f56`, behind `fopen_s("system\\save.dat","rb")`
@ `0x40eeb`; 65,016 B; written at `0x30ae6`/`0x310b1`). The port's own state is
carried by `SaveBlob` schema 1 instead, and only `system.dat` bytes
(`fread(..., 0x414, ...)` @ `0x40f1b`) are admitted as an original save.

**Remaining work.** Importing an original `save.dat`. The blob at base VA
`0xc4beca8` is a wholesale dump of the in-memory structures with no header, no
version field and no per-record tag, so the file carries no schema of its own
([`docs/native-api/prison.md` §2.2](../../docs/native-api/prison.md)). Import
needs the field-by-field reconstruction of the 160-byte record layout
(`0x27ce8`) and the rest of the persistent layout in §4.4; reading the file
before that reconstruction would invent field meanings.

**Closure evidence.** A user-provided original `save.dat` imported through the
adapter entry point, with every reconstructed field matched against the §4.4
behaviour evidence and a save/load round trip recorded in
[`docs/validation/prison.md`](../../docs/validation/prison.md).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | `SystemTable` + `SaveBlob` schema 1; original `system.dat` import/export; this refusal added. | The whole `save.dat` import. |
