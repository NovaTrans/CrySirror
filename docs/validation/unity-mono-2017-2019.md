# Unity standalone Mono player, 2026-12-03

The fixtures use EC 2017.4.24f1, AI 2018.2.21f1 and KKS 2019.4.9f1 for Windows.
The player runs their shipped managed assemblies in the Rust CLR. The release
desktop entry selects the executable explicitly because AI also installs a studio.

## Reproduction

From the workspace root on macOS, build and play with isolated writable storage.
The other two executables are `game-illusion-Emotion-Creators/EmotionCreators.exe`
and `game-illusion-Koikatsu-Sunshine/KoikatsuSunshine.exe` under Downloads.

```sh
cargo build --release --locked --target-dir target/play -p crysirror-desktop --bin crysirror
qa="$(mktemp -d)"
CRYSIRROR_UNITY_ICALL_REPORT="$qa/unbound.txt" \
CRYSIRROR_UNITY_DRAW_REPORT="$qa/draw.txt" \
target/play/release/crysirror play \
  "$HOME/Downloads/game-illusion-AI-Syoujyo/AI-Syoujyo.exe" \
  --data-dir "$qa/save" --frames 900 --headless --capture "$qa/frame.png"
```

## Evidence by subsystem

- Across all three installed players, the public managed Physics methods hit a
  transformed collider at distance 2.5, select colliders by layer mask including
  layer 31, exclude origins inside the collider, and distinguish trigger modes.
  EC's RaycastHit contains a managed Collider reference. AI and KKS store its
  signed instance ID. Tests exercise each version's own managed wrappers.
- Mesh queries use the shared shape-query implementation. A bounded cache
  holds cooked triangle meshes keyed by the object's identity, vertex/index
  revision, convex flag and transform basis. Tests cover winding, original
  triangle index, barycentric coordinates and cache invalidation.
- All three original hair samples contain four bone influences per vertex.
  The EC sample stores a separate weight array (806 vertices). AI (7,384) and
  KKS (806) store skin data in vertex channels 12/13 with different index
  formats. A controlled skinned model presented through the release desktop
  Metal path changes the expected red and blue pixels when one bone moves.
  The fixture checks geometry rendering separately from game screenshots.
- In all three installed players, `GameObject.CreatePrimitive` returns
  the original Sphere, Capsule, Cylinder, Cube, Plane and Quad mesh assets.
  The tests read their vertices and triangle indices, check the filter and
  collider identities, destroy the GameObjects and recover the shared sphere
  from a new GameObject. Default material availability depends on stripping.
- AI's installed title Animator changes actual TextMeshPro caption alpha.
  The regression pauses the clip and resumes it, checks RGB preservation, and
  uses a serialized PlayableDirector and animation track to seek the caption.
- All three original legacy Animation/AnimationState wrappers pass the
  named-clip and queued-state tests. AI's imported BlueFlap clip contains
  12 rotation, 12 position and 12 scale curves. Sampling two frames changed
  9 of the 14 transforms of the installed bird hierarchy.
- The AI 2018.2 original WeatherMap pass writes a 1024×1024 render target.
  Eight pixels (32 channels) matched an independent evaluation of the
  installed D3D11 shader. The camera tests separately check color clear and
  preservation on a depth-only clear, concurrent render-target leases and
  delayed release of idle temporary textures.
- A manual AI moon camera renders its original sphere, shader and
  4096×2048 BC1 texture with 13 mip levels into an offscreen target. Seven
  pixel samples match independent shader, geometry and texture calculations.
  The sun-direction shader passed additive blending and camera layer culling.
  The phase shader passed a further seven samples each at +0.25 and −0.5
  with source-alpha blending. These tests use a normalized RGBA8 attachment.
- AI's custom sky draw in UnityPlayer 2018.2.21f1 (RVA 0x3621c0) uses the
  sphere built at RVA 0x35f810. The eight starting triangles undergo three
  four-way splits. Two more passes refine triangles with maximum absolute Y
  at or below 0.5 and 0.25. The geometry test checks 1,680 inward-facing
  triangles, unit-length position/direction inputs and polar sample vertices.
  The installed camera fixture binds level3 material 1 through the original
  RenderSettings setter. It resolves both passes, the class 89 stars and
  galaxy textures, their slot order, and removal on a null setting.
  Actual screen rendering still needs the first pass's atmospheric
  program with MoonTex, Stars/Galaxy cubemaps and SatTex, and the second
  pass's alpha-blended cirrus program with CloudMap. In the first fragment
  program the first cube sample reads Galaxy at SHDR word 689 (t2/s3),
  followed by Stars at word 737 (t1/s0). A near-uniform teal sky remains in
  the 1,350-frame capture.
- The installed original system-SFX banks supplied 14,907 mono/stereo-projected
  frames at 22,050 Hz in EC, 53,526 at 44,100 Hz in AI and 88,200 at
  44,100 Hz in KKS. Absolute peaks were 0.595, 0.797 and 0.489. A separate
  managed AudioClip fixture wrote interleaved stereo frames across the end
  of a resident clip and read them back through each original public API.
  All three installed system sounds use DecompressOnLoad. Public GetData
  returned their original stereo PCM with those same peaks. Each player
  unloaded its file-backed clip, reported Unloaded, explicitly loaded it
  again, and reported Loaded. A created one-shot source reported playing
  before pause, resumed on UnPause, and cleared the state on Stop.
- The CLR retries no managed delegate body after a nested host rejection.
  The regression counts side effects before the error. A separate regression
  formats an original-style Regex Group through System.Object.ToString.

- The three player installations pass separate Get/SendWebRequest tests for a
  scoped file, a provider-generated HTTP 404 with real response bytes, and an
  AssetBundle downloaded with matching and mismatching CRCs. They exercise the
  public managed wrappers and dispose each request. The HTTP fixture uses an
  in-process transport.
- The installed NavMesh and QualitySettings fixture compares the public
  managed agent count, IDs, radii, names, area costs and quality names to
  the corresponding records in each player's own globalgamemanagers.
- The AI scene-bundle test loads the 383-object title scene and two separate
  611-object instances of the title map. It unloads one instance with the
  public SceneManager API and checks the other instance's transforms.
- The KKS managed job fixture schedules dependent jobs through the original
  wrappers, observes the child transform move to 12 then 13, and calls Complete
  twice to check that work runs once. Its UI colour-picker fixture distinguishes
  writable CPU pixels from published pixels and checks disposal after Apply.
- Tests of the CLR Math.Round overloads check midpoint rounding, invalid
  precision exceptions and large values through managed code. AI's original
  EnviroSky weather script calls the overload with four decimal places.
- A title click entered EC's configuration scene and exposed a missing
  16-byte RectOffset in its generated managed layout. With the native
  left/right/top/bottom fields present, all 382 original MonoBehaviour
  objects in level10 decode. The layout test checks the original
  HorizontalLayoutGroup's padding, spacing of 17 and vertical control flag.

## Desktop playback evidence

In the 900-frame EC capture the title and menu entries are visible.
The headless shared mixer produced 580,608 PCM frames with a 1.0 peak and
zero underrun frames. This run used the virtual output device.
At 1280×720 an input track moved the pointer to (844, 549) at frame 903,
pressed the left button at 905 and released it at 906. The 1,050-frame
capture shows the original settings modal, including graphics controls,
shadow sliders, sound toggles and volume sliders.
The AI capture at 900 frames shows the original title logo, subtitle,
version label and courtyard. At 1,350 frames “Press Any Button” is visible.
The 1,500-frame installed-script test measures over 0.5 of caption alpha
variation after the title intro. The title scene retains the handle returned
while its additive map is queued. Its sky is still nearly flat teal. The
headless audio mixer emitted no samples in the AI title capture. KKS reached
the beach title, six menu entries and version label at frame 324. With the
original cancellation token preserved by the CLR exception constructor, a
second release run completed 900 frames at the title and produced 591,360
PCM frames without an underrun. A separate installed-script fixture observed
six persistent prefabs after Addressables initialization. KKS's original
settings slider also changed its GraphicSystem value through its managed
subscription in the API fixture.

### Original shader program draws (2026-12-04)

Implementation and validation are separate here: the program-draw path
(see the adapter README) compiles, and the following is the observed
behavior of one configuration only. Release build, Apple M4 Max (Metal),
headless 1920×1080, `CRYSIRROR_UNITY_PROGRAMS=1`, AI title, 1,500 frames:

* 556 program draws, 0 renderer program errors, no adapter translation or
  linkage failures reported (Standard, Lux Water/WaterSurface,
  Nature/SpeedTree and the scene's other static mesh shaders).
* VM-thread `cpu:vm.step` p50 10.3 ms against 9.0 ms for the PBR
  approximation in the same build (p95 11.9 ms).
* Bugs found by inspection of the captures and fixed: textures sampled
  top row first (atlas padding streaks), upper-case tag keys (water drawn
  in the opaque queue), SpeedTree variants without an empty LOD-fade
  option, a full SpeedTree LOD morph from `unity_LODFade`, and per-frame
  re-encoding of uploads refused by the host's decoded-lease cap.

The captures were compared with the engine's PBR approximation, not with
the original player; no claim of pixel equivalence with Unity is made.
Visible remaining differences include missing shadows on program draws,
and lighting that differs from the PBR path (expected where the original
shaders replace the approximation). The skybox remains flat teal in
both paths. EC, KKS and StudioNEOV2 title scenes produced no static
program draws in 1,500/2,500-frame runs.

### Program-draw shadows, deformation and Character Creation (2026-12-04)

Implementation and validation are separate; same machine and settings as
above unless stated.

* AI title, 1,500 frames, `CRYSIRROR_UNITY_PROGRAMS=1`: 556 program draws,
  0 errors, the directional light casts shadows (strength 0.99, quality
  shadows on), so `SHADOWS_SCREEN` variants are drawn. A temporary readback
  of the screen-space sun shadow mask (removed afterwards) showed occluded
  regions under the railing and the beams at the expected screen positions
  (stored bottom row first). The scene shows few cast shadows in either path,
  so the capture alone does not establish shadow correctness; no comparison
  with the original player was made.
* VM-thread `cpu:vm.step` p50: 10.8 ms with program draws (shadow-only PBR
  casters included) against 8.9 ms for the PBR path in the same build.
  Before the copy-on-write world entities it was 12.1 ms; the profile showed
  `World::apply_batch`/`tick` deep-cloning every entity per frame.
* Skinned/blend-shape deformation: `crysirror-wgpu`
  `program::tests::blend_shapes_then_skinning_deform_the_drawn_positions`
  (real GPU, ignored by default) reads back exact deformed positions for a
  blend shape followed by two-joint skinning. It found and fixed a binding
  layout that exceeded the device's four storage buffers per stage. No game
  scene with skinned program draws has been run: the title scenes have no
  skinned renderers in view, and Character Creation (below) did not finish.
* AI Character Creation via a scripted input track (title → Character
  Creation → Female): fixed in this round, in order of appearance,
  `new Texture2D(0, 0)` rejected, MessagePack `System.Version`,
  multidimensional arrays (`Vector3[,]`), `HashSet<T>`/`Queue<T>`/`Stack<T>`,
  DateTime (previously read as its default value) and TimeSpan formatters,
  constrained `IComparable.CompareTo(object)` on a primitive,
  `string.Compare(strA, indexA, strB, indexB, length[, …])` and
  `IComparable<DateTime>.CompareTo`. The scene then lists the installation's
  10,469 female character cards (1.6 GB) in several windows. The run reached
  the second pass after roughly 12 minutes and was stopped. Resident memory
  had reached about 63 GB before an allocation-volume GC trigger was added
  (512 MiB of managed payload between automatic collections); with it,
  memory stayed near 13–16 GB. Managed `byte[]` elements are stored as full
  interpreter values, which remains the main memory and time cost here.

Tests: unity lib 78 passed; scene program tests 3, dxbc, wgpu lib and
integration (non-GPU) pass; wgpu `gpu_smoke` ignored GPU tests 36/37 (the
Siglus project-load test fails identically on HEAD); CLR integration tests
pass. Eight scene UI/layer tests and the Siglus PCM/audio integration tests
fail identically on HEAD and are unrelated to this work.

## Scope

The internal-call inventory intersects statically referenced calls in game
assemblies with installed UnityEngine declarations lacking a named runtime
binding. It counts distinct owner/method names, collapses overloads, includes
code that may never run and excludes unreferenced engine methods. Serialized
property accessors also appear bound. These numbers cannot establish semantic
coverage, game completion, or compatibility with other Unity versions.

For a repeatable, overload-counted survey, `crates/crysirror-unity/tools/MonoIcallSurvey.cs`
reads the installed managed files with Mono.Cecil 0.11. It starts at every
method in the named root assemblies, follows direct metadata method references
into those assemblies and UnityEngine modules, and intersects the reached
internal calls with the release player's unbound report. Keys contain type,
method name and parameter count, so same-arity overloads share a key. The TSV
labels are `registered` and `unbound`. A registered accessor can still have
incomplete behavior. Reflection-driven targets, virtual overrides and methods
reached only from native code need independent evidence.

The 16:46 JST desktop build (SHA-256 d00c7880d0cb48e9fb216e9131ef9bb82a073fde2fbc2af1b0a04f508ccc194b) yielded the following counts, starting from
`Assembly-CSharp` and, where installed, `Assembly-CSharp-firstpass`.
Across the three versions the union contained 373 unbound keys, down from 423 in the 15:31 build and 378 in the 16:25 build. The largest remaining owners include Animator (41), GUI (35), NavMeshAgent (18), TerrainData (18) and VideoPlayer (15).

| Installed player | Reached internal-call keys | Registered | Unbound | Unresolved metadata references |
| --- | ---: | ---: | ---: | ---: |
| EC 2017.4 | 1,066 | 935 | 131 | 27 |
| AI 2018.2 | 1,523 | 1,287 | 236 | 22 |
| KKS 2019.4 | 1,221 | 1,049 | 172 | 32 |

Scanning every UnityEngine module with `--engine-modules` on the same build
gives a larger denominator. EC declares 6,118 keys with 2,754 unbound, AI
declares 6,449 with 2,956 unbound, and KKS declares 7,679 with 3,967
unbound (5,526 distinct unbound keys across the profiles). The installed editor-independent modules include features such as
additional devices and platform services that these games might never call.

```sh
mcs -r:"$CECIL_DLL" -out:"$qa/MonoIcallSurvey.exe" crates/crysirror-unity/tools/MonoIcallSurvey.cs
mono "$qa/MonoIcallSurvey.exe" "$MANAGED_DIR" "$qa/unbound.txt" Assembly-CSharp > "$qa/calls.tsv"
```

#### 2026-12-04 census

The 00:21 JST desktop build (SHA-256 8affae4f0192b8aaa4377b162648c5e01844e35a55895e2c97f329e2ab749bd8)
ran EC, AI, KKS and StudioNEOV2 for 1500 headless frames each, and all four exited 0.
The same survey then left 3 unbound keys in the union, down from 154 in the
previous build: `Component.GetComponentFastPath`, `GameObject.GetComponentFastPath`
and `GameObject.TryGetComponentFastPath`, which the generic `GetComponent<T>`
bindings supersede. The unresolved references are multidimensional-array
runtime methods (`T[,]::Get/Set/Address`), which the CLR provides intrinsically.

| Installed player | Reached internal-call keys | Unbound | Unresolved metadata references |
| --- | ---: | ---: | ---: |
| EC 2017.4 | 1,066 | 2 | 27 |
| AI 2018.2 | 1,523 | 2 | 22 |
| KKS 2019.4 | 1,221 | 3 | 32 |
| StudioNEOV2 2018.2 | 1,523 | 2 | 22 |

A bound key reports only that a native implementation exists. These
1500-frame title runs do not reach Video, Terrain, Physics2D, CullingGroup or
compute content, so those families have only unit evidence: 2D ray/polygon
and ear-clipping tests and an FFT tone-bin test. Steady `cpu:vm.step` p50 on
the same build was AI 18.0 ms, KKS 19.3 ms and EC 2.1 ms over 1500 frames.

### Managed framework inventory

The same offline survey accepts `MANAGED_DIR --clr-profile`. It lists each
full method signature in the installation's mscorlib, System, System.Core and
System.Xml assemblies. The CIL column below excludes the small single-throw
bodies identified separately by the tool. The native columns describe the
original files. Some of those calls already have Rust CLR implementations.

| Installed framework | Methods with other CIL bodies | Internal calls | P/Invoke | Runtime-supplied | Bodies throwing only NotImplementedException |
| --- | ---: | ---: | ---: | ---: | ---: |
| EC | 58,217 | 708 | 426 | 884 | 709 |
| AI | 58,900 | 703 | 316 | 1,024 | 680 |
| KKS | 60,317 | 704 | 326 | 1,040 | 662 |

The inventory also lists abstract declarations and single-throw
NotSupportedException and PlatformNotSupportedException methods. A throw in
the original may be observable application behavior. Native method counts
alone cannot measure missing CLR implementations.

### Installed API regressions

EC, AI and KKS passed the public GUIStyle copy test with independent padding
and state color. Mutating the source RectOffset after assigning it leaves
the destination intact. An already retained wrapper still observes a later
assignment. Copies of the style keep separate storage. All three profiles
also passed the GeometryUtility test for six ordered normalized planes,
translated bounds and partial overlap at the frustum boundary. The AI
UnityPlayer routines are at RVAs 0x2fa440, 0x3adfb0 and 0x3a80a0.

The managed XML regression executes the same C# fixture in desktop Mono and
both Rust CLR host policies. It checks the complete XML output for interleaved
raw and escaped writes in an attribute, UTF-16 slices, named and numeric
entities, surrogate pairs and empty writes. It checks the namespace URI
seen by LookupPrefix independently of its escaped spelling and checks the
exception for an invalid buffer range. The previous Rust CLI stopped at
WriteRaw on the open attribute. The release regression and reference program
both passed.

The original KKS title receives the pointer click in its settings button.
Its album overlay has sorting order 99 and becomes transparent, but alpha
alone does not determine event interception. The original FadeCanvas requests
execution order −100 and disables raycast blocking during initialization.
In a 750-frame desktop replay, clicking Settings then the outline-width
slider changed the displayed value from 0.31 to 0.81. The slider handle
moved from x=818.62 to x=887.00 at 1280×720.

EC and KKS supplied four and 262 tiles of baked navigation data. Public
NavMesh registration, SamplePosition and removal tests checked area
and agent type filters, transformed positions, hit distance and the miss
result. Three profiles passed instance ownership, validity and pose tests.
The tested AI map did not supply equivalent baked tiles. Navigation path
construction, agent movement and runtime baking remain separate work.

Named registration also has known false positives as a measure of behavior.
For example, the legacy IMGUI `GUIStyle.Internal_Draw*` handlers in
`native/bind/imgui.rs` currently return without drawing. Text height there
uses a constant, so that path cannot establish original IMGUI layout or
rendering. Canvas and TextMeshPro in the game title screenshots use separate
paths. Successful legacy animation wrapper tests do not cover compressed
quaternion or object-reference curves. A menu reaching a stable frame does
not exercise all of those systems.

The next release replay reproduced the same KKS click sequence after
RectTransform dimension changes notified the original TMP components. Eight
of eight left-hand settings buttons then drew horizontal labels. The first
label's glyph bounds changed from 18.06 × 65.67 to 65.44 × 17.77 pixels.
The outline slider still read 0.81. Local evidence uses
`kks-real-slider.png` and `kks-rect-config.png`.

The three public Vector3.OrthoNormalize and AnimationCurve fixtures
exercise each installed assembly's own ABI. Tests cover the normal, tangent
and binormal fallback axes, preservation of a negative binormal, duplicate
key rejection, reordering a moved key and retention of its previous time
when the requested time collides with another key. At t = 0.5 the original
curve fixture goes from 0.75 to 1.0 after calling SmoothTangents with
weight +1. Index −1 throws the managed IndexOutOfRangeException.

### Physics, animation and framework behavior

The fixed-step fixture calls each installation's own Rigidbody and Physics
methods. A box fell onto the test floor and passed through when the two layers
were set to ignore each other. In manual mode, the body advanced on an explicit
0.125-second simulation step. The fixture checks all four force modes, local
forces, off-center impulses, point velocity, explosion force with falloff,
sleep/wake and kinematic targets. The release shared physics suite passed
26 tests. Collision callbacks, materials, pair-specific ignoring and 2D
dynamics require separate coverage.

The AnimatorOverrideController fixtures invoked all 11 declared entry points
in EC and all 12 in AI and KKS. Substitution changed actual pose sampling.
On AI's original title caption at three seconds, applying the replacement
changed its position to (11, 22, 33) and the reported clip to the
replacement. Removing it preserved playback time and restored the original
caption's alpha of 1 at four seconds. Other duration ratios and dynamically
constructed clips containing MonoScript bindings still need evidence.

A single ArrayBufferProfiles managed fixture ran on reference Mono and
.NET 8 and in both Rust CLR policies. It checks the Mono/CoreCLR distinction
in enum array assignment, overlap in both directions, by-value struct
elements, multidimensional lower bounds, and exception parameter names.
All four System.Buffer internal calls were exercised on each shipped
mscorlib. The XML character-data fixture reproduced an unsupported WriteRaw
in an open attribute on the preceding CLR executable. The fixed version
emits the reference XML and resolves the normalized namespace while retaining
the requested entity spelling in the output.

The three installed GUIStyle wrappers measured a deterministic bitmap font
with glyph advances 2 and 7 and a left inset of 3. At width 11 the first
UTF-16 unit of “i界i” fit. At width 12 the second fit. A missing glyph
returned −1. The same style took its effective font from GUISkin and then
from its explicit font. Changing its font size from 10 to 20 changed the
line height from 13 to 26. The 2019.4.9 player uses left plus right padding
at RVA 0x2ec2c0, checks UTF-16 units in FontImpl at RVA 0xc08980, and
clamps line-height scaling to 500 at RVA 0x2ec0c0. GUIStyle.CalcHeight
and the actual IMGUI draw calls still need their own implementation.

All three original AnimationCurve wrappers also passed the wrap-mode
roundtrip; the weighted-key fixture exercised authored handle lengths
in the two asset versions that carry weights. A separate Rust regression
checks the time/value inversion near a flat curve derivative.

The installed array test enumerates the System.Array internal MethodDefs
in each original mscorlib and checks the expected signature group.
Together the two installed Array/Buffer fixtures exercise all 13 Array
entries on EC and all 12 on each of AI and KKS. They cover typed byref
get/set, dimensions with specified lower bounds, null bounds when creating
a vector, flat copy and clear, indexed GetValue and SetValue, and EC's
native shallow clone with independent element storage and retained bounds.
The original List<T> constructors also passed with separate closed generic
backing arrays in all three profiles.

## Mono player CPU frame time, 2026-12-05

The baseline was main at `881f77ffd1`. CPU sampling of the KKS title found
most main-thread time in managed player-loop callbacks. The camera, animation,
audio and Canvas passes also repeatedly walked the entire object registry.
The player now shares a registration-ordered index of native component IDs
across those passes, tracks scripts awaiting Start, and leaves unchanged root
canvas transforms alone. The CLR reuses argument buffers for immediate calls
and transfers the argument suffix of the evaluation stack in call order.

Both desktop binaries used the same Apple M4 Max and release flags. Each run
started a fresh QA data directory, used the installed Windows player and
captured its title at frame 1,800. Builds, tests and sampling were stopped
during the timed comparisons. To repeat with either executable:

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release --locked -p crysirror-desktop --bin crysirror
qa=$(mktemp -d)
./target/release/crysirror play "$game" --headless --no-audio --frames 1800 \
  --data-dir "$qa/state" --capture "$qa/title.png" > "$qa/run.json"
jq '.runtime.profile.stages[] | select(.name == "cpu:vm.step")' "$qa/run.json"
```

Set `game` to `KoikatsuSunshine.exe` or `AI-Syoujyo.exe`. The profiler retained
1,363 VM samples per KKS run and 1,232 per AI run. End-to-end wall time also
includes startup, final capture and process teardown. GPU/window frame pacing,
IL2CPP, audio playback and interactive gameplay were outside this benchmark.

Two passes reversed the order of the binaries. P50 and P95 below are the
means of the two per-run percentiles. The maximum is the slowest retained
VM step across the two runs, in milliseconds.

| Title and capture size | Baseline P50 / P95 / max | Updated P50 / P95 / max | Total seconds, baseline | Total seconds, updated |
| --- | --- | --- | --- | --- |
| KKS, 1280×720 | 9.11 / 9.83 / 12.02 | 8.52 / 9.18 / 10.84 | 26.79, 26.67 | 28.43, 25.57 |
| AI, 1920×1080 | 10.30 / 11.23 / 14.32 | 10.12 / 10.98 / 14.13 | 33.34, 33.29 | 32.96, 32.96 |

The title PNGs were byte-identical across all four runs of each game. KKS
showed a repeatable reduction in VM time but variable total elapsed time.
AI still logged its two existing Odin serializer cast warnings on startup.

The release Unity player library suite passed 106 tests with 72 ignored by
default. The new installed-data registry and pending-Start regression also
passed when explicitly enabled. CLR scalar IL, managed foundation and managed
sequence integration suites passed 28 tests. Forcing the CLR unit harness
with `--lib` requires the external dev36 fixture corpus; this checkout was
missing seven fixture files, and that harness did not compile.

The subsequent [title memory and optional JIT comparison](unity-mono-memory-jit-2026-12-06.md)
uses the updated player above as its baseline.

The [December 6 Unity and CLR API checks](unity-dotnet-api-2026-12-06.md) record exact member identities, reference-runtime comparisons and installed-player geometry, navigation and material results.
