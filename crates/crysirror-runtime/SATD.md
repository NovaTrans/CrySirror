# crysirror-runtime self-admitted technical debt

## SATD-crysirror-runtime-translation-override

**Scope and current location.** [`src/translation.rs`](src/translation.rs) and
the `SharedHost::submit` replacement point in
[`src/runtime.rs`](src/runtime.rs). The affected behaviour is host-mounted
`pc2android-l10n.tsv` tables replacing submitted text runs between an
adapter's `HostServices::submit` and `SceneState::apply_batch`, with
`Status.translation` counters exposed through `Runtime::translation_status`.

**Remaining work.** The mechanism is a runtime, string-level bridge until
localized text has a resource-level home: whole-string exact match only
(no substring, template or regex), so formatted strings such as
`DATA  %d` / `DAY   %d` that are composed at run time stay untranslated and
are only counted as misses. A source text used with two different meanings
cannot carry two targets (the table is keyed by source; the duplicate-source
load check rejects the second row). Replacement happens after each adapter's
own line breaking, so a longer target can overflow or clip a fixed-width box;
that risk is accepted here and must be judged from placement screenshots at
the translation-face acceptance, never by shrinking the font or clipping.
The artifact writer, language gate and staged-tree fingerprint recomputation
live on the staging side (pc2android `localization_table` / adapters); this
crate only validates the mounted artifact.

**Closure evidence.** ADR 0105 records that this bridge is the accepted
translation mechanism, or localized text moves into resources and the
replacement point is deleted. Either way, the five-engine translation-face
acceptance (three reachable text faces per engine, `Status.translation`
counters plus placement screenshots) must be green first; then delete this
entry and its references, including the ADR reference in `src/translation.rs`.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | Recorded while adding the override loader, submit replacement and counters (leaf 09.2a of the 09-localization domain). Malformed tables (header, engine prefix, single `build`, empty source/target, duplicate source) fail by name before any VM starts; unmatched runs keep their original text. | Format strings composed at run time are not covered; per-source duplicate meanings are rejected; post-line-break box overflow is checked only at acceptance; artifact generation and drift fingerprints are owned by the staging tooling. |
