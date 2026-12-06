# Artemis adapter self-admitted technical debt

Every contract row that is not implemented lives here. The authoritative
per-name route is `src/host_map.rs`; this file records what the `Open` and
deliberately `Unsupported` rows still need, per ADR 0105. A row that is `Open`
fails visibly at its call site (source file, label, item index, tag name and
the reason below), so an unimplemented contract can never look like success.

Entered 2026-12-05 with leaf 07.5.

## SATD-artemis-native-denominator

**Scope and current location.** `src/host_map.rs` `NATIVE_TAGS` (146 static
names, `exe` 0x3d7058–0x3d76b3), `EXTRA_TAGS` (2 of the 6 names the engine
constructor registers outside that table, leaf 07.8), `CLUA_METHODS` (44 names,
0x3e0308–0x3e05d1) and `OFF_TABLE_METHODS` (5 script-called names the static
table omits).

**Detail.** The accepted command set and the luabind registry are open-ended:
`macroadd`/`macrodel` register tags at run time, the game's Lua framework adds
112 `tags.*` handlers of its own, and luabind builds its class/method registry
in `.data` so only one contiguous name table is separable. The engine
constructor (RVA 0x148a70) registers **152** native tag names — the contiguous
146 plus six literals (`var` 0x178380, `skip` 0x165a20, `lua` 0xb7ee0, `print`
0x15ccb0, `rp` 0x15d5a0, `font` 0x15dca0) — so 146 alone understated the table
by six (corrected with leaf 07.8). The 152 + 44 names are still a lower bound,
not the denominator. Nothing below changes that fact: each entry tracks one
unestablished contract inside the lower bound.

**Remaining work.** Any static avenue that separates the rest of the luabind
registry, or a run of the original program that observes registration, would
extend the table. Neither exists in this sample.

**Closure evidence.** An enumerated accepted set, or a documented proof that no
further name can be reached. Do not close this by listing the sample's used
names only: that is the denominator error this record exists to prevent.

## SATD-artemis-control-labels

**Scope and current location.** `src/vm.rs` `run_native`; rows `goto`, `tag`,
`if`, `elseif`, `loop`, `file`, `callnative`, `macroadd`, `macrodel`, `debug`,
`debugprint`, `debugreload`.

**Detail.** `jump`/`call`/`return`/`stop`/`exit`/`EXIT`/`calllua` are
implemented as label-addressed control flow. The rest are not: the `goto` vs
`jump` distinction, the `estimate=` expression language of `[if]`/`[elseif]`,
the `loop` grammar, the macro registration form, the native `tag` vs `e:tag`
relationship and the native function registry `callnative` resolves against all
lack static evidence. `file` (script switching by a native tag) and the debug
channel are unestablished.

**Remaining work.** Read the native dispatcher for each name. Until then, a
script that reaches one fails visibly; the boot chain of the sample does not.

**Closure evidence.** A per-tag attribute grammar with a source offset, plus a
synthetic and a retail execution that reach the tag.

## SATD-artemis-layer-and-tween

**Scope and current location.** `src/vm.rs` `create_layer`/`remove_layer`;
rows `lyrename`, `lyprop`, `lytween`, `lytweendel`, `tweenset`, `/tweenset`,
`anime`, `animedel`, `lyevent`, `lydrag`, `lyedit`, `flip`, `trans`, plus
`e:bindSurface`, `e:unbindSurface`, `e:bindSurfaceAsync`,
`e:isLoadingSurface`, `e:clearSurfaceLoadQueue`, `e:loadPngComments`.

**Detail.** `lyc` accepts `id`, `file`, `left`, `top`, `alpha`, `visible` and
publishes the pack image through `upload_encoded_image` before submitting a
`PutVisual`; `lydel` submits `RemoveVisual`. Everything else is open: the
documented property vocabulary (30 names from `left` to `layermode`) has no
shared mapping yet, tweens and the anime player have no shared model, the
surface-binding lifecycle (async load, queue, completion) is unestablished and
the native PNG comment container was not located. `lyc`'s `path=":bg/"`
asset-prefix directive is refused with the `e:setMagicPath` reason rather than
guessed.

**Remaining work.** Map the property vocabulary onto shared Sprite/Layer
attributes and animation; establish the surface-binding lifecycle; decide
whether transitions belong to a shared transition API or stay adapter state.

**Closure evidence.** A property-by-property mapping table with a rendered
comparison, and a tween/anime example that matches the native timeline.

## SATD-artemis-message-text

**Scope and current location.** Rows `ruby`, `/ruby`, `indent`, `wordparts`,
`prohibit`, `link`, `/link`, `linkreset`, `linkenable`,
`linkdisable`, `glyph`, `fontdefault`, `/font`, `hide`, `automode`,
`alreadyread`, `backlog`, `backloglayer`, `writebacklog`, `dialog`, `caption`,
`statusbar`, `ime`, `e:restoreFontCache`.

**Detail.** `fontinit` loads a pack face into the shared `font_library`
asynchronously and polls the receipt. The message container itself is open: the
layout policy (ruby, indent, word parts, link hotspots), the default face and
font stack, the backlog model, the window caption/status bar surfaces, the IME
session binding and the native font-cache container are all unestablished.
`text` (28,240 `.ast` occurrences) is dispatched to the game's own
`tags.text`, which reaches these native tags; the dispatch point exists, the
handlers below it do not.

Leaf 07.12 implements the container *selection* only: `chgmsg` (handler RVA
0x162590) and `/chgmsg` (0x162ba0) keep the current container id, the push/pop
stack (`stack="0"` suppresses the push) and the published variable
`s.current_message_layer`. The container record itself — its default copy at
`[this+0x347c]`, geometry, face, text area — is not created; `layered` stores
the record's draw mode (-1 for `"0"`, +1 otherwise, as `0x5dca30` adjusts it)
but no draw path consumes it yet; and `chgmsg` without `id` (the minting path
0x57ed00) fails by name. Those branches stay inside this record: they are why
the layout rows above remain Open even though the selection gate is closed.

Leaf 07.13 implements the `scetween` transition *spec* only (handler RVA
0x15e2c0): `mode="init"` clears the list selected by `type` and `mode="add"`
parses one track (`param` with the `entire` prefix, the 31 `ease` names, the
`diff` normalization, `time`/`msec`, `delay`, `randomdelay`) into the
per-container maps `[engine+0x3550]`..`+0x3568` or the renderer backlog
vectors `[[engine+0x6c]+0x2bc]`..`+0x2e0`. The draw path that plays those
tracks is not established, and an absent or unknown `ease` (the native ordinal
slot is only written on a match) fails by name. `scetween` therefore leaves
this record: the animation itself belongs to the layout work below.

**Remaining work.** Establish the message-container layout policy and the
property vocabulary, then route text through the shared `TextRun` and
`text_measurement` services instead of the adapter. The container record, the draw path that
consumes `layered`, and the `id`-less minting belong to the same work.

**Closure evidence.** A message rendered through the shared text service with
ruby/indent comparing to the native frame, and the backlog read back.

## SATD-artemis-audio-volume-units

**Scope and current location.** `src/vm.rs` `play_audio`/`stop_audio`; rows
`sfadein`, `sfadeout`, `sxfade`, `sfade`, `span`, `sefadein`, `sefadeout`,
`sefade`, `sepan`, `setonsoundfinish`, `delonsoundfinish`.

**Detail.** `splay`/`seplay`/`voice` prepare an encoded resource with
`begin_encoded_audio_resource`, poll `audio_resource_preparation`, publish with
`AudioRequest::PlayResource` and stop through `audio_playing` +
`AudioRequest::Stop`. Volume is accepted only as a percentage (`vol` 0..=100)
because the native unit is not established; a value above 100 fails visibly
rather than being rescaled. Fades, cross-fades, pan and the sound-finish event
need the native unit and curve.

**Remaining work.** Establish the native volume/pan unit and the fade curve,
then map them onto `set_audio_gain_envelope` and `AudioParameters::pan` (the
percent range becomes a validated conversion).

**Closure evidence.** A fade whose measured gain matches the native ramp, and a
`vol` above 100 accepted through the established unit.

## SATD-artemis-input-keys

**Scope and current location.** `src/engine` `Host::call` in `src/vm.rs`; rows
`e:isDown`, `e:isDownEdge`, `e:isUpEdge`, `e:overrideKey`, `@`, `rt`, `avoid`,
`unison`, `keyconfig`, `mouse`, `rclick`, `uidel`, `slider`, `reset`.

**Detail.** Code-free input is mapped from `InputFrame`: `e:isPush` (any
press), `e:isDecide` (Enter/Space/mouse-left), `e:getMousePoint`,
`e:getTouchPoint`, `e:getTouchCount` and the four `setUse*` switches. Anything
taking an Artemis key code is open because the code table is not established,
as are the input-wait grammar of `@`/`rt`/`avoid`/`unison`, the key
configuration and pointer modes, and the reset semantics.

**Remaining work.** Recover the key-code table from the key configuration
reader, then map codes onto the shared `buttons` set; establish the wait
grammars.

**Closure evidence.** A key-by-key table with an input frame driving each
mapped code, and the wait grammars exercised.

## SATD-artemis-script-status

**Scope and current location.** `Host::call` in `src/vm.rs`; rows
`e:getScriptStatus`, `e:setScriptStatus`, `e:getScriptWaitReason`,
`e:setScriptStack`, `e:getScriptStack`, `e:getScriptBlock`,
`e:convertEncoding`, `e:setMagicPath`, `e:setEventFilter`,
`e:setLogFilter`, `e:debugSkip`. (`e:setTagFilter` left this row in 07.5b:
its body is RVA 0x1c1640 and its state is the `CLua` member `+0x24`, see
`docs/native-api/artemis.md`.)

**Detail.** The script status/stack/block model, the wait-reason vocabulary,
the native charset conversion matrix, the asset-prefix directive
(`setMagicPath`) and the two remaining filter hooks have no static evidence.
The framework probes several of them, which is why an unlisted method returns
nil and a listed `Open` method fails by name.

**Remaining work.** Read each accessor in the executable; the wait-reason
vocabulary is the one the `[wt]` model most needs.

**Closure evidence.** Accessor semantics recorded per method, and the wait
reason observed for each implemented wait path.

## SATD-artemis-tag-handler-source

**Scope and current location.** `Bindings::route` / `Bindings::lua_tag` in
`src/bindings.rs` and `Machine::run_lua_tag` in `src/vm.rs`.

**Detail.** `e:setTagFilter` (body RVA 0x1c1640) requires a table and keeps it
on the `CLua` object at member `+0x24`; that much is read from the body. The
matching read site inside the tag dispatcher is not established: the dispatcher
keys its 146 names through a table built in the engine constructor (RVA
0x148fba onwards) and no access to `+0x24` appears in that region, so the
adapter cannot show where the native side consumes the installed table. It
dispatches from the installed table, which is the object `system/adv/var.lua`
installs and fills; the sample's only install (line 32) and its only `tags`
assignment (line 31) name that one table, and the global is never rebound.

**Remaining work.** Isolate the dispatcher's table read (a `+0x24` access in the
Lua-handler branch) or observe an install in a run of the original program.

**Closure evidence.** A cited instruction that reads `CLua +0x24` on the
Lua-handler path, or an observation that the installed table differs from the
global `tags` in effect.

## SATD-artemis-event-callbacks

**Scope and current location.** Rows for the `seton*`/`delon*` pairs
(`setonclick` … `delondirchg`, 40 names) plus `e:setEventHandler`.

**Detail.** Event registration is a native callback table with no shared
counterpart; the per-event attribute grammar and dispatch order are
unestablished. The adapter therefore cannot accept a registration and has no
placeholder to store it in.

**Remaining work.** Establish the event vocabulary and the dispatch order, then
map the events the UI framework actually registers onto `InputFrame` and the
shared UI input surface.

**Closure evidence.** Each registered event fired from a synthetic input frame
and observed by the registering script.

## SATD-artemis-explicit-unsupported

**Scope and current location.** Rows marked `Unsupported` in `src/host_map.rs`.

**Detail.** `video`, `setonvideofinish`, `delonvideofinish` need a shared
decoder frame path; `lyshader` needs a shared D3DX9 shader profile; `httpget`,
`httppost`, `e:setHttpResponse` are network requests; `openbrowser`, `exec`,
`e:callShellExecute` would start an external process; `purchase`, `trophy` are
storefront platform services; `scein`/`sceout` are PS Vita SCE APIs; `vibrate`
is a device effect outside the host contract; `e:initNis` is middleware;
`e:writeClipboard` writes host state the service contract does not own;
`e:callOeAPI` is a platform API. Every one fails visibly and opens no socket
and no process.

**Remaining work.** Each needs a shared capability and an ADR before the route
can change; the network/process refusals are policy, not a gap.

**Closure evidence.** A shared capability with a scoped contract, exercised
through the adapter, for every row except the policy refusals.

## SATD-artemis-native-save

**Scope and current location.** Rows `save`, `load`, `autosave`; adapter
`export_original_save`/`import_original_save` (default `Unsupported`).

**Detail.** The containers are `BOWG`/`BOWX` + zlib + a Pluto-persisted
length-prefixed variable stream (`s.engineversion = "3083"`,
`s.savedataversion = "1003"`); the field order is not established. The routes
are deliberately `Unsupported` so a save request cannot silently write.

**Remaining work.** Establish the field order and the Pluto payload schema,
then implement a versioned native import/export that validates before commit.

**Closure evidence.** A retail save imported and exported byte-comparably, and
a corrupt payload rejected without touching live state.

## SATD-artemis-duplicate-tag-priority

**Scope and current location.** `src/vm.rs` `run_tag` + `Origin`; the ruling
table is `src/host_map.rs` `DUAL_PRECEDENCE`.

**Detail.** Six names exist both in the native catalogue and in the Lua
`tags.*` set: `goto`, `stop`, `jump`, `call`, `wait`, `trans`. Leaf 07.8
settles them from the framework, not from an interim order:
`scriptMainloop` rewrites a command whose name has a handler into
`calllua tags.<name>` (`system/adv/mainloop.lua:186-191`); the handlers return
`1` to consume the command and `0` to let the native handler run
(`system/adv/system.lua:248-311`, `system/adv/func.lua:466`); and a queued tag
is a native request (`syswait` queues `{"wait"}` from inside `tags.wait`), so
the queue skips the filter. The adapter implements exactly that: stream tags
filter through Lua first, queued tags dispatch natively.

**Remaining work.** No static gap. A run of the original program would confirm
the two paths and the return convention at first hand; until then the ruling
rests on the framework source and the constructor's handler table.

**Closure evidence.** Per-name evidence (native handler RVA + framework
`file:line` + return contract) and behaviour driven by the test
`artemis_duplicate_tag_precedence_has_evidence`: a `1` return suppresses the
native `[stop]`, a `0` return lets it run, and a queued `stop` halts even while
the filter would consume a stream `[stop]`. Both hold.

## SATD-artemis-lua-pluto

**Scope and current location.** `Bindings::require` (`src/bindings.rs`); the
shared Lua host is `crysirror-lua` (outside this domain's write scope).

**Detail.** The engine ships the Pluto 2.x persistence library to Lua. The
framework serialises its tables through `pluto.persist`/`pluto.unpersist`
(`system/adv/fileio.lua:262-271`), and the shared `crysirror-lua` host exposes
no such module, so the first save path of the boot fails:
`[string "system/adv/fileio.lua"]:271: attempt to index a nil value (field
'persist')`. That is the next stop after the first `[wt]` — the gated probe
prints it as `boot_passed_first_wait=top:6:error:…`.

**Remaining work.** Provide Pluto persistence (or an equivalent that round-trips
the same payload) on the shared Lua host, or register a module of that name in
this adapter. Neither exists, and inventing a serializer that writes a different
byte format would corrupt the native save payload.

**Closure evidence.** `system_dataloading` runs past `config_default()` with a
`pluto.persist`/`unpersist` round trip whose payload the native engine accepts.

**Closed 2026-12-06 (leaf 07.10).** The premise of a pack-provided module was
false: `pluto` is a static C module of `启动程序.exe` (module table VA
0x89411c), and the shared VM is pure Rust. The adapter now installs the two
entries as the `pluto` global, reimplemented from the binary's wire format
(`src/pluto.rs`); the original text above is kept as the record. Evidence:
`boot_passed_persist=top:7:…` — the sixth item `[calllua system_dataloading]`
no longer stops at `persist`, and the next stop is a different named contract
(`var system="fullscreen"`, see `docs/validation/artemis.md`). The remaining
wire-format gaps (references, functions, threads, userdata) are
`SATD-artemis-pluto`.

## SATD-artemis-var-unset-default

**Scope and current location.** `Bindings::variable`/`set_variable` and the
`var` native tag (`Machine::set_variable`).

**Detail.** `e:var(name)` answers the string `"0"` for a name the `var` tag
never set. The default is inferred from the framework's own guards — `fload_pluto`
loads a payload only when `p ~= "0"` (`system/adv/fileio.lua:262-267`) and
`image_sys.lua:31` seeds `s.clickskip = "0"` — not from a run of the original
program. The `var` handler's `system=` queries are established for `os`,
`screen_width`, `screen_height` and `fullscreen`; every other query fails
visibly (handler 0x178380, literals 0x1784be/0x178514/0x178599; the
`writelocal` and `var_exist` branches are unread).

**Remaining work.** Read the `var_exist`/`writelocal` branches and the remaining
`system=` queries (`unixtime`, `minimize`, `get_layer_info`, `delete`,
`file_exist`, `file_update_time`, …), and confirm the unset default in a run.

**Closure evidence.** Each `system=` query answered from its native source, and
an unset read observed to answer `"0"`.

## SATD-artemis-shared-lua51-escape-gap

**Scope and current location.** `Host::call` `include`/`require` in `src/vm.rs`;
the shared lexer in `crysirror-lua` (`string()`), outside this domain's write
scope.

**Detail.** The shared lexer has no `Dialect::Lua51` branch for string escapes:
it rejects Lua 5.1 dialect escapes that 5.1 accepts literally. One retail
script hits it — `system/adv/system.lua:84` reports
`invalid escape sequence '\!'` (the line builds a character-set pattern with
`\!`, `\&` and `\|`). The adapter does not rewrite script bytes: every include
that reaches the gap fails with the resolved pack entry name in the message
(`e:include("system/adv/system.lua"): shared Lua rejected the source`), so a
census or boot unit that trips it fails by name instead of passing silently.

**Remaining work.** The fix belongs to the shared codec (a dialect-conditional
escape path). Until then the retail framework boot is blocked at that file, and
the adapter intentionally reports rather than works around it.

**Closure evidence.** The shared crate accepts the retail file under
`Dialect::Lua51`, and the census compiles 746/746 scripts.

**Update 2026-12-05 (leaf 07.6).** ADR 0105's shared fix
(`lua: keep unknown string escapes in the 5.1 and LuaJIT dialects`) is part of
this branch's single `crysirror-lua` commit, so the lexer now accepts the
escape. This record is not deleted: its closure evidence is the census re-run
(746/746), which belongs to leaf 07.7, and the adapter-side message stays as
the visible failure for any other shared rejection.

## SATD-artemis-adapter-snapshot

**Scope and current location.** `src/adapter.rs` `ArtemisVm::snapshot` and
`ArtemisVm::restore`; both return `Error::Unsupported`.

**Detail.** No native snapshot strategy is established. The original save path
is `BOWG`/`BOWX` plus a zlib-inflated Pluto payload, which is neither a raw VM
serialization nor a documented intermediate state; `snapshot_schema` is 1 so a
future format is versioned. `restore_resources` is not implemented because a
restore cannot succeed yet, and the host's native save import/export stays at
its default refusal (see `SATD-artemis-native-save`).

**Remaining work.** Establish the Pluto payload's field order (variables,
layers, queue position) and a resource-rebuild path after restore. Until then
snapshot/restore fail visibly instead of writing a partial state that would
look like a save.

**Closure evidence.** A snapshot/restore round trip that reaches the same first
wait as a fresh boot, with generated images rebuilt and no raw device handle in
the payload.

## SATD-artemis-deferred-volume-mount

**Scope and current location.** `src/adapter.rs` `ArtemisVm::step` — the pack is
mounted on the first `step`, not in `VmFactory::create`.

**Detail.** `create` receives only the client spec, so the four volumes can be
opened only through the client asset capability, which the host delivers to
`step`. The consequence is a boot failure that surfaces at the first tick
instead of at client creation. It is deliberate: an ambient filesystem path in
the project config would break network game directories and duplicate the
capability root.

**Remaining work.** None for the current host contract; if the runtime ever
passes a capability handle to factories, the mount can move back to `create`
without changing `Config`.

**Closure evidence.** A host-side factory contract that delivers the capability
handle, plus a test that asserts the boot error is reported at creation.


## SATD-artemis-pluto

**Scope and current location.** `src/pluto.rs` `decode`/`encode` and the Lua
bridge `to_wire`/`from_wire`. The serializer is installed as the `pluto` global
(`persist`/`unpersist`), reimplemented from the wire format in `启动程序.exe`
(`persist` VA 0x641110, `unpersist` VA 0x642ac0, module table VA 0x89411c).

**Detail.** The recovered grammar covers nil, the 32-bit integer head, and
objects of kind 1 (boolean), 2 (integer), 3 (number), 4 (string) and 5 (table),
including the table metatable and the pre-order object index. Five branches are
observed in the code and are *not* recovered, so each fails by name instead of
being guessed:

- the duplicate/reference form — a non-zero table body marker (`0x63fc10`
  writes zero for a definition) and a repeated or out-of-order object index
  (the reader's object map at `0x641250`);
- functions (`0x63fc10` `__persist`, `Attempt to persist a C function`);
- userdata (`Type not literally persistable by default`);
- threads (`Can't persist currently running thread`, string VA 0x80206c);
- kinds 6–10 and 101 of the dispatch table at `0x642a28`/`0x642a58`.

Two format facts are recorded but not established beyond the sample: the sign
of the 32-bit integer head (the samples only carry positive values; this
implementation sign-extends) and integer zero, which the native writer emits as
`0, 0` and the native reader also takes as nil — the format cannot carry
integer zero, and the bridge keeps that native conversion.

**Remaining work.** A sample or a static proof for the reference/cycle
encoding, and for function, userdata and thread payloads; negative integers if
the game ever persists one. The shipped `savedata/` samples exercise none of
them: all 1,903 objects of `saveg.dat`'s three values are strictly increasing
in index, and their kinds are only 1, 3, 4 and 5.

**Closure evidence.** A persisted table that is reached twice (or a cycle)
read back by the original program, or a disassembly walk of the reference path
that pins the wire form; then the corresponding failing branch becomes a
handled one and this record shrinks.
