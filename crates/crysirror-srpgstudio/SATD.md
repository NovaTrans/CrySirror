# SRPG Studio self-admitted technical debt

## SATD-srpgstudio-mp3-pool

**Scope and current location.** `MediaKind::Mp3` and `media::open_audio` in
[`src/media.rs`](src/media.rs), and the pool
addressing in
[`src/archive/srts.rs`](src/archive/srts.rs).
The affected behaviour is opening an MPEG audio division of `runtime.rts`
through the shared audio service.

**Remaining work.** The shared `crysirror-audio` service has no MPEG audio
decoder, so an MP3 division can be classified, addressed and copied but not
decoded. The gap is in the shared service, not in this adapter: the adapter
routes payloads and holds no codec. In the current retail copy the gap is
latent — the file holds three `ID3` byte runs and all three sit inside PNG and
Ogg payloads, so no division starts with one and no MP3 stream is reachable.
The block closes for any copy whose pool does hold an MP3 division.

**Closure evidence.** The shared audio service accepts an MPEG stream through
`media::open_audio` on a real copy, and the pooled stream decodes with a
non-zero sample rate and frame count. Record the run in
[the validation notes](../../docs/validation/srpgstudio.md), then delete this
entry and its references.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | Recorded the gap while implementing the `SRTS` media pool. `media::open_audio` fails with the id above instead of guessing a decoder; a synthetic MP3 division proves the named failure. | No shared MPEG audio decoder; this copy's three `ID3` runs are inside other payloads, so nothing is addressable yet. |

## SATD-srpgstudio-host-denominator

**Scope and current location.** `DENOMINATOR`, `SATD_DENOMINATOR` and the
[`ROOT_MEMBERS`](src/host_api.rs) table. The affected behaviour is the declared
size of the `root.*` host surface.

**Remaining work.** The surface is the embedded `MyScriptLib` type library
(interface `IRootItem`), and its size is still unknown: the name records are
MIDL-compressed, a record scan recovers 125 printable names, and the `FUNCDESC`
total has not been decomposed. The table therefore states `denominator:
unknown` and holds the exercised members of one copy as a lower bound. The 06.1
probe's figure of 101 distinct members is too high: an exhaustive pass over the
same store finds 98, because three matches sit in comment text —
`// Only this function cannot refer to the root.`,
`// root.resetConsole();` and `// Argument of root.setAppScreenMode.`. Every
reference in the store also sits inside a function body, so no unit touches a
member while it is being evaluated and there is no load-time member set to
pre-register.

**Closure evidence.** Decompose the type library's `FUNCDESC` records, publish
the declared member total in [`DENOMINATOR`](src/host_api.rs) with the same
three evidence columns, and add every declared member that the scripts never
reach as its own row. The comments the 06.1 probe counted as members must stay
counted as comments.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Added the exercised inventory with the 98-member correction. | Declared total open; type library `FUNCDESC` decomposition not done. |

## SATD-srpgstudio-root-open

**Scope and current location.** The `Status::Open` rows of
[`ROOT_MEMBERS`](src/host_api.rs) and `call_root`. The affected behaviour is a
script call to a member whose contract is not established: it fails by name
instead of answering a guessed value.

**Remaining work.** A row is `Handled` only when the retail scripts pin its
whole contract: one argument shape at every call site, a result class fixed by
an expression position that admits one class (`* - / %` on the value, or a
`Math.*` argument), no `try`/`catch` around any call site, and a declarable
dependency. Five members meet that today — `getGameAreaHeight`,
`getGameAreaWidth`, `getMouseX`, `getMouseY`, `getRandomNumber` — because an
arithmetic position fixes the value to a number. The rest answer objects,
booleans or text whose class no call site fixes, are called with optional
arguments (`log`, `msg`, `queryCommand`, `queryGraphicsHandle`,
`querySoundHandle`, `queryTextUI` take 0 and 1), or are used only as an
argument or an assignment source. Their rows carry `Unknown` and refuse calls:

```
    changeScene, closeMap, createEmptyHandle, createResourceHandle, drawAsyncEventData, drawCharChipHpGauge
    drawCharChipStateIcon, drawCharChipSymbol, drawFadeLight, drawMapAll, drawWavePanel, duplicateItem
    endEventCommand, endGame, getAnimePreference, getAppScreenMode, getBacklogCommand, getBacklogCommandCount
    getBaseData, getBaseScene, getChainEvent, getChainEventCount, getCharChipHeight, getCharChipWidth
    getConfigInfo, getCurrentScene, getCurrentSession, getDataEditor, getDefaultMessageLayout, getEventCommandObject
    getEventCommandType, getEventExitCode, getEventGenerator, getExternalData, getGlobalCustomRenderer, getGraphicsManager
    getHpDecoration, getIconDecoration, getIconHeight, getIconWidth, getLargeFaceHeight, getLargeFaceWidth
    getLoadSaveManager, getMapChipHeight, getMapChipWidth, getMaterialManager, getMediaManager, getMetaSession
    getObjectGenerator, getResourceProfiler, getRestPreference, getSceneController, getScreenEffect, getScriptVersion
    getStoryPreference, getSymbolDecoration, getUserExtension, getVideoManager, getViewportX, getViewportY
    isAbsoluteHit, isEventBackgroundVisible, isEventSceneActived, isEventSkipMode, isHighPerfMode, isInputAction
    isInputState, isLargeFaceUse, isMessageBlackOutEnabled, isMessageWindowFixed, isMouseAction, isMouseState
    isOpeningEventSkip, isSystemSettings, isTestPlay, log, msg, openMap
    queryAnime, queryCommand, queryGraphicsHandle, queryScreen, querySoundHandle, queryTextUI
    queryUI, resetGame, resetVisualEventObject, setEventExitCode, setEventSkipMode, setMousePos
    setSelfSwitch, setViewportPos, startBackgroundChange
```

**Closure evidence.** For each name above, establish the argument shapes and the
result class from the type library's `FUNCDESC` or from a native call-site read,
have the adapter answer it from the session, and flip the row to `Handled` with
the enforcement in `call_root` covering the new class. Deleting a name from this
list without a row change would leave a recorded gap uncovered.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded 93 members whose contract the retail scripts leave open. | Every name above: argument shapes and result class unestablished. |

## SATD-srpgstudio-hook-save

**Scope and current location.** The `Save` row of [`HOOKS`](src/host_api.rs) and
`call_hook`. The affected behaviour is the engine calling `ScriptCall_Save`.

**Remaining work.** The `.rdata` hook list names 27 `ScriptCall_*` globals, and
`executive\executive-scriptcall.js` declares 26 of them with their parameter
lists. `ScriptCall_Save` is not declared by any of the 255 units, so its
parameter count and its result are unestablished; the row states `Open` and a
call fails by name rather than passing a guessed argument list. The other 26
rows carry the retail declaration's parameter names.

**Closure evidence.** Read the native call site that passes the save payload —
the engine's save path in `game.exe` — recover the argument count, and either
declare the row `Handled` with that shape or record that the engine calls the
global with no argument. Do not infer the shape from the name `Save`.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the one hook without a script-side declaration. | Argument shape and result class of `ScriptCall_Save`. |

## SATD-srpgstudio-event-params

**Scope and current location.** [`event.rs`](src/event.rs): `EVENT_COMMANDS`,
`Cycle` and `SATD_EVENT_PARAMS`. The affected behaviour is an event command
reading its parameters out of a data record.

**Remaining work.** The 32 classes, their `enterEventCommandCycle` /
`moveEventCommandCycle` overrides and the `EnterResult`/`MoveResult` vocabulary
are read from the store, and `Cycle` drives them. How a class reads its
parameters is established only as an access path: the body calls
`root.getEventCommandObject()` and pulls named accessors off that object
(`isTwoLines()`, `getMessage(i)`, `getIconResourceHandle(i)`,
`getSelfSwitchId(i)` in `eventcommand\eventcommand-choiceshow.js`). The record
layout behind those accessors — per command type, and which part of a record
carries it — is not read, so no row states a parameter list.

**Closure evidence.** Read one command's accessors against the record that feeds
them, publish the per-class parameter list in `EVENT_COMMANDS`, and pass it
through `Cycle` with a test that drives a record-fed command end to end. Then
delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the 32-class cycle and the parameter access path. | Per-class parameter layout inside the data record. |
