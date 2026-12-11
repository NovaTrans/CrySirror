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
of every member, so each row states the class its `FUNCDESC` declares; 06.11b
answered the last two object getters from the decoded project block, 06.10
answered the title setup surface (`getCurrentSession` and the material and
decoration factories) from the session objects the stock `SetupControl.setup`
reaches, the input-action leaf answered the three device-table queries from
the admitted input frame, and the 2026-12-10 title-menu leaf answered `endGame`
as the adapter's terminal yield. 64 of the 98 rows now answer. The 34 that stay
`Open` have a complete shape and a handler step the port has no service for;
each row names its own handler address and the reason, and the reasons group
into five kinds:

* **Renderer** — `drawCharChipHpGauge`,
  `drawCharChipStateIcon`, `drawCharChipSymbol`, `drawFadeLight`, `drawMapAll`,
  `drawWavePanel`.
* **Scene and map driver** — `changeScene`, `closeMap`,
  `resetGame`, `resetVisualEventObject`, `startBackgroundChange`,
  `endEventCommand`, `msg`.
* **Object graph** — the interface getters and the decoration/query lookups:
  `getAnimePreference`, `getStoryPreference`, `getRestPreference`,
  `getVideoManager`, `getDataEditor`, `getResourceProfiler`,
  `getObjectGenerator`, `getEventGenerator`, `getGlobalCustomRenderer`,
  `getDefaultMessageLayout`, `getChainEvent`, `getBacklogCommand`,
  `getBacklogCommandCount`, `queryAnime`, `queryScreen`,
  `queryCommand`, `queryGraphicsHandle`, `duplicateItem`.
* **Handle table** — `createEmptyHandle`, `createResourceHandle`.
* **Input device** — `setMousePos`: the handler `0x425520` forwards the
  position to the input device at `[0x510550]` and then to the cursor calls at
  `[0x4C5374]/[0x4C537C]`; the port warps no OS cursor and feeds no device
  pointer, so the call stays unmodelled. The three action/state queries this
  family also carried (`isInputAction`, `isMouseAction`, `isMouseState`) now
  answer from the admitted frame; the ids they cannot bind are recorded in
  `SATD-srpgstudio-input-buttons`.

Each row also carries its handler's first foreign step, so the reason is
verifiable without reading this list:

```
    changeScene, closeMap, createEmptyHandle, createResourceHandle, drawCharChipHpGauge,
    drawCharChipStateIcon, drawCharChipSymbol, drawFadeLight, drawMapAll, drawWavePanel,
    duplicateItem, endEventCommand, getAnimePreference, getBacklogCommand,
    getBacklogCommandCount, getChainEvent, getDataEditor, getDefaultMessageLayout,
    getEventGenerator, getGlobalCustomRenderer, getObjectGenerator, getResourceProfiler,
    getRestPreference, getStoryPreference, getVideoManager, msg, queryAnime, queryCommand,
    queryGraphicsHandle, queryScreen, resetGame, resetVisualEventObject, setMousePos,
    startBackgroundChange
```

**Closure evidence.** For each name above, add the service the handler step
needs — the renderer for the draw rows, the scene driver for the map/scene rows,
the object graph for the interface getters, a handle table for the two
`create*` rows and a cursor service for `setMousePos` — have the
adapter answer it from that service, and flip the row to `Handled`. Deleting a
name from this list without a row change would leave a recorded gap uncovered.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded 93 members whose contract the retail scripts leave open. | Every name above: argument shapes and result class unestablished. |
| 2026-12-06 | 06.8 established every shape from the type library and every value source from the handler bodies; 33 rows answer and 60 remain. | The five service families listed above. |
| 2026-12-06 | 06.9 read `getEventCommandObject`'s wrapper table and `MessageShow`'s interface, so that row answers an object; 59 remain. | The five service families; wrapper interfaces other than `MessageShow`'s are recorded in `SATD-srpgstudio-event-params`. |
| 2026-12-07 | 06.11b answered `getConfigInfo`/`getUserExtension` from the decoded project block; the list above is re-derived from the table (52 answered, 46 open), dropping the object rows the title leaves answered earlier. | The 46 names above and their five service families; `isUnitCommandMovable` stays Open per member under `SATD-srpgstudio-project-config`. |
| 2026-12-07 | 06.10 answered `getCurrentSession` and the material/decoration factories from the session objects the title setup reaches; the list above is re-derived (57 answered, 41 open). `queryUI`/`queryTextUI` stay Open because the project UI/text UI tables are not decoded; they are the title draw layer's next named stop. | The 41 names above and their five service families. |
| 2026-12-07 | The title-draw leaf decoded the project UI table (class 0x2BF, loader 0x481620) and text-UI table (class 0x2C0, loader 0x4816C0), answered `queryUI` (null on the resolver's selector-2 branch), `queryTextUI` (getColor from the loader-swapped record colour) and `drawAsyncEventData` (no-op: no renderer); the list above is re-derived (60 answered, 38 open). The retail title frame commits (`title_draws=4`). | The 38 names above; the title tables' picture/font mapping is recorded as `SATD-srpgstudio-project-ui`. |
| 2026-12-08 | The input-action leaf answered `isInputAction`/`isMouseAction`/`isMouseState` from the admitted input frame (pressed word, held word, pointer delta, wheel latches; handlers `0x425CE0`/`0x425600`/`0x4255D0`, tables `0x458600`/`0x4586e0`/`0x4586a0`, polls `0x458060`/`0x458ae0`); the list above is re-derived (63 answered, 35 open). The engine ids with no host surface are recorded as `SATD-srpgstudio-input-buttons`. | The 35 names above; `setMousePos` and its cursor service. |
| 2026-12-10 | The title-menu leaf answered `endGame`: the handler `0x426F90` posts a window-close message through `[0x4C5390]`, and the port records the request in its session and answers `VmYield::Halted` after the calling frame commits — the shared adapter port's terminal yield, so the title's label_3 item closes the game cleanly (the desktop host closes when every session halted). The list above is re-derived (64 answered, 34 open). | The 34 names above; `setMousePos` and its cursor service. |

## SATD-srpgstudio-input-buttons

**Scope and current location.** `input_key_mask` and the `isInputAction`,
`isMouseState` and `isMouseAction` arms of `Session::answer` in
[`src/adapter.rs`](src/adapter.rs). The affected behaviour is a script query
for an engine input id the port binds to no host button.

**Remaining work.** The store's `InputType` enum
(`singleton\singleton-inputcontrol.js:1`) names twelve ids: the four
directions `0..=3`, `BTN1`/`BTN2` `4/5` and `BTN3`..`BTN8` `6..=11`. The rows
forward the id to the input device's tables unchanged, and the port answers
`0..=5` from the running frame's action word (LEFT/UP/RIGHT/DOWN/ENTER/ESCAPE)
while every other id reads not pressed/held. The native source of the table
entries above id 5 was not read: the binding members (`getKeyBinding`,
`setKeyBinding`,
`getGamepadBinding`, `setGamepadBinding`, `changeInputDevice`,
`getInputDeviceType`) have no call site in this copy, so no script proves which
physical input feeds them. The consequence is named rather than hidden:
`InputControl.isOptionAction`/`isOptionAction2` (BTN3/BTN4),
`isLeftPadAction`/`isRightPadAction` (BTN5/BTN6), `isSystemState` (BTN7) and
`isStartAction`'s skip check (BTN8) answer false for every host input. The
mouse side answers only `MouseType` ids `0..=5` (`MOV`, `LEFT`, `RIGHT`,
`CENTER`, `DOWNWHEEL`, `UPWHEEL`) and reads any other id as not held. ❓ The
device's id-to-input table and whether the game ever re-activates the device
(`0x458440`) mid-session were not located.

**Closure evidence.** Read the device's id table (the activation path around
`0x458440` and the poll sites `0x45827e`/`0x458352`/`0x458b18`), map
`BTN3`..`BTN8` onto host buttons, extend `input_key_mask`, add a test that each
mapped id answers its pressed/held bit, then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | Recorded while answering the three action/state rows: ids `0..=5` bind the host word, `6..=11` answer false, and the four mouse-wheel/movement latches hold for the session because the port never re-activates the device. | The id table above index 5 and the re-activation path. |

## SATD-srpgstudio-base-data-lists

**Scope and current location.** [`base_data`](src/script_js.rs)
(`root.getBaseData()`) and its list members. The affected behaviour is a
script reading one data-class list the port has not decoded.

**Remaining work.** The base-data object answers `getCommandLayoutList` from
the structurally addressed layout run. Two families it also answers are
placeholders. (1) `getDifficultyList` answers the empty class-201 container:
the title's new-game flow reaches it through
`DifficultyFlowEntry._createDifficultyArray`
(`scene\scene-title.js:663`, `getCount`/`getData(i)`/`isGlobalSwitchOn`).
The data class behind the list is located: `IScriptBaseData::getDifficultyList`
reads base-data cell `+0x3C` (`0x428530`, dispatch vtable `0x003C`), and the
section walker's loader (`0x494160`, called at `0x45CE85` with
`[0x503270]+0x1F8`) fills that cell with `loadDataList(0xC9)` — data class
**201**. The record grammar is decoded (loader `0x47B960`: index, one text,
class-`0xCA` sub-list; `0x47B9E0` at tag `0x524`: one word, a `0x30`-byte
block, the fixed `0x4747C0` `0x30`-byte block, one class-`0x9C6` list), and the
exhaustive record-grammar scan of the retail section finds no record run, so
`getCount` answers 0 and `getData`/`getDataFromId` answer null. What stays
open: the list's own section address (the base-data prefix loads and the
`0xE2` tail through `0x483F60` are unread, so no boundary anchors the cell),
the empty answer's risk on a copy
whose list carries records, and the three unread member bodies
(`getCollectionData`, `getCollectionDataFromId`, `exchangeUnit`, which fail by
name). (2) `getPointShop` answers an `IScriptShopData` object whose
`getShopItemArray`/`getInventoryNumberArray` are empty arrays: the member is
40 of the interface (vtable entry 48, implementation `0x428D60`), it wraps the
static class-`0xE1` record `0x5105A0` (ctor `0x47C850`, loader `0x47C8B0`), and
that record lives in the zero-filled tail of `.data` with only its ctor as a
writer — the ctor clears `+0x10..+0x38` and copies project `+0x438`/`+0x430`
into `+0x20`/`+0x24`, so the item and inventory blobs `+0x18`/`+0x1C` stay
zero on this copy. `getShopLayout` (`0x42D9E0`) and `isShopDisplayable`
(`0x43E590`) stay named stops. What stays open there: the blobs' element
conversion (`0x41E940` with class `0x2328`/`0x2329` plus `[0x4C5284]`), the
layout wrapper, and a copy whose blobs carry data. (3) The five dictionary
lists (`getRecollectionEventList`, `getCharacterDictionaryList`,
`getWordDictionaryList`, `getGalleryDictionaryList`,
`getMediaDictionaryList`) answer an empty list because their tables are not
decoded either; `ExtraControl.isLaunchable` then skips the title's EXTRA item
where the retail data would show it. The class loaders that fill these lists
(the `0x45CE5A` chain before the project block,
`SATD-srpgstudio-project-config`) are not read.

**Closure evidence.** Anchor the class-201 list's section address (decode the
byte grammar of the list around it in `0x494160`, or of the `0x494460` chain
that ends at the project block), read the three unread member bodies, and
carry a copy whose list has records through one record's fields; read the
point-shop blobs' conversion and the layout/displayable bodies; then decode
the dictionary data classes and delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | The fill/draw-chain leaf recorded it while taking the interactive title through `NewGame`: `getDifficultyList` was an absent member (the call surfaced as a bare script `TypeError`), so it now refuses by name. | The difficulty and dictionary data classes. |
| 2026-12-08 | Located the difficulty data class: dispatch vtable `0x003C`, implementation `0x428530`, loader `0x494160` → `loadDataList(0xC9)` into cell `+0x3C`; class 201's record loader `0x47B960` reads a text and a class-0xCA sub-list, and a test pins the named refusal. | The `IScriptDifficulty` field mapping, the class-201 list's section address, and the dictionary classes. |
| 2026-12-08 | The scene-table leaf completed the class-0xCA grammar (fixed `0x4747C0` block at tag `0x524`, `0x9C6` id list) and re-ran the record-grammar scan over the whole section: no class-201 record run, so the list answers the empty container (`getCount` 0, `getData`/`getDataFromId` null; test `srpg_base_data_difficulty_list_answers_empty`). The retail title's stop moves to `SceneController.initializeMetaSession`; the section address, the record-carrying-copy risk and the three unread bodies remain. | The class-201 section address, the three unread member bodies, the dictionary classes. |
| 2026-12-09 | The meta-session leaf answered `initializeMetaSession`, so the title's next stop is this object: `getPointShop` (declared beside `getMapColorList`/`getClearPointType`) now refuses by name (test `srpg_base_data_point_shop_refuses_by_member`) instead of surfacing as a bare script `TypeError`. | The point-shop record table and `getShopItemArray`, plus the list debts above. |
| 2026-12-09 | The point-shop leaf calibrated the interface's slots (member = vtable entry − 8; `getDifficultyList` 7 → entry 15 confirms it), located `getPointShop` (member 40 → entry 48 → `0x428D60`), decoded its record (class `0xE1`, ctor `0x47C850`, loader `0x47C8B0`) and proved the item/inventory blobs are never written, so the shop answers empty arrays (test `srpg_base_data_point_shop_answers_the_empty_shop`; retail prints `P2A-SHOP items=0 inventory=0`). `getShopLayout`/`isShopDisplayable` remain named stops. | The blobs' element conversion, the layout wrapper, `isShopDisplayable`, plus the list debts above. |

## SATD-srpgstudio-scene-table

**Scope and current location.** [`scene_controller`](src/script_js.rs)
(`root.getSceneController()`), the `getSceneBackgroundImage` answer and the
session entry points (`newGame`, `startNewMap`, `completeGame`, ...) other
than `initializeMetaSession`, which fail by name. The affected behaviour is
the stock `NewGame` flow calling the controller after the difficulty step.

**Remaining work.** The controller interface is `[0x5032A0]` (handler
`0x426540`, AddRef'd). The interface has 16 members in type-library order
(wrapper vtable `0x4DFFA8` slots 7..22); member 0 `initializeMetaSession` is
now answered behind the title gate (see
`SATD-srpgstudio-meta-session-tables` for its unread tables). Member 1
`newGame` (`0x438F80` → `0x416530`) reads `[0x503270]+0x374` into
`[0x502FB4]+0x56FA4`, then forks on `[0x503270]+0x37C`: non-zero sets
`+0x56FA8` = 2 and pushes the rest scene (6); zero prepares the start map
(`0x418A50` → `0x45A730` over the project map list at `+0xA0` → `0x418E00`)
and pushes the battle-setup scene (3). Both branches call `0x46EF50(scene,
-1)`. This copy's project block reads `[0, 0, 1, 0, 0]`, so it takes the map
branch and the member stops by name at the map record table, before any scene
push (the native order prepares the map first). `getSceneBackgroundImage`
answers null (the stock null branch leaves the scroll background empty)
because the project scene table is not decoded. The tables most likely behind
it are now recorded: `0x494460`
(called at `0x49436F`, before the project texts; its `this` is the project
`+0x1F8` sub-block, so the cells below are sub-block relative) loads six
class-`0xD4` lists into `+0x7C..+0x90` (project `+0x274..+0x288`) at tag
`>= 0x3F5` (five at `0x3F4`, none below), a class-`0x196` list at `+0x94`
(project `+0x28C`), two class-`0xE3` lists at `+0x98` (project `+0x290`), a
class-`0x9C6` list at `+0xA0` (project `+0x298`, not the map list at project
`+0xA0`) and a class-`0xDD` list at `+0xA4` (project `+0x29C`); the class-`0xD4`
record (`0x482530`) is two words, two texts, three words. The reader that picks a
`0xD4` cell per scene type is not read, so whether these six lists are the
scene table is unestablished.

**Closure evidence.** Read `getSceneBackgroundImage`'s implementation, confirm
or refute the six-`0xD4` mapping, answer the background per scene type, decode
the class-`0` placement record `0x475940` so the map list walks past its first
record (the walk itself, the count `169` and the six sub-list classes are
recorded in `SATD-srpgstudio-map-list`), then the preparation
`0x480260`/`0x480370`/`0x47F270`/`0x418E00`, and the rest-area tables of the
`+0x37C` branch; delete this entry when the stock `NewGame` reaches the first
scene frame.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | Registered while the class-201 leaf left `initializeMetaSession` as the new `NewGame` stop; recorded the `0x494460` table run (six `0xD4` cells at `+0x7C`, their record grammar) as the scene-table candidates. | The `getSceneBackgroundImage` reader, the `initializeMetaSession` session tables. |
| 2026-12-09 | The meta-session leaf decoded the interface (16 members, type-library order) and answered `initializeMetaSession` behind the title gate; `newGame`'s cells (`+0x374`/`+0x37C` → `+0x56FA4`/`+0x56FA8`, scene 6 or 3) are recorded but unread. | The `getSceneBackgroundImage` reader, `newGame`'s scene tables. |
| 2026-12-09 | The point-shop leaf decoded `newGame`'s fork and corrected the scene numbers (6 = `SceneType.REST`, 3 = `SceneType.BATTLESETUP`), read the project tail words (this copy `+0x374` = 1, `+0x37C` = 0 → map branch) and named the stop at the map preparation (`0x418A50`, project map list `+0xA0`), so the member no longer refuses for an unnamed reason (test `srpg_scene_controller_new_game_names_the_branch_the_project_selects`). | The map record table and its preparation chain, the rest-scene branch, the `getSceneBackgroundImage` reader. |
| 2026-12-09 | The map-list leaf decoded the list's carrier and record grammar: project `+0xA0` is a class-`0x190` `loadDataList` (`0x494CE0` → `0x48F120`, container `0x45D7C0`, record factory case `0x48D7D7` = `0x320` bytes / ctor `0x47F270` / vtable `0x4E1350`, record loader `0x47FA80`: index `+8`, width `+0x20`, height `+0x24`, name `+0x18`, the two `w*h*4` arrays and the six sub-lists), and corrected the `0x494460` cell table to sub-block offsets (its `+0xA0` is project `+0x298`, not the map list). Two scans of this copy's 21,919,990-byte section find no class-`0x190` run (639 count-shaped starts, longest 6 records; 464 prefix-shaped sites, longest id chain 3, all event data), so the count is unread, not zero, and `BaseData.getMapList` fails by name (`P2A-MAP count=unread`, test `srpg_base_data_map_list_refuses_by_name`). | The `0x45CCC0`/`0x45CE5A` framing walk that addresses the project block, the class-`0` loader `0x475940`, the `0xCE` record `0x482690`, the lazy tables `0x480260`/`0x480370`. |
| 2026-12-10 | The framing-walk leaf decoded the block's address: `reader+0x60` is container header `+0x14` (`0x45C84C..0x45C856`), so the project block starts at the section's hand-off cursor and the map list is the first list there — `0x14`, count **169**, record 1 index `149`, `20x15`, name `map_new`, sub-lists `3/0/0/1/0/2` (`src/map_list.rs`, `P2A-MAP count=169 walked=0`; retail test `srpg_map_list_real_copy_measures_the_count`). The walk stops at the class-`0` placement records. | The class-`0` loader `0x475940` and its `0x9C6`/`0x1F4`/`0x194`/`0x2710`/`0xD3`/`0x9CC` lists, the lazy tables `0x480260`/`0x480370`, the rest-scene branch. |
| 2026-12-10 | The scene-3 leaf closed this entry's controller scope: `newGame`'s map branch runs end to end (lookup → install → stack top 3 → `0x46EF50(3, -1)`), so the controller no longer stops and the `NewGame` path now stops inside the scene it enters (`SATD-srpgstudio-battle-setup`). The remaining controller work is the rest-scene branch and `getSceneBackgroundImage`. | The `getSceneBackgroundImage` reader, the rest-scene branch; the battle setup moved to `SATD-srpgstudio-battle-setup`. |

## SATD-srpgstudio-map-list

**Scope and current location.** [`map_list`](src/map_list.rs) and the
`getMapList` member of [`base_data`](src/script_js.rs). The affected behaviour is
`SceneController.newGame`'s map branch (`0x418A50` → `0x45A730` over project
`+0xA0`) and `singleton-rendercontrol.js`'s `list.getDataFromId(mapId)`.

**What is measured.** The project block starts at the data section's hand-off
cursor, and the map list is the first list there: count **169**, record 1 index
`149`, `20x15`, region count `5`, name `map_new`, empty description, end
`0x136C`, sub-lists `3/0/0/1/0/2`. The walk continues into record 2 (index
`90`): its six sub-lists, its six placement records, its map tail at `0x4202`
and the six events there are read, and the `0x1F7` list element is the two-word
`0x197` grammar (`vtable 0x4E1560`, `load 0x47D3C0`), not the `0x24`-byte
command object of `vtable 0x4E2140` that read three `0x1F7` lists.

**Remaining work.** `MapList::records` reports the records whose header, six
sub-lists and tail the walk finished — record 1 only, so far — and
`MapList::stop` names the class, the offset and the command type that stopped it
(`... carries type 0x66, whose body this port has no measured end for`). The
unread list classes are `0x1F9`/`0x1FC` (`0x48A800`'s bit arms), and every record
after the first needs the command types its events carry.

**Closure evidence.** Decode the remaining command bodies and list classes,
confirm the 169-record walk reaches the declared count (`map_list_walked=169`),
answer `getMapList` with real records and let `newGame` read start map `1`;
delete this entry then.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-10 | The continuation leaf read the `0x1F7` element (two words, not the command's three lists), the `0x515`/`2`/`0x57A`/`0x66`/`0x1F8` command bodies and the `0x1FB` element class, so the walk passes record 1's measured end `0x136C`, reads record 2's placement records and its map tail, and stops at `0x4FF6` on command type `0x44C` (`src/map_list.rs`; test `srpg_map_list_real_copy_walks_record_one`). | The `0x1F9`/`0x1FC` list classes, the command spans `0x44C`..`0x44F`, `0x4B0`..`0x4B3`, `0x5DC`..`0x5E0`, `0x640`..`0x648`, `0x6A5`, `0x708`, the records after the second, the map preparation chain `0x480260`/`0x480370`/`0x47F270`/`0x418E00`. |
| 2026-12-10 | The 169-record leaf finished the walk in Rust (all 169 to `0xB91FEE`, one FNV-1a digest over index/size/regions/end/name) and the scene-3 leaf ran the member end to end: `newGame` answers `undefined`, `0x45A730` looks up record `+8` index `1` (`25x18`, `OP`, end `0x4587AC`), `0x418E00` installs it into `Session::installed_map`, the stack resets to top 3 and `0x46EF50(3, -1)` runs `ScriptCall_Enter(3, -1)` after the frame's `Move`; `diagnostics` reports `scene=3`/`installed_map` (retail test `srpg_title_real_copy_enter_installs_the_start_map_and_enters_battle_setup`). `MapList::records` is now the whole list and `getMapList`/`getDataFromId` answer from it. | This entry's walk scope is closed; the remaining `newGame` work is the scene the map enters, registered as `SATD-srpgstudio-battle-setup`. The rest-scene branch (`+0x37C` non-zero) and the `getSceneBackgroundImage` reader stay open. |
| 2026-12-12 | The opening-element batch kept the `+0x244` list's elements (`MapRecord::opening_events`, `MapEvent`/`MapEventPage`) with the cells the `IScriptEvent` wrapper reads, so the battle-setup entry's `getData(i)` answers one; the other five lists keep their counts and their named refusal. The stream grammar is unchanged: the `0x1F5` pages and `0x1F6` command type words are captured instead of priced-and-dropped (`event_pages`/`event_command_list`). | The five other lists' elements, the `0x48A800` condition block and its `0x4127C0` evaluator, and the classes already listed below. |

## SATD-srpgstudio-battle-setup

**Scope and current location.** [`script_js::game_session`](src/script_js.rs)
(`session.getCurrentMapInfo` and the map-info object) and
[`adapter::drain_new_game`](src/adapter.rs) after the scene push. The affected
behaviour is everything `SceneType.BATTLESETUP` reads and draws between
`ScriptCall_Enter(3, -1)` and its first committed frame.

**What is measured.** The entry runs past the map's size cells: `getMapWidth`/
`getMapHeight` answer the record's `+0x20`/`+0x24` (the cells `0x445B50` bounds
an index with: `[+0x24]*[+0x20]`, stride `0x24`), so `CurrentMap.prepareMap`
finishes. `IScriptMapInfo.custom` answers the empty extension object the start
record's zero-length `+0x290` text produces, so
`SortieSetting.isNGForceSortie` (`OT_NGSortie\MapNGSortie.js:130`) passes.
`_completeSceneMemberData` (`scene\scene-battlesetup.js:106`) then stores the
two session words (`setStartEndType` `+0x56F70`, `setMapBoundaryValue`
`+0x4F200`), and `OpeningEventFlowEntry._checkUnitParameter` walks
`EnemyList.getMainList` → `session.getEnemyList`: the list answers its element
count and the element as an `IScriptUnit` over the class-0 record's own cells,
`ParamBonus.getMhp` reads the unit's eleven parameter words and its twenty
(empty) runtime item slots, and the run now stops at `unit.getClass()` — the
class record's parameter table is not decoded. The frame's
whole drawing is `session.drawMapSet(0, 0)` / `drawMapGrid` (layer 0),
`session.drawUnitSet` (layer 1) and `root.drawAsyncEventData` (layer 1). The
two session map entries answer `undefined` while their gates/empty states hold
and name their missing inputs otherwise; `drawUnitSet` now models the unit
renderer (`0x43DF90` → `0x404190`: the list walk, the placement
`cell * chip-size - scroll + slide`, and the chip lookup inputs) and names the
unit chip graphics block `[0x503270]+0x4D0`, whose class-`0x12C` records this
copy's section does not carry. `root.drawAsyncEventData` crosses with no
output, and the panels that draw beside the unit layer need unit/cursor state
the port does not carry, so no sprite reaches `DrawState::commit`.

**Remaining work.** Four tables, in the order the entry meets them:

1. the map object's script interface (`IScriptMapInfo`) — the object is the
   class-`0x190` record (ctor `0x47F270`, vtable `0x4E1350`) whose `+0x20`/
   `+0x24` are its dimensions (`0x445B50` bounds an index by
   `[+0x24]*[+0x20]` and indexes a `0x24`-byte element array), and both member
   names are in the `MyScriptLib` typelib resource (`getMapWidth` `0x560A60`,
   `isBattleSetupScreenDisplayable` `0x560E20`). The wrapper that dispatches
   them is unidentified; the typed-property accessors at `0x445C43`/`0x445C93`/
   `0x445F93` are not it.
2. the map chip draw path behind `drawMapSet`/`drawMapGrid`/`drawUnitSet`,
   including the record's two `width*height*4` cell arrays (`+0x220`/`+0x224`,
   walked and discarded) and the chip asset set in the pool.
3. the session's unit/player tables. The two words the entry stores by value
   (`+0x56F70`, `+0x4F200`), the meta session's empty `DataList`
   (`getTotalPlayerList`) and the nine record-backed list members are modelled —
   `getEnemyList`/`getAllyList`/`getGuestList` read the record's `+0x228`/
   `+0x230`/`+0x294` and the six event members its `+0x238`..`+0x24C`, and each
   answers that cell's count. The class-0 elements answer their cells
   (`getParamValue` over `+0xC..+0x34`, `getItem` over the zeroed `+0x1FC`
   slots, `saveMhp` as a no-op cache); what stays open is `getClass` — the
   `+0x54` class id resolves through the session class list
   (`[0x503270]+0x1FC`) and the class record's parameter table is undecoded, so
   the member refuses by name. The player-mode loader never resolves the
   record's twenty item ids (`+0x58`), which stays open as well.
   `getMapCommonEventList` (`[[session+0x56F88]+0] + 0x1C`) answers the project
   block's map-common-event list: `[+0]` is the 0x274-byte array `0x45A960`
   builds during the game-data load (`0x4595F0`'s tail call at `0x45A675`) and
   slot `+0x1C` wraps `[0x503270]+0xB0` (`0x45AA4C..0x45AA5D` / `0x459550`).
   The port declares the member and refuses the returned list's `getCount` by
   name until the project list is decoded. `joinGuestUnit`
   (`0x43DAB0` takes five arguments and indexes the map by `y*width+x`) is
   also open.
4. the async event object `session+0x56F68` behind `0x426810`. That handler is
   not the screen effect — it sets draw layer 2 (`0x448710`), draws
   `session+0x56F68` twice through `0x448FB0` (at `+0x56F30`/`+0x56F34` on
   layer 1 and at the scroll origin `+0x258`/`+0x25C` on layer 0) and runs an
   optional blend block behind `[session+0x571FC]`. The fade itself is the JS
   `MapLayer._drawColor` → `drawScreenColor()` path, which
   `SceneManager.setEffectAllRange(true)` only arms (alpha 255 / range `ALL`);
   the port stores both words.

**Why this is three gates, not one.** The frame driver runs `ScriptCall_Move`
before the two `ScriptCall_Draw` layers and errors out of the whole boundary
when the move fails (`adapter::scene_frame`). So no battle-setup frame can
commit until the entry chain itself completes, and that chain is the unit's
class table, then the opening event list's one entry through the event machine,
and only then the chip drawing. The chip blitter `0x4062D0` and the chip
graphics set are the last gate, not the first.

**Closure evidence.** Decode the class record's parameter table behind
`getClass` and resolve the item ids the loader leaves unresolved, draw the map
chips and units through shared capabilities, decode `joinGuestUnit` and the
async event object; then the `BEFORESETUP` frame commits and the command list
(`setupcommand_title`, `CommandLayoutType.BATTLESETUP`) follows once
`OpeningEventFlowEntry` completes. Delete this entry when the stock `NewGame`
commits a battle-setup frame.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-10 | Registered while the scene-3 leaf pinned the driver chain: `newGame` → install → stack top 3 → `ScriptCall_Enter(3, -1)` after the frame's `Move`, observable through `diagnostics.scene`/`installed_map`; the entry stops at `IScriptMapInfo.getMapWidth` and the first frame's drawing is three declared no-draw members plus the screen effect. | The four tables above; the `CommandLayoutType.BATTLESETUP` list behind the command labels. |
| 2026-12-10 | The map-info leaf answered the twelve members whose native getters read record cells, so the entry now passes `prepareMap` and its next stop is `IScriptMapInfo.custom` (the `OT_NGSortie` extension's `SortieSetting.isNGForceSortie`), registered as `SATD-srpgstudio-map-info`. The three draw entries now carry the call site and the missing shared-draw input in their own doc table. | The custom object, the chip cell arrays and chip graphics set, the unit/player tables, the screen effect's drawing. |
| 2026-12-10 | The cell-array batch kept the record's two `width*height*4` arrays as words (`MapRecord::cells`/`cells_second`) and named `+0x290` the custom-data script text, so `IScriptMapInfo.custom` answers the empty object the start record's zero-length text produces and the entry passes the sortie setting. It also decoded the `IScriptGameSession` typelib member table (65 members, 54 functions, wrapper vtable `0x4DEB70` slot `7+index`), implemented the two session words the entry stores (`0x43D7C0`/`0x43D670`/`0x43D690`, constructor values `7`/`0` at `0x402305`/`0x401251`), and replaced `MetaSession.getTotalPlayerList`'s bare array with the empty `DataList`. The entry now stops at `session.getEnemyList` (`EnemyList.getMainList`, `singleton\singleton-unitlist.js:114`). | The current map object's lists (`+0x28C`/`+0x290`/`+0x294`), the six event-list members, `joinGuestUnit`, the chip cell encoding and chip graphics set, the screen effect's drawing. |
| 2026-12-10 | The draw-family batch measured the three MapLayer draw entries (call shapes and native bodies) and the unit chip resolution, made the five object-argument draw members cross the host boundary as renderer-open no-ops (each row stays Open; `drawAsyncEventData`'s precedent), and made `drawUnitSet` skip this copy's empty unit-chip state (`[0x503270]+0x4D0` and its class-0x12C records are absent — the native empty state; the custom-charchip script path supplies the visuals). The retail BATTLESETUP entry completes and its frame loop runs clean with no stop. | Every renderer itself (nothing draws yet), the chip cell arrays/sets as visuals, the unit placement cells (+0x29C/+0x2A0 slide, +0x1A4/+0x1C0/+0x27C guards). |
| 2026-12-11 | The list batch resolved `[session+0x264]`: it is the installed record, and `session+0x250` is the map object whose `+0x14` points at it and whose `+0x3C`/`+0x40` are the record's `+0x228`/`+0x230` list pointers (`0x418A50` is called with `ecx = [session+0x250]` at all five sites). The reset `0x418730` clears the same cells, so the two reads never shared a layout with the record's `+0x28C`/`+0x290` texts. All nine record-backed list members now answer their cell's measured count (the six event lists are the record's `+0x238`..`+0x24C` from `0x47FF3C..0x47FF9E`, in the member order), `MapRecord` keeps `tail_events`, and the start map measures `sub_lists [4,4,1,1,0,0]` / `tail_events [0,3,0,1,0,0]`. The stop moved from the undeclared member to `getData(0)` of the enemy list. `0x426810` was re-read: the fade is not there. | The class-0 element behind `getData`, `getMapCommonEventList`, `joinGuestUnit`, the chip blitter `0x4062D0` and chip graphics set, the async event object `session+0x56F68`. |
| 2026-12-11 | The unit-cell batch retained the class-0 record's `0x50`-byte `+0x58` block (twenty item ids; the save writer `0x475390` writes the runtime pointers back as ids) and the `0x483A10` block's eleven parameter words (`+0xC..+0x34`, `0x2C` bytes at tag `>= 0x418`). It implemented `getParamValue` (`0x42CAF0`), `saveMhp` (`0x42BE50`, a no-op cache) and `getItem` (`0x42C3B0`: the player-mode loader zeroes all twenty runtime slots, `0x475FDF..0x476005`, so every slot is null), and named `getClass` (`0x42C4C0`, the `+0x54` class id through the session class list) as the next refusal. Measured on this copy: the start map's enemy `unit_name_probe` carries item ids `[16, -1 x19]` and parameters `[23, 18, 18, 14, 10, 7, 5, 4, 7, 1, 6]`. The BATTLESETUP stop moved from `getItem` to `getClass`. | The class record's parameter table, the item-id resolution the player loader does not perform, `getMapCommonEventList`, `joinGuestUnit`, the chip blitter and chip set, the async event object. |
| 2026-12-11 | The draw-input batch decoded the cell word (`0x40672A..0x406740`: chip id `bits 16..27`, selector `bits 28..31`; the low `u16` is not read on this path) and the blitter's guards: selector `0/1` reads `[0x503270]+0x4D0`, `2/3` reads `+0x490`, `4/5` draws nothing (`0x40678E..0x4067A6`), an empty or missed list skips the cell (`0x4067B2`, `0x4067C0`), and `0x403FC0` returns unless map state 0 is set (`0x403FCE`, again `0x4060F4`). `setMapState`/`isMapState` now carry the nine words at `session+0x268` (`0x43E01A` stores `value == -1`, `0x43E040` answers `-1`/`0`), so `drawMapSet` answers `undefined` while the gate is clear and refuses by name once it is set, `drawMapGrid` (`0x43DF70`, no gate) refuses for an installed record, and the cell decode is `MapCell`/`MapRecord::cell`. The chip lists are project-side: `0x492020` zeroes sixteen pointers at `+0x490` and sixteen at `+0x4D0`, and `0x495250` loads sixteen class-`0x12C` lists at `+0x490` (then two `0x12D` at `+0x510`, fifteen `0x12E` at `+0x520`, `0x12F` at `+0x598`, `0x130` at `+0x5A0`); the start map's 450 words are selector `2`/`3`, so its chips come from the first `0x12C` list. | The class-`0x12C` record's own layout (name at `+0xC`, frame list at `+0x1C`, sheet words at `+0x28`/`+0x2C`/`+0x30`, row/column tables at `+0x304`/`+0x3FC`), and `[0x503270]+0x4D0`'s writer (the constructor zeroes it; no loader in this image fills it). The stop stays `getClass`. |
| 2026-12-12 | The map-common-event batch resolved `getMapCommonEventList`'s chain: `0x43D5B0` reads `session+0x56F88` (`0x45EDBA..0x45EDCC` copies `[0x5102E0]+0xC` there) → `[+0]` → `+0x1C`; `[manager+0]` is the 0x274-byte slot array `0x45A960` builds — called from the runtime-table builder `0x4595F0`'s tail (`0x45A675`) inside the game-data load (`0x45DCD8` passes `ecx = [0x5102E0]+0xC`), allocated at `0x45A98A..0x45A9B2` — and slot `+0x1C` takes `[0x503270]+0xB0` through the wrapper `0x459550` (`0x45AA4C..0x45AA5D`). The member is live on the player path; the earlier null-cell reading had missed the write through the call argument (`ecx`), not a load of `0x510554`. The stock `EventCommonArray.createArray` takes its second arm because `newGame` leaves base scene 3 (`0x416719`) and `_isMapCommonDisabled` is read off the `EventCommonArray` receiver, which nothing sets. The port now declares the member; the returned list's `getCount`/`getData` refuse by name and the BATTLESETUP stop moved from the undeclared-member trap to that refusal. | The project block's `+0xB0` list decode (its loader's grammar), the class-`0x1F4` map-common-event record fields `createArray` filters on, `joinGuestUnit`, the chip blitter and set, the async event object. |
| 2026-12-12 | The opening-element batch decoded the `IScriptEvent` wrapper (typelib typeinfo 66; vtable `0x4DD930` slots 12..20: `getExecutedMark`/`setExecutedMark` `0x443880`/`0x4438B0` through `0x415EC0`, `isEvent` `0x4438E0` → `0x416200`, `useCachedEventPage` `0x443B30` (`+0x60`), `getAssociateRecollectionEvent` `0x443B50`, `startEvent` `0x443A50`), kept the record `+0x244` list's class-`0x1F4` elements (`MapEvent`: `+8` id, `+0x20` type, `+0x5C` enable, `+0x50`/`+0x54`, `0x1F5` pages), and answered `getOpeningEventList().getData(i)` with those six members. The executed mark is the install-copied registry (`0x418D80` seeds `{+0xC: 0, +0x10: element+8}` per element; `0x415EC0` reads `+0xC`, so a fresh element answers `FREE`). The BATTLESETUP stop moved from the `getData` refusal to `startEvent`: the measured page `0` carries command type `0x579`, whose class/cycle the event container has not read. | The map-record page's command classes in the event machine (`0x412350` start), the recollection table `[0x503270]+0x440` by `+0x54`, page conditions (`0x48A800` block, `0x4127C0` evaluator), `joinGuestUnit`, the chip blitter and set, the async event object. |

## SATD-srpgstudio-map-info

**Scope and current location.** [`script_js::session_current_map_info`](src/script_js.rs)
and the [`MapRecord`](src/map_list.rs) cells. The affected behaviour is every
`IScriptMapInfo` member read between `ScriptCall_Enter(3, -1)` and the frame's
drawing.

**What is measured.** The object is the `IScriptMapData` wrapper `0x480260`
builds into the record's `+0x30C` cache; `[wrapper+4]` is the class-`0x190`
record. Twelve members answer one record cell each (`getId` `+8`, `getName`
`+0x18`, `getMapName` `+0x28C`, `getMapWidth` `+0x20`, `getMapHeight` `+0x24`,
`getChapterNumber` `+0x2C`, `getSortieMaxCount` `+0x28`, `getSortiePosX/Y` the
`+0x30` pairs with `-1` outside `0..+0x28`, `getMapType` `+0x1C4`,
`isBattleSetupScreenDisplayable` `+0x1C0 != 0`, `isMapScroll` `+0x1C8 != 0`).
The `+0x20`/`+0x24` answer is the engine's own bound: `0x445B50` bounds a chip
index by `[+0x24]*[+0x20]` and then indexes a `0x24`-byte element array.

**Remaining work.** `custom` (the per-map extension object the `OT_NGSortie`
extension reads), `getDescription` (`+0x1C`), `getIconResourceHandle`,
`getFixedBackgroundImage`, the seven music handles, `getReinforcementPosCount`/
`getReinforcementPos`, `getForceSortieCount`/`getForceSortie` (`+0x27C`),
`getSortieAggregation`, `getLocalSwitchTable`, `getVictoryCondition`/
`getDefeatCondition`, `getShopDataList`, `getListFromUnitGroup`.

**Closure evidence.** Decode each remaining cell or list and its getter, answer
the member from it, and delete this entry when the `get` trap has no name left
to refuse.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-10 | Registered when the twelve record-cell members began answering; the map record keeps `+0x28`/`+0x30`/`+0x2C`/`+0x1C0`/`+0x1C4`/`+0x1C8` and the test `srpg_session_map_info_answers_the_record_cells_the_battlesetup_frame_reads` pins the answers and the `-1` bound. | The list above. |

## SATD-srpgstudio-meta-session-tables

**Scope and current location.** The tables `0x416360` (the body behind
`SceneController.initializeMetaSession`, handler `0x438F50`) resets and
rebuilds, in [`scene_controller`](src/script_js.rs) /
[`initialize_meta_session`](src/script_js.rs) and
[`meta_session`](src/adapter.rs). The affected behaviour is a new game whose
meta-session state the native side initialises before `newGame`.

**Remaining work.** The answered part is the difficulty selection: `0x416360`
stores the difficulty's id at `[0x502FB4]+4`, which
`MetaSession.getDifficulty` (`0x425080`) matches against the runtime
difficulty records at `[0x503270]+0x230` (record id `+8`, cached wrapper
`+0x34`, unmatched id falls back to the first record). The unread part:
`0x416B70` called with `[0x503270]+0x36C`, the `+0x384` list whose nodes'
`+0xC` selects class-201 records to copy into the `[0x502FB4]+0x1FC` runtime
list (`+8` id, `+0x184` option bits, `0x41E1D0(..., 2)`), the clear of the
`[0x502FB4]+0x571EC` vector (`0x496A80`), the emptied list at
`[0x502FB4]+0x57140` and the zeroed `[0x503178]`. Their script-visible effect
is not decoded, so the port stores the selection and leaves the rest of its
meta-session state as it stands (a fresh title run has the same new-session
defaults); it answers the stored selection (null on this copy) where the
native id-0 fallback would answer the runtime record table's first entry.

**Closure evidence.** Decode `0x416B70` and the `+0x384` record fields, then
the `+0x1FC`/`0x571EC`/`0x57140`/`[0x503178]` cells; carry one retail
`initializeMetaSession(null)` run whose meta-session reads match the native
records; delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-09 | Registered while answering `initializeMetaSession`: the difficulty id store is implemented, the session rebuild/reset tables are recorded but unread. | `0x416B70`, the `+0x384`/`+0x1FC` records, the `0x571EC`/`0x57140`/`[0x503178]` resets. |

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

**Remaining work.** Seven command classes now state their record layout, read
out of their `load` — `MessageShow` (0, four words then one text, `0x486A60`),
`MessageErase` (1), `MessageTerop` (2, two words then three version-gated words
and one text, `0x486BC0`), `StillMessage` (3), `MessageScroll` (100),
`MessageTitle` (101) and the first two words of `ChoiceShow` (103). What is still
unread is the ids the factory at `0x4857E0` builds without a read `load`
(`0x64`..`0x67`, `0xC8`..`0xCC`, `0x12C`..`0x130`, `0x190`..`0x195`,
`0x1F4`..`0x1FF`, `0x3E8`..`0x3EB`, `0x44C`..`0x44F`, `0x4B0`..`0x4B3`,
`0x514`/`0x515`, `0x578`..`0x57C`, `0x5DC`..`0x5E0`, `0x640`..`0x648`, `0x6A5`,
`0x708`), the tail of `ChoiceShow`'s `load` after its second word, and the
wrapper interfaces: the table at `[0x503234]+0xC` has an entry per type, but only
`MessageShow`'s (`0x4E012C`) was read, so `root.getEventCommandObject()` builds
that one and refuses any other type by name. `MessageErase` has no class among
the 32 the store ships, so its cycle side is open too: whether `game.exe`
implements it alone was not read.

**Closure evidence.** Read those `load` bodies, publish each field order in
`COMMAND_CLASSES` (or state the class the EXE implements alone), read the
remaining wrapper interfaces, and extend `tests/event.rs` so one record of each
decoded class drives its cycle. Then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the 32-class cycle and the parameter access path. | Per-class parameter layout inside the data record. |
| 2026-12-06 | Published five record layouts (`load` addresses and field orders) and the factory's case spans; every other id now fails by name with its type and offset. | Type `0`, the ids without a read `load`, the tail of `ChoiceShow`, and `MessageErase`'s cycle. |
| 2026-12-06 | 06.9 added `MessageShow` (0) and `MessageTerop` (2) layouts and the `MessageShow` wrapper accessors; the factory address was corrected to `0x4857E0`. | The ids without a read `load`, `ChoiceShow`'s tail, the other wrapper interfaces, and `MessageErase`'s cycle. |
| 2026-12-12 | The opening-element batch hit a map-record page whose command type `0x579` is built by the same factory (`0x486B80`: three words) but has no read script class/cycle for the event container, so `startEvent` refuses by name with this id instead of claiming the page ran. | The spans above, including the `0x578`..`0x57C` wrapper and cycle. |

## SATD-srpgstudio-event-container (closed 2026-12-06)

**Closure record.** This entry is closed; it stays as the record of what closed
it. 06.9 read the container in `game.exe`: a page is data class 501 (`0x1F5`,
`load` `0x48A760`), a command record is data class 502 (`0x1F6`, `load`
`0x4856D0`) and carries its command type at `+0xC` to the factory at `0x4857E0`,
so each record names its own class; an event record (`load` `0x489A20`) embeds
the page list at `+0x4C` and reads its name text at `+0x58` (`0x489FDE`), eight
bytes, then `+0x18` (the event name) and `+0x1C`. The port reads that grammar in
[`src/event.rs`](src/event.rs) and runs the first page the section yields; the
retail copy reaches its first frame with a real `MessageShow` record. The
`parked` diagnostics field and the constant are gone. Evidence, with commands
and output, is in [the validation notes](../../docs/validation/srpgstudio.md);
the accessor table is in
[the developer reference](../../docs/native-api/srpgstudio.md#069-the-event-container-and-the-command-object).

**Successors.** Three residuals are separate entries: the page-list locator scans
for the first structurally valid list because the fixed sequence of data-class
lists before it (`0x45CE5A` onward) is not decoded
([`SATD-srpgstudio-event-loader-sequence`](#satd-srpgstudio-event-loader-sequence)),
the wrapper interfaces other than `MessageShow`'s are unread
([`SATD-srpgstudio-event-params`](#satd-srpgstudio-event-params)), and the
port answers each record's cycle boundary without evaluating its class body
([`SATD-srpgstudio-event-command-body`](#satd-srpgstudio-event-command-body)).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the boundary while implementing the port: the session boots and parks, and says so once instead of pretending to run. | The whole driver: record layout, command instances, hook order, input consumption. |
| 2026-12-06 | Narrowed it: the data section decrypts through the port, its key copy is checked, the record grammar and five command layouts are decoded, and the frame machine runs; the boundary is now the list-to-class container and the command object. | The container that orders the lists, and `root.getEventCommandObject()`'s answers. |
| 2026-12-06 | Closed by 06.9: the page/record container and the `MessageShow` wrapper were read, a real record reaches a frame boundary, and the session no longer parks. | None in this entry; the two residuals are the successor entries above. |

## SATD-srpgstudio-event-loader-sequence

**Scope and current location.** `locate_page_list` in
[`src/event.rs`](src/event.rs) and `SrpgVm::locate_events` in
[`src/adapter.rs`](src/adapter.rs). The affected behaviour is which page list of
an installed copy the session addresses first.

**Remaining work.** The native loader reaches the event records through a fixed
sequence of data-class lists (`0x45CE5A` onward), and that sequence is not
decoded. The port therefore scans the section from the loaders' cursor and
accepts the first list whose pages, tagged command lists and event-record tail
all parse, with the following word in `1..=4096`. On the retail copy this lands
on a real event page and a real `MessageShow` record, but the port cannot yet
prove that the page is the one the engine would run first, and a section with a
structurally valid look-alike before the real list would misaddress it. The
scan also costs one pass over the 21.9 MB section at boot.

**Closure evidence.** Decode the loader's class sequence and its table offsets,
address the opening event by that sequence, and observe the same page as the
scan picks (or the difference) in
[the validation notes](../../docs/validation/srpgstudio.md). Then delete this
entry and the scan.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the scan as the port's stand-in for the loader sequence while closing the container entry. | The sequence `0x45CE5A` onward, the table offsets, and whether the first accepted list is the engine's first page. |

## SATD-srpgstudio-event-command-body

**Scope and current location.** `SrpgVm::event_frame` in
[`src/adapter.rs`](src/adapter.rs) and `Machine` in [`src/event.rs`](src/event.rs).
The affected behaviour is what one addressed event command does when it runs.

**Remaining work.** The machine runs each record's enter/move boundary, but the
class body is not evaluated: the port answers `Enter(true)` and `Move(END)`, so a
`MessageShow` message is not shown, a choice is not offered, and no
`ScriptCall_*` hook fires. The class bodies (`eventcommand\eventcommand-*.js`)
read the command object through `root.getEventCommandObject()` and call other
`root.*` members; most of those rows are `Open`, and the adapter has no scene or
message driver to run the effect. The cycle machine is therefore correct in
shape but carries no command's own behaviour.

**Closure evidence.** Evaluate each class's `enterEventCommandCycle` and
`moveEventCommandCycle` against the command object and the answered host
surface, observe the class's own effect on a real page in
[the validation notes](../../docs/validation/srpgstudio.md), then delete this
entry. The event and script layers exist; what is missing is the evaluation and
the services the bodies call.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded while closing the container entry: the page runs, the class bodies do not. | Class-body evaluation, the hook calls it makes, and the effects behind them. |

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

## SATD-srpgstudio-project-config

**Scope and current location.** [`src/project.rs`](src/project.rs)
(`decode_project_config`), the `SATD-srpgstudio-project-config` id, and the two
rows `getConfigInfo`/`getUserExtension` of [`src/host_api.rs`](src/host_api.rs),
which 06.11b answers from the block while these boundaries stay open. The
affected behaviour is the project-config block the two interfaces read.

**Remaining work.** The block itself is decoded: six texts, the `ConfigInfo`
numeric block (8 options, 7 max values, 11 max parameters, 4 battle values,
resolution index) and the 41-word `UserExtension` run, with the gate defaults of
`0x483540`. Three boundaries stay open:

* **The class lists before the block are not decoded.** The native walk
  (`0x45CE5A`) crosses ≈21.5 MB of map/unit/class/tables `load` bodies before the
  project texts (retail block at section `0x148432E` of 21,919,990 bytes). The
  port addresses the block by its own grammar and requires exactly one
  structurally complete candidate; a copy with a second complete segment fails
  by name instead of being misaddressed. Decoding the earlier data classes would
  replace the locator with the native cursor walk and let the page/command-layout
  scans go too.
* **The unnamed words.** `+0x398`, `+0x3C0`, `+0x3EC`, `+0x410`, `+0x414`,
  `+0x418`, `+0x41C`, `+0x420`, `+0x424`, `+0x428` carry no named getter (design
  ❓7) and are answered by index only; the `+0x36C` structure and the
  `0x195`/`0x1FE` lists are walked (their record sizes are established) but their
  meanings are unread, as are the three text fields at `+0x2E4..+0x2EC`. The
  same walk is why `isUnitCommandMovable` stays Open per member: the member
  traverses the `+0x298` linked list (node `{next+4, key+0xC}`) that the
  `0x195` records fill, and the node key's meaning is unread (design ❓5), so
  the call fails by name instead of answering a guessed membership.
* **The unbounded option read.** `isGameOptionOn` (`0x429280`) tests
  `[project + idx*4 + 0x2F0]` with no bound, so an index above 7 reads adjacent
  project fields; the port answers the eight decoded option words and fails any
  index outside `0..=7` by name (design ❓4). This is a documented divergence
  from the native read, not a default value.

**Closure evidence.** Decode the preceding data-class `load` bodies, address the
block at the loader's own cursor on a retail copy and observe the same six texts
and numeric words in [the validation notes](../../docs/validation/srpgstudio.md);
name the unnamed words from their getters or the editor's data classes; read the
`+0x298` node key and answer `isUnitCommandMovable` from the decoded list. Then
delete this entry (the locator, the scan bounds and the residual notes at once).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | 06.11a decoded the block and recorded the write points; the locator and the unnamed words stay open. | The 0x45CE5A prefix classes and the unnamed extension words. |
| 2026-12-07 | 06.11b published the two interface objects: every declared member answers from the block except `isUnitCommandMovable` (the `+0x298` list), and an option index outside 0..=7 fails by name. | The prefix classes, the unnamed words, the `+0x298` node key and the unbounded option read. |

## SATD-srpgstudio-project-ui

**Scope and current location.** [`src/project.rs`](src/project.rs)
([`decode_project_ui`]), [`src/draw.rs`](src/draw.rs)
([`text_ui_object`]) and the `queryUI`/`queryTextUI` rows of
[`ROOT_MEMBERS`](src/host_api.rs).

**Remaining work.** The UI table (`project+0x450`, class `0x2BF`) and the
text-UI table (`project+0x454`, class `0x2C0`) are decoded from the section by
their loaders' grammar, but three mappings are unread: (1) the picture the
project graphics lists (`project+0x520`/`+0x55C`, class `0x12E`) name: the
lists are decoded (constructor `0x45E140`, load `0x47EB80`; the selector-1
array is constructor-empty and the section fills the selector-0 lists only), so
`queryUI` now answers null where no record matches (`menu_selectCursor`) and a
resolved record's picture measures and draws stay named failures under
`SATD-srpgstudio-project-graphics`; (2) the
text-UI `getFont` handler and the project font list, so the port answers a
fixed default face (`srpg-default`, 16 px) instead of the record's font;
drawing resolves every run's face against the host font library and
substitutes the host `default` face, with an appended log, when the name has
no published alias (the Android host publishes only `default`; device stop
2026-12-07), while a host without a font library fails by name; (3)
the text-UI `getUIImage` handler and the record's `+0x20`/`+0x24` image
reference, so `getUIImage` answers null and `TextRenderer.drawTitle`'s title
parts are not drawn (the shared `Visual::Sprite` also carries no source rect
for `Picture.drawParts`, ADR 0105). The retail title's `gamelogo_frame` record
selects graphics selector 2, which the native resolver (`0x48E740`) answers
null for, so the logo draws nothing in both implementations.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | The draw commit resolves each text face against the host font library (unpublished name → host `default` + appended log; no font library → named failure); anchors in `tests/title.rs`. | The `getFont` handler, the project font list and the picture/image mappings. |
| 2026-12-07 | The graphics-list leaf decoded the class-`0x12E` record grammar and the project constructor's fifteen-list selector arrays; `queryUI` returns null when the searched list has no record (the selector-1 array never carries any), so the retail title no longer stops at `menu_selectCursor`. | The resolved-record picture: `runtime.rts` set-A division measure/draw (`SATD-srpgstudio-project-graphics`); the text-UI font/image references. |

## SATD-srpgstudio-project-graphics

**Scope and current location.** [`src/project.rs`](src/project.rs)
([`decode_project_graphics`]), [`src/draw.rs`](src/draw.rs)
([`graphics_picture`]) and the `queryUI` row of
[`ROOT_MEMBERS`](src/host_api.rs).

**Resolved.** The graphics lists (`project+0x520`/`+0x55C`, class `0x12E`) are
decoded by the class loader's grammar (`count`, then `{id, kind, name,
category}`). The project constructor (`0x45E140`) builds fifteen lists per
selector; the section loader (`0x495250`, and the older chain at `0x45CF90`)
fills the selector-0 array from consecutive section lists, and no writer fills
the selector-1 array (the only static reference besides the resolver is the
constructor's zero loop at `0x492048`), so `0x48E740` answers null for every
selector-1 record. The retail `menu_selectCursor` record
(`{id 3, image 0, graphics 0x10000, group 10}`) therefore answers null
natively. The record's picture mapping is decoded too: `category` (`+0x24`)
indexes the sixteen `runtime.rts` set-A name lists (`[0x5030B0 + category*4]`,
verified against the retail pool's sixteen slots and names), the record name
(`+0xC`) is the pool record key, and `kind` (`+0x10`) selects `png`/`jpg`/
`bmp`/`mas` (`0x4E0D60..0x4E0D78`).

**Remaining work.** A resolved record builds a picture object whose `getName`
answers the record name, but the referenced `runtime.rts` division is not
measured or decoded, so `getWidth`/`getHeight`/`draw`/`drawStretch` fail by
name. Closing the entry requires reading the set-A pool division for the
matched record (the shared media layer already classifies the payload), its
pixel measure, and the asset path the host resolves; then the members answer
like the native wrapper (`0x423CB0`, object `0x463400`).

**Closure evidence.** A copy (or fixture) whose section carries the fifteen
class-`0x12E` lists resolves a selector-0 record to a picture whose name,
width, height and drawn sprite match the pool division; a selector-1 record
still answers null. Then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | Decoded the class-`0x12E` lists, the constructor arrays and the pool name/category mapping; `queryUI` returns null on an empty-list search and a named picture on a resolved record. | The runtime pool division's measure, decode and host asset path. |

## SATD-srpgstudio-save-format

**Scope and current location.** [`script_js::load_save_manager`](src/script_js.rs)
and the `LoadSaveManager` rows: the twelve file/folder members (`saveFile`,
`loadFile`, the interruption-file family, the two sync scans and the info
members) fail by name with this id, while `getSaveFileCount` answers the
session's cached count (0 on a launch that read none) and
`setTemporaryInterruptionData` answers through
[`save`](src/save.rs) — it gates on the savable scene types and the
`game.ini` `[game] ScriptErrorTerminate` switch (`0x446A40..0x446A66`; this
copy's zero key closes the native serialization, a no-op either way) and, when
the gate opens, stores the port's `Checkpoint` prefix stream in the session
cells (`[0x502FB4]+0x2C8`/`+0x2CC`). The affected behaviour is the native
load/save manager (`root.getLoadSaveManager`, handler `0x4267C0` →
`[0x5032F4]`) and the save format behind it. The native-api reference's
`save:save%02d.sav` row carries the same id.

**Recovered 2026-12-09 (read-only static probe; see
[the native-api section](../../docs/native-api/srpgstudio.md#the-save-manager-and-its-temporary-interruption-data-2026-12-09)).**
The manager is a 12-byte object (vtable `0x4DE398`) whose fourteen
`IScriptLoadSaveManager` members sit at vtable indices 7..20; the type library
declares them with their argument lists. The format is one writer/reader pair:
`0x416EC0` serializes, `0x4171C0` parses. A stream starts with a 0x28-byte
header — ASCII `SAVS`, the project's first 16 bytes as a fingerprint, 16 bytes
from session `+0x571EC`, and `u32 0x524` (the 1.316 version; the reader's
minimum is `0x455`) — then the map id, the map record's id and UTF-16 name, the
0x190-byte table at session `+0x18`, and four groups of lists (`+0x1FC`/
`+0x200`, `+0x224..+0x238`, `+0x240`, `+0x294..+0x2B0`). The custom-object
argument is stored as the script engine's `uneval` text and re-parsed with
`sys_getObjectFromString` on restore, which invokes `ScriptCall_Retry`.

`saveFile` (`0x446780`) writes `save%02d.sav`/`save%03d.sav` through
`0x416DF0` → `0x496C80`/`0x416EC0`/`0x496DC0`; `saveInterruptionFile`
(`0x4469B0`) writes `interruption.sav` the same way; `loadFile` (`0x446820`)
and `loadInterruptionFile` (`0x446B30`) read the same envelope through
`0x496D00` → `0x4171C0`. `setTemporaryInterruptionData` (`0x446A30`) is not a
file writer: it runs the same `0x416EC0` into a 0x3700000-byte session buffer
(`[0x502FB4]+0x2C8` length, `+0x2CC` data), which the script-error path
(`0x46E576..0x46E636`) hands back to `0x4171C0` after a MessageBox confirmation.
That is why the port keeps the member `Open`: the in-memory checkpoint carries
the save stream, so answering it needs the format.

**Remaining work.** Decode the stream body: the list record grammar behind
`0x4966D0` (`+0x1FC`/`+0x200`, six `+0x224..+0x238` lists, eight
`+0x294..+0x2B0` lists, and `0x417830`), the 0x190-byte table at session
`+0x18`, the cells `[0x503178]`, `[0x503118]`, `[0x502FEC]` and
`[0x502FF4]`, the session stamp `+0x571EC`, and the `game.ini` key behind the
restart switch at `[0x510500]+8`. Then implement `saveFile`/`loadFile`/
`saveInterruptionFile`/`loadInterruptionFile`/`getSaveFileInfo` and the
temporary checkpoint over the port's session state, keeping the named refusal
for any record the decode does not cover. The port writes no save file until
then.

**Closure evidence.** One copy's `save%02d.sav` and `interruption.sav` decode
field by field through the published grammar, the port's writer reproduces a
stream the native reader accepts (and vice versa), the temporary checkpoint
round-trips through the port's session state, and the load/save screens run
against the port without a named refusal. Record the run in
[the validation notes](../../docs/validation/srpgstudio.md), then delete this
entry and its references.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-09 | Recovered the manager object, the fourteen-member dispatch, the shared writer/reader pair, the 0x28-byte header and the `setTemporaryInterruptionData` checkpoint, so the BATTLESETUP stop is classified as the save format rather than a member gap; nothing was implemented. | The stream body (list records, the 0x190 table, four cells, the stamp) and the restart switch's ini key. |
| 2026-12-09 | Implemented `src/save.rs` and answered `setTemporaryInterruptionData`: the ini restart switch (this copy: zero key, native no-op), the savable-scene gate, the 0x28 header (magic/fingerprint/stamp/version) with the reader's own gates, the 0x0C body prefix (map id, step, elapsed time) and the interruption session cells; the twelve file members keep named refusals with their handler's first missing service. The BATTLESETUP stop advanced past the manager to `game session does not declare "getMapCommonEventList"`. | The file envelope (`save%02d.sav` writer/reader, the folder scan), the body layers past `+0x0C` (five session words, uneval custom text, the 0x190 table, four list groups, `0x4966D0`), the project fingerprint (`SATD-srpgstudio-project-fields`) and a wall-clock stamp source. |
