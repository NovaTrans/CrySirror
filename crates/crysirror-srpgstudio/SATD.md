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

**Remaining work.** The declared total is established: the embedded `MyScriptLib`
type library parses as an MSFT library with 169 type infos, and interface
`IRootItem` (IID `{936AF951-DAA3-40E5-B20A-16E6B0233778}`, DISPATCH kind)
declares 131 functions, each with its DISPID, its vtable slot and its parameter
list. `DENOMINATOR` now carries that number, and `ROOT_MEMBERS` holds the 98
members this copy's 255 units reach. The 33 declared members the copy never
calls have no call site to read and are deliberately **not** rows:
`setAppScreenMode`, `setAppSoftScreenSize`, `getFullScreenModeFromGameIni`,
`setSoftwareFullScreenInterpolationMode`, `getLanguageCode`,
`getLocalizationFolder`, `setSystemSettings`, `watchTime`, `getElapsedTime`,
`getCycleTime`, `getFPS`, `resetConsole`, `saveScreenShot`,
`createStateInvocation`, `setRandomNumberSeed`, `setGlobalCustomRenderer`,
`setMaxParameter`, `getWindowWidth`, `getWindowHeight`, `getSteamManager`,
`getModManager`, `getUserFileManager`, `getCustomizationOptionsManager`,
`getEventCommandIndex`, `appendBacklogCommand`, `changeInputDevice`,
`getInputDeviceType`, `getKeyBinding`, `setKeyBinding`, `getGamepadBinding`,
`setGamepadBinding`, `readTestFile` and `writeTestFile`. A row is added for one
of them only when a unit's call site gives it something to answer; the declared
shape is already in this reference.

**Closure evidence.** The gap is closed for the denominator itself; what stays
open is the row coverage of the 33 unexercised members. Delete this entry when
either every declared member has a row or the reference states that the copy's
exercised set is the scope.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Added the exercised inventory with the 98-member correction. | Declared total open; type library `FUNCDESC` decomposition not done. |
| 2026-12-06 | 06.8 decomposed the type library: 169 type infos, 131 `IRootItem` functions, `DENOMINATOR` = 131. | The 33 never-called members have no rows. |

## SATD-srpgstudio-root-open

**Scope and current location.** The `Status::Open` rows of
[`ROOT_MEMBERS`](src/host_api.rs) and `call_root`. The affected behaviour is a
script call to a member whose answer the port cannot produce: it fails by name
instead of answering a guessed value.

**Remaining work.** 06.8 decomposed the type library and read the handler body
of every member, so each row now states the class its `FUNCDESC` declares and
38 of the 98 answer. The 60 that stay `Open` have a complete shape and a handler
step the port has no service for; each row names its own handler address and the
reason, and the reasons group into five kinds:

* **Renderer** — `drawAsyncEventData`, `drawCharChipHpGauge`,
  `drawCharChipStateIcon`, `drawCharChipSymbol`, `drawFadeLight`, `drawMapAll`,
  `drawWavePanel`.
* **Scene and map driver** — `changeScene`, `openMap`, `closeMap`, `endGame`,
  `resetGame`, `resetVisualEventObject`, `startBackgroundChange`,
  `endEventCommand`, `getEventCommandObject`, `msg`.
* **Object graph** — the interface getters and the decoration/query lookups:
  `getCurrentSession`, `getMetaSession`, `getBaseData`, `getExternalData`,
  `getConfigInfo`, `getUserExtension`, `getAnimePreference`,
  `getStoryPreference`, `getRestPreference`, `getLoadSaveManager`,
  `getGraphicsManager`, `getMediaManager`, `getVideoManager`,
  `getMaterialManager`, `getSceneController`, `getDataEditor`,
  `getScreenEffect`, `getResourceProfiler`, `getObjectGenerator`,
  `getEventGenerator`, `getGlobalCustomRenderer`, `getHpDecoration`,
  `getSymbolDecoration`, `getIconDecoration`, `getDefaultMessageLayout`,
  `getChainEvent`, `getBacklogCommand`, `getBacklogCommandCount`, `queryAnime`,
  `queryUI`, `queryTextUI`, `queryScreen`, `queryCommand`,
  `queryGraphicsHandle`, `querySoundHandle`, `duplicateItem`.
* **Handle table** — `createEmptyHandle`, `createResourceHandle`.
* **Input code space** — `isInputAction`, `isInputState`, `isMouseAction`,
  `isMouseState`, `setMousePos`: the handler forwards the script's `value` to
  the input device at `[0x510550]`, and the port has no map from the engine's
  input code enum to its host input.

Each row also carries its handler's first foreign step, so the reason is
verifiable without reading this list:

```
    changeScene, closeMap, createEmptyHandle, createResourceHandle, drawAsyncEventData,
    drawCharChipHpGauge, drawCharChipStateIcon, drawCharChipSymbol, drawFadeLight, drawMapAll,
    drawWavePanel, duplicateItem, endEventCommand, endGame, getAnimePreference, getBacklogCommand,
    getBacklogCommandCount, getBaseData, getChainEvent, getConfigInfo, getCurrentSession,
    getDataEditor, getDefaultMessageLayout, getEventCommandObject, getEventGenerator,
    getExternalData, getGlobalCustomRenderer, getGraphicsManager, getHpDecoration,
    getIconDecoration, getLoadSaveManager, getMaterialManager, getMediaManager, getMetaSession,
    getObjectGenerator, getResourceProfiler, getRestPreference, getSceneController, getScreenEffect,
    getStoryPreference, getSymbolDecoration, getUserExtension, getVideoManager, isInputAction,
    isInputState, isMouseAction, isMouseState, msg, openMap, queryAnime, queryCommand,
    queryGraphicsHandle, queryScreen, querySoundHandle, queryTextUI, queryUI, resetGame,
    resetVisualEventObject, setMousePos, startBackgroundChange
```

**Closure evidence.** For each name above, add the service the handler step
needs — the renderer for the draw rows, the scene driver for the map/scene rows,
the object graph for the interface getters, a handle table for the two
`create*` rows and the input code map for the five input rows — have the
adapter answer it from that service, and flip the row to `Handled`. Deleting a
name from this list without a row change would leave a recorded gap uncovered.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded 93 members whose contract the retail scripts leave open. | Every name above: argument shapes and result class unestablished. |
| 2026-12-06 | 06.8 established every shape from the type library and every value source from the handler bodies; 33 rows answer and 60 remain. | The five service families listed above. |

## SATD-srpgstudio-project-fields

**Scope and current location.** `Project` and `Session::new` in
[`src/adapter.rs`](src/adapter.rs), and the rows of
[`ROOT_MEMBERS`](src/host_api.rs) whose `Dependency` is
`Dependency::ProjectRecord`.

**Remaining work.** Eleven members read the project record through
`[0x503270]+offset` (large-face `+0x6B0`/`+0x6B4`/`+0x6B8`, message black-out
`+0x6C4`, fixed window `+0x6C8`, character chip `+0x6F8`/`+0x6FC`, icon
`+0x700`/`+0x704`, map chip `+0x708`/`+0x70C`) and one reads its opening-skip
flag at `+0x5F4` behind the console gate. The record itself is not decoded: it
lives in the addressed bulk of `data.dts`, whose per-record transform 06.2
recovered but whose record layout is unread. The port therefore answers the
value a zeroed record would hold, so a copy whose project sets, say, a 32-pixel
character chip is answered `0` until the record is decoded. The same gate
applies to the session flags whose source is `game.ini` (`isTestPlay`) and to
the engine-object flags (`isHighPerfMode`, `isAbsoluteHit`, `getAppScreenMode`).

**Closure evidence.** Decode the project record, fill `Project` from it, record
the run in [the validation notes](../../docs/validation/srpgstudio.md), and
delete this entry. The rows themselves do not change: they already read the
field, so the fix is one decode and no row edit.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | 06.8 added the project-record fields the handlers address and answers them from a zeroed record. | The record layout and the values of one real copy. |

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

**Remaining work.** The step and the range are established: the handler at
`0x426F40` advances the state at `[0x503118]` with `state = state * 0x343FD +
0x269EC3` and answers `(state >> 16) & 0x7FFF`, which is the C library's
linear congruential generator followed by the usual high-bit mask, so the answer
is an integer in `[0, 32767]`. What is still open is the *seed*: the state field
is zero-filled at load and this copy's first call was not observed, so whether
the engine seeds it (and from what) is not established. The port starts the same
field at a fixed seed so a run is reproducible; a script that compares a value
across two runs, or that depends on the engine's own first draw, will differ
until the seed source is read.

**Closure evidence.** Read the native seeding path — whether `srand` is called
and with what argument — start the port's `stream` from the same value, and
record the observed distribution in
[the validation notes](../../docs/validation/srpgstudio.md). Then delete this
entry. The step itself needs no change: it already mirrors the handler.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the fixed-seed `[0, 1)` answer while wiring the five answering members. | Range, seed source and distribution of the native stream. |
| 2026-12-06 | 06.8 read the handler: the step is the C `rand()` LCG and the answer is an integer in `[0, 32767]`; the port now mirrors the step. | The seed source, and so the first value of a run. |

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
