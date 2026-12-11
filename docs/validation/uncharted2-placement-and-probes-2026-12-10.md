# Placed level skinning and title lighting, 2026-12-10

Release player, Apple M4 Max / Metal, 1280×720. These are runtime captures
from the installed game, not GLB previews. Original disc assets and extracted
screenshots are not redistributed in this repository. This pass does not claim
full title, chapter, water or character fidelity.

## Two sources of conspicuously floating scenery were actually the same bug

In the vista approaching Shambhala, the two large dark shapes overlapping
the upper/left sky in the user capture are two instances of backdrop
prototype 10, using `levels/temple/stone/tmp-stone-column-to-moss/tmp-pillar-stone`.
The engine read their rigid placement (+0x40) but not the original deformation
palette (+0x10). These are six 3×4 row matrices per instance; the native mesh
stores each vertex's weighted influences. The two instances do not share the
same translation or rotation. We now apply each weighted pose before the
instance placement, including normals. Rigid geometry and individual physics
bodies are not snapped, shifted or hidden. Equal poses share output geometry.

Reproduction: `crysirror play GAME --start-task sham-vista-intro --frames 180
--headless --no-audio --data-dir EMPTY --capture vista.png`. To inspect both
rocks at the user angle, set `ND_CAPTURE_CAMERA` to a JSON array with time
2864 and camera eye (−199.1340,46.2166,−61.5499), target
(−196.3315,45.8422,−60.5469), up (0,1,0), vertical FOV 58.71551, near/far
0.1/20000. Only the camera changes on the last frame. The once-dark pixels at
(709,72) and (491,184) now expose the sky: RGB (18,28,34) → (81,173,228)
and (10,17,25) → (85,132,177), respectively. This is a matched port A/B, not
a synchronized original console frame.

The same error affected the courtyard grass strip (`sham-courtyard.pak`,
mesh 125 instance 1, `shm-grass-gen/default`). A grass tip well above a
collision floor is not sufficient evidence. This particular instance has 62
connected blade patches across 422 vertices. For each patch we locate a root
proxy (midpoint of its two lowest vertices in the given pose) and raycast
against the **placed original terrace stone**, not an imaginary flat floor.
Before: all 62 proxies were 1.77–2.30 m above stone (median 2.19 m).
After: −0.199 to +0.019 m (median −0.06 m), without altering the grass asset,
opacity or count. In the unchanged courtyard camera the strip is no longer
hanging in front of the stone. This is not a blanket statement about every
plant, particle or prop in the chapter.

Installed regressions:
- `installed_vista_places_the_two_rock_columns_with_their_own_skin_matrices`
  checks independent native matrix calculation and the actual GLB round trip.
- `installed_courtyard_grass_roots_meet_the_placed_terrace` checks each root
  and the exact material and placed terrace.
- Private captures: `target/uncharted2-validation/ultra-1210/`:
  `pose.png`/`pose-after.png`, `grass-before.png`/`grass-placed.png`.

## Title: the foreground willow needs local, directional light

The `title-vine-d.pak` color program samples a bound `AmbientColorSampler`
at FP+0x1e0 using its final shading normal; direct light and ambient occlusion
are separate. In the title scene, selecting an explicit RGB ambient on the
whole level had collapsed that directional signal. 874 native probe records
are present in `menu-temple.pak`. The actor origin (−78.59,33.53,−26.40)
is 7.37 m from the menu camera. The new path samples the field at the drawable,
carries SH coefficients once per entity through existing clustered-light GPU
storage, and evaluates them using the final world normal. It needs no extra
fragment binding. It does not replace the normal material, screen AO, direct
sun, fog or exposure. The two RGB SH sets are still summed and interpolated
using the existing inverse-distance approximation; this is **not** a verified
reconstruction of the complete PS3 probe generator.

Normal boot through Press START, frame 2050, with the existing
`target/uncharted2-validation/title-1127/input.json`, an empty data dir per
run, no camera overrides. Fresh release screenshots `title-current.png` and
`title-local-sh.png` have identical final cameras. Only entity 286 (the willow)
has a local probe. 17,588 pixels changed by ≥8 channel levels. On the 63,820
pixels changed by ≥2, mean RGB is (14,22,17) → (21,26,17); the available PS3
video averages (44,49,26) in that mask. The media reference is a matching
composition, **not** the same animation phase or a calibrated framebuffer. A
7×7 crop at (890,385) changes (2,4,2) → (17,16,3); stone at (100,303) and the
foggy pillar at (670,378) are unaffected. The willow is less uniformly dark,
but the gap to the reference is still visible.

## Same-camera comparison for Press START, not a brightness workaround

The old title camera took its position and orientation from the `menu-temple.pak` boot table and the FOV from the separate `menu-temple-ingame10.pak` live spawner. The two positions differ by about 14 cm and their orientations differ. On the PS3 video still's left statue, 14 independent 51×51 bandpass templates were offset from the port by 19–25 horizontal and 13–15 vertical pixels at 1280×720. The center HUD was already within two pixels. Reprojecting the first three independently raycast stone points from the boot camera to the native spawner predicted offsets of about (+23,+12) without fitting the screenshot. The normal startup now uses the complete live `menu-camera-1` (including up vector and original 75° horizontal FOV). In a new frame-2050 capture, all 14 left-statue templates align within two pixels horizontally and vertically, versus the same owner-supplied video reference. This is a perspective fix, not proof of matching light. At (100,303), for example, the release shows RGB (129,121,110); the reference is (166,169,156), sampled over 7×7 on aligned geometry.

The original layered normal prepass uses `T×N` with the source tangent's sign, the mirror convention to glTF. Layered Blinn draws retain and convert the original packed tangent instead of recomputing it from UVs. On the live-camera frame, suppressing only the transfer affects 2,739 pixels by at least two channel values and 161 by at least eight. This is a local surface correction, not the principal scene brightness difference. The native irradiance-to-albedo lane now carries bare authored irradiance for the recognized painted wall/column resolve. An earlier unshipped diagnostic unnecessarily removed the gold path's ÷π despite its importer already multiplying by π: those overbright results were rejected.

The particle group's original :tint at +0x440 was also incorrectly applied to all scenery. Remove that world-wide use: title particle tint is white, but the Shambhala vista's is (0.46,0.69,0.90) and its sun is separately (1.03,0.93,0.70) × 3.25. Normal headless frame 180 no longer applies the cyan film to the entire world; this does not model the particle shader's tint. Private captures, native source selections, material A/B and template scores: `target/uncharted2-validation/ultra-1210/{title-live-camera.png,title-live-camera-comparison.jpg,align.log,align-live.log,vista-scope-before.png,vista-scope-after.png}`. The release including original camera, tangents, painted-surface resolve and particle scope passed all 152 adapter tests with the installed disc.

## Title: separate the static vines, the cloth band and depth fog

The hanging foliage built into the background is **not** the foreground willow
actor. Its first color pass reads the original surface normal and FACE, and
uses a backward direct-light lobe colored by the production material. The
narrow FP matcher checks both operations and the actual bound screen samplers.
The ingame live camera, albedo, sun, exposure and fog were held fixed at frame
2050. With the RGB-difference threshold at 4, the 9,792 affected pixels
changed from mean (31,33,19) to (37,39,20), compared with (105,114,50) in
the reference. This is an improvement for the vine, **not** title parity.
The port A/B is `title-live-camera.png` vs `title-live-transmission.png`.

The native F16 fog resolve (post-56 FP 141, +0x90/0xb0, +0x140/+0x160)
uses forward view depth from the depth buffer, not the length of the spherical
view ray. Both geometry and transparent VFX now use that coordinate for the
native Gaussian fog. The ordinary radial Gaussian remains available for other
formats. In a fresh normal boot, frame 2050, the central band was virtually
unchanged, while the lateral edges became less fogged. The central brightness
error is therefore not explained by this correction. No exposure/curve
parameter was adjusted. The noise modulation and the selection of the
original post pass are not established by this A/B.

Direct draw isolation at 32,784 ms, separately for each of eight animated
cloth actors, identifies the bright central orange/cream band in the reference
as two moving banners in front of the masonry. Removing only entity 280
(simple-actor-7191) alters 45/49 pixels in the 7×7 patch at (670,378); the
adjacent left band belongs to entity 277. A static-only raycast reaches a
pillar at 18.2 m *behind* 280, so that patch cannot measure the pillar's fog.
Neither this capture nor its omission is a production change. The title
projects wood, masonry, multiple leafy materials, cloth and shafts onto
neighboring pixels: do not calibrate brightness against an unspecified
`green` or `fog` rectangle.

The foreground cloth's first production pass is a separate, matched diffuse-only program. It samples the two real striped sRGB albedos, directional ambient, screen AO and the sunlight visibility buffer; its vertex program raises the second mask channel to 2.2 **before** interpolation. The eight live banner instances now receive the original local-probe data. In the same two central banners the 9,712-pixel visibility selection changes mean (70,64,47) to (62,59,43), versus (148,132,87) on the reference. The cloth pass and the real Metal view-depth fog regression both pass; **the central band got darker, not fixed**. The complete adapter run passed 153/153, including the installed original banner GLB test.

For diagnosis, use the optional HDR capture directory with a named surface channel on a reproduced frame. It captures albedo, cosine / shadow visibility / AO, incoming solar RGB, indirect multiplier, resolved solar contribution, summed pre-fog RGB, effect id / fog / front face, or the world point. Diagnostic surface captures omit the additive particle draw; reading from a buffer called “opaque” *without* that isolation had added gray sunlight shafts even to the albedo/debug ids. The control with the normal production route differs from the prior normal capture by at most 1/255 at one channel. The adapter/world clock here is 32.784 s; the final GPU scene clock is 27.936 s.

At pixel (670,378), effect 23 reads the original cloth at world (-71.50,34.34,-15.12), cosine 0.230 and visibility zero. The camera-facing gold at (100,303), effect 11, has cosine 0.569 and full visibility. Tracing from the first GPU world point toward the authored sun intersects the original bronze canopy at 0.37 m and stone above at 4.27 m; the adjacent cloth (600,370) has a bronze hit at 1.53 m. The gold control has no static hit toward the sun. This rules out a globally dead sun and establishes real occluding triangles, not that the native shadow pipeline uses every one of them. Over the primary 7×7 cloth patch, independently resolving the observed scene/bloom and original curve gives RGB (55,55,36) against the actual (55,54,36). Hypothetically bypassing only the blocker gives (99,86,58), versus (210,194,134) in the video. Removing all shadows is neither justified nor enough. Private evidence under `target/uncharted2-validation/ultra-1210/`: `raw-real-metrics.txt`, `sun-cast-actual.log`, `sun-limit.txt`, and `title-banner-A-B-ref.jpg` (diagnostic, not a visual-parity example).

## Foreground cube and the limits of that correction

The retail SPU AmbientCubeMap routine evaluates the convolved nine-term diffuse SH quadratic and up to three clamped directional terms, then packs the result into a cube. The final foreground willow and cloth programs multiply albedo by their cube sample directly; there is no second Lambert /π on that input. Removing only that second division, with the same title input/camera, original AO, sun, exposure and fog, changed RGB means on 65,200 willow pixels from (51.0,40.0,29.1) to (62.2,50.4,31.4), versus (67.5,58.2,33.8) in the reference. The mean absolute reference error decreased from 24.60 to 21.05. On the central cloth mask it changed only 69.56 to 69.24. The gold control is unchanged (31.29). The original actor-fill pair in PPU sub_755AE0 is conditional: the original PM headers for these foreground cloth and willow assets have the enabling bit clear. Do not add those lights globally to make the screenshot brighter. A Metal regression feeds the foreground resolve a neutral albedo with two known signed-SH irradiances and checks the readback. Artifacts: `title-native-cube.png`, `title-native-cube-A-B-PS3.jpg`, `cube-ab.txt`, `title-pm-flags.log`, `test-metal-cube.log`. This still does not reproduce the reference's illuminated banners or left statue.

## Native foreground query and an independent output-color control

The original foreground SPU traverses the serialized KD tree (LIGHT_TABLE_1+0x3c, eight bytes per node, positive child first), searching radii 4, 8, then 16 for up to 32 candidates. In the ordinary prop mode it weights its five closest candidates by squared linear falloff. This is not the host's former inverse-square grid search. For a single valid table at zero level origin the adapter now consumes that tree; an unrecognized/multilevel field retains its previous path. The original higher-quality near mode also requires a per-instance flag, not camera distance alone. Independently checking the original package gives ordinary-mode nearest IDs 869,873,868,866,865 at the right banner origin, and 529,524,523,528,845 at the willow. The installed native test covers two banners and the willow. All 154 adapter tests pass. At the fixed validation frame, central cloth mean RGB changes (64.3,61.2,45.4) to (66.0,62.3,46.4), versus (148.3,132.6,87.3) in the reference. Gold is unchanged; the correction is not the source of the large original illumination difference. Private artifacts: `title-foreground-kd.png`, `title-foreground-kd-A-B-PS3.jpg`, `kd-ab.txt`, `test-foreground-kd-all.log`.

A separate check compares native menu texture 0435780a with the registered reference, using the **red channel** of native mask 9f98c4fa and only fully opaque interior texels (7×7 erosion, 47,314 pixels). The released port exactly reproduces the original texture bytes on those pixels; reference-vs-texture MAE is 12.3/255 unfiltered. In 9,339 interior red-logo texels with equal small spatial filtering the reference-vs-texture MAE is 6.1, versus 61.3 if the undecoded texture bytes are gamma-encoded again. Do not use that transform or an exposure change on the entire final screenshot. This control does not establish the original blend state on transparent texels, nor does it fix world lighting. `ui-logo-calibration.py`, `ui-logo-calibration.log`. Retail UI edge and 3D scenery remain separate.

## Native sun visibility is not the layer mask

The matched dual-Blinn VP (fingerprint in `rsx::blinn_mask_slots`) copies
v8.w to TEX5.w and v8.rgb times the vertex-light scalar to TEX5.rgb.
The layer mask uses an independent attribute v4.x. Gold FP34 reads both
world-normal T12 and diffuse-light T13; its 0xf0/0x100/0x150 sequence is
`bakedSun + (T13.a - bakedSun) * lodWeight`, before multiplying the
sun colour and normal cosine. On the same `menu-temple` raw draw (mesh 0,
group 6), 2,035 of 2,348 placed values are not one, and 2,283 differ from
the paint mask. Under exactly the same VP/FP fingerprint, seven title
groups have 7,354/9,387 nonunit values and seven gameplay temple-entrance
groups have 31,174/34,877. These are counts of the decoded vertex entries,
not unique positions. The old GLB export always wrote 1 in the fourth
lighting lane, then put the layer mask there. It cannot represent both.

The original pass parameter is `g_vLodLerp`, dynamic semantic 0x69
(`ShaderLodLerpFactors` in PPU diagnostics), patched at FP 0x120/0x140.
It is not the constants embedded in the unpatched FP. The regular PPU
0x72fd74 path supplies the final shadow range minus 5 m, then the final
shadow range, to gather; the alternate global debug override at 0x72f788
is not the normal path. SPU DpMeshGather 0x88fc..0x8934 computes
`slope=-1/(end-start)`, `bias=1-start*slope`. FP 0x50/0xe0/0x110/0x130
computes `clamp(slope*length(world-eye)+bias,0,1)`; the saturate bit is
present in raw word 0x83401088. The 0x7a4780 PPU pass constructs either
normalised or explicit cascade ends. For the title: four automatic
cascades ending at 20 m. For the sunny gameplay temple entrance: four
explicit ends (6,12,24,54 m), even though the nominal range is 50 m.
Prototype DP shader LODs 20/25 and 50/55 are a distinct facility, not
the end points of this pixel-local shadow blend.

The matched material carries the new separate scalar `_BAKED_SUN` through
GLB import and GPU interpolation. The foreground cloth FP is a different
program: at 0x1b0..0x1e0 the fallback is 1, with the same LOD factor,
not static vertex visibility. Neither change brightens surfaces by fiat or
affects ambient, albedo or fog. Unit distance/control: for a 20 m final
split, dynamic weights are 1, 0.5, 0 at 15, 17.5 and 20 m. The (100,303)
near title gold face is only 5.2 m away, and cannot be corrected by this.
This does **not** show that the original T13 producer and CrySirror's generic
cascaded shadow map are equivalent. Those are independent parts of the pass
chain; the port still does not implement original T12/T13 as render targets.

In the 1280×720 normal Press START capture at frame 2050, 12,654 pixels
change by at least three display levels. The 13,440 cloth samples inside
the 15–20 m handoff move from mean (62,55,40) to (74,62,45), versus
(137,116,76) in the reference. All 244,845 nearer gold pixels change by
less than three. The independent normal sunny-temple view changes by ≥3
at only one pixel. 154/154 installed adapter tests passed.
Capture and test records: `visibility-title-comparison.jpg`,
`visibility-differences.log`, `test-native-visibility-all.log`.

## The translucent shafts premultiply radiance by the world mask and depth

The installed BCAS20097 `general/particles/godrays-fog/default` normal
passes (techniques 0 and 1, both main permutations) use fragment 0x1e.
In original bytecode the six green-channel T0 samples are pair-summed and
weighted at +0x330, +0x3a0..0x3c0 (per-product scale 5 = half), using the
normalized absolute view axis. +0x3d0 calculates saturated soft depth;
T1 is the colour texture. +0x440 multiplies interpolated vertex alpha by
the weighted mask. +0x470 saturates that product times the depth factor.
Crucially +0x480 applies the result to **RGB**, +0x490 forcibly zeroes
outgoing alpha and +0x4b0 clamps the emitted color nonnegative.
The pass has native ONE,ONE blend factors, so its emission does not
extinguish opaque scenery behind it. The previous direct-additive path
computed the mask but added unmasked RGB. Treating that mask as screen
coverage in a later compositing experiment was wrong too: it subtracted the
opaque world beneath a rectangular card. The adapter now recognizes the
program's terminal math and routes it to the shared masked additive shader.

The PPU `0x6b2b8` schedules high-resolution background, main pass, possible
low-resolution target clear/composite, high-resolution foreground. The PS3
manager's low-res composite binds a particle-colour source, two depth buffers
and a nearest-filtered particle-colour source. This change restores the common
ordinary material's output, not adaptive low-res rendering or every particle
material; the ordinary port still renders these shafts on the full-size target.

Normal startup to Press START (frame 2050), fixed input, fresh isolated data.
Before: `visibility-after-title.png`; after: `shafts-masked-title.png`;
PS3 reference: user-provided `222.png` (not a calibrated buffer).
The top shafts region x=[280,765), y=[0,105) goes from mean RGB
(117,112,98) to (81,77,65), vs (85,88,68) in the reference. Mean absolute
error there falls from 29.52 to 15.79. The upper-left roof error falls
from 8.38 to 4.99. A middle-beam sample is now slightly farther from the
video. The central banners are darker with the stray emission gone and
still need physical illumination; the near gold face is nearly unchanged.
Across the frame 246,911 pixels differ by at least three levels.
An independent real gameplay temple view has zero differences ≥3, maximum 1.
Artifacts: `shaft-godrays-fp`, `shaft-vp.log`, `shaft-comparisons.log`,
`shafts-mask-title-comparison.jpg`, actual boot logs and captures.

The complete installed adapter suite (154) and the isolated Metal VFX suite
(6) passed, including a depth-tested card with different mask and background
values in the same draw.

## Material direct sunlight uses the original light-database units

The normal world update (PPU 0x6fb38 → 0xc29d8) refreshes the primary record
from the active render settings. The normal per-model light setup 0x755ae0
builds a 656-byte LightDatabase; its 0xc49c8 helper calls 0xc32f8 to fill
the first 32 bytes. 0xc33d8..0xc34ac multiplies each RGB component by the
authored directional intensity and raises the product to the power 2.2,
then stores radiance at byte 0 and normalized direction at byte 16. The
exponent is a constant, not an artist's post-process exposure. The debug
override at 0xe9b5f0+0x285 is normally initialized to zero. A separate
producer at 0xc38c0 emits the linear product instead; this conversion must
not be applied to every reader of the global sun. The dual-layer static
Blinn, foreground directional-cube willow and foreground diffuse cloth
programs all consume dynamic semantic 0x0c plus those light record offsets.
The adapter now exports its material radiance separately, and only those
decoded programs use it. Fog/particles, generic surfaces, albedo, shadows,
tone, metadata and all other light inputs are unchanged.

Example input [7.70,6.89,5.71] becomes [89.14,69.86,46.23] at the title;
courtyard [0.840,0.931,1.015] becomes [0.681,0.854,1.033], not uniformly
brighter. On a fresh normal boot to Press START, frame 2050, 117,747 pixels
differ by >=3. Against the PS3 video reference, mean absolute RGB error
on the cloth-owner mask (10,425 pixels) drops from 78.27 to 33.44; the gold
mask (85,605) from 32.70 to 21.79. A sunlit central 7x7 patch changes from
(73,64,41) to (196,166,108), compared to (210,194,134). Shaded foreground
cloth barely changes (34.94→34.40 error), some statue highlights are too
white, and luminosity/color through the foreground and depth still differ.
The logo control has zero pixels changing by >=3. A second real gameplay
capture in war-temple-1-after-pillar-topple is byte-identical at frame 180;
it is a negative control, not evidence every surface received this path.
Full captures/code/metrics: material-key-title.png, material-key-temple.png,
material-key-title-comparison.jpg, native-material-light-code.md,
material-key-native-code.s, key-metrics-title.log under the validation run.

The material-key change passed all 154 adapter tests against the installed
data. The independent Metal surface test passed with unchanged generic PBR
red light and independently green authored foreground light (1/1).

### Shared textured atmospheric scattering (independent of the material-key fix)

The retail fog pass is not just the Gaussian depth/height opacity.
`0x77cc60` gates its pattern producer on the area's float at +0x1d8.
`0x7853b0` registers the semantic `PostFogNoiseSampler` with slot 4.
Technique 2 of `post-56/f16-resolve-fog` (FP136) references T0 texture
0xf9474861: a 512×512, ten-mip ARGB8 authored fog pattern. Its sampler has
zero RGB gamma bits (in contrast to the 0x700000 colour-map sampler). Of
the four stored bytes, the first three are identical on every texel. No
random texture, leaf material, exposure or world sunlight is substituted.
The CPU writer projects the far (0x1dc) and near (0x200) world scales
independently; drift comes from +0x1e8/+0x20c in original 30 Hz frame units.
FP136 combines the products of three texture projections at ten far-ray
positions with the three near samples. The near/far weight is
`0.3+0.5*saturate(viewDepth/nearFade)`; its final operation is
`1+level*pattern`. The post resolve FP142 reads the result at +0x110 and
multiplies fog RGB at +0x280. Opacity is computed separately (+0x310/0x320).
Native inputs: title level 6, ranges [84,59,63]/[18.2,18.5,18.9], fade 40;
war-temple sunny-record level 6.5; sham-vista's record level 0. The
title floor fog is separate and starts at Y=-109.434; its mere presence is
not evidence for the foreground haze. Fog sprite/shaft coverage and sky
fog use other paths.

### River source audit (NOT a completed visual water port)

In `sham-vista.pak` water bodies 475/476 have real WATER_DATA geometry,
not just collision boxes. Their unrendered primary surface programs FP297/
302 bind two authored moving normal maps at T0/T1; foam colour/mask T2/T3;
their **own** 128 cubemap at T4 (475 and 476 use different cubes); diffuse
sham-vista water colour at T5; character disturbance T11; opaque scene
colour/depth T13/T14. FP302 samples both T13 and T14 twice at distinct
coordinates, and the cubemap at +0xab0. These are **not** the planar mirror
material already implemented. The port's planar-only receiver predicate
drops both bodies, even where the normal vista replay projects their real
geometry into unoccluded pixels. Trace: `river476-fp.txt`,
`river-sampler-owners.log`, `river-vp.log`, `water-normal-route.log`.
Removing the mirror-only gate without implementing the river program
would just introduce a wrong or static surface.

### Textured-fog verification on the actual title and a normal gameplay replay

Normal Press START frame 2050, independently booted, same published camera,
controls and operating point as the material-key comparison. Against the user
PS3 video reference the full-frame mean absolute RGB difference drops
21.76→18.08. 266,309 of 921,600 pixels change by ≥3 on at least one channel.
For the 14,321 pixels of mixed distant wall/foliage 15–25 m deep in
x=726..895, y=366..560, mean RGB changes (46,40,24)→(87,84,52), PS3
(92,96,52); MAE 48.07→21.35. This is a **mixed atmosphere measurement,
not validation of illumination on individual leaves**. The near willow
mask has median depth 3.08 m (under the 10 m fog start) and its MAE
only changes 21.18→21.02. No gold-mask pixel changes by ≥3.
The pillar-topple camera is an unchanged no-fog control. An actual normal
controller replay from sham-vista-intro through sham-vista-building-collapse
changes original fog pattern gain from 0 to 1 by frame 2850, so the generator
is not a title-bespoke grade. The old gameplay screenshot predates other
changes and is not an isolated A/B.
Installed adapter regressions: 154/154. Metal test: 1/1; swapping the fog
pattern changed scatter color, not transmitted blue surface or near pixel.
Files: fog-pattern-title.png, fog-pattern-title-comparison.jpg,
fog-pattern-sham-story2850.log/.png, test-fog-pattern-adapter.log,
test-fog-pattern-metal.log. Current host uses 1/8-resolution instead of
the native selectable 1/8 or 1/32, and uses scene time times active wind
rather than integrating the phase over a parameter change. Not bit exact.

For the river audit, normal water-render dispatch is PPU 0x798910→0x85ccf8,
not a material pass attached to the collision triangles. 0x85a7c0's
non-rain branch draws type=2 float attributes from an **80-byte generated
vertex**: position at +0 (3), normal +12 (3), tangent +24 (3), binormal
+36 (3), vertex values +48 (4), two UV sets +64,+72 (2 each), followed by
indexed drawing. The package's **40-byte source records** are different
from that generated stream. Binding the raw package records as 80-byte
vertices or treating their world positions as texture coordinates would
produce non-native placement/refraction. This distinguishes the input and
the original producer; no river output is claimed from this trace alone.

### Bronze canopy and the static hanging-vine shader (after the textured-fog baseline)

Use a normal title boot, frame 2050, not an invented camera or the
no-particle lighting diagnostic. Eight world rays at the upper opening
intersect the authored bronze canopy, 9.8–12.3 m, not a skybox. The original
FP42 reads sRGB base and a local sRGB reflection cube; its separate mask
is linear green. The original .9 metalness tints the dual Blinn and
reflection color; it does not remove nine tenths of the diffuse. Both
diffuse and reflection receive light (the cube is not emission). The new
PlacedCubeBlinn recognizer is based on the program/slots, not a prop name.
Within the debug-tagged canopy above y=130 (79,777 pixels), normal-display
RGB error against the PS3 reference falls 13.38→11.69. The red channel now
overshoots the reference (84 vs 75); the whole opening including the
shafts is not accepted as identical.

The far, static hanging-vine FP18 is distinct from the close willow and
from a mixed atmosphere crop. VP passes v8.w and scaled v8.rgb; FP
0x090/0x120/0x130 resolves dynamic screen shadow into baked sun,
0x160 reads LightDatabase directional radiance, 0x180–1d0 applies the
authored back-face extra direct term, and 0x1e0 modulates by albedo. Port
was using generic sun and not uploading the baked sun lane. Only 58 of its
297 original vertices are baked-sun positive. Switching to the real inputs
(without changing fog or exposure) changes normal-display far-vine RGB
from (54,55,35) to (69,70,39), reference (77,80,45), for 42,181 tagged
pixels; MAE 29.66→24.01. Front: 29.97→23.00; back: 28.38→27.73, still
underlit. On the valid 15–20 m subset (6,602 pixels), RGB (100,97,70)
→(111,108,72), PS3 (112,112,73); these averages are not per-pixel parity.
For 7,967 true-vine pixels within 10m, none changes by ≥3. Gold control
MAE 20.31 unchanged. No global fog/albedo/irradiance boost.
Full frame 18.08→17.65. Current generic cascaded shadow is not a dump of
the original T13.w; remaining disagreement is not attributed to absorption.
Sources: upper-bronze-fp.log, upper-bronze-native.log, upper-opening-rays.log,
far-vine-{fp,vp,native}.log, vine-canopy-source.log; captures
upper-far-{title,temple}.png, upper-far-title-comparison.jpg,
upper-far-metrics.txt and upper-far-raw-* under ultra-1210.

### Atrium decomposition and native camera processing

A second normal 2050-frame Press START boot isolates transparent draws from ordinary
geometry without changing materials, camera, exposure, tone curve, or file assets.
At (590,32), RGB is 124/118/99 normally and 36/37/25 for geometry alone;
upper-ROI averages are 97/89/71 vs 42/40/27. At (500,500) the difference is
under one display code. The bronze eave is real, but a large part of its apparent
brightness at the highlighted position comes from transparent layers in front of
it. This experiment does **not** apportion that contribution to individual emitters.
See `upper-atrium-metrics.txt` and the raw same-frame captures. The installed
adapter suite passed 154 tests; independent real-Metal tests passed for the cube
mask/no-emission and the static foliage light versus the generic light.

The original global normal/manual DOF switches (PPU 0xc93c4/0xc93c8) are both
initialised on. The normal post job constants writer (0x782ff0, DOF 0x783538ff)
uses render-settings +0x5dc and +0x5f0..0x60c, with a separate disabled branch;
the zero radius at +0x5d8 is not read in this path. Title's authored near 2.0–4.09781 m
falls from 1 to 0; far 10–21 m rises from 0 to .55. The linear contribution in
its nine-entry weight table is 1.0; the base is 1/9,2/9,...,1 at native 0xe19770.
The producer passes constants with a 384-byte job; the native post-processing SPU
loads the nine values at 0x790c..0x796c. Real retail fallback FP35 separately
mixes two pre-tonemap color buffers using the depth curve; bloom is an independent
term. An encoded PS3 frame alone is not evidence for these parameters. A uniform
blur, mixing with the thresholded bloom map, and blurring the UI are not equivalent.

## Native camera depth of field: not a blanket blur

The title camera enables both depth-of-field directions in its authored
render settings. The PPU post writer (0x782ff0, slopes 0x783594–0x783670)
reads the near interval 2.0–4.09781 m and the far interval 10–21 m, with
strengths 1.0 / 0.55. An unrelated zero radius is not the enable bit.
The shipping tile post job is descriptor group +896, entry +96, SPU
code at EBOOT VA 0xc19500. This is different from the RSX fallback
that mixes two render textures. Original job filtering (local 0x1380)
subtracts a defocus-dependent threshold from nine authored kernel
weights, normalizes, and filters horizontally and vertically. With the
title's linear profile, a point on a flat plane at 7 / 15 / 25 m
occupies 1×1 / 5×5 / 9×9 pixels. A real Metal renderer regression
checks the width and center amplitude against independently executed original
filter arithmetic. Near defocus is spread into the focus edge rather
than assigned purely by destination depth. Cross-depth silhouettes and
original depth ownership of transparent geometry are not yet proven
equivalent. No motion-blur or bloom change is part of this fix.

Normal startup, original disc, release M4 Max, equal title input at tick
2050: 223,004 interior samples on identified 4.2–9.9 m geometry were
byte-identical, as were 16,184 opaque title-label pixels. For 32,511
identified samples at 15 m or beyond including silhouettes, mean
adjacent-pixel luminance difference changed 5.77 → 4.46 (matched-framing
PS3 reference 4.55). The interior subset softened somewhat more than the
reference; this does not establish pixel parity. Source in-focus, far and
overlay are distinct. This does not fix the remaining illumination near
the upper opening or the central flags. Validation: `dof-title-real.png`,
`dof-title-comparison.jpg`, `dof-title-metrics.txt`, `dof-temple-real.png`
(the latter is a Shambhala vista boot), `test-dof-metal.log`, and
`test-dof-disc.log` under the private ultra-1210 artifact directory.

### Original Shambhala river surfaces (not the separate waterfall curtain)

The planar-mirror predicate was never a general river renderer. WATER_DATA
475/476/477/479 have 268/154/65/114 original 40-byte vertices. The retail WaterDisp SPU has an 80-byte fast conversion at local
0xc18..0xf70; an independent oracle matched it on all 601 records, but
this is not the type-4 branch used for these four bodies (see correction below). The water profile index is unit
record +8, resolved through the global water-parameters symbol 0x422d70be:
PPU 0x84fcb8 uses profile stride 1076 and its float +24. Here profile 6
yields 0.04, distinct from the flowing material's own UV multipliers.

The package loader now matches the actual vertex/fragment bytecode of
programs 297, 302 and 303. It submits four indexed transparent program draws,
each with its own six samplers and original VP/FP patch table, animated
current, normal, color and environment surfaces. The falling-water body 479
uses a third normal texture and a cube at T3, unlike 475–477. Opaque scene
color/depth come from the current frame; character disturbance is still
neutral, not a reimplementation of the interactive simulation.

Installed-disc Rust test `installed_vista_water_vertices_match_native_waterdisp`
checks all four packages, stream lengths and compiles/validates both shader
stages using Naga. Retail executable validation:
- Regular player, `--start-task sham-vista-intro`, normal walking input
  `target/uncharted2-validation/shambhala-astra-1210/vista-path-a.json`,
  frame 1505, no camera override. Toggle only `ND_DIAG_OMIT_REFRACTIVE_WATER`.
  4 native program draws vs 0, no Metal program errors, equal view/player.
  Of 51,936 projected candidate pixels in original water body 475, 51,901
  change by at least 3 levels. The new frame shows foaming water across the
  exposed stone at the character's feet. The vertical, smooth white curtain
  on the left is unchanged and **not fixed** by this draw path.
- Time control: use the same view, frames 190 and 205, on/off at both times.
  On 8,150 pixels of 475 where the no-water control changes by ≤1, 7,220
  change by at least 3 with the flowing material enabled.
- Normal title frame 2050 equals the preceding DoF title PNG byte-for-byte.
- Four submitted units do not prove four visually matched units. At a second
  diagnostic vista camera projected candidates for 476 produced **zero** A/B
  pixel changes; whether that estimate omits opaque scene occluders needs
  checking. No matching PS3 water frame or exact colored-depth edges across
  every body yet. The vertical fall is separate PM_COLLECTION mesh 4, not
  WATER_DATA unit 479: its original FP293 uses two scrolling material maps
  and a parallax factor per channel with depth/shadow/light inputs. Do not
  replace the real curtain with the water-body shader.

Evidence in `target/uncharted2-validation/ultra-1210/`: water-converter-all.log,
test-river4-wgsl.log, river-final-walk.png, river-final-control.png,
river-validated-result.log, river-motion-metrics.log, river4-diagnostic-result.log,
vertical-fall-audit.log.


For that remaining vertical curtain, a scalar backwards slice of the actual
color-pass FP output distinguishes color from coverage. In FP293 final alpha
is the saturated multiply at +0x14b0; in FP289 at +0x1eb0. Both depend on
the four independently scrolling layers from T2.r/g/b/a, T1.g and T0.g,
parallax and Fresnel controls, vertex attributes, and the packed active depth
buffer (T11). The original shadow map (T12) feeds color, **not** the final
alpha. `scene::document_lit` currently chooses one generic color map, and
the fallback tests `state & 0x8000` to enable simple alpha coverage. These
passes have 0x7b80 and their two moving masks are not evaluated by that path.
Switching the bit alone would still not reproduce the shader, nor would
removing shadow or desaturating the overall scene. The curtain lives on
mesh 4 with one placed instance; its 'b' group has fragments 0..3 and 'a'
has 3..6. Source traces: fall-passes.log, cascade-vp.log, waterfall-alpha.log,
waterfall-alpha-b.log. The current release restores the horizontal river
only; it does not yet render this curtain with those stages.

### Vista river/curtain: native draws restored, visual transparency **not accepted**

The formerly opaque vertical mesh now uses its two original placed-mesh
passes (FP289/293, three fragments on each sheet), three source textures per
pass, native vertex interpolators, animated scrolling masks, and packed depth
softening. The world-position shadow visibility is sampled at the curtain
itself, not at the opaque surface behind it. Six programs (four river bodies,
two falls) draw without Metal errors. The installed-disc cascade translation
test validates both sheet programs; the title capture with no such sheet
is byte-identical. These facts by themselves do not prove appearance parity.

At frame 1505 of the normal vista route above, there are matching real
no-water/river-only/fall-only/both captures in `ultra-1210/transfer-*.png`.
The figures below use the 1280x720 linear FP16 scene, not a difference
between tone-mapped screenshots. For each family the other is switched
off. Black/white source-color probes retain the running shader's original
alpha and actual blend; unit and black background inputs change only the
sampled RGB of the original T13 river refraction. No production color,
alpha, foam amount or light intensity was tuned for this measurement.

- Horizontal river 475: 51,145 mesh-owned drawn pixels. Actual refracted
  background luminance tracks the dry stone (medians ~0.05); 99.3% respond
  by >0.05 to a unit T13 test. On the 43,833 interior pixels with measured
  coverage >0.999, register readback at FP297 +0xbe0 still shows the dark
  riverbed. Adding diffuse water color (+0xc30) leaves median 0.063;
  the subsequent authored foam stage (+0xc60/0xc70) raises that to
  0.363. Foam accounts for 97.4% of the net luminance rise there. The
  cube/refraction sampler is not hiding the bed; the foamy final image is.
  That does NOT yet prove any specific original parameter is wrong.
- Vertical sheets, left portion (x<455,y<520): combined coverage median
  0.298 (5th/95th 0.022/0.563, 208,322 nonzero pixels). Even though the
  background still contributes, final median luminance rises from 0.033 to
  0.284. Inspect sheet color/lighting separately from coverage; replacing
  an actual soft waterfall with lower global alpha is not a validation.
- An original chapter video is available, but no original PS3 capture has
  been registered to this exact player view. Do not call this pass matched
  or treat the animation/difference count as evidence a stone outline is
  visible. Inputs and scripts: `water-transfer-check.py`,
  `water-transfer-scores.py`, `water-lobe-check.py`, `river-tape-475.log`.

### Type-4 WaterDisp and pixel-level register cross-check

Retail PPU 0x8512f8 reads the unit type at WATER_DATA record+0x10, and
0x84fcb8 feeds the wave variant. SPU job entry 0x4cc takes 0xc18 only for
types 1/3/5. For type 4 it takes 0x1070 → 0x1758 → 0x1df8. Its zero-strength,
flat-profile specialization normalizes the packed normal and applies profile+144
gain to the foam lane, weighted by source byte 27. This is not a generic
replacement for nonzero physical waves. The independent instruction
interpreter compared 601 × 20 lanes across three times to ~0.0002. In
unit 476, 29/154 foam values changed, as much as 1.0 → 0.7; in unit 475 the
mask stays unchanged. Real normal route frame 1505 before/after is pixel
identical (visible horizontal unit is 475; installed vertex regression passes).

For 475 on this exact camera, the independent pixel oracle starts at
type-4 SPU records, runs the actual VP constants/operations, projects and
perspective-correctly interpolates the real indexed triangles, decodes the
disc BC1 foam color/mask mip levels, and computes the original smoothstep
and foam source in FP297. Against actual Metal register readback at 283
inside-water pixels: predicted foam weight median 0.05760, measured 0.05722
(mean absolute error 0.00091; correlation 0.9990). Predicted foam radiance
median 5.424, measured 5.413 (MAE 0.051; correlation 0.9964). This does not
validate the final scene transfer; it rules out reducing the foam amount
to fake a match. Source: ultra-1210/{water-type4-oracle,river-spu-rsx-pixel}.py.

### Shared authored post-tint fixes a missing HDR-to-display step

The source river arithmetic above did not explain what reached the display.
Retail PPU 0x7833f8–0x7834c4 derives RGB gain and lift from seven vectors
in each area post record. For each channel, with hi=max+maxAdjust,
lo=min+minAdjust and s=baseMult/(hi−lo), native gain=s×finalMul and
lift=finalAdd−s×lo×baseMult. The fullscreen FP #35 +0x220 applies that
affine *after* the exposure/glow composite and *before* its filmic curve.
The previous port skipped the affine. The adapter now keeps the seven
vectors, interpolates them before computing the reciprocal, and passes
the gain/lift to the shared tonemap. Neutral default remains gain=1, lift=0.
All 238 source records examined produce finite coefficients. Real gains
are (0.5,0.5,0.5) in both vista settings, (1/8,1/7,1/7) in the courtyard,
and (1,1,1) in the menu temple, all with zero lift. Material color, foam,
exposure and alpha have not been edited to match this screenshot.

The normal 1280×720 frame 1505 (six source water draws) is
`ultra-1210/post-range-vista.png`. Scene FP16 buffers before tonemap are
byte-identical, as are the old output and new diagnostic identity bypass.
At fixed, strongly contrasting riverbed edges visible in both *dry*
references (no-water controls), actual river output retains a same-sign
contrast of >=3/255 at 43.6%, formerly 35.3% (9,926 samples). For the
waterfall this is 52.5% vs 40.4% (29,000 samples). These are edge
visibility checks on those samples, not physical transparency percentages.
Median display luma river 227→195, waterfall 224→191 on their diagnostic
masks. Title frame 2050 is pixel-identical, as expected in that neutral
area. Full installed-disc regression: 156/156. This is a verified shared
post bug, not complete visual parity: the whitewater below the large falls
is still very bright; no retail capture aligned to this exact camera exists.

### Native curtain vertex semantics and an ordinary shallow-river walk

The two `falla` groups' source semantic 0x15 is a three-channel differential
control, not generic vertex paint. Their PM output records specify RSX UBYTE
normalized (native setup 0x9ac9f0, vertex slot 0x00021f34). Inverting the
group's stored scale and bias and normalizing its packed bytes produces
R=0, B=64/255, G=0…255 and implicit W=1 across all 2,497 vertices.
The old generic paint decoder incorrectly added half-scale to every channel.
`fall-rsx-attribute-proof.py` validates the original output independently;
`installed_vista_cascade_translates_both_authored_sheets` checks the uploaded
GPU vertex buffer. No material alpha, texture, or renderer-wide color was changed.

The correction does **not** make the vertical foam sheet clearer: on the
same left-sheet pixels of the normal frame 1505, combined median coverage
increases from .298 to .445. Retained dry-edge contrast in the selected
region decreases. At the ordinary player-level view across the *horizontal*
shallows (frame 1220, `river-cross-early.json`), stone shapes and green bed
color are visible through moving detail; that view is unchanged by the
vertical sheet patch. `wading-early-{dry,water}.png` are the matched
control and true normal frame. A chapter video, not a registered PS3 frame,
is available. Neither a water-off screenshot nor a strong foam edge is
evidence of a retail pixel match. Release baseline
`ultra-1210/player-post-range-0508` and exact replay in
`repro-player-post-range-0508.txt` remain available.

### Courtyard water: distinct draws and the prologue's bottomless fall

The courtyard contains three authored water batches, not a water surface at the spawn: 447 (164 vertices, FP303), 448 (246, FP298), and 449 (45, FP312). The two lower bodies are near Y=-105; the high one is near Y=-27. Spawning the ordinary courtyard route puts the player near [28.885,-12.733,15.637], not in any of these. Honor the original variant's RGB/RGBA output mask, cube binding, file-texture count, SPU wave and its derivative tangent frame and foam normalization. For 455 vertices at four times (0, 0.5, 24.064, 153.27 s), an independent SPU replay returned a maximum difference of 0.0000126 across 20 components. 410 vertices use the dynamic profile; the other 45 use a zero-amplitude profile. No need to perturb the static water. Pinned executable: `ultra-1210/player-court-wave`. With fixed diagnostic cameras: `court-low-{real,dry}.png` differ on 198,936 pixels by at least 10 levels, and `court-deep-{real,dry}.png` on 8,765. These are renderer presence checks, not gameplay cameras, or an aligned PS3 comparison. The water and dry captures on an ordinary vista approach (`river-cross-early.json`, tick 1220) do show rocks and the green bed beneath moving shallow water. Waterfalls and foam are not that shallow river, and dynamic waves do not by themselves prove transparency parity.

Prologue: the normal New Game replay `crates/crysirror-naughty-dog/tests/data/train-wreck-story.json` used to end tick 15,500 with the player falling indefinitely (Y=-2805.968, speed 30, HP 100). Original state `0x5bf260` uses a 5 s timer (TOC float 0xdb903c) while in falling motion, independently of the departure-height damage threshold (0x5bf4c8). The former port only evaluated drop lethality on contacting a surface. The port now sends the airborne expiry through the existing death and task restart path; it does not impose an absolute world floor. Authored fall-kill events preserve their supplied fall flag too. `ultra-1210/player-train-fall` + the same input on a brand-new data directory ends back at [13.174,-21.981,-2.332]; no script errors. `train-fall-trace.log`: at tick 10056 the actor is falling at Y=-192.94, tick 10057 task runtime resets to VM frame 0, tick 10122 the reloaded original spawn is [12.267,-12.100,-3.711]. A second fall restarts at 11496. This fixes the no-restart failure, not car collision or camera framing.

### Opening train: fix the shot, the visible collision-like slab, and identify the separate body clip

All captures in this section start from New Game, with separate empty data directories,
the installed BCAS20097 disc, and `tests/data/train-wreck-story.json`. They are 1280×720
Metal captures; human play sessions are not involved.

* The script camera `cam-backside-bottom2` is not a missing single spawner. The
  game pairs the character-path spline with six `cam-backside-bottom2-0…5` camera
  spawners using their path ID and integer knot; their rotations and horizontal FOVs
  are separate from the rail geometry. Camera-manager `0x367720` interpolates the
  camera keys. They follow the animated carriage. The player no longer falls back
  to a generic shoulder camera. Compare `ultra-1210/train-rail-comparison-8445.jpg`
  (camera only, still shows the independent blue mesh).
* Native `camera` durations go from seconds to 300Hz ticks at `0x354f40`; the
  default transition at `0x362d10` uses the normalised sin arc from π/16 to 7π/16
  followed by the cubic [-2,3,0,0] installed at `0x922374`. The port previously
  took the camera identifier but dropped its duration. With the actual menu
  and identical controls, the previous and repaired eyes differ by 30.90m and
  13.12m at frames 5700 and 6000, and coincide after the blend at 8445 and
  15500. The player root is identical in each early A/B. See
  `train-native-camera-transition.jpg`: left is the old immediate cut, not a
  retail still. This is not an implementation of all camera-local-space modes.
* The apparently blue missing train underside is PM subset 179, material 52,
  `train-wreck-car-b/general/ik-only/shadowblocker`. Opaque pick 353 resolves
  directly to entity 1266/mesh 0/subset 179. Its group carries flag 0x0800;
  it is not the alpha of the shared colour program. The port now preserves
  these triangles as a shadow-only subset and no longer treats the proxy as
  visible scenery. Of its 40,632 pixels at 8445, 35,442 were within 8 of
  RGB (30,76,116) before the change and zero of those same pixels are
  afterwards. The shot now reveals train parts behind the slab. Compare
  `train-shadow-proxy-8445.jpg` and the full `train-blocker-8445.png`. The
  source PS3 walkthrough at https://www.youtube.com/watch?v=-Ir57osZa3E&t=94s
  shows the underside from a nearby path, not a registered camera.
* The blue slab was not the character contact issue. With the slab gone,
  the GPU skeleton at 8445 does not intersect the nearby solid triangles
  along the major torso and limb segments checked. Frame 8510 places the
  right knee through the rail's collision; at 8610 the lower neck and right
  shoulder cross triangle 7 of `wrk-car-b-undercarriage`, and at 8655 the
  left arm/leg intersect faces 1/7. Those PAT 0x08000093 faces are solid
  but not standable or grabbable. The rail floor is valid directly below
  the root while the rigid underside above it leaves just 1.34–1.44m.
  A foot-only mantle query, the horizontal knee/chest rays, and the old
  unconditional application of positive jump Y cannot establish that an
  upright character fits. `train-contact-{8510,8610,8655}/` contains the
  posed bone locations, world collision triangles and pictures.

### Retail train: standing clearance and cinematic-to-gameplay handoff
A fresh New Game replay on the old collision implementation places Drake's neck/right shoulder and, during the next jump, left arm/leg through the actual moving undercarriage triangles. The foot ray was on a valid surface but the remaining headroom was only 1.34–1.44 m. The controller now tests its existing 0.4 m radius/1.8 m standing envelope before offering a mantle and sweeps its crown on ascent. Against the installed geometry the previous undercarriage intersections disappear at replay frames 8610 and 8655; a transient right-upper-arm crossing of another collision face remains at 8655. This is not proof of complete visual/body collision parity. With unchanged controls the previous infinite fall is gone and the original three car shifts play; frame 15500 holds car B edge 97. An ordinary lateral shimmy, corner and jump reach the yellow fixed pipe and both scripted rail bends. These later beats were also reached by the separate Dec 9 pipe track; the new result restores them from the former failing New Game route.

The second break exposed an independent handoff: the actor reaches [19.48,-15.47,-1.13] but walking/climbing resumed from the stale vertical pipe [15.73,-9.18,-2.23]. The original `ss-train-wreck.bin` lambda at 0x31f00 invokes `wait-animate(player,bottom-rail-break-2-drake,7,locator,9,2,2,0.0,4,0.3)`; the first bend instead uses option 9 value 4. PPU 0x2da900 writes option 9 at request +0x24. The player's full-body controller (event 0x09a3f435, 0x5b4538, 0x7c1ff8, layer zero via 0x5b40c4) copies that field through 0x7c4338 and 0x66e5b0 to exit switch 0x66f364. Mode 2 queries posed right wrist (0x658ac43c) then left (0x57f325c7); 0x50c4a8 selects collision edge bits 0x24 and compares the side normal (+0x24) with facing. Its diagnostic explicitly reports an edge-grab failure within 1.5 m of the wrists. Mode 4 instead checks the stiff-vine controller. Native event 0x6f437411 is the stop-speaking event (0x13f8d8), not a climbing order. Store explicitly limited claims: this work targets mode 2; the other authored exit modes are not generally implemented. Pre-fix frame 17312 identifies the nearest valid edge on the animated wrk-bottom-shimmy-rail body. Baseline and subsequent replays are under `target/uncharted2-validation/ultra-1210/third-shift/`.

### Rail grip, framed lens, and area-linked particle births (ordinary New Game)
- The terminal state's argument 554922559 is the original `ledge-grab` entry in `anim-player.bin`. Both input and animation had separately reclassified a free-standing authored grip as overhead-swing. They now keep the directed grip while its owning body persists. The train region's 0x67305c temporarily suppresses reverse-edge candidates (0x5ad27c), not all jumps. From a clean save, ordinary left/right on the broken rail move to s=1.68m / 0.00m on body 1276 edge 6. Releasing input stops in `ledge-grab`. Previously both entered `ledge-overhead-swing` and Cross dropped to Y=-71.88 by the end of the same replay. The handoff no longer reattaches to the obsolete pipe. This is **not** a verified transfer through the carriage window.
- The authored five-key rail `cam-rail-to-window` is DAMPED, not TIMED. 0x352e28 initializes the mode, 0x353c48 resolves the default rail record from disc camera.bin (+0xd4 is false), and 0x3688a8 calls 0x344c80 after sampling/damping the lens unless rotation is locked. The neutral-stick branch of 0x344248 retains correction inside signed horizontal-FOV fractions ±0.4/±0.2 and follows outside that envelope with native damping 15. On exactly the same controller input at 19020, the projected character root moved from y=797 (below 720p) to y=606. The early blended tick 18400 is still out of frame (y=1058); neutral framing does not complete native right-stick history or establish PS3 composition parity. Captures: `ultra-1210/third-shift/{unframed,framed}-19020`, chart `train-rail-framing-19020.jpg`.
- 0x76bc28 enumerates **camera region entries** 0x1cf04f9e (0x115a94, camera category, 0.1m shape tolerance), resolves each value as a spawner and submits its particle group; the input is not a list of every PartSpawner in every resident package. The port previously activated all of those, even cutscene effects meant to be requested at named locators. The installed prologue packages contain 240 such entries, including valley fog, smoke and ambient dust but no explicit falling debris of future train shifts 03/04. Ambient spawners now require this region membership; explicitly scripted groups retain distinct handles. Frame 15500, identical actor and camera: previously 231 shift03 and 411 shift04 particles; both are zero after the fix. Actual valley fog remains; older explicitly-scripted shift00 emitters are still present (422 particles), and the remaining white plume is **not** claimed fixed. At 19020 the same comparison removes 91 shift03 and 337 shift04 particles. The original menu region includes 21 emitters including its light shafts. The native Press START input must be supplied for a valid title control; an untouched fresh save instead stops at autosave warning. With the original menu input at frame 2050 the baseline and corrected builds each run 35 emitters and produce byte-identical 1280×720 PNGs (SHA-256 beginning a8fe60f2242cd68704, `third-shift/menu-{grip-owner,spatial-fx}`). See `third-shift/{before,after}-fx-{15500,19020}`. Source originals remain outside version control.

- A second fault explains the conspicuous left-hand column of dust still visible in the previous capture. PPU 0x769a98 loads the parent's emission operand at +0xc8, calls 0x8ceac8 for the last cubic interval's final end-time lane, and writes it to the parent attribute named `lifespan` (attribute table +0x94). With flag 0x10 or a zero period it writes -1; otherwise the minimum is one 300 Hz tick. This is distinct from the individual particles' lifetimes. The shared VFX scheduler had looped all continuously emitting groups. The new adapter stops continuous births at that authored endpoint and lets already-born children expire normally; individual rate curves are still reduced to their mean in this pass. Installed examples include shift00 dust lasting 2.0, 4.133 or 14.6 s and the repeatedly emitting menu dust with flag 0x10 and period 6.567 s. From New Game the same camera and player root at tick 15500 now have 0 vs. 422/117 expired shift00/01 particles; all 49 original valley-fog particles are retained. At 19020 the previous 412/119/124 from shift00/01/02 are zero and the 34 fog particles remain. The left white stripe reveals the mountain. The normal (not warning) title at 2050 still has 35 systems, 8 barndoor and 16 skinny godray particles and exactly the same pixels. Images and original input are under `ultra-1210/third-shift/{live-life-15500,live-life-19020,menu-life,rail-handoff.json}`. This does not establish PS3 colour or meteorological parity.

### Normal New Game: release from the second breaking rail (Dec 11 JST)

- The original chapter-1 reference at 148–152 s shows Drake pump his legs, jump *from* the broken yellow pipe and catch the protrusion on the red/grey car-body seam. The open grey roof beyond is the entrance, not the red windows straight ahead (`ultra-1210/rail-ref-sequence/jump.jpg`, `later.jpg`). Independent projection of the posed collision places car-b handholds 217 and 220 on that protrusion, roughly 2.7 m in front of the nearer end of rail 6. No destination coordinate, owner or edge index is used to perform the transfer.
- Port errors: a directed wrist-grab overrode the player's later forward input; the generic swing animation anchored its root without its changing align channel; and a release was a vertical impulse that discarded both of the original release motions. The initial neutral grip still allows shimmy. Forward stick beyond .3 within the forward 45° sector (native `0x5ACD88`) now engages overhead swing, whose real animation state requests `0x7A92466E` for a long release, then transitions to `ledge-overhead-swing-jump^fall`. The two original clips' roots are sampled relative to the same world bar, using their separate action-pack frames. The flight uses the usual directional, nearby collision-handhold query; there is no instant transfer to a chosen edge.
- On the same normal startup, same inputs, tick 19420: `third-shift/swing-to-gray-before` holds yellow/1276 #6. `swing-to-gray-after` and `swing-aligned` hold car-b/1266 #220; no reset, checkpoint launch, or scripted player placement is used. `swing-to-gray.json` is the controller recording. The buffered release selects the moving-forward swing phase closest to the authored jump start, not an arbitrary loop frame. The catch's placement uses the falling-ledge-grab action and its actual root: just before returning to ledge-grab its Y changed from −12.46 (an erroneous rise during the clip) to −14.94; the final idle grip is around −15.02. These results demonstrate one transition, not a complete playable prologue.
- Native bar release 0x6EE100 resolves the current feature owner (0x58C09C / 0x3784AC) and posts event 0x380E50B8 through 0x820D0. On the disc the yellow rail's spawner-bound `ss-train-wreck-rail-swinger` listens to this event and forwards 0x1CB682F5. The separate rail-bend controller then plays `bottom-rail-break-2-fall` for 10 seconds, deactivates its two spline paths and removes the rail/dummy. The former port never emitted this contact event. The same normal New Game replay at tick 20050 in `third-shift/swing-rail-fall` logs release to the actual source owner, its original 10 s fall, and Drake remains hanging on the car's handhold; no actor or chapter name is used to dispatch this event.

**Rail release and exterior-to-window route.** On the same normal New Game
(ordinary input, no hand placement or checkpoint entry), tick 20,050 shows
the original rail fall on departure `380e50b8 → 1cb682f5`. Before the release
event it was still hanging at the top right. The next blocker was independent:
the port limited every corner to 22 cm hand-to-hand, but the actual red/grey
exterior grips have a 34–36 cm gap. The two original outside-turn clips move
the root up to about 96 cm sideways / 76 cm depth. For non-contiguous grips
on a single owner, test the required *body* travel in the source hold frame
against that envelope, orientation/endpoint tests, and chest clearance.
Normal stick A now plays both outside-turn clips on car-b; at 20,320 the
character is on the grey side with hold 139 instead of stranded at 220.
Forward then climbs via three alternating original left/right hand actions.
At 21,450 the chapter's `rs-task-climb-complete-1` entered and the native
state script advanced to `train-wreck-bench-climb` (car-b hold 148).
Screenshots: `ultra-1210/train-rail-script-20050.jpg` and
`ultra-1210/train-gray-corner-20320.jpg`. These demonstrate the handoffs,
not whole-chapter physics, material or camera parity.

Centering on the window sill, rather than attempting to stand against its
right-hand jamb, permits the full-body mantle. At 22,700 the actor is
standing at the opening. The next ordinary forward jump actually catches
`car-b-seat-d-1` inside at 23,660. Normal reproduction input for the sill:
`crates/crysirror-naughty-dog/tests/data/train-wreck-first-window.json`.
This revealed a separate wrong-chapter dispatch; the first and later visits
to the wreck contain different subnode *records* of the same names. Do not
take a screenshot of this older release's outside camera as interior parity.

### Chapter identity and first playable controls (supersedes the inferred chapter in earlier rail/window runs)

The earlier moving-car grabs, bends, corner and sill were real geometry, clips and player actions, but were not proof of the original chapter-1 sequence: the original game uses the same subnode ids and rail geometry again in its later train chapter. In particular `train-wreck-first/train-wreck-climb` and `train-wreck/train-wreck-climb` are distinct disc records. New Game started the right opening film, then the host threw away the requested chapter during the transition and looked up the displayed subnode name in physical array order. Direct menu indexes, natural advancement and save/restore now use both node and subnode, preserving authored story order. Old v1 saves still honor their explicitly saved chapter; v2 save completion differentiates the two records as well.

Selecting the real opening exposed two independent failures. The introductory movie and first climb share a map, but only the climb has a continue-player rig. A background-cache hit used to skip binding the playable cast, leaving an unanimated entity-less player at [0,0,0]. This handoff now uses normal continue-player setup; an ordinary checkpoint with an existing player still reuses it. The next failure was reproducible with a real live rig: on the same first eligible update at 89.57 seconds the camera script sent event 0xb2beed83 to `ss-train-wreck-control-disabler-1`. When traversed after the sender our target still occupied its initial wait-for-level state (0x8e93ac28), which did not declare this handler. It then switched to 0x60657061 and called `player-disable-controls(0)`, permanently losing the matching event. The PPU send-event chain (0x83da8 → 0x83430 → 0x48c78 → 0x81ffc) addresses the receiver process. The host now retains an otherwise unmatched peer message only across that receiver's own same-tick startup transition and only if its selected state subscribes. Ordinary unhandled events are not replayed indefinitely and no chapter-specific input override was introduced.

Real fresh-save route, identical inputs and tick 10000: before, hang at original start rail #7 [13.43,−22.35,0.01]; after, #64 on the car body [11.27,−20.05,−2.25] with the large exterior shot active. The native trace now shows `player-disable-controls-explicit(2)` (circle-only) at 89.60 seconds, then preset 5 on leaving its specified region. At tick 23660 this old input recording reaches #81, **not** the first chapter's car interior. The original two-process test exercises camera-first and receiver-first scheduling and all 168 installed runtime tests pass. Reproduction: normal `play`, isolated data directory, `--input-track crates/crysirror-naughty-dog/tests/data/train-wreck-first-window.json` (the existing input recording), no task override. Evidence: `ultra-1210/third-shift/chapter-{id,cast,controls}-*`, `train-opening-controls.log`, `train-chapter-control-10000.jpg`. Interior camera, jump-spawner consumption and original first-chapter escape remain independent validation items.

**First chapter: semi-fixed camera, not a raw locator.** The exterior shot `cam-backside-bottom-1` uses mode 0x3224c57a. The PPU factory 0x352e28 selects `CameraControlSemiFixed`, distinct from fixed and rail. Spawner parameter copier 0x33e164 binds eye offset 0xc0eb4216, target offset 0xeffa69c5, projection axes 0xc912c842 and FOV 0x6fbd6d25. Setup 0x363b84 reads the ASCII x/y/z flags; vtable slot +0x70 → 0x364030 projects the offset actor target onto the spawner's translated line (0x363dac), plane (0x363b04) or origin, adds the rotated eye offset, then builds a world-up look-at with 0x357478. The genuine opening has `yz`, [3,-4,-3.5], [0,2,0], 100 degrees, all four now consumed. In the clean-save capture at tick 10620, old and new input and Drake's world coordinates ([11.53,-19.27,-2.24], car body #1266 handhold #73) are identical. At 1280×720 the projected middle of his body moves from (372,-479), completely outside the shot, to (610,453). The new shot shows the actor hanging against the rails and the length of the carriage above him. It does not prove skeleton focus-node choice in all poses or the later window entry. Image pair and route: `ultra-1210/train-semi-10620.jpg`, `third-shift/{opening-after-10k-up.json,opening-10620-up,semi-first-10620}`. 169/169 runtime/installed tests pass, including a disc sample that exercises moving within and normal to the authored plane.

A separate controlled test isolates the blue-white cross in the OLD 10620 camera: all 66 live particles belong to `fog-valley-axis-fog`. Removing only that group in the diagnostic copy leaves zero drawn sprites and removes the cross while the mountain remains unchanged. The authored effect uses three intersecting planes (orientation 5/6/7) and the same material `general/particles/fog-looping-fog/default`. This is not another train collision mesh, and removing all fog is not a fix. Camera and visibility check do not establish full PS3 transparency parity.

**Qualified train replay.** Set `ND_VERIFY_TRAIN_ROUTE=first` in a fresh, ordinary New Game. This checks the actual menu selection, the original first film, the selected task record and world, `train-wreck-climb-fg`, and the first original cliff-camera process entering `cam-climb-zoom-1`. The later `train-wreck` has a different world, selects `cam-climb-zoom-2`, and can be guarded with `revisit`; neither the rail meshes nor the shared climb name proves identity. Mismatches abort; a success ending before those events does not qualify. Keep real camera/control takeover after the proper chapter-1 window as a separate, still-open gameplay check.

**First shift in the actual opening.** Starting in the same direction as above, move toward the right endpoint of #73, jump right onto the original side ladder, continue climbing and trigger `rs-shift-01`. At the end of the 6.1667-second `shift-01-drake`, the host previously compared the actual root [11.90, −22.14, −0.33] with a stale ledge-controller position [11.77, −17.62, −0.19]. Script animation and gameplay now use the same located actor path *before* region and camera queries; confirmed identical coordinates at handoff. Independent bug: the director explicitly waits for `train-wreck-car-b-1 / shift-01-car-b`, whose camera is 6.70 seconds long. At 6.133 seconds the actor and car camera exports agree within 3 cm, but the car continues with authored eye and FOV after the player clip ends. During this interval the host formerly used the raw script-process locator, showing only distant mountains. The fallback now consumes the synchronized, located, waited-for track issued by the actual director. Same clean-save inputs at tick 11110 show the character and car again: `ultra-1210/train-first-shift-tail-comparison.jpg`, compared with `third-shift/first-shift01-rig/image.png`. Both LOD, input and actor world position are held fixed. At tick 11940 the player has subsequently climbed to #94 and jumped to #95. 171/171 runtime/installed checks passed including disc camera exports, duration and local-to-world transforms. This does not prove the later window or route complete.

**Native valley fog blend.** In the looping fog original, program #43 emits premultiplied RGB and stores coverage in alpha. The host had treated it as a purely additive effect, losing destination attenuation in overlapping fog cards. Select the existing premultiplied render path for this checked program, not for shafts or dust. At the same true-opening tick 10620 with the corrected camera this changes 100,016 pixels by at least two byte values (maximum 48). This is distinct from the diagonal/cross geometry finding above; the original two noise UV warps in the fog material are not yet reproduced, so visual equivalence is not claimed.

**Qualified first-chapter window handoff (supersedes old 23660-tick route).**
The regular title → New Game route now passes the initial train guard and crosses
the actual first-chapter window. An unrelated script-wide data bug had skipped
both authored shots upon arrival: the runtime initialized each process with an
empty variables table, so the first-visit Boolean read as false. The original
`ss-train-wreck.bin` definition at 0x72c stores that variable
(0x2917bfcc, boolean) in its +4 dictionary; its referenced value at 0x8d84
is 1. Both process creation paths now copy authored scalar defaults, including
relocated identifier hashes. This uses the script definition, not a forced
first-visit flag. The unmodified first branch now binds `interior-intro-cam-1`
and then `interior-intro-cam-2`, waits 1.5 and 2 s respectively, then binds
the follow rail (0x06bf4f1d). The player's seat D to C movement under physical
controller input after the handoff completes a separate gameplay assertion;
neither a shot registration nor just reaching the bench task qualifies.

Use the updated `train-wreck-first-window.json` fixture with
`ND_VERIFY_TRAIN_ROUTE=first` for **19860** ticks from a clean save; no task
override. All three end markers are positive (route identity true, three
actual interior shot stages, interior control true) with Drake hanging on
seat C grip 2, 1.67 m higher than on seat D. A separate explicit revisit
(`--start-task train-wreck/train-wreck-climb`) passes only the revisit
guard; selecting the first guard on this route fails before replay. Same-run
stills: `ultra-1210/train-opening-interior-handoff.jpg`. 171/171 installed
runtime tests, and the first 1500 frames of the existing Shambhala intro
check have no native/script errors. These checks validate gameplay through
the first interior jump, not later seats, the full opening chapter, or
original lighting fidelity.

**Layered gold material control.** The original fragment program #34's MUL at
+0x270 has source1 usage flag 0x10000000, RSX result scale 1 (×2). Following
ADD +0x2b0, MAD +0x2e0 and the saturated division +0x3b0, the base blend
is `saturate((height − (1+2s)·vertexMask + 2s)/(2s))`, where s is softness.
Using (1+s) mixed both albedo and specular masks incorrectly. Only the matched
dual-Blinn material now uses the decoded term. A real Metal test feeds an
independent 0.5 vertex mask, three texture weights and inverted green masks
to directional and baked lighting. No exposure/DOF/light or generic mask
curve was changed. Real New Game/Press START same tick 2050, current release:
76,127 eroded central statue pixels average RGB 88.6/79.5/58.9 before,
93.6/84.0/62.5 after, PS3 reference 93.2/88.6/63.7. RGB MAE 21.59→20.82.
The far-from-sun subset is still dark; highlights were too bright and this
fix raises them slightly. Do not apply gain to the whole scene or claim
the highlights are fixed. See gold-fp-actual.log, gold-blend-source-
compare.log and title-gold-mask-native-comparison.jpg under ultra-1210.

**First train, real seat C slide and moving-seat handoff.** The original seat
C script (0x2ee51d42 / state 0xb2bef232) listens for the owning object's
zero-argument acquired-hold event, 0xa3375591. PPU 0x59eaa8 resolves the
actual selected traversal feature's owner, not every nearby seat; this event
is distinct from the earlier overhead-release notification. Only actual
new catches on a live receiver now deliver it. On normal New Game the script
plays the one-second `bench-c-slide`, arms the seat regions, and the next
controller jump catches A. A negative installed regression checks unrelated
spawners, inactive receivers and duplicate delivery.

One of those regions (`rs-perch-entrance-1`) reads pad 1: its `inside`
handler calls the actual bytecode function 0x35df9f5c in script-funcs.bin,
which reads pad-get-info word 0 and tests bit 4, d-pad right. Its original
`anim` property is `drake-bench-side`, not a synthetic climb clip. The
four-second action finishes [13.97,-6.36,1.09], 4 cm above moving seat A.
Although the script supplied no option-9 override, the prior runtime would
resume the old hanging grip next tick. PPU 0x7c0fb8 initializes the exit
field +36 to zero; 0x66f364 requests `idle` (0x41c84248) for zero, `run`
(0x25a767cf) for one, while two separately queries a ledge at the wrists.
A completed located player animation using 0/1 now relinquishes old traversal
ownership; ordinary contact physics finds support at its actual end position.
Same unmodified pad recording and tick 20520: old Y -7.85 hanging underneath
A, repaired Y -6.39 standing on A, both frame paths completed the window-camera
and control assertions. Comparison: `ultra-1210/train-first-seat-perch-handoff.jpg`.
With a subsequent physical diagonal long jump Drake catches the actual seat B
edge (#0, body 1298, Y -5.58). He has not yet exited through the broken shutter:
a grip on B does not alone establish the separate traversal event 0x68ca61f4.
The authored perch-region locomotion and jump through the window remain open.
173/173 tests including installed checks. SHA is unchanged; these changes are
in the current main working tree.

**Parallel perch posture after the first seat climb.** PPU 0x663e38 finds an
active player region's `perch` property and the referenced spline. For
`parallel`, 0x6624a4 opposes its tangent; 0x662ad0/0x6626d8 requests the
original resting `perch` pose. The loader now follows that spline's moving
parent and the player uses the original injured crouch on its feet without
capturing the next stick or jump. Same unmodified replay at tick 20520:
`balance-crouch-idle-hurt`, world [14.161,-6.388,1.137]; no change of root from
standing on the seat. See `ultra-1210/train-seat-perch-native-pose.jpg`.
This demonstrates the stationary parallel case, not every perch mode.

**Opening train: the next seat, shutter break and exterior control.** The
earlier bench handoff is not the broken window. PPU 0x6cc6cc sends 0x68ca61f4
to the selected target of a grounded traversal action (0x6d46f0/0x6d4b40);
a generic jump that happens to catch the same edge does not. First-visit
seat B forwards 0x380e50b8 to the window process, which starts seat A
moving and separately awaits the physical window region. The forward grab
family now checks its authored receiving edge, approach and clearance,
plays the loaded launch/flight root tracks, and lands in the native
0x6cfc70 catch, rather than a generic hang. The next obstruction proved
to be seat F only 1.20 m above B: the old mantle demanded 1.8 m. The
original CAN_STAND branch in 0x587d08 calls 0x6c5cd0 (horizontal entry
sphere and downward support sphere); that is separate from upright walking
or crown collision. Blocked entry or missing support still rejects a climb.

The existing normal New Game tests/data/train-wreck-first-window.json now
continues through both windows. Ordinary forward input starts a pull-up and
enters rs-drake-window-bench-1 without altering its six planes. Original
0x2cd0c6b9 resolves the simultaneous Drake/seat B/shutter clips
(3.70/3.70/8.80s), cuts to cam-bench-exit-1, then selects exterior rail
0x183d5aef. Exit mode 2 catches car B body 1266 edge #5. A subsequent
stick input yields injured shimmy on that body with no script owning the
player. ND_VERIFY_TRAIN_ROUTE=first, 22000 fresh-save ticks gives
train_route_verified=true, train_interior_views=3, train_window_playable=true,
train_shutter_beats=3, train_exterior_playable=true. Unit/disc suite
176/176. Evidence: ultra-1210/third-shift/verified-first-shutter and
ultra-1210/train-first-authored-shutters.jpg. The subsequent exterior
ascent, other upper-ledge classes and whole chapter remain separate.

**Statue softness versus capture/scene effects.** Fixed new gold material,
1280x720 Press START at 2050, four actual runs toggling only camera DOF and
scene bloom (both, no DOF, no bloom, neither). The central left statue ROI
has 5th/50th/95th view-depth percentiles 4.95/5.42/9.51 m; 98.5% is in
the camera's authored sharp zone. Each isolated edge's 10-90% width uses
its own dark/light levels. Median width for 71 matching dark engravings is
3.54 px with both or without DOF, 3.44 without bloom, vs 4.04 in the
supplied original reference. For 52 light details the widths are
2.83/2.83/2.73 vs 3.46; for 55 opaque logo edges, 1.46 with any combination
vs 2.62. Global UI opacity excludes either scene effect. Thus the near
statue really looks softer in that reference, but the discrepancy is not a
missing near-depth blur switch. The source image (2406x1348) is not a
native 720p capture: resample, video processing, native resolve and display
path contributions remain unseparated. No global blur or exposure change
was made. Evidence under ultra-1210: statue-post-{both,no-dof,no-bloom,
neither}, statue-post-edge-metrics.txt, title-original-sharpness-controls.png.

**True first chapter: window shutter to the top of the hanging coach.**
Earlier edge #5 above was an intermediate port capture, not retail behavior.
The early cinematic release calls the retail collision feature query
(0x66f364, 0x50c4a8, 0x4fc568, 0x4f8318). For a flat edge array with no
tree, that query requires first local face normal · local world-up ≥
0.707000017. An indexed database instead returns its registered leaf IDs.
Car B has 438 edges and no tree. Edge #5 (0.1093 m from the wrist) fails
the face test. #3 (0.1165 m) passes and permits genuine lateral travel
onto the car. The two indexed level fixtures independently retain all
35/35 and 183/183 registered edges. No global snapping or scripted warp.

The existing ordinary New Game input recording continues along the car to
the 8.049 m vertical pipe 0xfc91b62e. Moving 5.69 m up it fires rs-shift-03.
The authored bend checks the player's input towards pos-reach-1 and the
pad mask; holding only upward runs the original failure/death branch.
A valid reach at the bend runs shift-03-drake-jump-state-1 under d7de9bab,
then the wrist catches train-wreck-car-b-door-2 edge #0. A separate jump
catches upper car edge #198; climbing it enters the original summit cameras
and rs-task-bench-climb-complete-1. At frame 24482 the actual task is
train-wreck-treadmill, with all prior view/shutter checks plus
train_summit_beats=3 and train_roof_playable=true, no missing natives or
script error. This is not a completed treadmill, opening chapter or PS3
visual-parity claim.

**Original timed-reach camera (shared raw camera decoder).** In
anim-train-wreck-climb.pak both shift-03-drake-rail-idle-1 and
shift-03-top-rail-bend-1 encode components 6: only Q and translation change
while the 35mm focal length in scale.x remains in the header at +16.
The old director read only varying values, treated an omitted scale stream
as no lens, rejected BOTH authored cameras and fell back to a shot of the
mountains. The static scale is now decoded with its native Q/S/T defaults.
The independent rail and hero shots agree within 2.5 cm across five original
keys. Same input and tick 23700 before/after: the actor position is identical
[18.6307,−1.8894,2.2026]; delivered camera moved from [0.523,3.355,−6.813]
to [21.849,−1.435,−2.017], showing Drake on the bar in front of the broken
door. The whole installed/runtime library suite is 176/176. Evidence under
ultra-1210/third-shift/{exterior-original-shot-23700,
exterior-header-lens-idle-23700,first-roof-provenance-24482}; compare
first-train-constant-lens-idle-23700.jpg, first-chapter-door-roof.jpg.

### First train: B car roof to A car exterior doorway

The recorded New Game input continues with screen-left movement across B, a
real targeted jump to the A-car ladder, the actual rockslide/ladder-shift
script and the pull-up onto A. Fixed-spawner cameras now drive grounded
movement relative to the displayed axes rather than the hidden orbit yaw;
this does not change climbing, movie/director or rail-camera input.

The original cliff script asks for `drake-ladder-react-add` on track 1
(option 8) with 0.3 s fade. BCAS20097 0x2da900 writes the track to request
+4. The player receiver for 0x09a3f435 distinguishes that from a track-0
full-body request. The previous port ended the 1.10 s reaction as a
cinematic exit and dropped both hands. The same ordinary input which ended
back on B at Y=1.49 now retains A's actual #7 handhold. The rung below
is #133. Edge #7 has flags 0xa006, a 4.29 m top face and a walkable floor
just inside it. The generic unsupported-bar ray looking into empty air
below a *supported platform* must not override a successful original
mantle query. With forward input the player climbs onto the doorway
rather than hanging from the rim as a gymnastic swing. These are not
changes to the chapter script or any particular collision object.
See third-shift/{roof-car-a-ladder-ahead,first-ladder-delta-contact,
first-platform-pullup-a} and first-train-car-a-ladder-and-pullup.jpg.

Pulling onto that platform also emits retail `player-climb-up` 0x928ac7fc:
0x587000 / 0x58fbe8 resolve the current physical feature via 0x3784ac and
send to its owner via 0x820d0. ss-ladder-grab-listener handles first contact
and pull-up separately: 0xa3375591 sends 0x5198804e (ladder tremor), while
0x928ac7fc sends 0x85cde611 (both car shifts and drake-climb-stumble).
Neither an arbitrary contact nor a global broadcast is equivalent.

The runtime contact-owner query identified the previous foyer wall (e.g.
chest ray 0.03 m away at [15.05,5.38,1.15]) as train-wreck-car-a-lamp-4,
not the railway car. Neither train-wreck-car-a-lamp[-lit].pak has a
COLLISION_DATA_FOREGROUND item; both render normally. The old generic
no-shape fallback built a solid body from every visual triangle in bind
pose. It is no longer used for original props without a native shape.
The genuine car's independently parsed rigid bodies, floor and climb
features remain registered. Removing a false collider does not on its
own establish passage through the chapter.

The post-stumble hurt landing had a second independent playback defect.
The actual hard-landing tree reaches the absolute, **one-frame** pose
idle-hurt-arm-l-part at full weight, covering just 30 of 204 animated
joints; at this point the port erased the underlying moving clip and
used its zero duration, so the original auto→run transition could never
fire. The adapter now preserves the underlying pose and clock for a
sparse part, and applies that part only on the authored nodes through
the existing priority layer (distinct from an additive pose). Actual
continuous New Game now logs land-hard^run-stumble plus the stationary
injured arm, then enters run without another press. The 180 installed
tests include owner-only dispatch of both distinct retail ladder events,
the original collision presence/absence fixtures and the hard landing
automatically leaving the state. Reference evidence: third-shift/
{first-platform-door-owner,first-platform-midshift,first-door-partial-rig}.

### True first train: A-car doorway, shared event state, and running down the aisle

The animated lamps are decorations, not a second rigid copy of their skins.
`train-wreck-car-a-lamp` and its lit variant contain a renderable foreground
section but no foreground collision record. The car itself does contain one.
The old generic mesh fallback planted an unmoving triangle wall where the
lamp was originally bound. A car pull-up also sends a different owner event
from the initial hand contact: the original A-car listener triggers tremor
on acquiring the handhold and the three synchronized mid-climb performances
only on the explicit mantle. The clips remain live for 5.90 seconds.

In `fall-land-hard-run` the right leaf of the original hurt blend contributes
a one-frame arm pose, not a zero-length full-body landing. Retain the clock
and movement of its left sibling; a sparse absolute pose is a joint override,
not a delta pose. The recorded input lands then returns to normal running.

Normal play subsequently reaches `rs-shift-04`. Its installed on-enter sends
0x70d80c4d to `ss-move-type-1`. The active state 0xf209c884 has no handler:
it is authored in the script's separate `--all--` state. Retail PPU 0x7c8b74
calls the same event dispatcher 0x7ddfe0 first on the active state and then
on 0x29ba234b (`--all--`). After restoring the shared event path the
installed process switches from walk-hurt to walk-fast-hurt/run-fast-hurt;
this is not a chapter-specific speed setting.

There was a separate physical stall. In the previous run's tick 26020,
A-car triangle 88 is 0.389 m from the upper capsule centre (radius 0.4).
Only part of the forward motion points into the jamb, but multiplying the
whole vector by the time of impact returned zero. The head sweep now clips
only the inward horizontal component and re-sweeps the tangential remainder
against possible second obstacles. It adds no Y displacement; the original
vertical clearance test still rejects penetration of the undercarriage.
Native test and same-input fresh-save metal replay in `ultra-1210`:
`third-shift/{treadmill-corridor-steps,treadmill-slide-retail}`.
The corrected run enters the three authored speed-check volumes and the
final jump area. Merely reaching that volume is not a successful cliff grab.

At the end of the aisle, two real controller jumps (ticks 25880 and 25899 in
the recorded route) cross `rs-jump-to-cliff-1`. The original on-enter sends
0xd62f6f02 to a process which is *not* spawned by the initial climb package
set. The single original camera volume `level-load-train-wreck-first-1`
re-evaluates to scheme 2 in treadmill, adding train-wreck-a/a-fg among
others; scheme 1 is correct at the start. Under the previous position-only
cache the process was absent on a continuous run but present in a checkpoint
reload of the same task. Invalidate its task-dependent answer at a real task
handoff; do not force extra packages at game start or respawn the player.
The source-data regression evaluates that very same mapped scheme lambda
against each original task record. The actual fresh-save run now dispatches
the new cliff reaction plus the two authored car clips.

The natural jump still died five seconds into the correct cliff response.
Both scripts animate the same two cars. The old wait attached to the object,
so after replacement it followed the new cliff-leap clip while the old
treadmill timer remained active. Native wait-animate (0x2db0c4) waits on a
particular animation request; replacing a SimpleAnimator request (0x162ba8)
releases its old waiter via 0x7bf5d8 / 0x7bf338. Track the request token,
even if a replacement has the same resource and occurs on the same tick.

On the extended controller fixture `train-wreck-first-window.json`, starting
at New Game, the five consecutive original beats now pass with no treadmill
checkpoint restart. The jump trigger fired at 414.512 s, the full-body
drake-fall ran 9.33 s, the cliff climb began at 423.856 s and ran 7.90 s.
At 431.760 s the original task hands off to the 247.3 s Flynn flashback.
This covers the hanging train section, *not the rest of Chapter 1*. The
native release regression suite passed 183/183. The late fall close-up still
frames the actor at the lower edge, so this is story/control proof and not
a claim of exact camera framing.

**Snowy wreck / Chapter 1 is not over at the bar.** A fresh-save continuous
controller replay naturally finishes the entire original 247.3 s Flynn
movie. At 679.056 s the graph selects train-wreck-burning-tree; the original
actor script puts Drake prone and waits for the left stick towards the
authored leap-dest-pos-1. The port's signed forward direction was the
opposite of actual gameplay: from the real fixed overlook, upper left did
nothing, lower left started drake-get-up. PPU 0x14d574 calibrates its raw
stick using 0xad2bc (0.2 radial dead zone) and compares dot > 0.7. Use the
already-normalized host pad's **up-positive** Y. The regression uses the
actual authored point and captured actor and camera. Same continuous replay
at 687.056 s, upper left now starts the 4.53 s get-up, at 691.600 s hands
control to the player, and left-stick walking crosses rs-how-am-i-1. The
native release suite passes 184/184. This is not proof of the subsequent
collectible, vehicle lock, later movies, or entry into the museum chapter.

For the snow appearance, see the 2013 PlayStation Nation PlayStation 3
recording `-Ir57osZa3E` around 08:38 and the ordinary New Game fixed snowy
overlook after the bar. The original foreground snow shelf reads brighter
and the snowy rock boundary has much more contrast. Our distant mist
streaks are conspicuous. Camera/event phase and video encoding are not
identical; a flame of a different size here is not evidence that the
later scripted explosion (animation, particles, lighting or audio) is absent.

### First visit snow wreck: full squeeze, snow melt, first physical pickup

The normal New Game replay (isolated save, no task override) now starts
the bar at 431.760 s, returns from the original 247.3 s film to the snow
at 679.056 s, plays the get-up at 687.056 s, changes to the cattle-car task
at 734.304 s, and enters the original squeeze at 747.776 s. Two independent
issues had prevented this: the script's Move/GunMove/IdleAmbient check
was always given Normal for ground travel (native current action comparison
0x675664 / 0x708ef0), and a fire reaction's stop-animating track 2/3/4/5
had canceled the unrelated track 0. The stop selector is read at 0x2db2b0;
0x7c0ca0/0x7bfb78 select the animation group. Protecting the base track
from that accessory stop does not implement independent accessory blend
stacks. The original 7.07 s synchronized set consists of Drake, two steel
beams and the motor. Drake now emerges at [7.74,2.44,-50.77] at 754.848 s
and can walk away. Do not widen the trigger or remove the motor collider.
The local heater separately issues make-character-more-wet(0/1,-0.005)
per tick: 0x13e690 -> 0x37b034 -> 0x384090 saturates a subtraction from
each original mask. This is not a fix for the overall ground snow material.

The first pistol spawner (7a3ca39d) has no ammo-amount. The prior adapter
ignored it on contact, even with the right input. Original 0x8a0bc8 ->
0x86f840 selects player-weapon-settings.bin single-player table 974cf651
and offsets 0x94/0x98 (22..26 on Normal for f7dbf4c5). weapons.bin's
separate capacity is 15. The contact test uses the same route/binary settings
apart from the fix, crosses within 0.1 m and presses Triangle; one physical
pickup replaces zero. Normal New Game at 762.88 s independently confirms
the same pickup, +22 total and 15 displayed in the active magazine. No
duplicate collection, no climb/treadmill reload. Exact global retail RNG
sequence, unlocked bonuses, pickup-reach animation and enlarged contextual
prompt area have not been validated; the current default draw on collection
is not the original spawn-time RNG ordering.

Artifacts under ultra-1210/third-shift: first-native-track-cleanup,
snow-first-contact-{old,new}, first-native-pickup. The PS3 recording cited
above around 09:27 shows the squeeze and then the pistol. Match the event,
not the exact camera, and do not use this as proof of later gunplay, story,
explosion, materials or chapter handoff.

**Cattle-car entrance and real follow camera:** The original region's
`script-funcs.bin` helper 35df9f5c uses held pad 1 mask 1 (D-pad Up,
Inspect), independently of Triangle for the physical pickup. Moving to the
authored pad, Drake and the door start cattle-car-entrance-drake (4.20 s)
and cattle-car-entrance-door-anim (2.70 s). The opening is at the end of
the sliding door: the pre/post collision meshes moved 0.89 m along its rail,
so trying to walk through its middle is correctly blocked.

Inside the car rs-cam-cattle-car-interior-1 directly issues
camera-enable(cam-follow-tight-1,follow,2.0,12). The exit requests a 2 s
fade. 0x14c908 passes the typed camera to 0x356770; 0x353c48 initializes its
parameters and 0x33e164 loads authored overrides. Its profile contains the
camera.bin default follow block at +0x54; 0x82f45382 overrides +0x6c
(follow distance 2.5 m) and 0x361bc929 sets +0x74 (HFOV 90). The old
adapter rendered from the parameter locator [4.49,7.31,-46.10] with its
identity rotation, facing straight away from the player. The shared mode
now follows the player, frames the rendered target, accepts normal stick
movement, uses those overrides, and crossfades from the real outgoing view.
Other authored follow tuning and the full native camera-priority stack are
not certified here.

Fixed-frame images snow-follow-latched-{old,new} keep the **identical**
body position [2.26864,2.66553,-49.01732] in both; eye to actor+1.2m dot
view changed from -0.5795 to +0.9953. This is not a PS3 frame match and
does not correct untextured silhouettes outside. Normal New Game from an
empty save, `ND_VERIFY_TRAIN_ROUTE=first`, using the extended
`tests/data/train-wreck-first-window.json` at 48791 ticks: snow proof
**10/10** (bar handoff → grounded locomotion → full 4-actor squeeze → actual
pickup → door duet → interior region with normal movement), final
[-3.66248,2.96082,-50.37144], first-visit world, no scripted fatal error,
no treadmill reset. Files: first-follow-cattle-interior, snow-cattle-follow-before-after.jpg.
This is the interior barrier, **not** the locked exit, explosion, or Chapter 2.

### First-visit cattle car: actual locked exit

The rear barrier is not unlocked by simply interacting twice. The original
gate class runs the failed kick, leaves a real gap, then waits for an attack
on the lock actor before enabling its successful duet. Retail process
initializer 0x7c96d4 distinguishes immutable class defaults from mutable
process variables by the field at declaration +8, not by treating that field
as an array count. A missing instance tag still uses its original typed
class default. Retail boolean setter 0x7d7940 and waiter 0x7d7450 normalize
truth values: the gate writes 1 and waits on 0xffff. Comparing these two
as integers permanently blocked the actual script, even with correct tags.

Normal aim now dispatches the retail attack message to the **nearest** owned
foreground collision hit when its process accepts attacks. World triangles
and solid vehicle panels in front still occlude the lock. No automatic aim,
direct unlock, gate-specific ray exception or forced task change is used.
An empty-save New Game with first-visit fail-fast checks traversed the fence,
failed kick (786.896 s), actual lock hit (800.496 s), original lock/chain
animations, second kick, and natural switch to train-wreck-flaming-boxcar
(811.136 s). See first-flaming-through-native-lock and
snow-chained-gate-comparison.jpg. The latter compares the PS3 sequence,
not a synchronized frame. There are 191 passing installed/runtime tests
in test-chain-proof.log. This does not certify the explosion, snow rendering,
remainder of chapter 1 or Istanbul; the next tick range revealed a separate
animation-layer validation failure.

The next crash reproduced at frame 50,730: the same one-arm sparse pose
appears in nested branches of the native landing animation. The flattener
kept all left-arm coverage while also adding the right arm sample. At a
0.64 crossfade the merged `idle-hurt-arm-l-part` weight reached 1.28.
The right sparse sample now takes its weighted share of the matching
left clip's joints, preserving unaffected body, unrelated parts and
additive tracks. The scene still rejects invalid weights. The same clean
New Game input subsequently finished all 51,015 requested frames
(first-boxcar-through-layer-bound), 15/15 snow-story beats, through the
same landing without a runtime error. 192/192 tests passed; later events
in the flaming wreck and full Chapter 1 are separate checks.

The subsequent snowy boxcar had a white sheet across the right side. Original
placement group 0 of `train-wreck-a` mesh 56 instance 0 is the
`general/shadowblocker/shadowblocker` proxy with draw flags `0x5800`; the
adjacent group 1 has `0x4000`. The color pass formerly excluded only the
`general/ik-only/shadowblocker` variant. Both names now honor the authored
shadow-only bit without changing collision or excluding the unflagged group.
Same camera/input at snow frame 10,420: the three proxy pick depths were
2.07–2.73 m, in front of the actual car wall. At (1100,355) RGB changed
from 180/176/189 to 46/32/34. A floor control (570,590) stayed 76/85/135.
`snow-boxcar-white-sheet-before-after.jpg` is a port before/after, not a PS3
reference. All 193 installed/runtime tests passed. This does not validate
the ground snow material, sky, or later tanker explosion.

### First chapter, through the burning boxcar: a false shell was both visible and solid

The wall at the first wooden crate was not defective jump clearance. A sphere
with the retail ground-acquire endpoints hit at 0.42597 with normal
(-0.926, -0.143, 0.349). Casting separately against every resident package
found one source: graphics mesh 1, instance 2 of `train-wreck-a-low`, material
`trnwrk-boxcar-main-cheap/default`. That package has **zero** BG collision
triangles. The full-detail car has 45,166 native triangles; the same cast
against those, and against the other actual collision resources, was clear.
The low car shell was also in front of the crate in the previous normal render.

On the disc, streaming region `level-load-train-wreck-first-1` in scheme 3
requests `train-wreck-a-low` as a resident package **and** includes it in
`level-no-display-3`. PPU 0xBA9D0 adds the load records; the subsequent
0xBA258 marks existing matching records with the no-display high bit. Being
resident does not imply having a scene draw or a native physical wall.
The adapter now applies the active native visibility mask to already-loaded
and newly spawned static draws, without hiding actors or deleting real
collision. It does not fabricate collision from an alternate art-only
package that declares none. This is not a global `-low` name filter.

An input track starting at the **official first-chapter flaming-boxcar
checkpoint** runs to the burning car, vaults the obstacle, opens the door,
grabs the first wooden crate edge #430 at height 10.24, shimmies over #429
to the authored standable portion #428 and pulls on top at height 10.26.
These runs used the normal player and keyboard with no transforms or chapter
changes written by the test. Evidence:
`ultra-1210/third-shift/snow-native-{vertical-handoff,case-first-grab,case-rim-up}/`.
The original console footage shows the same sequence of actions, but is not
a synchronized render comparison. This is not the subsequent tanker blast,
the end of chapter 1 or verification of the snow shaders.

A separate upstream failure was visible with forward held at an ordinary
snow slope. The hurt walk was replaced entirely by `run-spine-down`, so
physics received **zero** intended displacement although head clearance
was 1.0. The retail spine clip has only 32 animated joint rotations, no
root/pelvis animation, zero align travel and flag 3 at ANIM payload +4,
while `walk-hurt-long` has flag 1 and 1.85 m/s align motion. PPU 0x2EA370
masks bit 1 of the same ANIM flags and branches over the installed
“non-additive” diagnostic if set. A clip name need not contain “add”.
Using the actual flag retains full locomotion under the slope correction:
the identical controller replay is moving at 1.85 m/s at tick 2364 instead
of 0. A delta joint stream can still own a separate ordinary raw action-pack
locator: e.g. the original pipe idle atop `idle-base-noarms`. Joint blend
type and physical authority must not be conflated.

### Train wreck: the tanker trigger belongs to the moving car, not the action-pack origin

The completed flaming-boxcar state is not proof of the tanker explosion.
From the installed first chapter's flaming-boxcar checkpoint, ordinary input
climbs the red wall rungs, exits at the roof, then the VM receives
`rs-task-flaming-boxcar-complete-2` at 55.872 s and enters
`train-wreck-tanker-exp`. The actual subsequent `rs-hill_slide-1` region is
parented to `wrk-passenger-car-02` in `train-wreck-b-ingame10.pak`.
Its original inside handler sends event `0x830017b7` to
`ss-train-wreck-cars-top-1`. A camera cut or an earlier fire is not evidence
that this handler ran.

Retail `0x114D60 -> 0x114738 -> 0xFAED8` resolves a physics-bound actor's
foreground binding rather than reading the action-pack frame. SimpleActor's
foreground collection is at +0x84; `0x396EF0` reads the default body index
at +0x20. Records are 192 bytes; descriptor +0xB4 points to the body whose
joint index is at +0x20. `0x3E6754` then supplies the posed body transform.
The default is binding zero when no joint override is supplied. Named joint
overrides are not covered by this particular passenger-car fixture.

A fixed frame (3610) with identical public inputs before and after binding
restoration leaves Drake at [-13.04, 17.07, -67.94]. The region previously
resolved to [0,-0.00000477,0] and identity rotation. After correction its
origin is [-0.663196,14.032119,-81.567940], q=[0.112125,-0.36158,-0.05071,
0.924184], matching the on-disc parked actor. The 77-joint installed
regression tests a point in the car, rejects the same point by the obsolete
origin and suppresses the trigger when its owner is not spawned. 196/196
runtime library tests pass. This establishes trigger placement, not the
complete tanker cutscene, first-chapter completion, or visual parity.

### Train wreck: through the passenger-car stack to the tanker director and second flashback

The real gap after the burning crate leads to the **rear of the passenger
car**, not directly to its roof. From the official first-chapter tanker
checkpoint, `ultra-1210/third-shift/tank-skylight-w.json` crosses the gap,
lands at [-7.85,13.65,-72.69], enters the original target-car camera region,
and traverses the inside using controller input. The area by the stacked
army crates runs `rs-disable-aim-1`: retail 0x5B67FC clears a single action
flag. The former adapter treated its explicit 0x10 as a disable-everything
fallback, losing both sticks and jump while standing next to the exit.
It now suppresses aim without suppressing locomotion or jump. Two other
native calls there set finite dyno controls (bool at 0xF50553, aim angle
at 0xF504D0 when supplied). Their setters are represented; equivalence of
every downstream retail dyno candidate test is **not** asserted.

The trajectory catches army crate #150 at 12.320 s, rises to the skylight
and enters the original moving region `rs-hill_slide-1` at 16.224 s.
That fires event 0x830017B7 on `ss-train-wreck-cars-top-1`, which starts
the 17.33-s Drake and carriage tracks. At 19.024 s the native program
starts `tanker-explode-1` (2 s) and `tanker-cap-explode-1` (1.83 s).
At 41.568 s the native task transitions to `movie-intro-flashback-chloe`.
Evidence: `third-shift/tank-story-settled/replay.log`. That is the **second
first-chapter flashback**, not Chapter 2 or proof that the full chapter is
playable from a fresh save on this revision.

Notably the car animations alone produce **no fireball** across the
same outside-camera frames 1185/1193/1201/1214/1234 on the earlier binary.
The early bright fire at the flaming boxcar and the blast outside the
passenger car are separate events. A reference console gameplay clip from
[the original playthrough](https://www.youtube.com/watch?v=-Ir57osZa3E&t=701)
shows an outside-camera flash at that later event; timing is matched by
scene/action, not a synchronized retail input trace.

**Tanker particles and the next playable handoff (original-disc release).**
The shared spatial effect manager accepted camera-linked spawners but lost
explicit scene-script births (0x150674 → 0x150008 → 0x80e00). The three
named tanker spawners all have the no-auto-birth flag. On this route their
FG package also arrived **before** their region-declared `part-trainwreck`
module (52 groups / 200 descriptions). Missing groups were dropped
permanently. The adapter now honors independent explicit births and
resolves waiting templates when a later region supplies the module.
The actual three groups resolved 6/6 explosion, 3/3 continuing fire, 2/2
dust emitters. Tick 1234 on the normal-input route now has a bright fireball
in front of the tanker and a dust cloud. Suppressing only these named
emitters on the fixed binary changed 500,271 pixels by at least 8/255,
413,036 by at least 32, maximum 210. See
`ultra-1210/chapter1-tanker-blast-before-after-console.jpg`.
Large lobes remain too smooth: the native fireball material
`general/particles/explosion-02-fog` samples edge-trans, twisting noise,
and a gray fire texture. The generic port had used just edge opacity.
The explosion's look and timing are **not** certified console-identical.

After the Chloe flashback (time 144.704 s on the continuous tanker replay)
the original accepts forward on the stick, plays the 6.70 s sit-up, then
the 5.00 s get-up. The old player completed that task at world
[-1.31,5.14,2.83] with no floor, far outside the actual car. The original
named reference `pos-wrk-passenger-car-01-apref-1` is a child of
`wrk-passenger-car-02`. 0x14bf58 → 0x7fa3c resolves its live parent/body
via 0xfaed8; 0x29ccc keeps the parent's binding rather than treating the
result as a fixed world position. The adapter now supplies/follows the
correct frame. On the same input at t=14.272 s from the wake-up checkpoint,
the character **and** controller hand off at [37.44,8.98,-70.25] with real
floor Y=8.98. `ultra-1210/third-shift/tank-wake-physical-locator/`.
The real post-wake boxcar route, later Istanbul transition and complete
start-to-finish acceptance still need their own control replay.

### Tanker receivers, particle density and the separate smoke disk

The tanker's fire graphic and its light on the environment are two
separate original emitters. The fire program reads the green density
channels from two warped samples and uses the clamped edge sampler for
coverage. It emits RGB with alpha zero under ONE, ONE_MINUS_SRC_ALPHA;
this is not interchangeable with an opaque radial sprite. Restoring
these inputs on the scripted player route changed 148,398 pixels by
at least 8/255 at engine tick 1234. See
`ultra-1210/chapter1-tanker-native-density.jpg`. The reference-console
shot is at a nearby phase, not the same input/camera.

The type-8 map on `igc-train-wreck-tankerexplode-a/light-emitter`
contains **position, RGB and extent**, not particle texture coordinates.
Its eight destination lanes bind attributes 0/1/2, 9/10/11, literal 1,
and attribute 12. The retail cull SPU tests this type at 0x14588,
validates its map at 0x9ba8 and writes half the extent as radius to light
record +0xc (0xa6a8..0xa6e0). The stationary single-burst case now runs
its particle update clock and sends that light to scene receivers instead
of generating a radial sprite. This does not implement all moving
particle lights or certify the original attenuation equation.

Original-disc `train-wreck-first/train-wreck-tanker-exp` checkpoint,
normal pad, 1280×720, tick 1234: the blast light was at
[-18.19,34.33,-109.04], radius 13.84 m, linear RGB [6.414,4.026,2.861].
`ultra-1210/third-shift/tank-map8-{default,off}-1234` differs only by
suppressing particle lighting (capture, input, camera, grading and
exposure unchanged). On vs off, car (300,220) reads RGB [92,82,108] vs
[62,72,104]; the boulder draw identified by an independent unlit ID pass
at (475,390) reads [129,129,157] vs [90,103,140]. 98,384 pixels change
by at least 8/255; maximum 122. See
`ultra-1210/chapter1-tanker-local-light-on-off.jpg`. This establishes
world-surface lighting, not light-energy parity with the PS3.

The hard white circle near (600,322) is **not the light**. Suppressing
only `igc-train-wreck-tanker-fire-a/volumeSmoke-emitter` removes all
4,365 white pixels in the (565,281)..(645,366) diagnostic crop. Removing
only the light emitter, smoke stack or embers does not. Its shader is
`general/particles/smoke-volume04-fog`, a different 0x840-byte fragment
program with original density/normal/mask/scene-depth inputs and
premultiplied coverage. Do not hide the smoke to make the screenshot
pass; the volume-material path remains open.

The exposed foreground boulder is native shader 111 in `train-wreck-a.pak`,
not the ground, snowflakes or a separate fog layer. The fixed-camera ray
and magenta material-ID control identify mesh 23 / mesh 51 instances.
Original FP 0x1f0/0x380/0x490 remaps N.y with authored 0.63/0.83
endpoints; 0x360/0x420 also remaps directional light with 0.39/0.71
endpoints before blending the authored snow colours. A first change to
baked prototype mesh 0 (host mode 8) caused **zero** pixel change: these
visible multi-instance rocks lack placed irradiance and use host mode 9.
Both now transmit the same slope/shade data while retaining distinct
light sources. The installed-disc GLB round trip asserts both modes.
`ultra-1210/third-shift/tank-{map8-default,real-rock}-1234` (same light,
camera, input, fog and exposure) changes 116,523 pixels ≥8/255, max 100;
steep faces darken and upward rims retain cover. In the ID-confirmed
rock at (475,418), RGB changes [122,124,152] to [56,64,95].
See `ultra-1210/chapter1-tanker-boulder-snow-authored.jpg` for the full
frame and same-pixel crop. This is support for authored snow coverage,
not parity of snow grain, scattering, distant weather or console luminance.
Installed original-disc and ordinary library regressions: 201/201.

### Post-wake crossing into boxcar 2: public player and ordinary inputs

The official `train-wreck-first/train-wreck-boxcar-1-wake-up` checkpoint
starts the injured get-up; free control resumes inside the rocking
`wrk-passenger-car-02` at [37.44,8.98,-70.25]. The script's
`pos-post-wash-rail-jump-1` belongs to the *other* moving car,
`wrk-box-car-02`; its live world point near takeoff is [43.30,9.41,-75.00].
Do not use the package's static [33.12,6.09,-68.87]. A contact trace
checks the original actor-region half-spaces without expanding them:
in the earlier path frame 1162 was just outside the jump setup region;
frame 1166 was inside, and the native setting was then present.
Receiving the marker by itself is not evidence of the entire native
midair controller.

Replay `ultra-1210/third-shift/tank-box-up-diagonal.json` from that
checkpoint (2490 frames, 16ms step). There are **no player warps,
task switches, scripted grasps or debug pose commands in the track**.
At 18.54s takeoff; at 19.664s the falling player catches the yellow
bar underneath the far car. Shimmy right on the linked edges of
`wrk-box-car-02` from 68 to the end of 57. The open floor lip
(edge 44) is 2.14m from the hand there; the right/up jump at 35.200s
plays the three native `ledge-jump-up-right-long` clips and catches
the floor lip at 36.544s. Pushing over the edge makes the native
`rs-complete-task-boxcar-1` volume fire at 37.552s; task advances to
`train-wreck-boxcar-2`. Ordinary walking after the mantle is confirmed
on the car deck; running off its next broken section falls through the
actual opening. The source reference shows a second jump across it.
This is a checkpoint-through-natural-task-transition, **not** a claim
of an end-to-end Chapter 1 replay or original camera fidelity.

Continuing that same ordinary input recording (`tank-dagger-museum.json`):
at 45.024s another run-jump crosses the broken boxcar floor, followed by
the original moving trap door at 51.184s and Drake's 9.00s drop clip
at 51.520s. On walking after landing, the real `rs-task-knife-found-1`
fires at 70.688s; disc film `movie-wrk-find-dagger` plays and clears
without a skip at 250.736s. Next task/chapter/level is
`museum-start / museum / museum-sewer-start`. Two runs with identical inputs up
to tick 20,250. Results at tick 20,250 (neutral) and 20,500 (forward 128 frames,
then released) give [-111.86,-29.50,69.22] and [-115.20,-29.50,71.68],
respectively, with locomotion returning to idle: the sewer is controllable.
`chapter1-boxcar-to-istanbul.jpg` shows actual handrail, broken floor,
disc movie and real-time chapter-2 player. This verifies the final
checkpoint-to-next-chapter stretch, not an uninterrupted title-to-sewer
run. This capture also revealed a real missing Flynn voice, separate
from successful player control.

### Museum opening: Flynn identity, order and first line

The continuing actor field at task +0x48 holds the checkpoint-specific
spawner, not the symbol used by the script. It binds `flynn` to
`continue-flynn-start-1` here, `continue-flynn-steam-1` later, and
`continue-ally-start-position-113` even in the named Gompa Flynn task.
The scene and the NPC order/wait table now resolve to one live actor; a
binding alone does not create or resurrect an agent.

From the official `museum/museum-start` checkpoint, same neutral pad and
1,500 frames, the old run produced both a missing speaker and a one-second
fake speech wait. With the task role only, it started Flynn's original
6.30s traversal but `npc-move-to` still could not find Flynn. With the
shared NPC lookup, the traversal starts at 0.384s with zero script errors
and zero missing natives. Compare `third-shift/museum-flynn-{nobind,slot48,order}`.
The original English line for 0x24017e79 is
`mus-fln-n-enter-sewer-001.xvag`: actual disc decode, 30,408
sample frames at 32 kHz, non-silent PCM16 peak 30,490. This checks the
asset, not audible hardware output or the entire cooperative lift.
Full installed/runtime regression 203/203. The ordinary post-wake route
above is preserved in `tests/data/train-wreck-first-wake-to-museum.json`;
use the public headless player with the named train-wreck-first/wake
checkpoint, 20,500 ticks, a fresh data directory, and no script inputs.

**Fresh New Game to the burning boxcar, one ordinary controller track.**
With an empty data directory, no task override, 51,480 frames and
`ND_VERIFY_TRAIN_ROUTE=first`, the revised fixture
`tests/data/train-wreck-first-window.json` reaches the original window
and interior (3 camera views), all 3 shutter/3 summit/5 treadmill beats
and recovers control after the roof with no treadmill checkpoint reload.
The unskipped first flashback starts at 432.368 s. Back outdoors,
the track completes all 15 ordered snow/door checks: actual pistol
pickup, failed manual kick, reactive lock opening, then the successful
kick at 806.016 s. At 815.040 s the campaign changes naturally to
`train-wreck-flaming-boxcar`, with the original acquired handgun
(0xf7dbf4c5, 14 left in the current magazine). This is **not** the
whole chapter. The accumulated diagnostics include a missing VOX argument
and absent tag 0xa3cb433d; the current script-error field is clear.
Evidence: `third-shift/newgame-original-pistol-gate/replay.log`.

The independently reproduced museum speech handoff on the headless audio
service is Drake at 1.888 s, channel 256, 1.403 s; Flynn at 3.552 s,
channel 257, 0.950 s (`third-shift/museum-flynn-audio-bus`). No
speaker output is claimed. Separately, accelerated CPU-only replay could
exhaust the 16 MiB VFX owner-state history before its workers caught up;
that run was aborting, not discovering a bad game script. Offline playback
now fences and drains already accepted owner-state samples before taking
the next one, without redriving the game VM. Interactive mode stays
nonblocking and GPU packets never enter this CPU-only shortcut. All 17
VFX tests passed; the formerly aborted 8,450-tick input completes with
the new build (`third-shift/snow-old-track-fence`).

**Complete continuous first chapter to controllable Istanbul.** The
desktop player on Apple M4 Max completed 84,400 frames of a single
public-controller recording with an empty data directory and no task
override. See `tests/data/train-wreck-first-newgame-to-museum.json`.
It passes the previous 15 snow checks and all 15 consecutive story
transitions without a repeated task: climb, first flashback, cattle car,
burning car, tanker, Chloe flashback, both remaining cars, dagger movie,
then the museum. The original tanker animation triggers at 894.944 s;
the second flashback begins at 917.488 s, the dagger movie at 1091.312 s
and the first playable sewer at 1271.360 s. The original Drake/Flynn
VOX are submitted in that order. The final forward-then-neutral input
moves Drake 4.15 m horizontally before returning to idle.
This run establishes route continuity and gameplay
handoffs, not full parity for visuals, combat, audio mixing, or Chapter 2.
Earlier per-task script diagnostics reset on chapter transitions; empty
diagnostics in the sewer cannot be used to clear earlier tasks.
Reproduce with `ND_VERIFY_TRAIN_ROUTE=first ND_TRACE_TRAIN_ROUTE=1
ND_TRACE_SPEECH=1` and the public headless player; check its combined
output with `python3 tools/verify_nd_first_chapter.py replay.log` (an
incomplete/checkpoint-only recording is rejected). Screens and the
qualified log are under `third-shift/newgame-istanbul-continuous-1`.

**Title statue: native normal prepass tested and excluded as the broad
shadow problem.** In the matched dual-Blinn programs, the VP uses the
same world inverse-transpose rows for original vertex normal and tangent,
independently normalising both. FP35 0x010/0x070/0x100 normalises N, T
and their signed cross separately, not by orthogonalising T to N. The
mapped result is written to the normal buffer without a final normalise.
In the receiver FP34, 0x160/0x170 compares its squared length to
0.89990234375; 0x1b0 copies the geometric normal under NE on the resulting
condition code, before 0x1e0 normalises. The Metal path and regression
now preserve this difference: a deliberately nonorthogonal frame with
T·N=0.6 falls back for one test normal but not the opposite slope. No
assumption about exact PS3 RT precision or sample locations was made.
Only 29 of 9,069 real gold vertices across six materials have |T·N|>0.1.
In a fresh ordinary Press START capture at 2050, **zero** of 76,127
central statue pixels change by three or more display levels; the 35,213
away-facing samples remain RGB 54/48/35 vs 69/64/42 in the registered
reference. This fixes semantics but is *not* a new visually improved
statue or evidence that all shared illumination is correct. Disk evidence:
`ultra-1210/gold-t12-normal/{before,after}.png`, `metrics.log`,
`gpu-test.log`, `gold-all-passes.log` and `gold-source-frame-orthogonality.log`.

### Chapter-one tanker: phase reference, firelight, intersecting dust and cold snow

This is the exterior passenger-slide event on the initial wreck, not the earlier
boxcar flame. Use train-wreck-first/train-wreck-tanker-exp and the ordinary
input track third-shift/tank-skylight-w.json for local fixed-frame controls.
The authored exterior camera begins at engine tick 1014 and tanker clip at
1189 (19.024 s). For comparison with real PS3 footage use **both** original
tanker sounds, not the first bright video frame alone. Four independent spectral
matches (scores .818–.918) locate sound 1 at video time 18.191 s and sound 2 at
19.317 s. The original visible flash follows at ~18.218 s, interior shot at
~19.052. Our camera and character framing differ. Compare corresponding event
phases, not identical camera pixels. See fire-phases/tanker-sound-synced.jpg.

- Six stationary fire emitters in the neutral pre-blast shot are ordinary
  parentless PartSpawner births, not gated by the director blast camera list.
  The two fireball particle programs request finite birth schedules (sixteen
  births each), and the position/size of their emitter volume changes during
  that interval. The retail spawn job 0xb9b300, at +0x6818/+0x6e34, also
  fires the gated blastMaster triplet after 0.10 s. Start-rate-only allocation
  discarded the triplet because its first sample was zero. The verified
  flash at +128 ms and +400 ms now reveals this fire; +32 ms is still weak.
- The fire emitter volumeSmoke has separate authored billow, spherical normal,
  heat, parallax, colour and radial-coverage channels. Implementing those
  channels changes real frames. This **does not** explain the whole late white
  veil. With the main fireball held fixed, excluding only the *separate*
  igc-train-wreck-tanker-a-dust group changes 787681 pixels by >=8/255 at 1234
  (+720 ms). At (100,480), RGB 168/170/191 becomes 34/45/72. Excluding the
  body's dust changes zero pixels by that threshold. Neither isolation is a fix.
- The fire-flicker parent's emission curve ends at 1.9333 s but its stationary
  light child has an infinite authored life after spawn; losing this child
  switched two burning-tanker sources off. The explosion light child's own
  native lifetime is 1.8 s. Do not confuse those lifetimes with parent emission
  duration or resurrect killed owners. The regular-flicker-only fixed-input
  render changes 25508 pixels by >=8 at tick 1075, 32070 at 1188 and 10695
  at 1214. At the two prior sample car/rock pixels this particular change
  is zero; the *blast* point light, separately isolated, does affect them.
- The original first tanker clip's EFF event at frame 0 resolves through
  audio.bin and Scream's train-wreck-local index 17/external-grain 45 to
  wrk-tanker-explode-v2.xvag. The passenger car's slide clip, EFF frame 119,
  resolves index 18 to wrk-tanker-explode-02.xvag. The common decoder
  previously rejected the latter six-channel asset solely because cpan was
  absent. Native reader 0xaaa9bc uses the tagged order table at 0xe1bea0
  instead (0x80000001 through 0x80000008); six independent speaker impulses
  verify the restored interpretation. Real software mixer output, without
  changing system volume, has both streams decoded and playing at 19.024
  and 20.192 s respectively: inter-cue distance 1.168 s versus 1.125 s in
  the PS3 capture. The short live-window source peaks do not prove matched
  final loudness/spatialization.
- Keep the cold scene and warm light separate. Original pre-battle area
  0xf8cd5e96 includes ambient light, blue fog (.05,.11,.20) and the final
  grade (1.1,1,1.3); all were active in the sampled frame. The original
  video is limited-range BT.709, converted to RGB before sampling. Paired
  *patches*, not exact corresponding texels, have PS3 vs earlier host B/G
  1.40 vs 1.33 (unlit snow), 1.86 vs 1.66 (shadow rock), 1.65 vs 1.52
  (distant opening), but 1.32 vs 1.33 on warm metal near the flames. Do not
  globally add blue. Snow-bearing boulder FP111 and drift FP86 both bind
  g_cRim / g_cSubSurf and g_fRimSubSurfaceInOut; on each original shading
  path the view-dependent terms precede final lighting or rock coverage.
  The producer in 0x7587f8 (0x75915c..0x759234) multiplies settings
  +0x7a8/+0x7b8 intensity by the next three RGB values into constant
  buffer 2 +0x1f0/+0x200, and copies the four +0x7c8 endpoints to +0x210.
  In this scene both colours are **neutral .5/.5/.5**, endpoints
  .4,-.1,.6,1. Missing snow angular response is a real material omission
  but cannot itself be the source of a blue screen-wide colour cast.
- The veiling group's blowOut-emitter uses smoke-wispy-02-ambient, FP139.
  T0/T1 are two scrolling sRGB reads of the same offset texture, T2 is
  a linear radial distortion mask, T4 green holds opacity at the displaced
  base UV, and T3 supplies colour. Premultiplied coverage uses soft depth
  (0.5 m). The vertex tint (.8,.9,1) and shader ambient (.125,.13,.15)
  multiply to (.10,.117,.15) **only on effects declaring that specific
  ambient path**, not on the emitted fire or a global screen overlay.

### Actual boulder placement streams vs. boxcar and title statue

The snow at the foreground rock and the left red boxcar are different receivers,
not grounds for globally tinting the scene. In `train-wreck-a`, prototype
30 has ten placements with separate light buffers linked at +0x18. A single
shared prototype's vertex array previously dropped these when there was
more than one placement. Angular snow bakes are now decoded per placed
palette; V8.xyz is authored indirect illumination, V8.w is a separately
unscaled sunlight visibility. At the same 234 vertices, the medians of
placement 9 are [.045,.068,.122,1], and placement 3 [.019,.028,.050,0].
The scene exports this RGB in the host baked-irradiance units and retains
the actual visibility input for the material's distance-dependent resolve.

For identical camera, inputs and release binary at train tick 1075, disabling
only the new placement path reproduced precisely the previous pinned release
PNG (SHA-256 `71cf84bb1e20b8faf86761abd85d939d032a2cfbb0fbcc2be953f0214c71c117`).
Enabled it changed 98,372/921,600 pixels by >=8/255 in at least one channel.
One identified boulder pixel (475,390) changed RGB (33,48,78)→(34,50,83);
terrain (410,405) stayed (36,50,81); left car (300,220) stayed (58,55,79).
This is missing data restored, not a claim of identical PS3 snow coverage,
ambient colour, fire brightness or penetration. Staged Metal originals and
the reference comparison are in `ultra-1210/fire-phases/placed-snow*` and
`boulder-placed-preblast.jpg`. The installed adapter run passes 208/208.

At the same frame, ray intersection with **posed** retail car art puts
(170,210) and (300,220) on LOD1 of `wrk-box-car-01`, actor 287, at view
depths 27.30 and 27.71 m respectively. Its vertex program does not take
placed V8. The normal-prepass consumer uses the world normal T12, probe
ambient T2, screen AO T0, diffuse T13 (+0x0190 in local-light FP20), and
separate specular T14 (+0x0150); the alternate unlit-by-local color variant
FP16 reads only T13.w for shadow. The original FP20 adds T13.rgb before
multiplying by albedo. The current generic metal/roughness path is not that
contract; the original point-light T5 falloff-texture row still has to be
traced. File evidence: `fire-phases/car-{poses.tsv,rays.log,vp.log,fp.log,sampler.log}`.

The title left gold sculpture is also **not** the lost multi-placement case.
All 27 draw fragments of the six visible gold materials use mesh 0's same
single-placement table (0xa9d50); the previous importer consumed it.
Three real surface samples have varying baked RGB and sun visibility (.390,
.876,1), and the original gold VP uses V8. This does not certify matching
original illumination, gloss, fog, DOF or final grade on the statue.

### Tanker blast: separate the opaque receivers, smoke, and moving flame

For actor 287's boxcar, FP20 adds the screen-local diffuse T13 then multiplies
by albedo; the native sphere producer FP97 had already applied normal cosine,
light colour and its T5 falloff sample. Applying generic GGX diffuse, including
1/π, to that screen result darkened it a second time. The matched receiver now
preserves original diffuse units separately from its specular contribution.
FP114 on the placed angular snow rock uses T13 but *no* T14 local specular. Its
mixed rock/snow albedo also receives the local diffuse units, without the
generic local metal/roughness specular term. This does not replace the still
unmatched radial T5 LUT, nor the original car specular producer. FP97 +0170
takes the squared distance, but +01d0 RSQ happens **before** +0240 DIV.SAT:
the numerator times distance is used for T5.x, not inverse-square attenuation.

Same binary, close controls and tick 1197 (+128 ms after the tanker cue):
correcting the car raised the upper louver mean from [92,80,109] to
[125,91,112], and lower panel from [91,76,102] to [115,85,105].
Turning only particle point lights off isolates upper-louver red contribution
of +26.6 before versus +59.6 after. Comparable (not identical camera) PS3
louver mean remains [224,143,137]. The sky (-0.1 to +0.1) and the foreground
snow control (≤0.1) did not follow the car change. Turning off only the new
angular-snow receiver in a second pinned replay changes 7,605 pixels ≥8/255.
At (486,376), a ray into placed medium rock mesh 23 placement 3 shows a
separate mean RGB change [83.0,98.5,140.6]→[90.4,102.6,142.7]. This is a
weak but measurable warm response, not original snow-rock parity. The nearby
brightest rock sample has particles in front and is not isolated proof.
See fire-phases/{car-panel-compare,static-1197,snow-receiver-poses}.log and
boxcar-material-locals.jpg.

Volume birth source: the task callback at table 0xeeb0 (worker loaded at
0x4000) picks separate sphere/cylinder branches. Out uses an X-rotated
cylinder, Up a ball, with linear radius and distinct seed steps; neither is
a half-extent random box. It forms the sum of the authored directed, radial,
XZ-plane radial, and Y terms with independent conditional jitter, then rotates
the launch vector. This is different from selecting the largest coefficient.
For the fixture at seed 73 and authored extents [2,3,5], the original raw SPU
blocks write Out velocity [3.549178,0.223041,0.693542] and Up
[-0.704497,1.048094,4.148928]. Both per-seed shape/velocity pairs now have
installed regressions; raw shape traces match 96 components (max 2.97e-7).
Real replay shows the +400 ms bright core closer, but at +720 ms >220 RGB
area **increases** from 104,356 to 117,226 vs PS3 nearby-view 62,758. Before
birth, both host frames are byte identical. Therefore restoring the shape and
motion is not a fix for excess white/late flame, and effect removal is only
an isolation control. Evidence: fire-phases/{volume-oracle,compare-fire-motion}.log,
tanker-birth-motion-phases.jpg. All 209 installed ND tests pass.

Native FP70 fireball material now uses the separately authored finite state for
each child, not a single averaged colour, size, lifetime and shader-input
curve shared by a whole emitter. At the same normalized age Out's original V5
mask weights include (.204,.796), (.707,.293), (0,0) and (.280,.720) for
four different children. Preserve the parent emitter clock on the original
Op10 path. The material's nonlinear density threshold is evaluated *after*
these per-child values. Same-camera pre-blast frames are unchanged. At +400 ms
>240-white count falls 62,463→61,342 (nearby PS3 64,723); at +720 ms >220
rises 117,226→117,698 (PS3 62,758), and >240 rises 81,376→85,922 (PS3
30,019). This is a verified implementation correction, but **does not
resolve the overexposed fireball**. See compare-child-density.log.

### Train-wreck chapter weather and injured Drake's original body frost

The original train-wreck task graph forks movie-intro-cliffhanger into the
foreground route and a parallel train-wreck-weather process through the
chapter join. This script-only process **does name a logical level**; it is
already in the loaded area. The importer mistakenly required all parallel
processes to have an empty level and therefore never ran it even after a
normal chapter start. The runtime now accepts a scoped no-continue, no-manager
parallel arm naming an already resident level, without triggering another
load. Train script 0x3ed2be7a runs its original state, including body/head
masks .75/.85 for the tanker continuation; enables ground and sky separately;
and sets the drying period of 80 s. At the live checkpoint tick 1281 both
64x64 masks are nonzero (no contact painting in this short replay).

This scene loads actor 263, hero-dirty-beatup; its outfit is *not* the winter
parka. Cloth FP60 differs from the parka's original fragment stream in just
one encoded instruction: +0xaf0 samples the global WetMaskSampler at TEX0.xy
not TEX0.zw. The injured VP duplicates V1.xy to both halves whereas the parka
has a separate UV atlas. The installed-data test checks genuinely exported
skinned vertices with the correct diffuse UV on this exact program pair,
in addition to the original parka control. No other character material is
forced to use the player mask.

Tanker checkpoint with normal inputs: frame 1075, same Metal executable and
camera, changing only the actor's bound body mask affects 12,624 pixels by
>=8 in the character region, maximum 67. Car and sky controls are identical.
Frost is clearest on the right side of Drake's shirt and at the hem; original
shoulder and pants response is stronger and the head, hair, ordinary weather
streaks and outdoor accumulation are not signed off. This is separate from
the tanker's fire and from ankle contact painting. See
fire-phases/{tanker-drake-injured-outfit.jpg,compare-drake-snow.log,
hero-weather-bytecode.log,hero-tanker-cloth-vp.log,hero-tanker-cloth-fp.log}.
The installed adapter suite passed 211/211.
