# Pasture self-admitted technical debt

## SATD-pasture-save-import

**Scope and current location.** [`src/save.rs`](src/save.rs): the spans of the
native `0xC18`-byte save record that the implemented title archive does not
name, listed as `Open:` rows in `SLOT_SPANS` and `RECORD_SPANS`, and the mapping
of an imported image into [`GameState`](src/rules.rs). The import itself is landed:
`import_original` validates the 65,016-byte image (21 × `0xC18`, `0xFDF8` @
`0x40f56`) and commits it with `write_atomic` to the client Save mount;
`read_original` returns the same bytes.

**Remaining work.** Naming the unnamed spans of a record (the header before the
day word, the `+0x0c..+0x2f4` band, the `+0xb14..+0xc18` tail, and the
unlisted words of each patient record) and resuming a session from a record:
which record the UI selects, and how each word feeds the rules and state
machine. The established anchors are the day word at `+8`, the 13 patient
records at `+0x2f4`, and the onset/cooldown/trust words at `+0`, `+0x24` and
`+0x78`. Reading a value whose meaning is not established would invent a field,
so the bytes stay opaque until the accessing bodies fix each one.

**Closure evidence.** A user-provided original `save.dat` imported through the
adapter's host-facing entry, each reconstructed field matched against its
accessing body, and a save/load round trip recorded in
[`docs/validation/pasture.md`](../../docs/validation/pasture.md).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | `SystemTable` + `SaveBlob` schema 1; original `system.dat` import/export; `save.dat` refused as a named `Open`. | The whole `save.dat` import. |
| 2026-12-06 | 08.12: `import_original`/`read_original` import the 21 × `0xC18` image byte-for-byte; the established spans are named and the rest stay `Open`. | The unnamed spans and the mapping into `GameState`. |
| 2026-12-06 | 08.13: entry renamed `SATD-prison-save-import` → `SATD-pasture-save-import` with the engine-level crate; the record layout is the title archive's and the scope is unchanged. | Unchanged. |

## SATD-pasture-examination-flow

**Scope and current location.** The `examination-flow` row of
`rules::BEHAVIOURS` in [`src/rules.rs`](src/rules.rs), anchored at `0x10000a`,
`0xf1bd`, `0x10f10`, `0x11430` and `0x11c93`, and the same row in the
implementation table of the [native inventory](../../docs/native-api/pasture.md)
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
