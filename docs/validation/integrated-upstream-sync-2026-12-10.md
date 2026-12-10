# Siglus, BGI and SoftPAL upstream synchronization, 2026-12-10

The source records pin 193 Siglus modules at `739cd34d`, 175 BGI modules
at `904a7296` and 113 SoftPAL modules at `5ea58b0a`. Each upstream hash
is the SHA-256 of the Git blob contents before module-path normalization.
The 119 SoftPAL mixer source files matched the sena-rs vendor tree byte for
byte before the move into `crysirror-softpal/src/mixer`. Imports now use
the internal namespace. The stream teardown change and its original licenses
are retained. Workspace and Vita lockfiles resolve the mixer inside SoftPAL.

## Desktop release verification

On Apple Silicon macOS, the three integrated crates passed a release check
together with BGI network resources enabled. The optional BGI native GPU
configuration also passed a release check. The synthetic Siglus bootstrap
test recovered the expected scene key through the resource entry point.
The two SoftPAL tests checked both inherited blend mode and actual composed
pixel values during a crossfade. After the mixer moved into SoftPAL, both
passed again. A third test started an actual streaming decoder worker, dropped
the sound without issuing an audio callback, observed the stopped handle
and received a notification from the decoder destructor.

The final BGI library suite passed 1,071 tests with 16 ignored. It covers
explicit and wildcard archive lookup, private file overlays, headless
presentation and pause, font family discovery and graph text operands.

```sh
cargo check --locked --offline --release -p crysirror-siglus-integrated -p crysirror-bgi-integrated -p crysirror-softpal --features crysirror-bgi-integrated/nfs,crysirror-bgi-integrated/smb
cargo check --locked --offline --release -p crysirror-bgi-integrated --features native-gpu,nfs,smb
cargo test --locked --offline --release -p crysirror-siglus-integrated -p crysirror-softpal --test scene_only_bootstrap --test upstream_crossfade
cargo test --locked --offline --release -p crysirror-softpal --test stream_shutdown
cargo test --locked --offline --release -p crysirror-bgi-integrated --lib
```

## Platform scope

The Switch runtime input translation compiled in C syntax-only mode against
libnx. The Vita BGI GPU driver passed the corresponding VitaSDK check with
the embedded shader header generated from the checked-in GXP files. The
Vita dependency graph resolved with its locked manifest. These checks did
not exercise console linking, hardware playback, real network I/O, or retail
gameplay. The Siglus fixture contains synthetic data only.
