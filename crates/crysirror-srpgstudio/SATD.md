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

**Scope and current location.** [`event.rs`](src/event.rs): `COMMAND_CLASSES`,
`command_class`, `decode_record_list` and `SATD_EVENT_PARAMS`. The affected
behaviour is a command record whose class layout is not established: it fails by
name instead of borrowing a neighbour's field order.

**Remaining work.** Five command classes now state their record layout, read out
of their `load` — `MessageErase` (1), `StillMessage` (3), `MessageScroll` (100),
`MessageTitle` (101) and the first two words of `ChoiceShow` (103). What is still
unread is type `0` (`MessageShow`, the command every scenario starts with and the
one id the factory at `0x485690` has no case for), the ids the factory builds
without a read `load` (`2`, `0x64`..`0x67`, `0xC8`..`0xCC`, `0x12C`..`0x130`,
`0x190`..`0x195`, `0x1F4`..`0x1FF`, `0x3E8`..`0x3EB`, `0x44C`..`0x44F`,
`0x4B0`..`0x4B3`, `0x514`/`0x515`, `0x578`..`0x57C`, `0x5DC`..`0x5E0`,
`0x640`..`0x648`, `0x6A5`, `0x708`), and the tail of `ChoiceShow`'s `load` after
its second word. `MessageErase` has no class among the 32 the store ships, so its
cycle side is open too: whether `game.exe` implements it alone was not read.

**Closure evidence.** Read those `load` bodies, publish each field order in
`COMMAND_CLASSES` (or state the class the EXE implements alone), and extend
`tests/event.rs` so one record of each decoded class drives its cycle. Then
delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the 32-class cycle and the parameter access path. | Per-class parameter layout inside the data record. |
| 2026-12-06 | Published five record layouts (`load` addresses and field orders) and the factory's case spans; every other id now fails by name with its type and offset. | Type `0`, the ids without a read `load`, the tail of `ChoiceShow`, and `MessageErase`'s cycle. |

## SATD-srpgstudio-event-container

**Scope and current location.** `SATD_CONTAINER`, `SrpgVm::read_data` and
`SrpgVm::present` in [`src/adapter.rs`](src/adapter.rs). The affected behaviour is
addressing an installed copy's event commands.

**Remaining work.** The data section and its records decode: the `_dynamic` key
is established, the section's key copy is checked against `system.dat[8..24]`,
the list grammar (`u32 count`, then `count × { u32 index, <fields> }`) is
implemented, five command classes state their field order, and
[`src/event.rs`](src/event.rs)'s `Machine` runs the enter/move cycle one frame at
a time. Two things are still missing before a copy can advance a scenario. First,
the container that maps a list to its class: the class is fixed for a whole list
and the factory keys by command type, but the structure that orders those lists —
a type tag before each record, or a page index into per-type lists — was not
located, so nothing says which list is a command list or which record a page
starts at. Second, `root.getEventCommandObject()` is one of the `Open` rows of
[`SATD-srpgstudio-root-open`](#satd-srpgstudio-root-open), so a decoded record
cannot yet be handed to its class body for an answer. Until both exist the
session boots, decodes the section, hands the host one frame boundary and parks
at `WaitForInput`, reporting that by name instead of drawing an empty scene.

**Closure evidence.** Read the container in `game.exe`, address one page's
commands out of a real record list, build the command object a class body reads,
and observe that copy reaching a frame in
[the validation notes](../../docs/validation/srpgstudio.md). Then delete this
entry and the `parked` diagnostics field.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the boundary while implementing the port: the session boots and parks, and says so once instead of pretending to run. | The whole driver: record layout, command instances, hook order, input consumption. |
| 2026-12-06 | Narrowed it: the data section decrypts through the port, its key copy is checked, the record grammar and five command layouts are decoded, and the frame machine runs; the boundary is now the list-to-class container and the command object. | The container that orders the lists, and `root.getEventCommandObject()`'s answers. |

## SATD-srpgstudio-random-number

**Scope and current location.** `SATD_RANDOM` and `Session::random` in
[`src/adapter.rs`](src/adapter.rs); the `getRandomNumber` row of
[`ROOT_MEMBERS`](src/host_api.rs). The affected behaviour is the value a script
receives from `root.getRandomNumber()`.

**Remaining work.** The row's class is fixed — an arithmetic call site consumes it
as a number — but neither the range nor the seed is established: no call site
multiplies or bounds the result in a way that names its distribution, and the
native stream's seed is not observable from the bytes. The port answers from a
fixed-seed session stream in `[0, 1)`, so a run is reproducible; a script that
expects an integer range would see a different distribution from the original.

**Closure evidence.** Read the native `getRandomNumber` implementation, record its
range and its seed source in [`src/host_api.rs`](src/host_api.rs), answer
accordingly, and add the observed distribution to
[the validation notes](../../docs/validation/srpgstudio.md). Then delete this
entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the fixed-seed `[0, 1)` answer while wiring the five answering members. | Range, seed source and distribution of the native stream. |

## SATD-srpgstudio-game-area

**Scope and current location.** `GAME_AREA` in
[`crates/crysirror-launch/src/detect/srpgstudio.rs`](../../crates/crysirror-launch/src/detect/srpgstudio.rs)
and `Config::screen` in [`src/adapter.rs`](src/adapter.rs). The affected behaviour
is the game area the host presents and the value `root.getGameAreaWidth()` /
`root.getGameAreaHeight()` answer.

**Remaining work.** The project's own size record sits inside the encrypted
`data.dts` bulk whose record layout is unread, so the launch plan carries a
placeholder `640×480` and the port answers the same value. Nothing renders yet,
so the value only sizes the window; a copy with another project size would be
presented at the wrong shape once frames exist.

**Closure evidence.** Decode the project record that carries the game area, have
`detect` write that value into both the plan's `canvas` and the client config,
and observe the host presenting it on a real copy. Then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the placeholder while adding detection and the port. | The project record's location and value. |
