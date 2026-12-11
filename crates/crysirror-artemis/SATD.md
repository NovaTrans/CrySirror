# Artemis adapter self-admitted technical debt

Every contract row that is not implemented lives here. The authoritative
per-name route is `src/host_map.rs`; this file records what the `Open` and
deliberately `Unsupported` rows still need, per ADR 0105. A row that is `Open`
fails visibly at its call site (source file, label, item index, tag name and
the reason below), so an unimplemented contract can never look like success.

Entered 2026-12-05 with leaf 07.5.

## SATD-artemis-native-denominator

**Scope and current location.** `src/host_map.rs` `NATIVE_TAGS` (146 static
names, `exe` 0x3d7058–0x3d76b3), `EXTRA_TAGS` (5 of the 6 names the engine
constructor registers outside that table — `var`, `skip`, `rp`, `print`,
`font`; leaf 07.8 plus batch 2), `CLUA_METHODS` (44 names,
0x3e0308–0x3e05d1) and `OFF_TABLE_METHODS` (5 script-called names the static
table omits).

**Detail.** The accepted command set and the luabind registry are open-ended:
`macroadd`/`macrodel` register tags at run time, the game's Lua framework adds
112 `tags.*` handlers of its own, and luabind builds its class/method registry
in `.data` so only one contiguous name table is separable. The engine
constructor (RVA 0x148a70) registers **152** native tag names — the contiguous
146 plus six literals (`var` 0x178380, `skip` 0x165a20, `lua` 0xb7ee0, `print`
0x15ccb0, `rp` 0x15d5a0, `font` 0x15dca0) — so 146 alone understated the table
by six (corrected with leaf 07.8); batch 2 added the `rp`/`print`/`font` rows
when the framework sources showed `tag{"rp"…}`, `tag{"print"…}` and
`tag{"font"…}` calls, which the 07.8 census did not count, so only `lua` keeps
no row (the `.iet` `[lua]` block is parser-level). The 152 + 44 names are
still a lower bound, not the denominator. Nothing below changes that fact:
each entry tracks one unestablished contract inside the lower bound.

**Remaining work.** Any static avenue that separates the rest of the luabind
registry, or a run of the original program that observes registration, would
extend the table. Neither exists in this sample.

**Closure evidence.** An enumerated accepted set, or a documented proof that no
further name can be reached. Do not close this by listing the sample's used
names only: that is the denominator error this record exists to prevent.

## SATD-artemis-control-labels

**Scope and current location.** `src/vm.rs` `run_native`; rows `goto`, `tag`,
`loop`, `file`, `callnative`, `macroadd`, `macrodel`, `debug`, `debugprint`,
`debugreload`.

**Detail.** `jump`/`call`/`return`/`stop`/`exit`/`EXIT`/`calllua` are
implemented as label-addressed control flow, and `if`/`elseif` are linked and
dispatched since batch 5 (`SATD-artemis-estimate-expression` records the one
open piece of that language). The rest are not: the `goto` vs `jump`
distinction, the `loop` grammar, the macro registration form, the native `tag`
vs `e:tag` relationship and the native function registry `callnative` resolves
against all lack static evidence. `file` (script switching by a native tag) and
the debug channel are unestablished.

**Remaining work.** Read the native dispatcher for each name. Until then, a
script that reaches one fails visibly; the boot chain of the sample does not.

**Closure evidence.** A per-tag attribute grammar with a source offset, plus a
synthetic and a retail execution that reach the tag.

## SATD-artemis-estimate-expression

**Scope and current location.** `src/expr.rs`; `src/vm.rs` `link_branches`
and the `if`/`elseif` arm of `run_native`; rows `if`, `elseif`.

**Detail.** The established surface is one attribute form and one operator.
The dispatcher (0x155520..0x1555ed) substitutes a leading-`$` value through
the variable manager's expression reader (0x1e47e0) once per `$`; the shared
handler 0x17d3f0 reads the leading integer of the answer with `atoi` and seeks
the appender-written `index` when it is zero; the appender 0x1ac260 links
`if`/`elseif`/`else`/`/if` with synthetic `\x0bgoto` items. The only retail
use is `system/first.iet:40`, `estimate="$t.load != 0"`, so `!=` is the only
operator implemented. The reader's tokenizer also reads number, string,
identifier and operator tokens beyond that line; their identities, precedence
and result types are not established and every other operator fails visibly by
token. Two smaller unknowns: the native appender keeps the `[else]` and
`[/if]` items themselves and no handler reads them, so this port drops them
after resolving their indices; and the value of `t.load` is never written by
the shipped scripts (the save/load machinery is the likely writer), so the
branch takes the unset-variable default `0` in this adapter.

**Remaining work.** Read the full operator/token table of 0x1e47e0 (and the
result formatting, e.g. the `%.*g` printer at 0x195370) and a retail script
that compares strings or combines operators; decide whether the native runtime
executes `[else]`/`[/if]` as no-ops or refuses them.

**Closure evidence.** An operator table with a source offset plus one retail
expression per operator class, and a `t.load` producer observed in the save or
load path.

## SATD-artemis-layer-and-tween

**Scope and current location.** `src/vm.rs` `create_layer`/`remove_layer`;
rows `lyrename`, `lyprop`, `tweenset`, `/tweenset`, `anime`, `animedel`,
`lydrag`, `lyedit`, `flip`, `trans`, plus
`e:loadPngComments` (`lyevent` moved to `SATD-artemis-event-callbacks`);
`lytween`/`lytweendel` closed their first shape in batch 9 and their remaining
fields are `SATD-artemis-tween-easing`.

**Detail.** `lyc` reads exactly the six native literals of its handler (RVA
0x166f90) — `file` 0x7d8a68, `width` 0x7d8014, `height` 0x7d801c, `color`
0x7d8120, `mask` 0x7dea5c and `id` 0x7de38c — and publishes the pack as the
client asset provider at mount; each `lyc` submits a `PutVisual` naming the
pack entry, sized by the shared image metadata; `lydel` submits `RemoveVisual`.
`width`/`height`/`color`/`mask` fail by
name until a shared solid-colour or masked layer mapping exists; `path` is not
a `lyc` field (the framework composes `path..file` in Lua,
`system/adv/image.lua:29,41`) and is refused like any unknown attribute; magic
prefixed paths written into `file` (`":name/rest"`) resolve through the
`e:setMagicPath` table (resolver RVA 0x1aac10, process map VA 0x8a6d80;
07.15). Everything else is open: the documented property vocabulary (30 names
from `left` to `layermode`) has no shared mapping yet, tweens and the anime
player have no shared model, and the native PNG comment container was not
located. Batch 2 closed the surface-binding registration half:
`e:bindSurface`/`e:bindSurfaceAsync` resolve the pack entry at bind time
(appending the `.png` platform rule when the script path has no extension),
`e:unbindSurface` erases it, `e:isLoadingSurface` answers false and
`e:clearSurfaceLoadQueue` is a no-op because no load queue exists here; the
decode itself is deferred to the first `lyc` upload and the async completion
is not modelled.

**Remaining work.** Map the property vocabulary onto shared Sprite/Layer
attributes and animation; model the deferred surface decode and its async
completion; decide whether transitions belong to a shared transition API or
stay adapter state.

**Update 2026-12-10 (game batch).** `tweenset` (0x16f140) and `/tweenset`
(0x16f200) moved to `Dispatched`; `lyrename` left this record for
`SATD-artemis-layer-path`. The pair is one batch around `lytween`: the open
handler allocates the 0x18-byte record at `[engine+0x3608]` (vtable 0x7d734c,
self-linked list sentinel at `+4`), `lytween` branches on that cell twice
(0x16de96 and 0x16e629 skip the node's own start call at vtable `+0x50` and
join the set instead, recording the id in `[engine+0x360c]` at 0x16e6e5), and
the close destroys the record (`0x1356c0`), clears the cell (0x16f243) and
walks the id list. The adapter keeps both cells as `Machine::tween_set` and
`Machine::deferred_tweens` and starts the batch at the close's clock. What
stays open: whether the native record's own `time` origin is the registration
or the flush instant (only the flush is observable in the body), and the id
list's `0x7e`-prefixed entries (`/tweenset` strips the leading byte before its
`[engine+0x10]+0x4c` lookup, 0x16f326 onward) whose meaning is not isolated.
The two retail sites are the reason the batch exists:
`system/extend/image_fg.lua:296-300` runs `yscale="0,5"` then `yscale="5,100"`
on one layer between the tags, and `system/adv/image.lua:522-545` runs a
`複数tween` chain the same way.

**Closure evidence.** A property-by-property mapping table with a rendered
comparison, and a tween/anime example that matches the native timeline.

**Update 2026-12-09 (batch 3).** `lyprop` (0x168e50) moved to `Dispatched`:
the attribute sheet is stored on the layer record (`Layer::properties`,
`LYPROP_ATTRIBUTES`) and the one property with a shared destination —
`alpha` 0–255 — is applied to the retained `Sprite` tint and re-published
with `PutVisual` (the tween parser divides alpha by 255.0 at 0x85be00). The
`lyc2` table (`system/adv/image.lua:430-444`) supplies `x`/`y` (folded into
`left`/`top`), `zoom` (folded into `xscale`/`yscale`; the string occurs
nowhere in the executable) and `anchorx`/`anchory`; those and the 30-name
geometry/text vocabulary stay verbatim on the sheet until a shared transform
or text surface exists. `lydel` (0x167e80) does not `atoi` its `id`: the
handler hands the string to the layer-tree walker (0x1dc890), which resolves
an id path and erases the collected nodes; an unresolved path erases nothing.
The adapter keeps integer-addressed scene layers only, so the real boot's
`{"lydel", id="500.100"}` (`system/ui/backlog.lua:256`, `top:9` item 465)
removes no shared visual and an absent node is tolerated
(`SATD-artemis-layer-path`).

## SATD-artemis-layer-path

**Scope and current location.** `src/vm.rs` `layer_handle`/`remove_layer`/
`detached_sheets`/`layer_aliases`; rows `lydel`, `lysave`, and the `lyprop`
path ids (`lyrename` left this record for the alias, see the update below).

**Detail.** The native layer store is a tree keyed by the `id` string: `lyc`
(0x166f90) copies the `id` bytes into the tree call at vtable `+0xb4`, and
`lydel` (0x167e80) resolves a dotted path through the walker 0x1dc890,
collecting the nodes to erase. Framework ids are therefore paths —
`{"chgmsg", id="1.80.mw.name"}` (`system/adv/message.lua:62`),
`{"lydel", id="500.100"}` (`system/ui/backlog.lua:256`), `{"lyprop",
id="fontcache"}` (`system/init.lua:424`) — not integers. The adapter maps a
layer on the shared scene handle `u32` by the `atoi` value and keeps only
scene layers created through `lyc`; a non-integer path names a tree node that
flat handle cannot address, so `lyc`/`lyprop` refuse it by name and `lydel`
skips it (the walk over the adapter's scene map finds nothing). Update
2026-12-09: the erase **subtree** range is measured — `ui.asb` `game_start`
items 236-240 delete `1`/`500`/`600`/`ui`/`titlecache` expecting the whole
per-name namespaces gone (the title's `500.*` buttons/logo and the scene's
`1.*` layers), and `remove_layer` now erases the named path plus every
`id.`-prefixed key (dotted prefix boundary, so `5000.*` is untouched), taking
the subtree's detached sheets and layer events with it. The erase's range over
*siblings* of the named node (if the walker collects a chain) remains
unestablished.

**Remaining work.** Replace the `u32` layer map with a string-keyed tree (or
a name registry) so dotted paths and non-integer ids address their native
nodes; then apply the walk's erase range and decide whether `lysave` should
capture only the named node. `detached_sheets` is the stop-gap the pump reads:
a `lyprop` whose id has no `lyc` node keeps its sheet so an ancestor's
`left`/`top` is still available as a hit origin (batch 9). It now carries the
measured subtree range: a `lydel` on a dotted prefix drops the subtree's
sheets and events (update 2026-12-09), and `clip` inheritance is not modelled. `visible` inheritance is, for the hit test
only: batch 12's `Machine::layer_hidden` walks the dotted parents and treats a
`visible="0"` ancestor as hiding the child, because `title_page`
(`system/ui/title.lua:96-107`) toggles the two parent layers `500.bt`/`500.ex`
while `csvbtn3` registers every button on its own child layer
(`system/ui/button.lua:100`), so the two pages' rectangles overlap
(`bt_load` 497,628 200x67 vs the hidden page's `bt_cg` 512,628 168x67).

**Closure evidence.** A tree-backed layer map driven by the boot's own
`chgmsg`/`lyc2`/`lydel` id forms, with a screenshot-parity case for a dotted
delete.

**Update 2026-12-10 (game batch): `lyrename`'s tree half is established, its
landing is not.** Handler 0x168000 reads `id` (0x7de38c) and `to` (0x7dea64),
resolves `id` through the walk (vtable `+0xa0`) and logs a miss with
`「指定されたレイヤーが見つかりません。」` (0x3dea68, two bytes after the `to`
literal) — a no-op, not a failure. It then calls `0x1dc890` (the `lydel`
walker) with the id to collect the nodes, and inserts the **same** node under
`to` through vtable `+0xb4` (0x1681fc, the insert `lyc` uses at 0x1676b7), so
the tree ends with one node reachable by two keys; the node's own id is never
rewritten. The immediate-path tail (0x168208 onward, skipped when the
dispatcher's second argument is non-zero at 0x16820c) rewrites a *second*
registry `[[engine+0x74]+0x34]` (lookup 0x57e250, erase 0x57e3c0) to the name
`node_name[id_len..] + to` built at 0x168280..0x168315.

The adapter cannot land the alias yet: `Machine::layers` stores `Layer` by
value, so a second key would copy the node and the two keys would diverge after
the first `lyprop` — a second truth, not an alias. Faithful modelling needs
shared node ownership (the native hash-map entry points at one object), which is
a storage change for every resolution site (`layer_handle`,
`apply_layer_properties`, `remove_layer`, `publish_message_text`, `hit_test`).
The only corpus site is commented out (`system/extend/image_sys.lua:63`), so the
row stays `Open` with this reason instead of being guessed.

**Update 2026-12-10 (tail batch): the alias landed without the tree.**
`Machine::layer_aliases` records `to -> node key`, `Machine::node_key` resolves
every layer lookup through it (property sheet, text, `lysave`, `hit_test`,
`layer_z`, `rect`, `publish_message_text`, `lydel`), and a second `lyc` under
an alias key replaces the entry (the native insert overwrites the tree slot).
One node therefore keeps one sheet and one handle, which is what
`artemis_lyrename_aliases_one_node_under_both_keys` pins. The boundary the
alias leaves: the native `lydel` erases tree entries, so an aliased key's
erase semantics (does the other key survive with a dangling node?) are not
established; the adapter removes the node and every alias naming it rather
than leave a dangling key. The dotted-path side of this record is unchanged —
the tree is still flat.

**Closure evidence (unchanged, now scoped to the alias).** One node written
through both keys with one `PutVisual` per change, driven by a synthetic
`lyrename` whose old key keeps resolving — met by the test above; the tree
itself stays open for dotted paths.

## SATD-artemis-image-pack-paths (resolved 2026-12-09)

**Scope and current location.** `src/vm.rs` `open_layer_image` (the image open
behind `lyc`), `src/bindings.rs` `resolve_magic_path`, the `lyc` row of
`src/host_map.rs`, and `Machine::image_misses`.

**Detail (was Open).** The magic-path prefix resolves (`:bg/white` →
`image/bg/white`) and the platform extension rule is applied (`rule_ext`
`.png`, `system/csv_windows.tbl`), but neither name is in the mounted pack. A
read-only dump of the four directory indexes settles it:

```
root.pfs     658 records, 0 match 'white'
root.pfs.000 2234 records, 0 match 'white'
root.pfs.001 10111 records, 0 match 'white'
root.pfs.002 292 records, 0 match 'white'
root.pfs.000 65 'image\bg\bg99a.png' 70170635 5480
root.pfs.000 66 'image\bg\bg99b.png' 70176115 6478
```

`image/bg/` holds 67 entries named `bg00a`..`bg99b` and no `white` at any case;
the pack stores the separator `\` and the `.png` extension, which the shared
VFS publishes as `/`. The name the retail build actually means for the
framework's white sheet is `system/csv_windows.tbl:19 ["white"] = ":bg/bg99b"`
(`system/adv/image.lua:40-44` substitutes `init.white` when `file == 'white'`),
so the intended sheet is `image/bg/bg99b.png` — but the ASB literal
`lyc id="1" file=":bg/white"` (`system/ui.asb:357`) bypasses the Lua wrapper
and reaches the native handler unchanged.

**Native behaviour (handler RVA 0x166f90).** The handler never tests the
entry: it builds the sheet, calls the layer constructor 0x142480 and inserts
the tree node at vtable `+0xb4` unconditionally (0x1676b7..0x167975). The only
"file not found" report in the body (the Shift-JIS message at file 0x3dea24,
pushed at 0x16759f) belongs to the arm **without** a `file` attribute (the
solid-`color` layer). The retail build queues this very tag from `game_start`,
so the retail image manager runs the same miss and the stream continues.

**Resolution.** `open_layer_image` answers `Ok(None)` for a miss; `create_layer`
keeps the node with no `VisualNode`, records the resolved name in
`Machine::image_misses` (published in `diagnostics` as `image_misses`) and logs
the candidate names plus the `bg99b` alias. `width`/`height`/`color`/`mask`
still fail by name.

**Closure evidence.** `artemis_lyc_missing_image_keeps_the_native_empty_node`
(synthetic: the empty node, one `PutVisual` for the hit, diagnostics name the
miss) and the gated title probe reaching `image_misses={"image/bg/white"}` and
past the tag.

## SATD-artemis-message-text

**Scope and current location.** Rows `ruby`, `/ruby`,
`link`, `/link`, `linkreset`, `linkenable`,
`linkdisable`, `fontdefault`, `/font`, `backloglayer`, `dialog`,
`print`, `font`, `ime`, `e:restoreFontCache` (`src/host_map.rs`), plus the
text-layer consumers of the flag and layout state batch 2 stores
(`src/vm.rs` `TagFlags`, `MessageLayoutSpec`).

**Detail.** `fontinit` loads a pack face into the shared `font_library`
asynchronously and polls the receipt; the container record's `face` names one
of those bindings (the tag's `name`, else its `file`). When no binding holds
the name, the draw opens the face as a pack path through the same worker — the
retail framework hands over pack paths, not bindings (see the 2026-12-09
game-batch-2 update). Either way the run carries the canonical alias the
worker published, refusing a face the pack cannot open by name (loading,
never-bound and not-in-the-pack are named apart). The message container itself
is open: the layout policy (ruby, indent, word parts, link hotspots), the
`fontdefault` binding and the face stack (`rubyface` is stored, no draw path
reads it), the backlog model, the window caption/status bar surfaces, the IME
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

**Update 2026-12-08 (batch 2).** The flag/layout/caption half moved to
`Dispatched`: `alreadyread`/`writebacklog`/`backlog`/`hide`/`skip`/`automode`/
`rclick` store their engine cells (`TagFlags`), `prohibit`/`indent`/
`wordparts` store their parsed spec per container (`MessageLayoutSpec`),
`statusbar` is the native `ret 8` stub, and `caption data=` publishes the
title through the engine log (`SATD-artemis-window-caption`). What stays Open
here is the text-layer consumption of that state (backlog reader, message
draw, flag pumps) and the rows listed in Scope, including the two
message-text tags `print` (0x15ccb0) and `font` (0x15dca0) that the
constructor registers and the framework issues via `tag{...}`.

**Update 2026-12-09 (batch 3).** `font` (0x15dca0) moved to `Dispatched`: the
parsed property sheet is stored per message-container id
(`Machine::message_fonts`, `host_map::FONT_ATTRIBUTES`). The vocabulary is the
layer/text name table at `exe` file 0x3d6c08-0x3d6df2 plus the keys the
framework passes through from its own record (`system/init.lua:429-465`
`set_textfont` copies the whole `csv.font` entry and calls `e:tag(font)`; the
shipped `system/csv_windows.tbl` records carry `show`/`stack`/`ruby`/
`prohibit`/`indent` beside the established names). The real boot queues the
`adv` record at `top:9` item 311. What stays Open is everything the record
would feed: the face stack, glyph style, ruby/link layout and the draw path
itself; `print` remains the family's Open row and is now the real boot's next
stop (`game_start:20` item 491).

**Update 2026-12-10 (batch 4).** `print` (0x15ccb0), `ruby` (0x1618d0) and
`/ruby` (0x161a60) moved to `Dispatched`: the container accumulates
`MessageText` (plain runs and ruby blocks; nested `ruby` and an unmatched
`/ruby` are the native logged no-ops at 0x7de7d4/0x7de7fc), and every change
republishes a shared `TextRun` (`simple-horizontal-v1`, bounded by the same
`face`/`size`/`left`/`top`/`width`/`height`/`color`/`alpha` sheet `font` and
`lyprop` write). The layer tree is now keyed by the exact native `id` string
(`lyc`/`lyprop`/`lydel`/`lysave` resolve the same key; path ids get adapter
handles, integer ids keep their `atoi` bits), which the container ids
(`1.80.mw.adv`) require. What stays Open: the native fitting call (window
vtable `+0xc8`/`+0xd0`) and its one-line/overflow branches (messages
0x7de448/0x7de48c, including the `s.overflowed` write and the queued `@`/
`rp`), the ruby draw, the link/hotspot model, the backlog reader, the
default container record `[this+0x347c]` (a text tag without a face fails by
name), and `dialog`/`ime`/`fontdefault`//`font` stay Open; `glyph` left this
record (it is the pointer-glyph state, not a font cache — see
`SATD-artemis-pointer-glyph-tick`). Erratum:
the batch-3 row's `Machine::message_fonts` is the same record now kept on the
container node's property sheet.

**Closure evidence.** A message rendered through the shared text service with
ruby/indent comparing to the native frame, and the backlog read back.

**Update 2026-12-10 (game batch).** `rt` (0x15d3a0, 0x200 bytes) moved to
`Dispatched`: it is the message-text line break — the framework calls it
`改行` — with two retail sites, `system/adv/message.lua:166-168` (`rt2()` tags
`rt` with `omitblankline="1"`) and `system/adv/adv.lua:487-489` (print a line,
then break it). The body reads one literal, `omitblankline` (0x7de4c4),
compares its text with `"0"` (0x4aa770 against 0x7d7f1c) and negates the answer
(0x15d457) before calling `[engine+0x10]+0x5c` through vtable `+0xd4`; on the
immediate path (the dispatcher's second argument is zero, 0x15d4fb) it also
copies its own 0x40-byte tag (vtable 0x7d7148) into the current container's
command vector `[[engine+0x74]+4][[engine+0x3450]]`. The adapter appends the
break to the container's `MessageText` and republishes the `TextRun`; the
`omitblankline` boolean is kept on `Machine::omit_blank_line`. What stays Open
here: the **consumer** of that boolean. The native effect is a method on the
window view object, and the view's own fitting/draw path (`+0xc8`/`+0xd0`) is
the same Open item as the rest of this record, so the flag is named state with
no reader rather than a modelled suppression; the container's queued-command
vector is likewise not a queue the adapter runs (the break is applied at
dispatch, which is the same frame the native `e:tag` would drain it in).

**Update 2026-12-09 (game batch 2, face resolution).** The container record's
`face` is a **pack path**, not a `fontinit` binding name. `set_textfont`
(`system/init.lua:429-465`) copies the whole `csv.font` record, resolves its
symbolic face through the `init` table at `system/init.lua:443`
(`font.face = font.face and init[font.face] or 'ＭＳ ゴシック'`) and sends the
result with `e:tag(font)`; `system/csv_windows.tbl:29` is
`["font01"] = "font/VL-Gothic-Regular.ttf"`. The retail boot never calls
`fontinit` at all: `system_initialize` calls `font_init` (`init.lua:189`),
`system_starting` enqueues `jump … label="game_start"`
(`init.lua:285`), `system/first.iet:32-35` runs
`[calllua function="font_cache"][wt]`, and `system/adv/cache.lua:290-304`
(`base_fontcache`, "font本体を読み込んでおく") is what queues the boot's first
text: `chgmsg id="basefont.font01"`, `font face=init["font01"]`,
`print data="　"`, `/chgmsg`. The whole corpus has no `fontinit` tag in any
`.iet`/`.asb` and one Lua call, the attribute-less `e:tag{"fontinit"}` at
`system/ui/config.lua:230`. So the native `font` handler resolves a face path
itself; the engine-side mechanism is the font cache (image strings `font_cache`,
`loadFontCache`, `restoreFontCache`, `_font_cache/`, `index.dat`,
`ini.FontCacheSize`, `FONT_CACHE_SIZE`; RTTI `CFont`, `CFontProperty`,
`CRenderedFontFile`, `CSystemFont`), which is why
`e:restoreFontCache`/`fontdefault` are the two Open rows in this record.

The adapter now opens a face that is neither a binding nor a pending job from
the mounted pack and loads it through the shared `font_library` with the same
`FontLoadSpec`/poll machinery as `fontinit`, binding the path itself in
`Machine::fonts` to the canonical alias the worker published. Because
`FontLibrary::begin` is asynchronous, the draw leaves the container in
`Machine::deferred_text` (with the drawing tag) and the frame yields
`VmYield::WaitUntil(now)` — the same frame-boundary hold `var system="unixtime"`
uses — so `poll_fonts` + `retry_deferred_text` publish the `TextRun` on the
next frame with the canonical alias, and the stream cannot reach a `[stop]`
with the text unpublished. A repeated print while the job is pending reuses the
job (`PendingFont::face`); a face the pack cannot open fails by name with both
reasons (never bound, not in the pack). The literal path never reaches the
shared layer. Evidence: `artemis_container_face_from_the_pack_loads_without_fontinit`
(one `font_library.begin`, the run carries `__font/7/font/main.ttf`, the raw
path is absent) and `artemis_container_face_absent_from_the_pack_fails_by_name`;
the mutation that removes the pack open turns the first red. A read-only retail
probe (the installed pack mounted by offset, a synthetic font worker and
in-memory storage/log/image stubs) opens `font/VL-Gothic-Regular.ttf`
(27,462,932 B, the census size) exactly once, publishes the `basefont.font01`
warm-up text under the canonical alias, and carries the boot past the face to
the next unrelated stop (`splay` at `title_windows`, the audio-status seam).
The native fitting/draw branches, the `fontdefault` binding and the font-cache
container itself stay Open as above.

## SATD-artemis-pointer-glyph-tick

**Scope and current location.** `src/vm.rs` `Machine::glyphs`,
`GlyphRecord` and `record_glyph`; the `glyph` row of `src/host_map.rs`.

**Detail.** The handler (RVA 0x164000) reads seven literals — `layer`
(0x7de98c), `left` (0x7d8008), `top` (0x7d8010), `rplayer` (0x7de994),
`rpleft` (0x7de99c), `rptop` (0x7de9a4), `homing` (0x7de9ac) — and writes one
record in the map at `[engine+0x35dc]`, keyed by the current container
selection `[engine+0x3450]`: `layer` copies the name into the record and sets
its enabled byte, `homing` stores `value != "0"` (`[record+4]`, compared
against the literal `"0"` at 0x164952), and the position fields go through
`atoi` (0x6cbcef). A call without `layer` is the framework's `glyph_del` and
clears only that byte (`system/extend/adv_mw.lua:199-201`). The handler draws
nothing: the per-frame path that reads the record to place the pointer glyph
and its rollover target is not located (the record's `+0x38` sub-objects are
property curves). The adapter stores the record; no layer is moved and no
sprite is drawn.

**Remaining work.** Locate the frame tick that consumes `[engine+0x35dc]`,
establish the pointer-to-layer transform and the rollover (`rplayer`) homing
rule, and decide whether the shared retained layers can carry the glyph
without a cursor surface.

**Closure evidence.** A synthetic frame where the pointer moves and the glyph
layer follows, with the record's `left`/`top` matching the native path.

## SATD-artemis-window-caption

**Scope and current location.** `src/vm.rs` `set_caption` and
`Machine::caption`; the `caption` row (`src/host_map.rs`
`CAPTION_ATTRIBUTES`).

**Detail.** The native `caption` handler (RVA 0x159700) reads exactly one
literal, `data` (file 0x3d7d6c), and writes it as the OS window title:
`[engine+0x10]` → window object → vtable `+0x3c` (the HWND) →
`USER32!SetWindowTextW` (IAT slot 0x7023b4), with `[engine+0xa70]` selecting
the wide conversion helper (0x127970 vs 0x12fc30). `HostServices` publishes
no window-title surface, so the adapter publishes the exact text through the
canonical engine log (`window-caption: <text>`) and keeps the last value in
`Machine::caption`; an absent `data` clears the title. The five literals
`varname`/`textfield`/`textfieldsize`/`message`/`title` belong to `dialog`
(0x1590d0), not to this handler.

**Remaining work.** Add a host window-title capability (or accept the log
line as the permanent boundary) and route the title there without changing
the dispatcher.

**Closure evidence.** A titled run whose OS window title matches the script's
`data=` value, and an absent-`data` run whose title is cleared.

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

## SATD-artemis-reset-scope (resolved 2026-12-10)

**Scope and current location.** The `reset` row of `src/host_map.rs` is
`Route::Control`; `src/vm.rs`'s `reset` arm and
`Bindings::clear_transient_variables` carry the one call that has an adapter
substrate.

**Detail (the three calls, all identified).** Handler 0x15afe0 (0x50 bytes,
`ret 8`) reads no attribute and calls, in this order:

1. `[engine+0x74]` through `0x1cd3c0(0, 1, std::string{})` (0x15b00c..0x15b013;
   the empty string is the narrow literal at 0x32ecea assigned by 0x4a7f70).
   `[engine+0x74]` is the save manager; with an empty name and `arg2 == 1` the
   call takes the 0x1cd5df branch, which rebuilds the save-slot map at
   `[engine+0xaa0]` and never reaches the `onSave` slot
   `[engine+0x88]+0x39c8` (0x1cd42a). A discard, not a write.
2. `0x14dcb0(1)` (0x15b01c): builds the key `"ini.Boot"` (0x14dd01/0x14dd03)
   and reads the record through `0x527a80` — a boot-configuration reload.
3. `[engine+0x64]` vtable `+0x1c` with no argument (0x15b021..0x15b026). The
   cell is the **variable store**: the engine constructor writes a shared_ptr
   to a 0x50-byte object there (0x148c72; the object's constructor 0x13eca0
   installs vtable 0x7d6b74 at `+0`, a 1.0 float at `+0x10`, a tree at
   `+0x38` and a byte at `+0x4c`), and the native `var` handler reaches the
   same cell (0x17845e/0x17846a). Slot `+0x1c` is 0x13f880: it walks the
   records and erases every one whose key does not begin with `g.` (0x7d8304)
   or `s.` (0x7d8308), testing a `find`-at-position-0 (0x18c3d0, the
   `memchr`-based substring find at 0x6b4f70) and skipping the erase on a
   match. The two prefixes are the same classes the save writer splits on
   (`g.` global store, `s.` system store, `t.` temporary — adjacent literals
   at file 0x3d6f04, `write_save`'s record), so the call clears the temporary
   class and every unprefixed name.

**What the adapter does.** The third call is implemented: the arm calls
`Bindings::clear_transient_variables`, which keeps `g.*`/`s.*` and drops the
rest, and logs the count. The first two have no adapter substrate and are
named in the arm instead of fabricated: the save family is a deliberate
refusal (`SATD-artemis-native-save`), so there is no in-memory slot map to
discard, and `Boot` is read once from `system.ini` at `Machine::boot`, so a
re-read would answer the same bytes. Retail sites: `system/adv/func.lua:95`
(through `system/adv/system.lua:156`, the quick return to title) and
`system/first.iet:66` (the Android resume routine).

**Closure evidence.** `artemis_reset_drops_temporary_variables_and_keeps_the_
persistent_classes`: a script writes `g.keep`, `s.keep`, `t.drop` and an
unprefixed name, tags `reset`, and the store afterwards holds the two
persistent names (plus the seeded `s.engineversion`/`s.savedataversion`) and
neither of the others.

## SATD-artemis-input-keys

**Scope and current location.** `src/bindings.rs` (`isDown`/`isDownEdge`/
`isUpEdge`/`overrideKey` in `Host::call`, the `released`/`key_overrides`
state), `src/host_map.rs` `KEY_BINDINGS`/`key_button`, and the `wait`/`@`
branch of `src/vm.rs`. The still-open rows are `avoid`, `unison`, `uidel` and
`slider` (`rt` moved out with the message batch, `reset` with the tail batch).

**Detail.** The key state (`in.isDown` RVA 0x143680; bodies
0x1c4110/0x1c4190/0x1c4210 through input-object vtable +0x10/+0x14/+0x18) is
indexed by Win32 virtual-key codes: `system/csv_windows.tbl` `advkey.def` binds
exactly `1,2,8,13,17,18,27,32-40,112-121` to VK values, which fixes the code
space as VK. `KEY_BINDINGS` maps that set restricted to codes with a shared
`buttons` bit, plus the wheel codes `136`/`137` (the game's `HUP`/`HDW`); down
is `buttons_down`, down edge `buttons_pressed`, up edge the previous step's
down mask minus the current one. Codes without a shared bit — `124`/`125`, the
touch/flick codes `139,140,143,151-154` and the pad block `256-307` — answer
false and log; VK codes the title's scripts never pass (letters, `VK_TAB`) are
likewise unbound. `e:overrideKey` (body 0x1c4860) writes `(status & 0x3e) | 1`
state words for key codes `0..=0x13f` (bit 2 down, bit 3 down edge, bit 4 up
edge), one key or the whole range; a word whose bit 2 is clear suppresses the
shared input of that key. The words last for the step that wrote them: only
the writer and the constructor's clear are visible in `.text` (the input-poll
rewrite of `[engine+0x1f58]` was not isolated), so `Bindings::advance` clears
them — a recorded boundary, not an established native lifetime. `@`/`wait`
enter status 1 through the status writer and fire the click-wait events (see
`SATD-artemis-event-callbacks`).

**Remaining work.** Establish the `avoid`/`unison` input-wait grammar and the
UI widget modes; isolate the native input-poll writer to replace the per-step
override lifetime; add a shared multi-touch/flick source for the synthesised
codes. The text-entry path stays unmodelled on purpose: the `ime` row
(`SATD-artemis-message-text`) has zero corpus calls, and the title's
`click2:141` stop is `VmYield::WaitForInput` from the `@` handler (0x15c320) —
a pointer click wait, not a text box — so there is no retail input box to
route into a `TextRun`. Batch 2 moved
`keyconfig` (role→key map `[engine+0x40]`), `mouse` (`left`/`top` warp
through `HostServices::warp_pointer`, `hide`/`autohide` as adapter state) and
`rclick` (`allow`/`file` cells) to `Dispatched`; the input pump and rclick
menu consumers of those cells stay unmodelled, which is recorded on the rows.

**Update 2026-12-10 (param.key delivery).** `param.key` reaches a
`setonpush` handler: the pump hands the stored tag sheet back to the
dispatcher, whose `calllua` body passes the map as the call table
(`0x158080`), so `setonpush_calllua`'s `tonumber(param.key)`
(`system/adv/keyconfig.lua:85`) sees the registered code. The handler's own
`e:isDown`/`isDownEdge` reads see the surrogate press on the code the record
names: `TAB` (VK 9, unbound) presses VK_F7 (118), `isDown(118)` and
`isDownEdge(118)` answer true, and `isDown(9)` stays false; `SHIFT` presses
VK_F8 (119) the same way. Retail evidence: the ADV opens `scr.uifunc = "save"`
on TAB and `"load"` on SHIFT (`advkey.def` rows 118/119,
`system/adv/adv.lua:159-161`). Tests:
`artemis_param_key_reaches_the_handler_with_the_surrogate_state`,
`artemis_param_key_unregistered_press_delivers_no_key`,
`artemis_param_key_presses_the_save_action_on_the_retail_adv`.

**Closure evidence.** A key-by-key table with an input frame driving each
mapped code (ENTER is exercised by
`artemis_key_queries_read_the_shared_input_frame`), the wait grammars
exercised, and an override observed over consecutive native frames.

## SATD-artemis-script-status

**Scope and current location.** `Host::call` in `src/bindings.rs` and the
machine seam in `src/vm.rs`; rows `e:getScriptStatus`, `e:setScriptStatus`,
`e:getScriptWaitReason`, `e:setScriptStack`, `e:getScriptStack`, `e:debugSkip`
(handled), `e:convertEncoding` and `e:getScriptBlock` (Open), and
`e:setEventFilter`/`e:setLogFilter` (registration only).

**Detail.** The status pair is the two cells `[engine+0xb60]`/`[engine+0xb64]`
(bodies 0x1c1700/0x1c17e0); a transition into or out of 1 fires the click-wait
events through the status writer 0x1558a0, and the `stop`/`exit` handlers
write 3/14. `e:getScriptWaitReason` (0x1c1830) builds the five-field table
(`time`, `textTween`, `textClearTween`, `sound`, `video`); the adapter's waits
engage the clock deadline (see `SATD-artemis-wait-predicates`), but the
machine does not publish its wait state into `Bindings` yet, so the honest
answer stays an empty table.
`e:getScriptStack` (0x1c1b20) reports one `{index, file, reservedCommands}`
table per machine frame bottom-up; `reservedCommands` is empty because the
adapter keeps no per-frame reserved-command queue. `e:setScriptStack`
(0x5c23d0) applies the last entry's `index` when its `file` names the running
frame and refuses a different file by name (the native body only records the
cells at `+0xab0`/`+0xac8`). `e:debugSkip` (0x1bea40) fast-forwards the
running frame to `index`/`label` and fires the one-shot `onDebugSkipOut`; the
native skip executes commands in skip mode, this adapter does not dispatch
them. `e:setEventFilter`/`e:setLogFilter` (bodies 0x1c1680/0x1c16c0) require a
function and store it on `CLua+0x2c`/`+0x34`; the native dispatchers that
consume the slots are not modelled.

**Remaining work.** `e:getScriptBlock` (body 0x5c2830) returns
`{command, line, parameter}` from the engine block map at `+0xa74` by
file+index; the adapter item stream keeps no native command ordinal map, so
the row stays Open. `e:convertEncoding` needs the shipped charset conversion
matrix. The filter consumers need the native event/log dispatch sites, and the
wait-reason fields need the tween/sound/video waits before they can be driven.

**Closure evidence.** A block read back byte-comparable for a file+index pair,
a conversion round trip from the shipped tables, a cited filter dispatch site
(or an observed invocation), and each wait reason observed from its wait path.

## SATD-artemis-wait-predicates

**Scope and current location.** `src/vm.rs` `Machine::begin_wait`, the
`ClockWait` state and the `step` resume seam; the `wait` row in
`src/host_map.rs` (`WAIT_HANDLER`, `WAIT_ATTRIBUTES`); the `[@]` click wait
remains the sibling handler 0x15c320's contract.

**Detail.** The `wait` handler (RVA 0x15c480) reads exactly five attribute
literals — `input` (0x7de428), `se` (0x7de430), `time` (0x7de434), `video`
(0x7d8a44) and `scenario` (0x7de43c) — and engages one engine cell: the
deadline pair `[engine+0xacc]`/`[engine+0xad0]` (`time` branch, deadline =
`atoi(time) + clock()` at 0x61d140), the SE pair `[engine+0xad3]`/`[engine+0xad4]`
plus baseline `[engine+0xaec]`, the video pair `[engine+0xaf0]`/`[engine+0xaf4]`,
or the tween cells `[engine+0xad1]` (`scenario=1`, `textTween`) and
`[engine+0xad2]` (`scenario=2`, `textClearTween`). The tail writes the script
status through 0x1558a0: `1` when `input=1` (the click-wait status), else
`4`. The per-frame tick (0x1507d4) clears the status once the predicate holds
(deadline strictly past, SE play state 0, tween check false, video check
false), and `e:getScriptWaitReason` reports the cells under
`time`/`textTween`/`textClearTween`/`sound`/`video`. `eq` is not a native
field: the framework's `tag()` routes `p.eq` to `e:enqueueTag`
(`system/adv/func.lua:4-9`), so the adapter accepts the key and it changes
nothing at the handler. The adapter keeps the deadline and resumes at the
host clock (`VmYield::WaitUntil`); the `@` click wait is unchanged.

**Update 2026-12-10 (batch 4).** Moved the `wait` tag family to Dispatched:
the clock wait (deadline + status 1/4), `video` and `scenario=1/2` engage
their cells with a dispatch-moment deadline and complete at the first tick
because their substrates are Open here (the `video` tag is Unsupported, the
message text draws statically with no tween path). The real boot passes the
framework's `eqwait()` queue (`game_start:20`) and advances to the `if` tag
(`game_start:25`, `estimate=`).

**Remaining work.** (1) The `se` wait needs the engine SE table
`[engine+0x3968]` keyed by the `seplay` id; the adapter's play path records
neither `id` nor a playing set, so `wait se=` fails by name and the
registered-SE branch (flag + name + baseline count, completion when the play
state reaches 0) is not implemented. (2) The `input=2` branch gates on engine
bytes `[engine+0x24..0x26]` and the debug-skip cell `[engine+0x33d0]`; the
adapter keeps neither cell. The same gate is reached from the `trans` handler's
`input="2"` tail (0x1434f0 at 0x173278), so that value is refused there too.
(3) The deadline branch of the tick prolongs the
wait while a pending voice (`[engine+0x3424]`..`[engine+0x3428]`) still
plays, but only when `[engine+0x1b]` is set; that gate is not established, so
the prolongation is not claimed. (4) `scenario=1` also calls the window
vtable `+0xe4` (the message-window side of the branch), which has no shared
mapping; the cell engage is modelled, the call is not. (5) The tick expires
strictly after the deadline; the adapter's `WaitUntil` resumes at it, so a
same-millisecond frame difference is a recorded boundary, not modelled.

**Closure evidence.** A wait run whose `getScriptWaitReason` table carries the
engaged field and whose status transitions match 0x1558a0, plus the SE wait
observed against a recorded `seplay` id.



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
(`setonclick` … `delondirchg`, 40 names) and `lyevent` in `src/host_map.rs`;
`src/vm.rs` `CallbackRecord`/`LayerEvent` and `Machine::register_layer_event`;
and the two `e:setEventHandler` trigger faces that stay stored but unwired:
Load and InputEvent (`src/vm.rs`, `bindings::EventSlot`).

**Detail.** The `e:setEventHandler` registration face (body 0x1c2f20) is
closed: the eight table keys write seven engine string slots
(`[CLua+0x20]+0x3970`..`+0x3a00`, `onClickWait`/`onClickWaitIn` sharing
`+0x3988`), a registration calls nothing, and every face fires one-shot (the
slot clears after the handler returns). Four trigger faces are wired to their
native seams: `onEnterFrame` at the step seam (0x14f68c), `onClickWaitIn`/
`onClickWaitOut` on the click-wait status transitions through the writer
0x1558a0 (0x15c3eb/0x1559b9 and 0x155927), `onSave` with `{file=…}` before
the save containers are written (0x1cd42a) and `onDebugSkipOut` after the
fast-forward (0x150f00). `onLoad` stays stored but unwired because the
adapter's `load` handler is a deliberate refusal (SATD-artemis-native-save);
`onInputEvent` has no trigger site anywhere in `.text` ❓ — only registration,
the property-id 0x54 serialization and teardown read the slot. The 40
`seton*`/`delon*` pairs are `Dispatched` since batch 2: one set handler
(0x1708b0) serves all 21 events and dispatches on the tag name, one del
handler (0x171b00) removes by selector, and the record stores `file`/`label`
plus the selector (`key`/`id`/`button`) and the `penetration`/`keyrepeat`
flags (`src/vm.rs` `CallbackRecord`). The framework's `handler`/`function`/
`adv`/`ui`/`btn` keys are carried because the native bodies never look them
up (they belong to the Lua `setonpush_calllua` dispatcher). The pump is
modelled for the two families this copy drives: a layer hit sends the
`lyevent` record (`Machine::fire_layer_event`) and a pressed key code sends
its `setonpush` record with the whole registered sheet as the handler's table
argument (`Machine::fire_key_push`). Measured 2026-12-10: a surrogate press of
TAB (VK_F7 surrogate, `host_map::SURROGATE_KEYS`) fires the 118 record with
`param.key` = the registered selector `"118"`, and the handler's own
`e:isDown(118)`/`e:isDownEdge(118)` read true while `e:isDown(9)` (VK_TAB)
reads false; the retail ADV then opens `scr.uifunc = "save"`
(`artemis_param_key_reaches_the_handler_with_the_surrogate_state`,
`artemis_param_key_presses_the_save_action_on_the_retail_adv`). The other
event seams stay unmodelled.

The layer form is `lyevent` (handler RVA 0x16a460, registered at 0x14ad41 for
the name at RVA 0x3d8690), `Dispatched` since batch 8. Its body pushes four
attribute names — `id` 0x3de38c, `type` 0x3de37c, `mode` 0x3de2b0, `penetration`
0x3deb88 — and copies the whole 0x40-byte tag (`0x16aa71`, `0x5510c0`) before
publishing the event on the layer object's vtable `+0x80` (0x16a9b7), so the
Lua handler name (`function`, written by the wrapper in bracket form because
`function` is a keyword, `system/adv/keyconfig.lua:452`) and the framework's
`name`/`key`/`no` ride along in the record. `mode` has four values in the body
— `init` 0x3de518, `reset` 0x3d8538, `enable` 0x3deb94, `disable` 0x3deb9c —
and only `init` stores a `LayerEvent`; the other three (the `btnstat` state
switch, `system/ui/button.lua:639-646`) fail by name. The wrapper's own
`click`/`over`/`out`/`dragin`/`drag`/`dragout` keys reach the tag because it
hands on `tcopy(param)` (`system/adv/func.lua:211-217`); they are transport and
are accepted, unread.

**Remaining work.** Wire `onLoad` when the native `load` path lands; either
find an `onInputEvent` trigger or keep the key documented as stored but dead;
establish the per-event firing seams and dispatch order for the 40
`seton*`/`delon*` records — the `setonpush` face is modelled (pump below), the
other twenty are stored only; establish the `lyevent` pump's native walk (the
hit test that walks the layer tree and hands the stored tag to `0x154e70`) and
the `reset`/`enable`/`disable` state switches.

**Pump model (batch 9).** `Machine::pump_input` fires two faces: layer events
and key pushes. The pointer has one hit test (`Machine::hit_test`): a
registered layer contributes its sheet's `clip` extent at the origin its own or
nearest ancestor's `left`/`top` states, because `csvbtn3` places a button by
tagging the parent (`500.bt.2 left=339 top=628`, `system/ui/button.lua:63`)
while the image child carries only `clip` (`csv_android.tbl:586`); the topmost
candidate wins by `z` and then by id, since the native sibling order is open
below. A hover change fires `rollout` then `rollover`, a press fires `click`,
and the same step's key press fires the `setonpush` record through
`host_map::KEY_BINDINGS`. The layer event precedes the key push because the
framework encodes that order: `btn_clickex` stores `flg.btnclick`
(`system/ui/button.lua:159-172`) and `setonpush_calllua` refuses a click key
without it (`system/adv/keyconfig.lua:147-151`). The dispatched call is the
`calllua` body (`0x158080`): one field, `function`, and the tag table as the
argument. Not modelled: the native tree walk (clip/`dragarea` shapes,
penetration, sibling order), pointer coordinates on the tag, the drag family,
`keyrepeat`, and the twenty non-push `seton*` faces.

**Pump drain (batch 12).** A native `e:tag` dispatches inside the Lua call
(`0x1c0691` → `0x154e70`), so the tags a pumped handler queues are already
applied when the frame ends. `Machine::step` therefore runs
`Machine::run_pump_tags` right after `pump_input`: it takes only the entries
the pump added (`bindings::take_queued_from(pending)`, arrival index as the
split) and dispatches them until the pump's work is empty, leaving a queue a
`[stop]` inherited untouched (status 3 keeps it, §10.1 of
`docs/validation/artemis-title-interaction.md`). Without the drain a machine
parked at `[stop]` has no next stream item and the retail title's whole
reaction — `btn_over`'s `lyprop`, `btn_click`'s `call_lua` — never runs. The
hit test also skips a layer whose own or inherited `visible` is `"0"`
(`Machine::layer_hidden`, see `SATD-artemis-layer-path`). Both are pump-model
choices, not recovered native code: the native tree walk above stays open.

**Closure evidence.** Each registered event fired from its real seam and
observed by the registering script (the click-wait, save and debug-skip cases
are exercised by `artemis_click_wait_fires_the_registered_events`,
`artemis_save_fires_the_registered_on_save` and
`artemis_debug_skip_fast_forwards_and_fires_out`); for `onInputEvent`, a cited
trigger site or a recorded negative.

## SATD-artemis-tween-easing

**Scope and current location.** `src/vm.rs` `Tween`/`TweenEase`/`begin_tween`;
rows `lytween`, `lytweendel`.

**Detail.** The handler (RVA 0x16c600, registered at 0x14aed9 with
`mov edx, 0x56c600`) reads one attribute name per field: `id` 0x7de38c,
`param` 0x7de290, `from` 0x7debd0, `to` 0x7dea64, `time` 0x7de434, `msec`
0x7de780, `delay` 0x7de778 and `ease` 0x7de594, plus the completion and
looping fields `handler` 0x3de208, `file` 0x3d8a68, `label` 0x7de200,
`delete` 0x3debd8, `loop` 0x3d8a60, `loopdelay` 0x3debf0, `repeat` 0x3debe0,
`yoyo` 0x3debe8 and `sync` 0x3debfc. `param` selects one of six properties —
`alpha` 0x7d8060, `left` 0x7d8008, `top` 0x7d8010, `xscale` 0x7d8110,
`yscale` 0x7d8118, `rotate` 0x7d8068 — and the completion synthesises a
`lyprop` with the end value (literal at 0x16e969), which is why an animation
publishes through `apply_layer_properties` instead of a private write.
Batch 9 models `id`/`param`/`from`/`to`/`time`/`msec`/`delay`/`ease` plus the
framework's `sys`/`event` transport and publishes through the `lyprop` sheet;
the ten loop/callback fields fail by name.

**Remaining work.** The thirty curve names sit at 0x3de59c..0x3de76c
(`easein_quad` … `easeinout_bounce`) behind an index the body compares one by
one; only the unshaped curve and `easeout_quad` are modelled, and
`easeout_quad` is written as the standard `1-(1-t)^2` because its formula was
not byte-compared — no reference frame exists to settle it. Also open: the
loop family (`loop`/`repeat`/`yoyo`/`loopdelay`), `sync`, and the completion
callback (`handler` with `file`/`label`) and `delete`.

**Closure evidence.** A tick-by-tick value table for each of the thirty curves
read out of the handler's own arithmetic, plus a loop/repeat example whose
frames match the native timeline.

## SATD-artemis-script-stop-resume

**Scope and current location.** `src/vm.rs` the `jump` arm of `run_native`;
rows `jump`, `stop`.

**Detail.** `stop` (0x157690) writes status 3 at 0x157726 and never clears it,
and the status-3 tick path (`0x14fc16` → `0x14fc2c`/`0x14fc4b`) only updates
the window list, so the stream stays parked while the frame services and input
keep running. The writer that returns `[engine+0xb60]` to 0 after a click was
not located: the status writer 0x1558a0 has seven call sites (0x14fc3e for a
clock wait, 0x1506bd/0x15085e/0x1509dc for the transitions, 0x150ef6 for
`exit`, 0x15cc46 inside the `@` click wait, 0x16e7d9 in the tween body) and
none of them is an input pump, while the framework's own `game_run()`
(`system/adv/func.lua:87`) has no caller in the shipped scripts. Batch 9
therefore resumes on the cursor move a jump performs
(`docs/validation/artemis-title-interaction.md` §9 ❓1, §10.5): a `jump` that
arrives while the stream is halted clears the halt and writes status 0.

**Update 2026-12-10 (the title's config return): closed.** The `[return]` a
`fn.pop` queues when its Lua stack empties (`system/adv/system.lua:469-473`)
had no frame to restore after `open_ui`'s cross-file `jump`: `jump` seeks
through `0x144a30` (container/label resolution only), while the sole frame
`push_back` (`0x17eb20`) is called from the `call` helper `0x144ba0`
(`0x157d1f`) and `0x1cf561` — so a jump never pushes, and the adapter modelled
the jump as a pop-and-push that left one frame. The retail title returns to
itself after the config screen, so a frame survives the jump: `0x1cf561` is the
dispatcher's push for a command the Lua side issued, which is why
`tags.reset2` can pop `#getScriptStack() - 1` frames with `[return]` to get back
to `first.iet` `*top` (`system/ui/title.lua:313-357`) and `releaseStack` reads
the frame below the top's `reservedCommands[…]{"parameter"}{"handler"}`
(`system/adv/func.lua:412-422`). The jump arm now re-targets the running frame
for a stream `[jump]` (0x144a30) and runs a queue-dispatched jump to another
container in a reserved frame on top of it, so `fn.pop`'s `[return]` pops that
frame and the title's own stream resumes. Evidence:
`docs/validation/artemis-title-interaction.md` §20, and the gated
`artemis_conf_round_trip_returns_to_the_title`.

**Remaining work.** Locate the native resume writer — the input pump that
delivers a registered handler is the remaining candidate — and replace this
model with its cell write and its ordering against the handler call. The
reserved-command tables of a frame are still not modelled
(`docs/native-api/artemis.md`, `getScriptStack`), so `releaseStack` reads an
empty list and releases nothing.

**Closure evidence.** A call-site or cell-write trace showing status leaving 3,
plus a boot whose click continues the stream without the jump-driven resume.
The frame half is closed by the gated round trip above; the status cell remains
this row's open part.

## SATD-artemis-explicit-unsupported

**Scope and current location.** Rows marked `Unsupported` in `src/host_map.rs`.

**Detail.** `video`, `setonvideofinish`, `delonvideofinish` need a shared
decoder frame path; `lyshader` needs a shared D3DX9 shader profile; `httpget`,
`httppost`, `e:setHttpResponse` are network requests; `openbrowser`,
`e:callShellExecute` would start an external process; `purchase`, `trophy` are
storefront platform services; `scein`/`sceout` are PS Vita SCE APIs; `vibrate`
is a device effect outside the host contract; `e:initNis` is middleware;
`e:writeClipboard` writes host state the service contract does not own;
`e:callOeAPI` is a platform API. Every one fails visibly and opens no socket
and no process. `exec` left this record in batch 2: its handler (0x166870)
never starts a process — it toggles `automode`/`skip` and refuses the window
commands by name, which is a dispatcher contract, not a platform refusal.

**Remaining work.** Each needs a shared capability and an ADR before the route
can change; the network/process refusals are policy, not a gap.

**Closure evidence.** A shared capability with a scoped contract, exercised
through the adapter, for every row except the policy refusals.

## SATD-artemis-native-save

**Scope and current location.** Rows `save`, `load`; adapter
`export_original_save`/`import_original_save` (default `Unsupported`).
`autosave` left this record in batch 2: its handler (0x15a5d0) is the
mode-flag setter for `[engine+0xbb4]` (`allow=0/1/2`), not a save operation.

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
false: `pluto` is a static C module of `launcher.exe` (module table VA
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

## SATD-artemis-lua-or-assignment

**Scope and current location.** The shared Lua 5.1 source compiler in
`crysirror-lua` `src/compile.rs`: the `Expr::Bin("and" | "or")` arm of
`to_reg` (the `TEST`/jump pair evaluated into the destination register) and the
single-local-target fast path of `assign` (`Var::Local(l) => to_reg(rhs, l)`),
outside this domain's write scope. The blocked retail site is
`system/extend/image_sys.lua:38` (`time = init[time] or time`) reached from
`system/init.lua:349` (`trans{ fade=1000, sys=true }`) inside `brand_logo`; the
idiom `t = <lookup> or t` recurs throughout the framework's transition and
image paths.

**Detail.** Stock Lua 5.1 compiles an assignment's right side into a free
register and stores it with `MOVE` (`lparser.c` `restassign`), so when the
destination local is also an operand — `t = init[t] or t` — the fallback `t`
still reads the pre-assignment value. The shared compiler instead evaluates
the right side straight into the destination local's register; for `or`, the
first operand's `GETTABLE` writes its result over `t`, and the fallback
operand's `Name(t)` then resolves to that same (already nil) register and
emits no `MOVE`. The fallback is lost whenever the lookup misses.

Evidence (2026-12-12, gated real boot against the installed pack). The first
`brand_logo` statement is `trans{ fade=1000, sys=true }`; a live probe in the
same VM reports `p.time=nil`, `p.fade="1000"`, `init["bg_fade"]=1000`,
`init["1000"]=nil`, and the failing call chain from a `debug.traceback()` at
the nil argument: `system/init.lua:349` → `system/extend/image_sys.lua:41`
(`checkDashTime`) → `system/extend/image_bg.lua:57` (`r > 0` comparing with
nil). Isolated chunks through the same VM score `1000, 2, nil, 1000, nil` for
`init[q] or q`, `local z = 1 z = 2`, the `trans` else-branch shape, the bare
`p.time or p.fade or "bg_fade"` chain, and `t = init[t] or t` — only the
destination-alias assignment breaks, which places the defect in the compiler,
not in a host binding: the host answers `init["bg_fade"]=1000` from the retail
`system/csv_windows.tbl` and the tag attributes hand `fade="1000"` unchanged.

**Remaining work.** Fix the shared compiler: either add
`Expr::Bin("and" | "or")` to the temporary-register detour already used for
`Call`/`Method`/`Table`/`Paren` in `assign`'s single-local-target path, or make
`to_reg` route the `or`/`and` fallback through a temp when the destination
register is an operand register. Add shared-crate tests for `t = t[k] or t`,
the `and` twin and a multi-statement branch line. This record was opened in
the `brand_logo` batch, which is scoped to the Artemis crate; no shared bytes
are changed here, so the retail boot keeps failing by name at
`image_bg.lua:57` instead of being worked around in the game Lua.

**Closure evidence.** `tests/vm.rs::artemis_lua_or_assignment_keeps_the_local`
passes without its `#[ignore]` (both the direct and the `trans`-branch shape
answer `"1000"`), and the gated
`test_real_boot_passes_artemis_open_batch` reports a stop after `brand_logo`
rather than `image_bg.lua:57`.

**Closed 2026-12-08 (shared commit `dbe87a37`).** The single-local-target
detour in `crysirror-lua` `assign` now covers `Expr::Bin("and" | "or", ..)`, so
the right side is evaluated into a temporary and the destination is written
with a `MOVE` afterwards — the `lparser.c` `restassign`/`luaK_storevar` order
the stock semantics rest on. `crysirror-lua` `tests/assignment.rs` gates it
(lookup miss and the `and`/truthy twin, literal `nil`/`false` left operands,
`or`/`and` chains and mixes, global and multi-target non-regression, short
circuit), and the `tests/vm.rs` anchor runs green without its `#[ignore]`. The shared
fix is a capability of its own and landed as its own commit, separate from this
adapter's record.

## SATD-artemis-screen-transition

**Scope and current location.** `src/vm.rs` `Machine::begin_transition`, the
`Transition`/`TransitionKind` record and the `trans` row in `src/host_map.rs`
(`TRANS_HANDLER`, `TRANS_ATTRIBUTES`).

**Detail.** The native handler (RVA 0x172830) does two things the adapter splits:
it writes the request's script status and it builds a 0x90-byte transition object
that it stores at `[engine+0x3604]` and registers with the transition list
(0x17fad0) — the fade form carries `atoi(time)` (0x172a5e) and the rule form
carries the resolved rule sheet and `vague`. The per-frame tick advances that
object and the renderer composites the alpha ramp or the rule mask over the
presented frame. Only the instant form arms the clock cell `[engine+0xacc]`
(0x17295c); the timed forms arm no deadline, so the script does not wait for the
fade natively — the retail framework queues its own `wait` for the visible
duration (`system/extend/image_sys.lua:90`). The workspace has no shared
transition surface: `HostServices` publishes retained visuals and frames, not a
cross-fade between two presented states, and the rule-mask path needs a shared
image-mask composite. The adapter therefore records the request and writes the same
status (4 for the instant form, 2 for the timed forms); since batch 7 it also
follows the cell: only the instant form arms the zero-length deadline and
yields, the timed forms return to the stream with no VM wait, as the handler
does (the framework's queued `eqwait` at `system/extend/image_sys.lua:90`
carries the visible duration). It draws no transition; the layer switch happens
at the dispatch frame instead of after `time` milliseconds.

**Remaining work.** Add the shared transition capability (an alpha fade between
the current and next composed frame, plus a rule-sheet mask composite), then
have `begin_transition` submit it and drive its completion from the transition
object. The pacing yield is gone (batch 7): the timed forms already follow the
native no-wait shape, so what remains is the composite itself.

**Closure evidence.** A retail `brand_logo` where the background switch is
visually late by `time`, and a rule transition whose mask is loaded from the
named sheet, both observed through the host's composed frames.

## SATD-artemis-audio-record

**Scope and current location (batch 11).** `src/vm.rs` `play_audio` and
`pan_audio`, and the audio rows of `src/host_map.rs`. Resolved in this batch:
`splay` (`Route::Audio`, native vocabulary `["file", "loop", "gain", "pan",
"buffer", "time"]`) and `span` (`Route::Audio`, `AudioRequest::SetPan`).
Still open here: `sfadein`/`sfadeout`/`sxfade`/`sfade`/`sefadein`/`sefadeout`/
`sefade`/`sepan` (`Route::Open("fade curve and fade-record semantics not
established")`), `splay`'s `buffer`, and `seplay`/`voice`'s `id`/`skippable`.
Batch 12 added the stop records to this scope: `sstop` (`Route::Audio`,
vocabulary `["time"]`, handler 0x174320), `sestop` (`["id", "time"]`, handler
0x175fb0) and `/voice` (empty vocabulary, handler 0x176ec0).

**Detail (corrected).** The native `splay` handler is RVA 0x173bd0 (registered
by `push 0x7d89c0` at 0x14c370 and `mov edx, 0x573bd0` at 0x14c39a). It reads
`loop` (0x7d8a60), `buffer` (0x7d5470), `file` (0x7d8a68), `gain` (0x7ded60),
`pan` (0x7ded68) and `time` (0x7de434), plus the Shift-JIS "file not found or
unsupported" message at VA 0x7dea24. It reads no `vol`. An earlier revision of
this record said `time` was unread; the body reads it at 0x17416f
(`atoi` 0x6cbcef) and passes it to the play call 0x6146c0 as the fade, so that
claim is withdrawn.

`loop` is a text compare with `"0"` (0x4aa770 against 0x7d7f1c): absent loops,
only the exact text `"0"` clears it. `gain` and `pan` are installed through
0x53d080 / 0x53d210 only when present, so an absent key keeps the loader
default (unity / centre). `time` is milliseconds. `buffer` is an integer handed
to the loader 0x614230 as its third argument; the loader's use of it is not
isolated — the earlier "load without playing" reading was a guess and is
withdrawn.

The retail record is `e:tag{"splay", file=(':bgm/'..file..game.soundext),
time=(time), loop=(loop), gain=(gain)}` followed by
`e:tag{"span", pan=(pan), time=(ptime)}` (`system/media/bgm.lua:38-39`).
`gain` is `sound_gain(p.vol or 100)` (`system/media/sound.lua:125-133`): the
input is a 0..100 step count and the answer is 0..1000 per-mille with
1000 = unity. `pan` is `sound_pan` (`...:99-122`): -1000..1000 with 0 centered;
the string forms `c`/`l`/`r`/`l<n>`/`r<n>` are folded to numbers by that Lua
function before the tag is issued. `span`'s handler (RVA 0x174f30) reads `pan`
with no presence test, so an absent key would be `atoi("") = 0`, hard left.

**Remaining work.**

- `sfade`/`sfadein`/`sfadeout`/`sxfade`/`sefade*`: the record (`gain` per-mille,
  `time` ms, `id` for the SE forms) is shared with `splay`, but the handlers'
  fade curves and their transport form are not isolated; the rows stay Open
  with the corrected reason. `sfadein` (0x174490) carries the same six fields
  as `splay`.
- `sepan` (0x174fd0 family is `span`; the SE pan row is its own handler) needs
  an id-keyed SE registry before it can target a voice; the shared pan targets
  a channel.
- `splay`'s `buffer` needs a shared loader counterpart (streaming/preload
  budget) before it can be mapped; today it is accepted and logged.
- `seplay`/`voice`'s `id` and `skippable` need an id-keyed SE registry and a
  skip-time gate. They are native fields (handler 0x175280 reads `id` at
  0x7de38c and `skippable` at 0x7ded6c), so they are accepted and recorded
  instead of refused: every framework SE writes both
  (`system/media/sound.lua:91`), and `btn_over`'s `se_active()`
  (`system/ui/button.lua:203`) sends `id="901"` on every rollover, so a
  refusal turns each hover into a hard error (measured: with the strict list
  the gated title stops at `title1_next2` item 790 `attribute id="901" is
  outside the accepted vocabulary`).
- `sestop`'s `id` is the same gap: the native body resolves it in two SE
  registries (`[engine+0x3968]` via 0x52bd10, `[[engine+0x74]+0x3c]` via
  0x57e250) and stops that one voice; the shared mixer stops its single SFX
  channel and records the id. `sstop`/`sestop`'s `time` is mapped (`fade_ms`).

**Closure evidence (partial, batch 11).** The retail `splay`/`span` pair from
`bgm_play` is accepted with the per-mille conversion
(`gain/1000` → `AudioParameters.gain`, `(pan+1000)/2000` →
`AudioParameters.pan`, `time` → `fade_ms`, deferred pan → `SetPan`), pinned by
`tests/vm.rs` `test_vm_splay_record_maps_gain_pan_loop_and_fade`,
`test_vm_splay_record_defaults_to_unity_centre_loop_and_no_fade`,
`test_vm_span_defers_pan_until_the_splay_voice_is_live` and
`test_vm_sound_records_refuse_foreign_and_out_of_range_fields`. The gated boot
moved from `title_windows:36` (splay vocabulary refusal) to
`title1_next2:90:halted`. The audible half (a `gain="500"` source at half
amplitude, a `span pan="l100"` moving the voice left) still needs a listening
check against the shared output.

## SATD-artemis-tag-boolean-attribute

**Scope and current location.** `src/bindings.rs` `attr_value`, the queued-tag
attribute conversion (`e:tag`/`e:enqueueTag`).

**Detail.** The framework's `tag()` helper passes the table through unchanged
(`system/adv/func.lua:4-9`), so the retail `trans_clear` enqueue carries
`sys=(p.sys)` and `eq=true` (`system/extend/image_sys.lua:91`). The native
conversion (0x1c0760, walked from the `enqueueTag` body 0x1c06c0) does not abort
the table walk on a non-string value: a non-string leaves the string branch at
0x1c0c7c and the walk resumes at 0x1c115b. Only a successful full conversion
reaches the queue push (0x17ef40); a failed one logs「tagの引数が不正です」
(0x7e1b98) and drops the request. What the queue entry then holds for a boolean
is not isolated — the region writes a `std::string` pair whose value source was
not traced.

**Remaining work.** Isolate the stored value (dropped, stringified, or a typed
variant) and match it here. The adapter writes the Lua text form (`"true"`/
`"false"`): it is the value's only script form and keeps the truthiness the
consuming Lua sees, while recording no value (`None`) was rejected because it
would make `trans_clear`'s `p.sys` falsy and change the boot's own control flow.

**Closure evidence.** A native trace of the queue entry produced by an
`e:enqueueTag{"calllua", sys=true, eq=true}` call, with the recorded bytes.

**Update 2026-12-08 (batch 8).** Closed by a negative on the reader side
instead of the trace. `eq` as a *tag attribute* has no native reader: the only
`eq` string any code compares against is RVA 0x314e30, and it sits in the
comparison-operator block `le`/`ne`/`lt`/`ge`/`eq`/`gt`
(0x314e24..0x314e34) consumed at 0x3547f..0x35493 as an operator code — a
different semantic unit, not a tag field. No handler pushes the attribute name:
the push-immediate scan over the three standalone `eq` strings finds none, and
the handlers of the tags that carry it (`lyc`, `lyprop`, `calllua`) hold no
such literal. The value is consumed only by the Lua helper
`system/adv/func.lua:5` (`if p.eq then e:enqueueTag(p)`), which runs before the
conversion; every extracted retail site derives it as `p.eq = p.eq or eq`
(`system/adv/func.lua:452`, `syswait`'s `v.eq = true` at `:460-462`), so the
extracted corpus only ever sends `true` or leaves the key out.
The stored text therefore has no observable consumer, and the adapter keeps the
Lua text form for the one reader that could exist (a Lua handler receiving the
tag map as its `p` argument, `0x5bc7a0`/`0x5bba50`): the text keeps the
truthiness `sys=true` needs. Reopens if a native body or a retail `tags.*`
handler is found reading the field.

**Update 2026-12-08 (batch 9).** The remaining-work paragraph above is
withdrawn: "isolate the stored value and match it here" was written before the
reader-side negative and is no longer work. Two texts still carried the
pre-negative claim and now carry this one — `src/bindings.rs`'s `attr_value`
doc said the bytes "are not isolated", and `tests/bindings.rs`'s
`test_bindings_tag_keeps_a_boolean_attribute` called the Lua text form what
"the native converter stringifies". Neither asserted anything a native body
shows, so both now state the established reason: no native reader exists, the
text form keeps the truthiness the only reader (a Lua handler) sees. Behaviour
unchanged; the fixture still queues `sys`/`eq` as `true`.

## SATD-artemis-queued-tag-attribute-vocabulary

**Scope and current location.** `src/vm.rs` `Machine::run_tag`'s `calllua` arm
(`tag.only(&["function"])`) and the queue-selector keys `system/adv/func.lua:4-6`
writes into every enqueued tag (`eq`, plus whatever the caller passes).

**Detail.** The retail `trans_clear` enqueue is
`tag{"calllua", ["function"]="trans_clear", wait=(p.wait), skip=(p.skip),
sys=(p.sys), eq=true}` (`system/extend/image_sys.lua:91`), so the dequeued
command carries `eq` — and `sys`/`wait`/`skip` when the caller sets them. The
native handler (0x158080) looks up `function` first (0x7de284) and never reads
those queue-side keys, while the adapter's `tag.only` refuses them by name. With
the `trans` batch dispatched, the gated boot walks through `brand_logo` and stops
at `game_start:27`: `tag `calllua`: attribute eq="true" is outside the accepted
vocabulary ["function"]`.

**Remaining work.** Establish which keys the native queue adds or rewrites
between `e:enqueueTag` (conversion 0x1c0760, push 0x17ef40) and the handler,
then accept exactly those on the tags whose retail sites pass them, dropping
them where the handler has no read — the shape `wait` and `trans` already use
for `eq`.

**Closure evidence.** A gated `test_real_boot_passes_artemis_batch2` stop past
`game_start:27` with the attribute-vocabulary refusal gone.

**Update 2026-12-08 (batch 7).** Closed by the queue seam rather than per-tag
lists. The `calllua` handler (RVA 0x158080, registered by `push 0x7d8494` at
RVA 0x1495f8 / `mov edx, 0x558080` at 0x149616) builds one literal, `function`
(0x7de284, `push 8` at 0x5580b5), and looks it up in the tag's map at
`[tag+0x1c]` (0x5580e3); the call helper 0x5bc7a0 hands that same map to the Lua
function as its argument table (0x5bcfb1 reads `[engine+0x7c]+0x1c`, 0x5bba50
walks it, 0x638230/0x5c5e20 push each key and set the field). So
`wait`/`skip`/`sys` from the retail `trans_clear` enqueue
(`system/extend/image_sys.lua:91`) are the function's own `p` fields
(`...:97-102`) and are accepted by name (`host_map::CALLLUA_ATTRIBUTES`), while
`eq` is now exempt for every tag at `Tag::only`: `tag()` consumes it as the
enqueue switch (`system/adv/func.lua:4-6`) and the wrappers forward it
(`system/adv/image.lua:430-434`), so it is transport, never a handler field —
the per-tag `eq` entries in `WAIT_ATTRIBUTES`/`TRANS_ATTRIBUTES`/
`SAVE_ATTRIBUTES`/`LYPROP_ATTRIBUTES` are gone with it. Gated evidence: the
boot passes `game_start:27` (item 511, the `calllua` `eq` refusal) and
`game_start:29` (item 540, the same refusal on a queued `lyc`) and runs to
`title:34:halted`. An unlisted key still fails by name.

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
(`persist`/`unpersist`), reimplemented from the wire format in `launcher.exe`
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

## SATD-artemis-animation-timeline

**Scope and current location.** `src/vm.rs` `Animation`,
`AnimationFrame`, `record_animation` and `delete_animation`; the `anime` and
`animedel` rows of `src/host_map.rs`.

**Detail.** The native `anime` handler (RVA 0x16f560) is a texture-and-frame
builder. The adapter keeps what the body states as state: one timeline per `id`
with the `init` file, the `loop` count, the frames (`file`, `mask`, `time` in
milliseconds) and the `end` length. `init` contributes its frame at 0 ms
because the body reads `time` only after the `add`/`end` lookup
(0x17030b); `mask` belongs to the frame because the shared file block reads it
(0x16f7f2/0x16f85d) and hands it to the texture builder. What stays open:

- the per-frame sampler and draw path that would read a timeline and publish a
  frame. The body draws nothing, and no call site that samples a timeline by id
  is located, so no shared visual is submitted for an animation;
- the texture the handler builds from each frame's `file`. The adapter records
  the name only; it does not open the entry or publish a sheet, because the
  consumer above it does not exist yet;
- the `clip` rect the wrapper computes (`system/extend/adv_mw.lua:188-190`).
  No `clip` literal is in the body, so the value is accepted as transport and
  never applied.

`animedel` is registered on `0x567e80`, the body `lydel` uses, so the adapter
runs the layer deleter; dropping the timeline under the same id is the
adapter's model of a node that owns its record, not a separately observed
field.

**Remaining work.** Locate the sampler/draw path and publish the frame through
the shared visual capabilities (a `PutVisual` per frame naming the pack
entry), with the `clip` rect applied as the layer's sheet. That also decides
whether the timeline really belongs to the layer node.

**Closure evidence.** A retail frame where a timeline id advances and the drawn
sheet changes with it — screenshot parity for two `time` values — plus the
disassembly of the sampling path that reads the map the handler fills.

## SATD-artemis-capture-consumer

`takess`/`savess`/`lysave` start shared frame or layer-prefix captures; the adapter polls each job and
drops the product, releasing the renderer's frame lease
(`Machine::poll_captures`). The native body stores the screenshot in an engine
bitmap that later tags/scripts may read; no shared consumer for that bitmap is
established, so the pixels are not retained today. The GPU cache bound
(256 MiB, `crysirror-wgpu`) made the old abandoned-job behaviour fail by name
once a boot called it repeatedly (2026-12-09 device run).

**Closure evidence.** A retail path that reads the screenshot bitmap (e.g. a
transition reusing the frozen frame) mapped onto a shared image handle, with a
screenshot-parity run showing the same pixels are drawn.

## SATD-artemis-video

`video` tags name clips the reference engine presents through its own movie
pipeline; the shared port has no video decoder. The tag degrades to the
native's completed state — one diagnostic per file in `Machine::degraded()` and
the diagnostics, then the script continues (the same ruling as the Aoi
`_CTaskMoviePlay` degradation, 2026-12-09).

**Closure evidence.** A shared video decoder (or a frame-sequence pipeline)
that presents these clips, with screenshot parity against the reference
playback and the degrade entries removed.
