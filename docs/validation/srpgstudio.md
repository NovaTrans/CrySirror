# SRPG Studio / DTS validation notes

Copy under test: `game.exe` 1.316 with `data.dts`, `runtime.rts` and
`system.dat` (identity in the
[developer reference](../native-api/srpgstudio.md)). All commands ran from the
repository root of the branch that carries the code under test; the copy is
read-only throughout, no original binary is executed and no game byte enters
the repository.

The three evidence classes are kept apart: 实现 is what the source and the
hand-written fixtures establish, 编译 is what builds and which cases ran, 行为 is
what one installed copy was observed doing.

## 实现

Written 2026-12-05 and 2026-12-06. Every entry names the source and the fixture
that pins it; no entry here is a claim about the installed copy.

| Area | Source | Established by |
| --- | --- | --- |
| `SDTS` v1 header, group table, named store run and the three record states | `crates/crysirror-srpgstudio/src/archive/sdts.rs` | Hand-written containers: a two-store walk that must land on the next store's first byte, a magic/version refusal, a repeated read that returns the same bytes |
| Per-record transform (RC4 keyed by `MD5(system.dat[8..24])`, the RC2 whole-file envelope) | `crates/crysirror-srpgstudio/src/crypto.rs` | Ciphertext written by the test from a known plaintext with the recovered schedule; the falsified-key case must fail by name instead of returning ciphertext |
| `SRTS` v10 index, unnamed records, division addressing, `SDAT` envelope | `crates/crysirror-srpgstudio/src/archive/srts.rs`, `src/archive/sdat.rs` | Synthetic pools and one truncated index; PNG decodes through the shared image service, Ogg opens through the shared audio service, `SDAT` carries its 16-byte body verbatim |
| Script host: 255 UTF-16LE units, definition order, the four `sys_*` prelude globals, `defineObject`, the `root` proxy, late-bound `ScriptCall_*` | `crates/crysirror-srpgstudio/src/script_js.rs` | Fixture stores whose units record their own evaluation order; one unknown member that must fail with its name; a single `boa_engine` in `Cargo.lock` |
| `root.*` rows (98) and `ScriptCall_*` hooks (27) with three evidence columns and `Handled`/`Open`/`OriginalNoop` states | `crates/crysirror-srpgstudio/src/host_api.rs` | Per-row evidence columns, an unlisted member that fails with its name, an inventory without `Partial` rows and the debt ids registered in `SATD.md` |
| 32 `BaseEventCommand` classes and their enter/move cycle | `crates/crysirror-srpgstudio/src/event.rs` | The retail vocabulary (`OK`/`NOTENTER`, `SELECT`/`CANCEL`/`CONTINUE`/`END`) and a named failure for any other move answer |
| Data section past the store run (`_dynamic` keystream), the record grammar, the five command classes whose `load` was read, and the frame machine | `crates/crysirror-srpgstudio/src/crypto.rs`, `src/archive/sdts.rs`, `src/event.rs` | Hand-built sections: a whole container whose section decrypts back to the plaintext, the key copy checked against `system.dat[8..24]`, one list of each decoded class walking to the next list's first byte, the `0xFF` lead skipping a word, and a named failure per unread id, truncated text and phase mismatch. `tests/event.rs` drives two commands through their cycles twice and compares the frame traces |
| Port: engine id `srpgstudio`, config validation, three bounded boot phases, the frame boundary and the parked session, the five answering `root` members | `crates/crysirror-srpgstudio/src/adapter.rs` | `tests/adapter.rs` and the module's own unit test: registration and duplicate refusal, five invalid configs, two dormant sessions from one spec, the session-state answers and an unlisted member's named failure; `tests/event.rs` boots a retail copy and reads the section's size out of `diagnostics` |

Implemented but not observed on any copy (the fixtures are the only evidence):

- The 93 `Open` `root.*` rows fail by name; none of them has a run-time answer.
- `root.getRandomNumber` answers from a fixed-seed session stream; the retail
  range and seed are unestablished (`SATD-srpgstudio-random-number`).
- The 27 hooks are declared and dispatched, but the port calls none of them: the
  driver that would needs a command object the `Open` rows do not answer yet
  (`SATD-srpgstudio-event-container`).
- The frame machine runs only on hand-built lists: no list of the installed copy
  is addressed, because the container that maps a list to its class is unread
  (`SATD-srpgstudio-event-container`), and types `0`, the ids without a read
  `load` and the tail of `ChoiceShow` fail by name
  (`SATD-srpgstudio-event-params`).
- Command classes read their parameters from `root.getEventCommandObject()`, which
  is `Open`.
- MP3 divisions are addressed but not decoded (`SATD-srpgstudio-mp3-pool`).
- Original saves are refused in both directions; snapshots are `Unsupported`.
- The game area is the launch plan's placeholder
  (`SATD-srpgstudio-game-area`).

## 编译

Run 2026-12-05 and 2026-12-06:

```
$ cargo check --release -p crysirror-srpgstudio --tests
    Finished `release` profile [optimized] target(s)
```

Warnings are the pre-existing ones of the shared `crysirror-image` and
`crysirror-audio` crates; the adapter crate itself compiles without warnings.

```
$ cargo test -p crysirror-srpgstudio --release --test srts
running 10 tests
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The ten cases are the synthetic `SRTS`/`SDAT` fixtures plus one gated real-copy
case; without `SRPG_GAME_DIR` that case prints `skip ...: SRPG_GAME_DIR is not
set` and returns, so the synthetic cases above are the compilation evidence.

```
$ cargo test -p crysirror-srpgstudio --release --test adapter
running 5 tests
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

```
$ cargo test -p crysirror-srpgstudio --release --test event
running 9 tests
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

Seven of those nine are hand-built sections and lists; the other two are the
gated real-copy cases below, which print `skip ...: SRPG_CENSUS_GAME is not set`
and return when the variable is absent.

```
$ cargo check --release -p crysirror-launch
    Finished `release` profile [optimized] target(s)
```

The launch crate builds with the port linked into `adapter_registry` and with
`detect::srpgstudio` in the detection order; that is a compile result, not a
detection or a launch result.

## 行为

Run 2026-12-05 against the installed copy, read-only:

```
$ SRPG_GAME_DIR="$HOME/Downloads/新说魔法少女/L2217/L2217/新説魔法少女" \
    cargo test -p crysirror-srpgstudio --release --test srts -- --nocapture
test srpg_rts_real_pool_opens_png_and_ogg ... ok
test result: ok. 10 passed; 0 failed
```

What that case asserts and observed:

- 33 pools, 628 records, and 1,308 PNG + 79 JPEG + 157 Ogg divisions; no MP3
  division.
- The record walk lands exactly on the `0x08` end value (`0x378A01C`), which is
  the file length minus a trailing four-byte zero pad.
- The first PNG division decodes through the shared image service (non-zero
  dimensions, RGBA length consistent with them) and the first Ogg division
  opens through the shared audio service with a non-zero sample rate and frame
  count. `runtime.rts` holds no `RIFF` payload.

Read-only check: the directory listing is byte-identical before and after the
run and no file under the copy is newer than the run stamp.

Static cross-check of the same copy (independent walk over the file bytes, no
crate code): the same 628 records, the same 1,308/79/157 division split, the
same exact end at `0x378A01C`, and the three `ID3` runs located inside two PNG
and one Ogg division rather than at a division start.

Script store, run 2026-12-06 against the same copy, read-only:

```
$ SRPG_CENSUS_GAME="$HOME/Downloads/新说魔法少女/L2217/L2217/新説魔法少女" \
    cargo test -p crysirror-srpgstudio --release --test script_js -- --nocapture
test srpg_js_loads_retail_store_when_gated ... ok
test result: ok. 6 passed; 0 failed
```

Observed: 255 units, 254 evaluated, and one named failure —
`ユニット一覧.js` (unit 219) carries `var i、unit, dataList;`, an ideographic
comma no JavaScript grammar accepts; the store's remaining 36 units still
evaluated. The load-time `root.*` set of this store is empty, so the surface was
not exercised by the load.

Data section, run 2026-12-06 against the same copy, read only:

```
$ SRPG_CENSUS_GAME="$HOME/Downloads/新说魔法少女/L2217/L2217/新説魔法少女" \
    cargo run --release -p crysirror-srpgstudio --example srpg_census
sdts_store_end=0x2312da2e
sdts_data_bytes=21919990
sdts_data_lead=238

$ SRPG_CENSUS_GAME="$HOME/Downloads/新说魔法少女/L2217/L2217/新説魔法少女" \
    cargo test -p crysirror-srpgstudio --release --test event -- --nocapture
srpg_event_driver_retail_section_matches_evidence: 21919990 plaintext bytes, lead 238, \
  loaders start at 0x14; the container that maps a list to its class is not read, so no \
  retail list is addressed
test srpg_event_driver_retail_section_matches_evidence ... ok
test srpg_event_driver_port_boots_the_retail_section_when_gated ... ok
test result: ok. 8 passed; 0 failed
```

Observed: the `21,919,990`-byte tail (`610,358,052 - 588,437,894 - 168`) decrypts
under the `_dynamic` key, and its first 16 bytes are `system.dat[8..24]`, so the
section boundary and the key are confirmed by the bytes themselves. The leading
word is `238` (not `0xFF`, so no extra skipped word) and the per-class loaders
start at `0x14`. The plaintext carries `新規マップ`, `新規スイッチ` and
`新規イベント`. Through the port's own `step`, boot reaches `WaitForInput` with
`data_section_bytes: 21919990`, `data_lead: 238`, `data_cursor: 20` and
`parked: true` in `diagnostics`.

未观察 (not observed): which list of that section is which class (the container is
unread), so no command of the copy is decoded and no cycle of it runs; also any
frame, playback, rendering, audio mixing, save access, host-API answer at run
time, and hook call. 未观察: the detection of this copy by the launch path, and
every cell of the platform matrix other than the macOS desktop host. The port
registers, boots and decodes the data section; it does not play. `system.dat` was
parsed only for its envelope and its 16-byte body; the rest of its role stays
open.
