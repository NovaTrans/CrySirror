# SRPG Studio / DTS validation notes

Copy under test: `game.exe` 1.316 with `data.dts`, `runtime.rts` and
`system.dat` (identity in the
[developer reference](../native-api/srpgstudio.md)). All commands ran from the
repository root of the branch that carries the container readers; the copy is
read-only throughout, no original binary is executed and no game byte enters
the repository.

## 编译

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

Not observed: playback, rendering, save access and every host-API behaviour.
`system.dat` was parsed only for its envelope; its 16-byte body is carried
verbatim and its role stays open.
