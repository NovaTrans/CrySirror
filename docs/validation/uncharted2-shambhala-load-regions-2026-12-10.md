# Uncharted 2: Shambhala load regions and player replay (2026-12-10)

On the installed BCAS20097 disc, the player used to evaluate all six world
streaming regions when entering `sham-vista-intro`. That made distant alley
and temple levels active at the vista. In the native level-manager path
(0xBF890), the query selects camera-tagged regions and tests their geometry
(0x114D60) before evaluating their load scheme. The relocated region records
use eight-byte tag entries and twelve-byte script-property entries; the two
strides are not interchangeable.

The adapter now uses the original checkpoint camera (with player/start-camera
fallback) to select initial regions and the live camera to detect region entry.
Entering another region can enqueue packages and register their records and
region scripts without re-spawning the player. Loaded levels stay resident
until a task unloads. A natural subtask change now invalidates the prior
selection even if the camera stays inside: the same first-train volume
chooses different level sets for the climb and treadmill tasks. Unloading
old levels on exit, and refreshing solely for non-task script variables,
are not established.

## Reproduce

From the repository root, with the disc set in `UNCHARTED2_ROOT` and no
change to the production save:

```sh
cargo build --release --locked -p crysirror-desktop --bin crysirror \
  --no-default-features --features audio,gamepad,nfs,smb
out=$(mktemp -d)
./target/release/crysirror play "$UNCHARTED2_ROOT" \
  --start-task sham-vista-intro --headless --no-audio --frames 1505 \
  --data-dir "$out/save" \
  --input-track crates/crysirror-naughty-dog/tests/data/sham-vista-walk-jump.json \
  --capture "$out/vista.png" >"$out/vista.log" 2>&1
cargo test --release --locked -p crysirror-naughty-dog --features runtime \
  --lib -- --include-ignored
```

The fixture uses ordinary forward movement and eight jump presses. No change
of task, direct position override, or debug teleport is in the input.

| Same 1,505-frame player input | Before | After |
|---|---:|---:|
| Evaluated world load regions | 6 | 1 (region 9, scheme 1) |
| Planned levels | 20 | 8 |
| Reported scene triangles | 3,730,848 | 1,444,422 |
| Script processes in final snapshot | 222 | 59 |
| Horizontal displacement from spawn | 19.04 m | 34.45 m |
| Final player position (x, y, z) | −186.24, 46.87, −77.72 | −174.18, 46.45, −88.12 |

The player reached the original `raven-wall-1-start-1` region after the
previous endpoint. This does **not** verify the subtask transition to
`sham-vista-building-collapse`, the entire chapter, facial rendering or
joint correctness. The replay reported no fatal script error or missing
native calls; nonfatal missing tag/spawner/state-script diagnostics remained.
The displacement is an observation, not attribution to a particular collision
mesh: correcting streamed content also changed when loading finished.

The installed-disc regression checks three distinct spatial regions. Separately,
220-frame player launches from `sham-courtyard-intro` and `sham-alley-intro`
selected region 10 (scheme 2) and region 12 (scheme 1) respectively. Both
loaded a player. The alley reported unsupported `set-rain-ripples-state`.
These independent starts are not evidence of continuous travel between them.
The release adapter library suite, including installed-disc tests, passed
95/95 on the validation Mac.


## Continuous route to the collapse platform

With the spatial fix, the ordinary-input replay
`crates/crysirror-naughty-dog/tests/data/sham-vista-platform.json`
(`--frames 2550`, same command above, separate save directory) traversed
`regionshape-5810`, `raven-stairs-start-1`, `ss-vox-8`, and `ss-vox-9`,
climbed the original stairs, crossed the ruined bridge and stopped on the
river platform inside `regionshape-5482`. At frame 2550 the player stood at
[−113.99, 43.65, −81.92]: 84.19 m horizontally from spawn, 2.83 m in 3D
from `continue-player-sham-22` of the next subtask. That location alone did
**not** change the active subtask.

The state script attached to `regionshape-5482` (symbol 0xe47341d1 in
`ss-sham.bin`) begins by testing the vista level, then `object-spawned?`
for Chloe and Elena, before selecting the original state for the active
subtask. A trace with `ND_TRACE_NATIVES=object-spawned` showed repeatedly
that role `chloe` (0x3f334972) was reported absent even though the current
checkpoint companion `continue-chloe-sham-1` was live. A separate process
also saw `player` (0xcde4b742) as absent. The world queried spawner
visibility under the supplied symbol without resolving the current cast.

## Resolve named actors and exercise the original script

The two companion continuation slots at +0x20 (Elena) and +0x28
(Chloe) in the installed task records identify cast roles even when
the target locator itself is named merely `continue-ally-…`. A role
now resolves to its active actor, independently of its render visibility;
`player` resolves to the current player. With the same platform input and
no warp, both original `object-spawned?` predicates return true. The
original controller prints `all-spawned`, enters state 0xee808cc8 and
drives the player toward [−112.33, 43.85, −84.81] by frame 2200.
This is distinguishable from merely walking onto the platform.
The player subsequently dies and the subtask restarts. Returning to the
same checkpoint is **not** progress to the collapse or courtyard.
The installed-disc release adapter suite after the cast change: **96 passed,
0 failed**, including the distinction between live and render-visible actors.

**Visual status: failed, not accepted.** The 2013
[Chapter 25 recording at 45 seconds](https://www.youtube.com/watch?v=8TxnhXjYNfA&t=45s)
shows Drake, enemies and companions moving around a carved spiral pillar
on a sunlit stone platform. That pillar and paving are identifiable in the
CrySirror navigation capture, but the lighting and composition differ,
and the cast is not performing that action together. At frame 2110 of
the cast-fixed replay the camera instead looks toward the arch with Drake
standing alone in frame. These are location references, not frame-matched
screenshots. They cannot establish the eye, hand, joint or facial correctness
of the actors. No claim is made about the full chapter, retail camera
parity, or how the sequence ends.

## Why the view and acting were wrong

At 31.33 game seconds in a platform replay the original process calls
`camera-enable self animated …`. Its PPU implementation (0x14c908)
resolves the owner (0x137ed4) and distinguishes mode 0x9cbea779
(`animated`). The adapter had discarded the mode, tried to find a static
spawner literally named `self`, and left the ordinary follow camera on.

The directed shot is in the full-body clips, not an invented viewpoint or
just the additive shake in `camera-sham.pak`. Drake, Chloe and the platform
export the same camera, stored relative to each actor. The camera is
`anchor · inverse(align₀ · apReference₀) · alignₜ · cameraₜ`, looking
down its local −Z. For example, the platform clip independently records
the eye at [−117.8313, 43.8848, −82.4353] and then at
[−111.0314, 45.1243, −84.3955] on sample 64. A separate read-only decoder
tested all 97 samples in *each* character clip versus the platform track:
maximum observed eye difference 0.0037 m (anchor rounded to centimetres),
absolute quaternion dot at least 0.9999998. The lens value goes from 35
to 183.9; the 36 mm horizontal film gate used to derive field of view
is an assumption, not a recovered PS3 constant.

Separately, the earlier combat trace identified autonomous fire from all
four soldiers: `npc-sham-vista-5…8` were playing
`sol-building-collapse-b/a/d/c` respectively, placed at `ap-pos-13` by
the original scene controller. The runtime's ordinary AI was still turning
and shooting at Drake over the performance. The adapter now suppresses that
autonomous behavior only while the locator-bound full-body animation owns
the NPC; explicit script shots continue to execute. No invincibility,
checkpoint jump, invented NPC positions or light/color overrides were added.

The release adapter suite including the camera check passed **97/97**. In
the desktop player at frame 2050, the live camera owner was the original
region process 0x7d9aadb7, not the free camera: it frames Drake from below
as he runs past the arch (retail reference around
[27 seconds](https://www.youtube.com/watch?v=8TxnhXjYNfA&t=27s)).
The same replay continued to `sham-vista-building-collapse` by frame 2850.
There were no missing natives or fatal script exceptions in the 2050,
2170 or 2850 snapshots. This supersedes the pre-fix reset above.
It does not prove that the player survives the whole collapse and can
move into the next courtyard. After frame 2850, matched no-input/right
replays changed yaw and animation but did not move the character; later
matched no-input/forward/back replays (frames 3251–3372) also left the
same position. The controller records `disable jump!!!`. No return to
normal ground movement was verified, and no save was provided to skip it.

Seen in that original shot: rendered arch, framing and actor pose are
much more relevant to the original than the old follow camera. Drake's
shirt/trousers are still dark, teal and mirror-like, and stone, lighting
and secondary actors still differ. That directed frame is not a parity
pass.

## Skinned cloth and skin: controlled render A/B

The platform checkpoint uses `continue-player-sham-1` → `hero-parka`.
A per-pass inspection of the installed asset showed jeans and trousers
being submitted to the metallic-roughness renderer with conductor weights
0.70 and 0.75, the shirt 0.90, head 0.60 and forearms 0.55. These are
cloth/skin programs, with cloth-rim or wet-mask and cloth-name evidence,
or a cheap subsurface diffuse constant for skin. Treating their legacy
third specular parameter as PBR metalness suppresses diffuse and produces
polished, blue-white reflections on trousers. For these skinned programs
only, set PBR metalness to zero. Keep the specular mask/strength, roughness,
normal and diffuse maps. The original metal attachment still exports 0.45.
This is a material-model conversion, not a claim that the source shader
has been reproduced exactly. No global re-lighting or grading was applied
by this change.

Using the same keyboard fixture, checkpoint, and frame 2050 with the
director in place both times, the logged eye, forward, up, FOV and player
position were **identical**. In the side-by-side captures the wide blue
highlights on the original jeans disappeared, and the shirt reads as brown
fabric rather than polished blue. Stone/sky lighting and the characters
still do not match the PS3 capture. In particular no eye, wrist or
secondary-character parity was established.

Validation outputs in `target/uncharted2-validation/shambhala-astra-1210`:
`hero-surface-audit.log`, `directed-2050.png` (material before),
`fabric-2050.png` (after), `Uncharted2-Shambhala-cloth-before-after.jpg`
(left=before; right=after; both are CrySirror), and `fabric-tests.log`.
The installed-disc release suite passed **98/98**, including
`installed_clothing_and_skin_are_not_metal_surfaces`. To reproduce the
after frame:

```sh
player=./target/release/crysirror
track=crates/crysirror-naughty-dog/tests/data/sham-vista-platform.json
work=$(mktemp -d)
"$player" play "$HOME/Downloads/game-Uncharted2" --start-task sham-vista-intro \
  --headless --no-audio --frames 2050 --input-track "$track" \
  --data-dir "$work/material-save" --capture "$work/material.png"
```

## Beyond the collapse: control returns, courtyard still incorrect

The continuous replay with no further input past frame 2073 reaches the
original `sham-vista-building-collapse-post` task and changes level to
`sham-courtyard` by frame 6500 without a checkpoint jump. At frame 6680,
three otherwise identical runs diverge on keyboard input at frame 6501:

| Held input (6501–6680) | Player XYZ (metres) | Movement relative to idle | Runtime state |
|---|---|---:|---|
| None | 3.824, −1.300, −14.806 | 0 | swim-idle |
| W | 10.414, −1.300, −10.272 | 8.00 m | swim-surface-crawl |
| S | 4.591, −1.300, −16.331 | 1.71 m | swim-surface-crawl |

Run the command above with `--frames 6680`, unique save/capture paths,
and either the same fixture for idle or a fixture with one final record
`{"frame":6501,"down":["w"]}` (or `"s"`). The logs and captures
`post-{idle,w,s}.{log,png}` were written independently. All three snapshots
had no missing native and no fatal script error. They did still report
unresolved tags and a region state script
(`sham-courtyard-trans-1`, `0x1e38235a`).
**This verifies input control, not correct courtyard gameplay**: Drake
spawns at Y=−5.099, rises to Y=−1.30 in an inferred water volume, and the
court renders severely washed out. The original includes a walkable
courtyard and companions. Water geometry/placement, regional scripts,
lighting and cast need separate verification.

## Why the dry courtyard put Drake into a swim cycle

The `WATER_DATA` broad-phase boxes were being used as full water footprints,
with the plane extrapolated into every corner. In the actual
`sham-courtyard.pak` all three records' +0x28 plane constants are **zero**,
but their three meshes have Y ranges [−107.962, −103.283],
[−111.175, −105.501], and [−27.142, −27.142] metres respectively. At the
post-collapse spawn (3.824, −5.099, −14.806), two XZ bounding boxes overlap,
but **none** of their original triangles contain this XZ. The old calculation
returned a nonexistent surface at Y=0 and floated Drake up to −1.30.

The records provide the surface mesh: vertex count +0x44, triangle count
+0x48, position stream +0x4c (40-byte vertex stride), and 16-bit
triangle-list indices at +0x50. The world-coordinate vertex extrema reproduce
the original bounds. Also independently checked that decoding against twelve
water bodies across dig-02-ship-water, gompa-main-b-water,
war-escape-watertower, and war-temple-1-hallways-entrance-water: bounds match,
all indices valid. `water.rs` now uses the binary triangles and interpolates
surface height only within their true footprints. Ray hits use the same
geometry. Plane-only fallback accepts only heights within the authored
vertical bounds. This does not implement animated offsets for dynamic water.
Logs: `water-extra-package-layout.log`, `water-courtyard-source.log`.

The rebuilt release desktop player then replayed the same three whole routes
to frame 6680. In `water-idle.log` Drake is now **standing on the ground** at
[3.828, −5.540, −14.806], not swimming. In `water-w.log` he runs to
[5.565, −8.618, −12.191] (3.14 m horizontal); in `water-s.log` he moves
backward to [−0.088, −5.434, −13.115] (4.27 m horizontal). All remain in
`sham-vista-building-collapse-post`, without fatal script exceptions or
missing natives. The installed-disc release adapter suite passed **100/100**.
These results supersede the false swimming in the previous section. The
view now shows the party, but the courtyard remains severely overexposed.
The idle snapshot reports 390 placed/visible effects, 96 live, with multiple
ground-fog emitters within 4 m. This is a diagnostic lead, **not a proven
cause** of the blown highlights. No shared lighting/effect settings were
overridden to force the image to match. This does not establish correct
companion handoff/eyes, or progression beyond the courtyard entrance.

## Courtyard whiteout: discard the particle hypothesis for this shot

Kept the same release binary, normal route, no-input endpoint and frame
6680. `ND_DIAGNOSTIC_EXCLUDE_VFX_MATCH` filters matching drawable effects
*after* normal selection so farther effects cannot backfill; script-visible
spawners remain present. Empty/unset leaves production behavior untouched.
The original camera (including FOV), player position, pose state and task
were identical in all three trials.

| Draw filter | Live effects | Particles actually drawn | Image median luma / 255 | Luma ≥245 | Mean absolute luma change / 255 |
|---|---:|---:|---:|---:|---:|
| none | 96 | 231 | 229 | 34.65% | 0 |
| `temple-trap-ground-fog/` | 64 | 210 | 229 | 34.66% | 0.05 |
| `*` (all) | 0 | 0 | 229 | 34.66% | 0.06 |

Image measures use RGB output downsampled to 320×180 and BT.709 luma
coefficients on the displayed byte values. The foreground and background
are visibly still washed out with zero particles. **Particles are not
the main source of the excessive brightness in this shot**; do not delete
fog emitters or turn down their intensity to mask it. This does not test
other scenes, scene-distance fog, irradiance/light-map decoding, or
tone mapping and eye adaptation. Those are separate from particle VFX.
Next compare scene-linear input before tone mapping with the final output,
and confirm the selected probe/render-setting volumes against original
courtyard assets. This investigation did not edit the shared lighting code.

For reproduction use the 6680-frame idle command above three times, setting
`ND_DIAGNOSTIC_EXCLUDE_VFX_MATCH` to empty, `temple-trap-ground-fog/`, and
`*` (quoted), with unique saves. Captures and renderer logs:
`iso-{normal,no-ground-fog,no-particles}.{png,log}`; image measurements:
`vfx-isolation-metrics.txt`. The gate is a diagnostic only, not a visual fix.

## Courtyard exposure: first bad stage and fix

The same continuous input track reaches `sham-courtyard` at frame 6680,
time 106.816 s. Read back the actual GPU scene (RGBA16F), bloom (RGBA16F),
1×1 exposure meter (R32F) and encoded PBR output (RGBA8); retain the
ordinary published PNG separately. Both runs use exactly the same player,
pose state and presented camera. The raw scene and bloom buffers before
and after are **byte-identical**. Their SHA-256 prefixes are respectively
`415ee2e858941224` and `4adc9f6ff99bb57c`. Neither a screenshot gamma
change nor a particle correction explains the before/after difference.

The original `render-settings.bin` records
`*sham-courtyard-render-settings-{01,02}*` both specify exposure method
0 at +0x4B0 and manual EV +3 at +0x4BC. PPU 0x7BADC0 distinguishes modes
1/2 and 3 from 0. At **0x7BB020**, mode 0 loads the record's EV, evaluates
pow(2,EV) (the base is the float 2.0 from the executable's table), and
stores the gain. The HDR setup 0x782FF0 reads this gain; the area filmic
bias at +0x4EC is separate. CrySirror instead forced automatic metering:
the active meter read −7.48067 log2, producing **45.47×** gain rather than
**8×**. The original courtyard curve bias remains +0.9 EV in both cases.

Read the method instead of guessing from a location, and for original
manual records use the existing fixed-EV renderer path. Do not change
the shared renderer's exposure defaults, light bake, curve, output
encoding, or textures. Non-manual and unresolved cross-method blends
retain the existing approximation. Of 238 typed records in the installed
module, 185 specify method 0, 52 method 1, and 1 method 2.

| Sample in same 1280×720 shot | Final RGB8 before | Final RGB8 after |
|---|---|---|
| Lit pavement (80,590) | 250,250,249 | 187,189,183 |
| Stone in shade (100,270) | 229,228,227 | 108,106,105 |
| Upper masonry (530,108) | 254,254,254 | 233,233,232 |
| Brown fabric (477,347) | 198,161,120 | 72,51,35 |

Values in the table are the GPU's output before the final presentation.
At 57,600 sample positions, independently applying the recorded bloom mix,
8× gain, original Hable curve and a **single** sRGB transfer predicts
encoded post-fix luma to mean absolute error 0.03 / 255. At 320×180 the
ordinary PNG's luma p10/p50/p90 changes **143/229/255 → 44/112/245**;
pixels at luma ≥245 fall **34.65% → 10.27%**. In the 285-frame title
check the same fix changes 23/50/154 → 22/37/125, versus the previously
documented original title reference 21/43/104 (not the same capture).
The release adapter suite passed **100/100**, including the installed
area-mode and transition checks.

**Not a visual parity claim.** The PS3 footage at 69–73 s shows the same
courtyard sequence but not the identical camera. Those reference shots
have luma medians 42–57; the new view is still brighter. Local tree,
pavement, and companion highlights still need spatial/material comparison.
Analytically omitting bloom with all other post values fixed only reduced
near-white luma from 10.57% to 9.35% on the GPU sample grid; bloom alone
cannot explain most of the residual. Do not remove fog or globally trim EV.

Reproduce with the frame-6680 idle command earlier in this note.
For stage readback, create a directory and set `CRYSIRROR_HDR_PROBE_DIR`
to it in the environment. An optional `CRYSIRROR_HDR_PROBE_AFTER`
filters by scene time in seconds; the first rendered frame after the limit
is recorded. With no directory configured, no GPU readback takes place.
Raw files are tight rows (little endian); the packed final rendering
target has no row padding in the exported file. Local proof:
`hdr-{before,after}.png`, `hdr-{before,after}.log`, `hdr-{before,after}/`,
`hdr-suite.log` and `Uncharted2-courtyard-exposure-before-after.jpg`
(left old, right new; both CrySirror).

Separately, ran the normal original boot/menu/New Game route with
`train-wreck-pipe.json` to 16,800 frames before and after. Both ended in
`train-wreck-climb` at [14.855, −19.861, −2.287], same ledge-grab state,
with no missing natives, warnings, or fatal script errors. This is an
opening-story regression, **not a playthrough from New Game to Chapter 25**.
