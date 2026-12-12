# Desktop input settings and native libraries — 2026-12-12

## Scope

Continuation of the working-tree gamepad worker and shared engine ActionMap.
New code adds the settings model, AppKit/Win32/GTK widgets, winit host entry
points, the macOS SwiftUI application bridge, and native Apple/Android cover
libraries. The Naughty Dog adapter, render implementation and its validation
notes were not edited by this task. No commit, push, publication, new worktree,
credential or account change was performed.

Contract and remaining product limits: [INPUT_SETTINGS](../INPUT_SETTINGS.md).
Independent controller slots are not multiplayer assignment. Identical models
lack serial identities and may require slot selection after reconnecting.
Mobile settings currently configure library presentation, not controller capture.

## Compilation

- macOS arm64: release checks of `crysirror-desktop`, `crysirror-mobile` and
  `crysirror-input-settings` passed. The latest completed host check is
  `/tmp/crysirror-settings-host-acceptance.log`.
- AppKit native source compiled with `clang -fobjc-arc -Wall -Werror`.
- Win32 native source compiled with `x86_64-w64-mingw32-gcc -Wall -Wextra -Werror`.
  This is a native-widget cross-compilation, not a Windows player build/run.
- Full Windows settings Rust check stopped at uncached
  `windows-link 0.101.0`; DNS resolution of `static.crates.io` failed. No
  dependency versions were downgraded to bypass it.
- Linux GTK 3 source is implemented but could not be compiled locally: no GTK 3
  development headers/pkg-config files are installed, and the Alpine package
  download attempt failed DNS resolution. Build-only Linux CI now installs
  `libgtk-3-dev`; no CI execution is claimed.
- Apple frontend type-checks passed for deployment targets macOS 13 and iOS 16.
  The local compiler needed a writable module cache and `-disable-sandbox`
  for its SDK macro subprocess because nested `sandbox-exec` is unavailable
  inside the existing execution sandbox. No system security setting changed.
- Android frontend Java sources compiled with `javac --release 17` against the
  installed Android 36 SDK, with a temporary generated-resource symbol stub.
  This checks Java/API syntax; it is not a Gradle APK/package or device run.
- `tools/package_platform.py macos` completed the release Rust library and
  Xcode application build. Local ad-hoc signing and
  `codesign --verify --deep --strict` passed. The artifact is
  `target/platform/apple/Build/Products/Release/CrySirror.app`; log:
  `/tmp/crysirror-settings-package-acceptance.log`. No distribution signing,
  notarization, installation or publication is claimed.

## Simulated and native-widget tests

- `crysirror-input-settings`: **8 passed**, none ignored. Covers independent
  identical-model slots, selected-device capture, conflict swaps, persistence,
  defaults, short press/release batches, signed axes, suppression, hot unplug,
  keyboard separation, held-key capture, axis conflicts despite tuning,
  invalid profiles, controller boundaries and failed writes without live
  mutation or game termination. Latest log:
  `/tmp/crysirror-settings-model-release.log`.
- `crysirror-gamepad --features native`: **6 passed**, none ignored; existing
  stalled-worker, failure, event-order, identity and pressure tests remain intact.
- `crysirror-engine --test input_rebind`: **5 passed**, none ignored, including
  the real App reflective API. Log: `/tmp/crysirror-settings-action-tests.log`.
- Desktop native-menu tests: **4 passed**, including the permanent host Settings
  entry and its accelerator. Log: `/tmp/crysirror-settings-menu-final.log`.
- Embedded host lifecycle/window tests: **8 passed**, including the existing
  pause/attach/detach coverage. Log: `/tmp/crysirror-settings-embedded-tests.log`.
- Standalone AppKit widget integration test passed using
  `native/test_macos.m`: actual native window/menu construction, Cmd+comma
  metadata, device/profile selection, button/axis view updates, capture and
  conflict commands, and close. It uses synthetic values and direct widget
  actions, not OS key injection or a physical controller. Log:
  `/tmp/crysirror-settings-appkit-test.log`.
- `native/test_macos_bridge.m` loaded the **packaged production dylib** and
  exercised the startup-library C entry point (`show`, `poll`, `input`,
  `reset`), owned JSON/free contract, native window creation and invalid
  requests. Passed; log: `/tmp/crysirror-settings-bridge-test.log`. This is
  a main-thread integration check without a guest surface or physical pad.
- Python tooling discovery ran **160 tests**, with **3 errors and 1 skipped**:
  two module imports need unavailable NumPy (`test_gow3_cubemaps`,
  `test_road_centerline`); `test_vfx_schema` rejects existing fixture fields
  `drifting_atlas`, `orbit_atlas`, `paused`, `revision`. These files were not
  changed. Log: `/tmp/crysirror-settings-python-tests.log`.

## Production paths and observed limitations

The release `crysirror` player built successfully; log:
`/tmp/crysirror-settings-build-final.log`. Its `settings` command remained
running during a four-second startup check and was then terminated by the test.
The standalone AppKit test above verifies actual widgets with simulated values;
the startup check alone does not establish visible layout or hardware behavior.

A synthetic schema-2 project (no user game data) was passed through the real
player's `render` and `run` commands. Offscreen rendering failed with no suitable
GPU/Metal adapter available in this sandbox. The windowed run remained alive
until its 30-second test timeout while the desktop was locked, and the test
terminated its own child. Neither is a successful gameplay/frame validation.
Logs/results are in `/tmp/crysirror-settings-fixture/`.

The Mac was locked. Computer Use reported it could not unlock the session;
manual visual inspection and a screenshot-based UI acceptance are not claimed.
No physical USB/Bluetooth controller, Windows desktop, Linux GTK session,
Android device/emulator or iOS device/simulator was exercised. Native-widget
construction and simulated inputs are not hardware acceptance.

## API generation

`cargo run --release -p crysirror-engine --example api_reference` ran and emitted
`081a2246f184bfeb`, compared with the checked-in `81d6303f60b434a7`. The generated
differences were concurrent World/VFX fields, not input signatures. The two
initially clean generated files were restored after retaining the generator
output under `/tmp/crysirror-settings-generated-*`; this task does not publish
another contributor's render API changes. The input settings additions are
Rust/C host contracts described in INPUT_SETTINGS and the platform header.
