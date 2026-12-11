# Uncharted 2: recovering from the collapse in Shambhala

Disc: BCAS20097. The input begins at the original `sham-vista-intro`
checkpoint. It reaches the collapsing walkway, then the courtyard, without a
second task selection, coordinate override or forced cutscene completion.
This is not a playthrough from the New Game menu.

## What was missing

A task with a null start lambda is not necessarily empty. At subnode offset
+0x30 the disc stores a state-script id, distinct from +0x38/start and
+0x3c/end callbacks. 120 of the disc's 494 subnodes specify this field.
The native task entry function (0x7e63b0, call at 0x7e6770) creates the SS
process before running the start callback; task finish (0x7e6108) releases
the owned process. The previous adapter never started these scripts. Merely
counting 120 fields does **not** mean 120 sequences have been play-tested.

The adapter creates one process for the current subnode and tears down that
specific process at task end. A task-owned process can refer to itself as a
camera owner without pretending to have a physical spawner. Speech pre-roll
now warms the actual speaker's line without playing it; the later request
consumes the cached sample. When the next task uses the same resident base
level the adapter retains the player, cast, and already streamed geometry.
Previously it could unload and respawn all three at their checkpoint poses,
even when the original transition was continuous.

## Authored order and evidence

1. Play from the vista, reach the original collapse trigger and run the
   building-slide sequence. Load the courtyard. This route uses normal
   movement/jumps, not a launch directly into the recovery.
2. On entry to `sham-vista-building-collapse-post`, run state-script
   `0xcbb1de6d` (disc task record 0x7758). Its update waits for the
   courtyard level **and** for Chloe, Elena and the player to be spawned.
3. Six parallel tracks begin: reset infinite ammo and enable the animated
   camera; play the three performances; pre-read the upcoming dialogue;
   run Chloe's lines; run Drake/Elena's lines; and place post-collapse dust
   at `elena-pos-13`. The dialogue preparation starts with three requests,
   then adds lines at authored frames 14, 157, 184 and 249. Playback tracks
   include the waits at 22 and 214, and Chloe's stop/restart at 279.
   Seven distinct samples were played from their pre-roll buffers in the
   continuous run; audible mix/lip sync and particle fidelity were not judged.
4. Elena, Chloe, and Drake each play their own
   `sha-building-slide-outro[-elena/-chloe]` from `ap-pos-29`. Each clip
   is 13.667 seconds; the script blocks on Drake, not on an arbitrary timer.
   The corresponding three clips carry the same animated camera at sampled
   frames 0, 150, 260 and 408, while their actor roots are distinct.
   There is no separate scripted weapon transfer, attachment, gaze command or
   free-standing handoff in this six-track script. Do not synthesize one.
5. The script requests camera fade-out for its own handle, waits one frame,
   then completes its own task. The next resident task is
   `sham-courtyard-intro`. In the no-input test, Drake stayed at
   (−3.11, −4.58, −16.18) after grounding, rather than jumping back to
   (3.83, −5.54, −14.81). From the same tick range (6501–6680), holding W
   moved 7.10 m from the idle endpoint; holding S moved 4.24 m in a different
   direction. These tests verify restored control, not completion of the
   following courtyard traversal.

The 2013 [PS3 Chapter 25 recording](https://www.youtube.com/watch?v=8TxnhXjYNfA)
shows the three recovering and looking around at roughly 54–74 seconds,
followed by player-controlled descent beside the waterfall and a **separate**
courtyard movie. Comparable character beats are visible in the adapter, but
the foliage/tree silhouette, eyes, hair, costume/materials, and lighting
still differ. Do not use the stills as visual-parity evidence. In particular
the later `sha-enter-courtyard.m2v` must not be mistaken for the in-engine
three-person recovery.

## Reproduce

From the repository root (`UNCHARTED2_ROOT` is the installed disc path):

```sh
cargo build --release --locked -p crysirror-desktop --bin crysirror \
  --no-default-features --features audio,gamepad,nfs,smb
cargo test --release --locked -p crysirror-naughty-dog --features runtime \
  --lib -- --include-ignored
out=$(mktemp -d)
for frame in 4370 4635 6680; do
  ./target/release/crysirror play "$UNCHARTED2_ROOT" \
    --start-task sham-vista-intro --headless --no-audio --frames "$frame" \
    --input-track crates/crysirror-naughty-dog/tests/data/sham-vista-platform.json \
    --data-dir "$out/save-$frame" --capture "$out/$frame.png" >"$out/$frame.log" 2>&1
done
```

At 4370 and 4635 the three original tracks are active at 7.904 and 12.144 s
respectively and own the presented animated camera. At 6680 the original
callback has changed tasks and returned camera ownership. The installed-disc
cast and ownership regression and the existing library tests passed (101/101).
A separate menu/New Game input replay still reached the fixed pipe in
`train-wreck-climb` at frame 16800; this is not evidence that the train
prologue can currently be completed. Both smoke routes had no missing SS
native or fatal VM error; diagnostic warnings, including a still unresolved
courtyard ambience, remain.

## From recovery through the original courtyard movie

`crates/crysirror-naughty-dog/tests/data/sham-vista-to-courtyard-movie.json`
extends the same input with movement and jumps down the ledges beside the
waterfall. It releases all controls at frame 7200 and sends nothing else.
Use it in place of the shorter track above with frame limits 7540 and 14780.

The disc's `sham-courtyard-ingame10.pak` has a player-only trigger named
`task-complete-23`. Its on-enter lambda (0x5f618, code 0x5f628) explicitly
completes **sham-courtyard-intro**, not the similarly named post-combat task.
The replay entered this actual volume and started the next graph task
`movie-sha-enter-courtyard`: at frame 7540 the non-looping 1280×720
MPEG-2 stream was playing at 6256 ms and its separate English XVAG
soundtrack had nonzero decoded peak 0.295. The 164,148,021-byte disc movie
contains 3431 pictures at 30 fps (~114.4 s). It was not manually skipped.
At frame 14780 the video and its audio track had ended; the foreground task
was `sham-courtyard-pre-combat` and the original spawn position was
(28.89, −12.73, 15.64). Adding W at 14600 produced (32.35, −12.96,
14.05) by 14780. Movie pixels are prerendered disc footage, not proof of
model or material correctness in the real-time renderer.

## Parallel courtyard AI and the original combat trigger

The original movie's graph fork starts both the presented pre-combat task and
the background `sham-courtyard-ai` task, which has a script but no level,
movie, audio or custom task callbacks. Both arms converge at post-combat.
Treating the graph as a list silently lost the AI arm. Its resident regional
callback explicitly sends `intro` to script id `0x9d53f754`, not the task
name. `0x7e6770` passes the subnode's +0x30 field to the native process
constructor. Start script-only arms concurrently, keep the same instance
through foreground advances, report their native active state and retire
them at the authored join. No additional AI task is inferred for linear paths.

To reproduce, extend the movie input track with three ordinary controls:
```sh
jq '. + [{"frame":14600,"down":["page_down"]},{"frame":14670,"down":["w"]},{"frame":15100,"down":[]}]' \
  crates/crysirror-naughty-dog/tests/data/sham-vista-to-courtyard-movie.json >"$out/route.json"
ND_TRACE_TASK_WINDOW=14280:15000 ./target/release/crysirror play "$UNCHARTED2_ROOT" \
  --start-task sham-vista-intro --headless --no-audio --frames 15200 \
  --input-track "$out/route.json" --data-dir "$out/continuous-save" \
  --capture "$out/continuous.png" >"$out/continuous.log" 2>&1
```
The trace is sampled before each fixed simulation step; the first resulting
state is visible at the next sample. No new checkpoint launch or movie skip.

| Global tick | Observed boundary in the single continuous run |
| --- | --- |
| 14295 → 14296 | Last sample with the original movie active (228720 ms; expected end 228719), then movie cleared and pre-combat selected, five loads pending. This is the video boundary, not a per-word speech cue. |
| 14349 → 14350 | Foreground ready, side process #94 instantiated, then its state changes from 0x167d4e25 to 0x8e93ac28 in the first update. |
| 14670 → 14671 | W held; Drake moves from (28.885, −12.733, 15.637) to (28.895, −12.733, 15.633). |
| 14958–14960 | The real `regionshape-5483` on-enter sends `intro`; foreground advances to combat and #94, still the same instance, enters its start state. |
| 15200 | `npc-sham-courtyard-1` and `-3` active; no missing native or fatal VM. Combat entry verified, not defeating the encounter or finishing this chapter. |

A direct pre-combat comparison with exactly the same input crossed the
volume before and after the fix: before, its message had no recipient and
the task stayed pre-combat. The direct comparison isolates the cause; the
full replay above verifies it in sequence. Installed-disc regression suite
after the fork/identity change: 102/102, including original region message,
process lifetime, and foreground advance. Separate 16800-frame New Game
regression still reaches the train pipe.

## Real-time recovery: foreground limb and the two live key-cache groups

The large green shape in front of Drake at frame 4635 is part of his draw,
not an extra cast member. A single-tick visibility ablation at 74144 ms
(`ND_CAPTURE_HIDE_ENTITY=74144,1022`) changed 97% of the 110×340 crop at
(70,20), thresholded at 2% grayscale difference. Hiding only Elena (1016)
or Chloe (1007) changed 0% in that crop. Actors, input and camera were
unchanged. This diagnostic must not be used to hide geometry in normal play.

The original `sha-building-slide-outro` animation and `proto` hierarchy
both have hash ef94465d. Frame records are 317 bytes. The first (71-item)
uniform cache fill consumes 963 bits, padded to 121 bytes. The second
(74-item) fill specifies +0x79 and consumes 1564 bits / 196 bytes.
Both fills start writing cache slot zero; interpolation commands between
them consume each group's results. The old decoder both ignored +0x79
and deferred writing joint tracks until *after* the second cache fill.
Reading the authored slice per group and committing joint writes from the
current cache generation fixes the pose without changing vertex weights.

At clip key 364, before/after height in unscaled actor space:

| | Old | Corrected |
| --- | ---: | ---: |
| Drake left ankle | 0.972 m | 0.027 m |
| Drake right ankle | 1.821 m | 0.176 m |
| Pelvis | 1.058 m | 0.926 m |
| Neck | 1.418 m | 1.397 m |
| Mesh triangles with an edge over 4× bind length | 212/34226 | 20/34226 |

Each hip-to-knee remains 0.506 m and each knee-to-ankle 0.394 m.
The official player was run normally from the vista with the same input;
frame 4635 has byte-for-byte equal camera parameters and the same player
position in the two snapshots. Drake is upright and the shin no longer
crosses the camera. The original 2013 PS3 recording linked above shows the
same three-person composition at about 66.5–68 s; frame synchronization
and exact fidelity are **not** claimed. Eyes, hair, skin/cloth shading and
surrounding vegetation still differ visibly. A repeat of the continuous
15200-frame courtyard encounter and 16800-frame train-route regression
both reached their previous checkpoints without fatal or unbound native
errors; 103/103 tests passed with `UNCHARTED2_ROOT` exported, including the
synthetic two-joint, two-frame interleaved program. Single-frame geometry
diagnostic: `LEGS=1 skin_stretch HERO_PARKA_PAK PROTO_PAK COURTYARD_ANIM_PAK sha-building-slide-outro 364`.

### Courtyard encounter: original inputs versus a simulated completion event

The 15,200-tick `loadout-fork` run (same continuous vista input above)
retains the selected chapter's inventory through the movie and arrives
in combat with the original semi-automatic pistol, its eight-round
magazine and two real 600-HP `SlaBeast` processes. Previously the session
never copied `*player-starting-weapons*` in chapter selection and discarded
the inventory on the following level load. The original Chapter Select
path calls 0x7e84cc (see 0x7e5e30); ordinary level reloads preserve the
current saved set, including a legitimately empty one. Rigged
`WeaponPickup` models are not NPCs, never run a patrol, and no longer
get counted as hostiles.

The two guardian spawn records name animations through property 0x388f178a,
copied at 0x1e303c into NPC+0x17e4 and selected for the intro at 0x1b5ef0.
Both are in the retail `anim-sla-base.pak`, hierarchy 0x5e771104.
In the `entry10` controller replay the first actor moves from
(48.22,-5.18,6.40) to (39.28,-7.63,12.05) in 5.23 seconds and the second
from (46.81,-5.07,10.69) to (34.21,-13.51,9.99) in 6.43 seconds.
The `align` motion updates both the drawn root and the hit target.
`shot10-b` records an ordinary controller shot reducing the second
guardian from 600 HP to 593, and reproduced the incorrect post-hit snap
back to its original high ledge.

The separate installed script test delivers actual native death messages
(source 0x1bd7c0 -> 0x7cdab0, event 0x80618d78, type-3 actor name).
It checks the resident courtyard script's local counter at 1, 2 and 3,
and checks that the third dispatch waits the authored three seconds
before it asks the manager for `sham-courtyard-post-combat`. This test
does **not** represent the player defeating the encounter. No full-chapter
or PS3 combat-parity claim follows from it. See `tests-v9.log`,
104/104 including all installed-disc tests.

Reproduce the physical hit from the original pre-combat checkpoint:
```sh
d=target/uncharted2-validation/shambhala-cast-1210
ND_TRACE_ENCOUNTER=1150:1750 "$d/cast-v10" play "$HOME/Downloads/game-Uncharted2" \
  --start-task sham-courtyard-pre-combat --headless --no-audio --frames 1751 \
  --input-track "$d/aim-entry-b.json" --data-dir "$d/check-hit"
```

### Combat and aiming follow-up

The lower guardian no longer snaps back to the spawn ledge when hit: each new
reaction starts at the agent's current pose. Static walls now compete against
the *first surface* of a character's capsule, not its centre. In the
`a13` real input replay the first guardian is hittable when the capsule
surface is before the wall but its centre is behind it. The separate
`b12` replay records repeated hits on the lower guardian at ground level.

Physical weapon pickup now resolves the map in retail `weapons.bin`
(0x4077a4a4) and the placed pickup's positive `ammo-amount`.
The `collect14` run touches rifle 932, presses Triangle and changes from
the pistol to a 30-round AK magazine with 64 total rounds. Pressing again
does not collect it twice. Firing consumes reserve + magazine total, and
reloading cannot invent more rounds. The implemented reach is deliberately
conservative (contact with the player's footprint), not verified as the PS3
prompt radius. Pickups without an explicit positive count, aim assist and
native damage parity are outside this verification.

Holding L1 uses the separate shoulder offsets in `camera.bin`. The
four-metre follow camera used to swing the *aim direction* around obstacles
that were entirely behind the shoulder camera. When aiming, pull the short
shoulder ray clear instead of changing the direction of the right stick;
unchanged free-follow behavior still permits its original automatic swing.

The third guardian is not another copy of the two entry spawners.
BCAS20097 `ss-sham.bin` entry 0x058c4194, code 0x15b94–0x15e50,
starts from the death listener's second kill. It waits two seconds, starts
script 0x719659a8, activates the third guardian and the bola prop, locks
controls, waits for the original bola and guardian animation, restores
killability, removes the prop, throws the scripted grenade, restores control
preset 5 and fades the animated camera. An actual controller run must
demonstrate that the script advances, not just that these instructions exist.

The optional movement-tracker branch is no longer a no-op.
`player-enable-move-tracker(distance, seconds)` (PPU 0x670e1c → 0x575ed0)
captures the current position. In 0x575f1c the timer expiry is checked
before strict **squared displacement**; either switches the tracker off and
both notifications can be delivered on the boundary tick. The original
court script's `send-event … self` must address its own process rather
than a native entity named “self”. An installed-disc test injects the alert
to isolate this branch, observes the real breach/re-arm and the expiry
leading to its flank request. This does not establish automatic detection
or retail tactical behavior. A separate test batches two genuinely distinct
actor death notifications in one VM tick and checks both are counted.
`tests-v18.log`: 108 tests passed, including the installed-disc fixtures.

### Verified continuous courtyard combat clear (release v16 and v18)

The earlier “not yet witnessed” boundary above is superseded for this
encounter. From the single original `sham-vista-intro` checkpoint, the
same keyboard/controller track passes the collapse, recovery and courtyard
movie and reaches ordinary combat. The first two guardians die from player
actions. The original scripted third guardian enters, the sequence returns
control, and the third is defeated with ammunition from a placed pickup.
The original three-second delay expires: the task changes to
`sham-courtyard-post-combat` on frame **24,142** in two production player
runs. The parallel encounter AI retires. Subsequent ordinary movement takes
Drake from [24.122, −13.320, 27.782] to [26.627, −13.082, 28.101].
No checkpoint selection after startup, actor relocation, forced task completion
or injected actor deaths were used by this input track.

From the checkout root (fresh, previously unused save directory):

```sh
d=target/uncharted2-validation/shambhala-cast-1210
ND_TRACE_TASK_WINDOW=23900:24389 ND_TRACE_ENCOUNTER=16300:24389 \
  "$d/cast-v18" play "$HOME/Downloads/game-Uncharted2" \
  --start-task sham-vista-intro --headless --no-audio --frames 24390 \
  --input-track crates/crysirror-naughty-dog/tests/data/sham-vista-courtyard-combat.json \
  --data-dir "$(mktemp -d)" --capture "$d/reproduced-clear.png" \
  > "$d/reproduced-clear.log" 2>&1
```

Recorded originals: `v16-clear-prod.{log,png}`, `v18-clear-prod.{log,png}`
under the directory above. The post-combat checkpoint is a real task change,
not completion of the chapter. The next candidate original player trigger,
`task-complete-19`, lies on a higher terrace; this replay has not entered it.
Sound-transition tag `0x1e38235a` is not evidence of a blocked story script.
This test is not a visual or tactical parity comparison or an audio playback
test. Melee damage and pickup interaction range are not retail-verified,
nor are the full map, automatic alert behavior, or the downstream route.

The upper-terrace trigger was independently resolved, not guessed from its
name. Retail `sham-courtyard-ingame10.pak` on-enter lambda at 0x5dfa8
invokes symbol 0x0028c7af with the node/subnode pair. This is an original
DC function exported by `script-funcs.bin`: it finds the named subnode,
checks whether it is active and completes it. The installed-data regression
`installed_upper_courtyard_region_finishes_only_the_active_post_combat_task`
runs the actual relocated lambda twice: during combat no task changes; during
post-combat the game requests **sham-courtyard-transition**. It tests point
membership against the actual rotated shape, not just a bounding box.
`tests-v19.log`: 109/109 passed. This isolated test does **not** demonstrate
that the player has reached the trigger. A continuous controller extension
reached the courtyard floor [38.26, −13.53, 13.87] at frame 24,936, outside
the trigger. Jumping directly at the wall below the upper terrace did not
reach it. Do not replace this traversal with a task skip. The runner's
[chapter 25 notes, first area](https://www.kirumofu-games.com/gametop/uncharted2_top/uncharted2_chapter25/)
show the route up the right-side platforms then across toward the guardians'
entry. The next passage is blocked by roots; the weight-operated door is later.

### Recovery eyes: source bindings and same-frame A/B

`eyes/before.png` and `eyes/fixed.png` are real 1280×720 release-player
captures, same platform input, same directed camera, same tick 4635 and
same elapsed time (12.144 s) on all three recovery clips. Run from the
original `sham-vista-intro` checkpoint with
`--input-track crates/crysirror-naughty-dog/tests/data/sham-vista-platform.json
--frames 4635 --headless --no-audio` and a fresh save directory.
`eyes/shambhala-eyes-frame4635-before-after.jpg` contains untreated crops
enlarged by nearest neighbour. These are not screenshots from a PS3.

- Hiding the eyeballs alone leaves bright outlines on Chloe and Elena.
  Hiding the lash cards instead removes the outlines. All three use real
  opacity textures; Elena's unblended colour pass was incorrectly shown on
  the whole card. The original lash gains are 0.02 on Drake, 0.05 on Elena;
  Chloe authors a three-channel multiplier (0.0241, 0.0118, 0.00453).
- Disabling only the generic reflection reveals actual iris/pupil colour.
  The three source eyes share the same 64×64 DXT1, six-face local reflection
  texture with seven mips per face; there is no separate corneal mesh in
  these three exports. The adapter uses the six real faces, not scene SSR
  or a sky reflection substituted for them. Source diffuse/reflection gains
  are 0.35/1.65 (Drake), 0.30/2 (Chloe and Elena); the later guardian uses
  a diffuse gain of 1.45, not a normalized glTF tint. Original per-material
  specular gain/exponent are retained for the direct eye highlight.
- At the same eye-centred 50×22 crops, pixels with all three RGB channels
  above 211 drop from 73 to 46, 32 to 15, and 122 to 37 respectively.
  This measures the prior bright pixels, not error against native pixels.
  The lash rings are reduced; the eyes remain too pale and Chloe's hair
  and scene lighting are visibly different from the original footage.
- Actual eye vertices bind rigidly to *distinct* left/right joints, with
  matched native clip/rig hashes: Drake 128/129, Chloe 132/133, Elena
  139/140. Across all 411 frames none of their three original recovery
  clips keys eyeball rotation. Do not infer fixed native gaze from that:
  procedural behaviour, pupil parallax, and PS3 shader parity are not
  established. The same-event console recording shows discernible human
  eyes but is not a calibrated, pixel-matched A/B.
- `eyes/tests2.log`: 111/111 including the original cast, eye atlas,
  local gains, lash coverage/tint and guardian HDR regression.

### Post-combat tick 24390: opaque white foreground polygons

The baseline is the actual user-reported screenshot, SHA-256
`aadf2746869a3de1d6a86619d0886e46ac0a703f002c5c29ca1210d3283962d1`.
The eye-only build reproduces it byte for byte, as does suppressing only
Drake on the capture tick. Increasing near clipping to 1 m changes the
occlusion without improving the underlying materials; normal camera still
uses 0.1 m. Of eight sampled camera rays against 1,256,186 triangles from
the six loaded geometry packages, all seven samples on the opaque white
facets first hit **sham-courtyard mesh 148, placement 1** at 0.151–0.820 m.
The unobscured sample hits distant bamboo at 16.545 m. The close object is
a two-sided *leaf card*, not ice, Drake, or a white HUD layer.

The leaf colour pass 0 uses depth EQUAL (0x0202), not blending. The original
prepasses 1 and 2 both bind the 512×512 DXT1 transparency atlas 0x5e87ac38.
Pass 2 is exactly TEX0 green → output alpha, GREATER (0x0204), reference
0x7f. Previously CrySirror imported only colour, ignoring that depth
coverage. Import now matches the program plus pass/compare state, and
binds the mask to main/depth/shadow draws via alpha test. Of the 262,144
original texels, 160,216 are outside native coverage; none of those
should produce an opaque polygon. The first repair removes some white
polygons and reveals silhouettes; it does **not** cure the still-bright
remaining leaf surfaces. On the unchanged-camera replay pixels with all
channels >211 drop 518,329→413,372; same player, same HUD ammunition 21,
same post-combat state. See `post-occluder/{triangular-ray-hits.txt,
comparison.txt,tests.log,eye-build-before-leaf.png,fixed.png}`. 112/112
tests pass including the installed foliage depth/coverage test.

### What actually obscured the iris (original recovery film, not the later archive movie)

Five independent outputs at tick 4635 isolate the remaining white eyes.
A flat red marker bounded to native UV radius 0.15 is visible on each eye,
at the centre predicted by projecting the animated original eye vertices.
For Chloe those centres are (503,351) and (477,351). Disabling both direct
and indirect light on the marker does not hide it. At those pixels the
standalone direct/cluster contributions were dark, but the standalone eye
reflection was near-white. Reading Rgba16Float before the filmic pass at
(503,351) produced **(0.0079,0.0153,0.0111)** for the filtered albedo and
**(0.0327,0.0372,0.0221)** for the former unlit local reflection. At
(1119,464), Elena's former reflection was **(1.138,1.147,1.138)**. This
was not an absent eyeball mesh or missing RGB texture. All three imported
256² albedos have a near-black central pupil; alpha there is height data,
not a request to cut a hole in the surface.

The source fragment record word at +0 is a byte **length from the
microcode start**, not an offset to the end of the entire record.
The preceding relocation table was being subtracted twice. In Chloe's
original pass 0 the application of the local reflection comes *after*
the old cutoff: +0x810 MAD multiplies TEX3's sample by the same
incident illumination as the eye base; +0x820 MAD applies the radial
corneal term and adds lit, parallax-sampled iris. The terminator with HDR
packing is at +0x890. Drake has corresponding operations at +0x990 and
+0x9c0. TEX2 is the scene AmbientColorSampler in these shaders, not the
material reflection. The host now uses its actual scene diffuse lighting
for this modulation; this does not claim reconstruction of the original
light-prepass buffer. The 0.03 radial limit, 4.5989 displacement, native
g_fPupilSize, albedo alpha-driven normal perturbation and the .3999/.6001
gate come from these programs. No global exposure, saturation, eye tint
or post-capture brightness change was made.

Correcting program length also reveals the final RGB=0 rewrite in the
leaf depth pass and the final alpha=1 write in the conditional hair
coverage pass. Both recognisers now check these actual tails. Installed
regression checks native +0x810/+0x820 instructions and the original
three actors' central iris/height texels. The full suite passes 112/112.
Do not mistake the still-unimplemented Drake-specific head-relative
darkening constants or unverified procedural gaze for verified parity.

### Foliage: coverage and surface lighting are two separate defects

After restoring the depth-cutout predicate, 7/8 tested postcombat foreground
rays still met leaves near the camera. The original bush shade pass samples
TEX0 color, TEX1 green specular mask and TEX13 light, not the scene-reflection
cube. Use its masked directional highlight, tint, exponent 500 and source
backlighting, not generic scene reflections. At the same original postcombat
tick (24390), position, camera and active task, pixel (640,360) changed from
RGB (196,210,225) to (34,51,20); (960,490) from (254,255,255) to (30,37,10).
413,372 pixels had all channels >211 before, 21,794 afterwards. This measures
the submitted buffers, not PS3 playback equivalence; the camera can still enter
the foliage. See `post-occluder/release-24390.png`, `fixed.png` and
`release-leaf-verify.txt` under the same validation output.

### Cast skin and winter clothing: blue-white spots at tick 4635

Native geometry rays in the exact recovery pose hit Drake's original
`hero-head/default` at pixel (426,234), `hero-parka-cloth/dirty-low`
at (233,508), and Chloe's `jacket/default` at (460,462). The cloth
albedos at those UVs are brown (65,42,29) and gray (66,65,66); Drake's
authored frost-mask texel is black and Chloe's snow-mask texel is 2/255.
The original cheek highlight mask is only 8/255. These are not white decals.

Render the original input track to tick 4635 and isolate forward shader
terms: compared with the normal output, environment specular alone still
produced 227/235/243, 168/186/213 and 233/239/246 at those three sites.
The term before scene SSR was identical there; all other lighting combined
gave 48/32/23, 69/38/22 and 65/55/50 in the diagnostic runs. Each run's
terminal simulation time, camera and cast animation tracks match. These
are final encoded pixel values from separate render modes, not additive
linear-light components. See `cast-white/f4635-channel-samples.txt`,
`original-posed-ray-hits.txt`, and the original pass binding/program dumps.
The auxiliary raw captures under `term-*/` represent an earlier rendered
subframe; they are not used as coordinates of the final frame.

Drake's original skin pass reads light plus a *green* mask (TEX7,
0x276fc7f3 at +0xb90; MAD gates the highlight at +0xbb0). The jacket uses
TEX6.g (0x455ff5c5), Chloe's winter jacket TEX5.g (0x94ecfdf0). Only the
normal/prepass, ambient color, wet or occlusion global texture slots are
bound, not the host sky/probe/SSR used by generic GGX. For these skinned
families, transport the author's mask, strength and Blinn exponents
(including skin's secondary lobe), and tint when present. Evaluate them
under the host key and clustered lights, not as ambient chrome. The host
irradiance field, wet/snow wrinkle layers and directional extracted-light
model are not a complete reproduction of either original fragment program.
Hair and eyes with a genuine material cube are deliberately excluded.

The normal Metal player after this material change renders the cheek spot
(230,235,243) → (50,34,26); brown sleeve (185,192,214) → (69,38,22);
Chloe jacket (233,238,245) → (79,72,73); hem (242,246,250) → (32,30,30).
The nearby cheek control changes only from (88,65,49) to (85,61,43);
the background control is unchanged. Elena's hair lit pixel stays
(251,252,253), as intended for this scoped change, not as an acceptance
of its lighting. Drake's pale upper neckline is not proven correct either.
See `cast-white/masked-4635.png`, `masked-frame-verify.txt`,
`shambhala-cast-material-4635.jpg` and `masked-motion-verify.txt`.
The installed-asset suite passes **113/113**. A separate real-Metal
green-mask/finite-light test proves the effect retains direct highlights
with a green mask, removes them with a magenta mask, and does not render
an ambient reflection when the scene environment is the only light.
Six shader-library tests also passed. No retail PS3 pixel-match claimed.

### Hair opacity, local strand reflections and skin depth

Production playback from the original Vista checkpoint, same input replay, frames 4605/4635/4670. Disk artifacts: `target/uncharted2-validation/shambhala-cast-1210/hair/`. Compare `../cast-white/masked-4635.png` with `depth-4635.png`; the other two frames are independent neighboring runs. No per-image exposure or tint edits. `confirmed-matched-poses.json` compares camera, cast and simulation time. The intermediate `strand-4635.png` exposes the missing **face depth** and is not the corrected result.

- The package-relative pass ordinals differ on Drake and Elena but execute the same green-channel coverage program. Bind their real transparency masks, retain the separate opaque scalp, and compose Elena's fine mask at the higher authored resolution before the production downsample.
- Elena binds a real reflection cube, noise-shifted strand highlights, authored tint and normal map. Drake uses strand lighting but does not bind that reflection cube. Use those distinct paths, not generic material reflections. The host tangent basis and incident environment estimate are not a literal PS3 light-buffer reconstruction.
- Enabling transparency alone exposed rear-head strands drawing over faces. Posed mesh rays recorded in `intrusive-mesh-rays.txt`: at (422,190) the skin is 2.5722 m from camera; the rear hair card is 2.7577 m away. The face emitted two unconditional sampler-free depth variants. Its color variant’s blend bit did not make the underlying head transparent. Restore the depth contribution only for matching skin variants.
- Frame 4635: forelock gap (434,133) sRGB (46,34,24) → (115,78,46); Elena hair (1085,403) (251,252,253) → (81,67,42); foreground face (422,190) (163,107,67) is preserved instead of being obscured. This is not a claim about original shot pixel parity, perfect per-strand shadows, facial animation, or hair highlights across the title.
- The installed regression validates opaque face/scalp versus masked fringe, the real mask and original strand/cube bindings on both characters. 114/114 adapter tests, including installed-disc regressions, passed in the hair-only build.

**White wedge under Drake's fringe (follow-up).** This was a second, separate material: the opaque skinned head-backing insert referencing `shambala-creature/base/black/default`. Its source lighting pass specifies black `g_cDiffuse` and has no local specular input; treating it as default white produced the wedge. Archived raw draw-program and posed depth hits in `hair/fringe-white-{source,owner-rays}.txt`. At pixel (455,116) this insert lies 2.5933 m along the camera ray, ahead of the nearest fringe card at 2.6039 m; (478,128) also first hits the insert, whereas (505,146) hits no cast geometry. The production correction honoring the zero diffuse factor changes the first two pixels from (234,232,227)/(229,226,220) to (22,16,12)/(32,25,19). Same simulation, camera, and input, with separately repeated captures `backing-{4605,4635,4670}.png`. This is not a correction to the outdoor background or a claim that the remaining forehead shape is authentic. A/B: `hair/fringe-backing-before-after.jpg`.
