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

## SATD-prison-examination-flow

**Scope and current location.** The `examination-flow` row of
`rules::BEHAVIOURS` in [`src/rules.rs`](src/rules.rs), anchored at `0x10000a`,
`0xf1bd`, `0x10f10`, `0x11430` and `0x11c93`, and the same row in the
implementation table of the [native inventory](../../docs/native-api/prison.md)
(§4.4, examination flow). The row is `Status::Open`, so touching it returns a
named failure carrying the behaviour name and its first RVA
(`Behaviour::require_implemented`).

**Remaining work.** Recover and implement the whole per-patient examination
flow: the item list, the identity confirmation, the body-part selection, the
no-abnormality and negative/positive result branches, and the end-of-examination
step. The five anchors above are the flow's entry points; the per-screen widget
lists, the result tables and the branches that write the patient record are not
recovered. Nothing in the port stands in for them: an `Open` row fails by name
instead of returning a neutral result.

**Closure evidence.** Implement every branch and verify it through the port's
normal entry points (the `Machine` tick loop over `GameState`), then compare the
record writes against the native branches at the same RVAs. Record the result in
the crate's validation notes and remove this entry and its reference in that
change (ADR 0105).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | Recorded the row under ADR 0105 while landing batch C of the rules port, with the reference at the `examination-flow` row in [`src/rules.rs`](src/rules.rs). | All five anchors and the result branches listed above. |
