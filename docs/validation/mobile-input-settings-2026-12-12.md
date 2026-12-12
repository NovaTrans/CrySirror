# Mobile input validation, 2026-12-12

## Android Cover Flow

The arm64 release build and GL instrumentation passed on the API 36.1 emulator.
The harness checks the first painted pixel of a single illustrated cover,
navigation across two through eight entries with up to five bound views,
a swipe, side selection without launch and activation of the centered cover.
The existing touch and surface lifecycle checks passed in the same run.

Cold launch showed the empty library and the five-entry library in separate
runs. The middle entry was a local copy of 102 Processing v1.02. Four side
entries used project manifests and sample renders for layout testing only.
After a side tap and swipe back, the center tap reached the LiveMaker title.
Returning to Library restored the selected cover. A separate one-game run
also reached the title by tapping the cover. No physical device or iOS library
validation was performed in this pass.

## Touch controls

- Release Rust tests passed (1 gamepad, 13 input settings). The touch-specific
  checks cover layout and bit uniqueness, mixed controller and pointer input,
  axis values, navigation edges, invalid masks, disconnect, modal and reset.
- Android arm64 release and instrumentation APKs built. On a temporary Medium
  Phone API 36.1 emulator the GL instrumentation passed. The touch harness uses
  a FrameLayout with a SurfaceView and the production overlay. It dispatches
  MotionEvents through the view hierarchy and reads the actual Rust live state
  over JNI. It checks simultaneous Left+A, changing direction, independent
  release, slide-out, two contacts sharing a key, simultaneous canvas input and
  B, cancellation and hidden-pad pass-through. Bitmap samples check translucent
  fill, highlight, release and a transparent center.
- The separate lifecycle portion reached 35 frames after reattachment. The
  touch assertions run before that session starts. This does not demonstrate
  an individual game's bindings, physical multitouch or Vulkan.
- The iOS frontend passed Swift type checking against the iPhoneOS SDK.
  No iOS app launch, device gesture test or signing was performed for this pass.

Run from the repository root with the Android arm64 JNI library built from
the same sources. Install both generated APKs on a disposable emulator.

```sh
cargo test --locked --release -p crysirror-gamepad -p crysirror-input-settings --no-default-features
xcrun --sdk iphoneos swiftc -typecheck -parse-as-library -target arm64-apple-ios16.0 \
  -sdk "$(xcrun --sdk iphoneos --show-sdk-path)" -import-objc-header platform/apple/Bridge.h platform/apple/Sources/*.swift
cd platform/android
gradle -PcrysirrorHostTest=true :app:assembleRelease :app:assembleReleaseAndroidTest
adb -e install -r app/build/outputs/apk/release/app-release.apk
adb -e install -r app/build/outputs/apk/androidTest/release/app-release-androidTest.apk
adb -e shell am instrument -w -e backend gl org.crysirror.player.test/org.crysirror.player.NativeHostInstrumentation
```

### Floating game controls and relative mouse

- Release tests above passed with 1 gamepad test and 16 input settings tests.
  These include relative pointer motion, click pulses, drag, cancellation and
  two-finger gestures.
- The Android release instrumentation above passed on the arm64 GL emulator.
  ControlHandleTest dispatches events through a FrameLayout, checks arbitrary
  offsets on all four edges, cancels a drag, rebuilds the view at swapped
  dimensions and checks one tap opens once. TouchGamepadTest also exercises
  pointer rendering and motion alongside pad input in the earlier arrow build. Surface reattachment
  finished at 35 frames in the separate lifecycle check.
- A local preview harness launched the unmodified 102 Processing title on the
  same emulator. The game filled 1600 × 900. Android's top pull-down and back
  gesture initially interfered with dragging. After applying insets and limiting
  back exclusion to the handle, swipes from left to bottom to top to right kept
  the game open. A relative swipe highlighted the start item. Tapping the handle
  opened the panel. Local captures under target/touch-preview are named
  android-dock-bottom.png, android-dock-right.png and android-dock-panel.png.
- Swift type checking passed with the iOS 16 deployment target and iPhoneOS
  SDK. iPad commands, glass, gesture arbitration and physical devices remain
  unverified. No commercial sample is needed for the instrumentation above.

### Cursor-free touch controls and native game menus

The iOS touch input object no longer owns a view. Android routes trackpad
gestures without drawing a pointer. Games can draw their own feedback.
The iOS player uses menu snapshots and forwards choices by session, revision,
owner, bar and item. The system Player menu keeps its own controls separate.

- Swift type checking passed for all Apple host sources targeting iOS 16 with
  the iPhoneOS SDK. The simulator harness used the SwiftUI dock and menu views,
  a sample menu tree and a static Rain Court frame. It opened the popover
  automatically and captured the view hierarchy at 1x on iPhone 17 Pro and
  iPad Pro 11-inch simulators running 26.5. See
  `target/touch-preview/ios-{phone,pad}-{closed,open}.png`. Both show
  Trackpad mode without an arrow. The full game, touch gestures, iPad system
  menu interaction and physical devices were not tested by this harness.
- Built the Android release APK and instrumentation APK with
  `-PcrysirrorHostTest=true`. The updated TouchGamepadTest checks transparent
  pixels near the initial pointer and relative movement with a held pad button.
- Ran NativeHostInstrumentation on a read-only Android API 36.1 arm64
  emulator using GL. TouchGamepadTest, including the transparent overlay and
  concurrent gamepad checks, passed. The separate lifecycle check reported
  35 frames and surface generation 3.
- `cargo test --release --locked --offline -p crysirror-desktop --lib embedded_menu_preserves_owner_radio_and_context_popups`
  ran one test and passed. It checks routing with colliding IDs, radio state,
  hidden and disabled entries, branch items, stale actions and context exclusion.
  On this Mac, Cargo used `LIBCLANG_PATH="$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain/usr/lib"`
  to keep CoreAudio bindgen on the same toolchain as the SDK.
- `cargo check --release --locked --offline -p crysirror-mobile` passed on the
  Mac host. `cargo test --release --locked --offline -p crysirror-input-settings --no-default-features --lib trackpad`
  ran three tests and passed hover/tap, right-click/scroll and drag/cancellation.
