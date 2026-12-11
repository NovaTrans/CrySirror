# Uncharted 2 script actions, 2026-12-09

Disc profile BCAS20097 01.00. The count below covers the four groups from the script-handler review. The three pre-change flag-store arms in `ss_misc.rs` contain 10, 24 and 2 distinct names. The corrected denominator is 47. It excludes the reciprocal rope-enable command and task callbacks added to support these handlers.

| Reviewed group | With an execution path in this change | Evidence and limits |
| --- | ---: | --- |
| Previously write-only settings | 15/36 with a consumer, plus one partial | Tests cover the script clock and slow-motion ownership, camera locator and aim, grapple and ignore targeting flags, timed rope character collision, platform detachment, live action-reference updates, and the kiosk loading image. The rope mask affects registered collision geometry. The loading test decodes both 1280×720 disc images and the task test invokes the disc movie's exit callback. Further consumers drive the wet-mask drying clock, rain register 64 in the sound bank, and the active follow camera’s distance and FOV. Kiosk input, pulse timing, wet-character shading and the full camera profile remain unverified. |
| Cleanup | 3/4 | Dropped weapon tests distinguish type, state, live position and the strict sphere boundary. Attach-tree tests exercise ProcessAttachable and EmptyMagazine both with and without a bound script. The disc registers EmptyMagazine with its own factory at 0x866408. |
| Animation | 6/6 | Three start-phase selectors, speed-to-phase, stumble and grapple now use scene or animation data. The walk fixture compares ankle samples with the disc clip. The stumble fixture exercises forward clearance, landing slope, surface and alternate selection. The grapple test moves and destroys the supporting platform. Visual parity of all animations remains unverified. |
| Scripted movement | 1/1 | `wait-player-move-to` sends a walk order to the player controller. The track waits during travel and obstruction. Tests cover arrival and replacement by another order. The additional movement-packet option's effect is unconfirmed. |

## Outstanding handlers

Of the 36 settings, 20 still have no consumer. One more, `demo-reset-defaults`, now publishes the hard difficulty to script queries and the checkpoint writer and reader (0x6714D8, profile+0x1DE0). Its controller and presentation options remain incomplete. The last cleanup handler also remains outstanding.

| Area | Exact names | Dependency |
| --- | --- | --- |
| Physics and character pose | `apply-explosion-impulse`, `predict-on-physics-driven`, `freeze-binding-when-non-physical`, `allow-leg-ik-by-others`, `disallow-leg-ik-by-others`, `set-off-balance-by-spawner` | Dynamic actor physics, binding transitions, contact constraints and off-balance skill |
| Snow, rain and wind | `set-state-character-accumulates-snow-from-ground`, `spawn-snow-disturb`, `set-rain-state`, `use-rain-intensity-values`, `use-wind-intensity-values` | Surface accumulation, disturbances and the original precipitation/wind rendering |
| Water | `use-water-unit-for-reflection`, `lerp-reflection-plane-of-water-units` | Resolve the original water units and pass their selected or blended planes to the reflection pass |
| Equipment and combat | `disable-gadgetry`, `enable-gadgetry`, `grenade-director-change-settings` | Per-object gadget controllers and the player's grenade director |
| Presentation and settings | `journal-set-ambient-scale`, `draw-reticle`, `sync-vox-mp-meta-data`, `disable-cover-camera` | Journal lighting, HUD modes, multiplayer voice metadata and cover-camera arbitration |
| Cleanup | `reset-actors` | At 0x13BE04 the primary player is terminated, followed by the root-tree visitor at 0x20F38, which tests live process bits 17 and 30, and additional manager resets. A blanket despawn would also remove protected processes. |

## Reproduction

From the original checkout, with the local disc mounted as a directory:

```sh
UNCHARTED2_ROOT="$HOME/Downloads/game-Uncharted2" cargo test --release --locked -p crysirror-naughty-dog --features runtime --lib -- --include-ignored
```

Before the Shambhala changes the release library suite passed 90 tests, with zero failures and zero ignored. The tests read disc data and exercise the adapter without launching the desktop player. Campaign progression, frame captures and end-to-end visual equivalence were not tested in this pass.

## Shambhala checkpoint

The retail task graph selects world `world-sham`, level `sham-vista`, player continue spawner `continue-player-sham-1` and module `ss-sham` for `sham-vista-intro`. `movie-sha-shambhala-intro` belongs to the preceding chapter. The 37 subnodes under `shambhala` include movies, AI and dialogue tasks as well as physical checkpoints.

Initial loading stopped at the renderer's 256-joint skin limit. Wide hierarchies now retain all joints. Each mesh fragment uses a local palette of its actual weighted joints, while clip libraries keep ordered inverse binds across multiple skins. A 300-joint test checks bone 299 by name and inverse bind, zero-weight lanes, and vertex-local indices.

The checkpoint also exposed two runtime defects. Its Chloe and Elena continue slots were treated as enemies. Party members now receive the player faction, scripts can subsequently change it, and an agent needs a resolved weapon to shoot. A single missing region script used to suspend every script in the level. Each missing binding now leaves a named diagnostic while independent processes keep updating. Region tags of types 1, 2 and 4 are read from the region's own 12-byte entries. The disc fixture checks both symbol tags in the courtyard sound transition.

`set-time-to-dry-period` clocks the six double-buffered character wet masks. Changing a rectangle writes both copies and moves the texel that controls drying. The script entry at 0x13E7A8 requests the opaque write mode of 0x384748. GPU shading with these masks remains open.

`use-audio-rain-level` supplies a one-update override to register 64. Its fallback uses the four render-region IDs tested at 0x35AF8C. Sound-bank tone selector −69 reads that register. Tests cover resetting, expiry and gain, while the checkpoint capture used muted output.

The two retail calls of `camera-set-default-follow` in `ss-global` and `ss-village-pre` pass camera profile 0x5e2f3167. The script selects its 2.5 m distance and 90° horizontal FOV through the normal follow camera, expiring after 39 ticks at 300 Hz (0x13B5C8, 0x15FA7C). Other profile fields and competing camera priorities remain open.

Reproduce the release build and muted checkpoint run from the repository root. This desktop build selects audio, gamepad and network storage explicitly because the concurrently edited embedded translation bridge references missing runtime methods. It exercises the regular desktop `play` command and the Metal backend.

```sh
cargo build --release --locked -p crysirror-desktop --bin crysirror --no-default-features --features audio,gamepad,nfs,smb
out=target/uncharted2-validation/shambhala-1209
mkdir -p "$out"
echo '[{"frame":155,"down":["d"]},{"frame":215,"down":["s"]},{"frame":280,"down":[]}]' > "$out/walk.json"
./target/release/crysirror play "$HOME/Downloads/game-Uncharted2" --start-task sham-vista-intro --headless --no-audio --frames 285 --data-dir "$out/qa-save" --input-track "$out/walk.json" --capture "$out/shambhala.png" > "$out/play.log" 2>&1
```

The updated release library suite passed 94 tests including the installed-disc fixtures. The original sound transition `sham-courtyard-trans-1` requests SsProcess script 0x1e38235a. Its ID occurs in the region package and has no matching export in the retail disc's DC modules. The transition's own audio behavior remains unresolved.

The final player completed frame 285 on `sham-vista-intro` with no fatal script error. Starting from the same spawner, the stationary position was (−195.575, 44.034, −61.118) m. The D/S track ended at (−196.745, 44.402, −61.093) m, 1.17 m away horizontally, with 11 movement-audio requests and state `run-idle`. W alone faced the rock and produced no measurable displacement. The snapshot listed 32 script diagnostics (the report is capped), including the unresolved sound region, unset tags and a spawner lookup. No missing-native dispatch was reported on this segment. The next task, the full chapter, physical controls and hardware audio were not validated. Local image, log and replay inputs are under `target/uncharted2-validation/shambhala-1209/`.
