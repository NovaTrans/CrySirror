# RGSS on crysirror-ruby, 7 December 2026

The RGSS adapter moved from the crates.io SabiRuby VM and its C compiler to
[`crysirror-ruby`](../../crates/crysirror-ruby/README.md): the VM forked into the workspace,
a Rust compiler, Ruby 1.8/1.9 dialects, an Onigmo-syntax regular expression engine and a
Zlib/encoding library. Host: Apple M4 Max, macOS 27.2, release builds.

## Implementation checks

| Check | Result |
| --- | --- |
| `cargo test --release -p crysirror-ruby --features compat --test compiler` | 80 programs print the same through the Rust compiler and the reference C compiler on one VM; also with `RB_GC_STRESS=1`. |
| Register coverage (`RB_NREGS_DIR`) over `crysirror-rgss/src/*.rb`, the RGSS fixtures and the compat library | Every irep's register count is at least the reference compiler's (after aligning the `ensure` layout). |
| `cargo test --release -p crysirror-ruby --features compat --test dialect` | 72 Ruby 1.8 / 1.9 behaviours, each in both dialects. Expected values come from MRI documentation and source; no MRI interpreter was run. |
| `cargo test --release -p crysirror-rgss --lib` | 7 passed, including the new frame-synchronized `GetKeyState` case. |
| API reference regeneration | Unchanged fingerprint `9f3f1a7b875494e5`. |

## Behaviour checks with the release player

- Orchard Gate (`crates/crysirror-rgss/tests/fixtures/replay.py`, pacing 2 ms): title, new
  game with movement and event, save and fresh-process load, for loose and archived XP, VX
  and Ace. Five consecutive full runs passed after the key-state change below.
- The XP new-game phase also passed with `CRYSIRROR_RUBY_GC_STRESS=1` (collection at every
  allocation).
- A 77-line probe project (`crates/crysirror-rgss/tests/fixtures/dialect_replay.py <player> <out>`; expected values written from MRI documentation, as above) run in
  each edition through `play --headless` reported 77/77 for XP, VX and VX Ace. It covers
  `when x:`, 1.8 block parameters, byte offsets of `=~`, `$!`, Zlib, `encode`,
  `Hash#index`, `Array#nitems`, `String#each`, `Object#to_a`, 1.8 `Float#to_s` and MRI
  `Hash#inspect`, and the RGSS-provided Win32API, Dir, FileTest, `load_data` and Marshal.

## Defect found and fixed

With the new compiler the Orchard XP route failed in two of three runs at "scoped right
key held". `GetKeyState` read the live host key state while `Input.press?` reflected the
frame of the last `Input.update`; any exchange between the two (instruction-slice yields,
audio requests) could hand the worker a newer frame. The previous build passed three of
three runs only because of its timing. `GetKeyState` now reports the buttons of the frame
the last `Input.update` consumed; `GetAsyncKeyState` stays live. This matches Win32, where
thread key state follows the processed message.

## Not covered

No original RPG Maker game is on this machine, and the earlier evidence directories under
`target/` no longer exist, so Knight-Blade, Legionwood and Crysalis were not re-run in this
change. Windows, Linux, consoles and mobile were not run.
