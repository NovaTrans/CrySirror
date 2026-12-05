# crysirror-unity

Bounded readers for Unity 4.x player data (serialized file format 9 without
type trees), producing engine-owned data: object tables, GameObject/Transform
hierarchies, MonoScript names, Texture2D level 0 (Alpha8, ARGB4444, RGB24,
RGBA32, ARGB32, DXT1, DXT5), Material properties, Font TrueType data, Sprite
rects, uncompressed Mesh vertex/index data, renderer material lists, shader
names, `ResourceManager` paths and `BuildSettings` levels. `managed.rs`
decodes MonoBehaviour fields under a consumer-supplied schema (see
`tools/unity_managed_schema.py`); `gltf.rs` assembles hierarchies into GLB for
the world renderer. The default asset reader opens serialized data without executing scripts.

## Standalone player bootstrap (adopt)

The desktop `crysirror play` registry tries this adapter after specialized game
adapters. It matches a Windows executable to its sibling `*_Data`, checks the
build managers, first level and scripting backend, and reads assets through
the client storage capability. Select the executable if a directory contains
multiple complete Unity players.

For Mono builds the adapter loads the game's own managed assemblies into the
CrySirror Rust CLR. The build's startup lists determine the callback order.
The first build scene provides active objects, script identities, execution
order and serialized component fields. Supported field shapes are restored
before dispatching `Awake`, `OnEnable`, `Start` and per-frame `Update`.
Application identity comes from the installation and frame timing from the
host. Both SceneUtility queries use the ordered paths in BuildSettings.
Managed execution uses the game CLR profile with explicit Unity bindings.
For Unity 2017.4 through 2019.4, see the [Mono player validation](../../docs/validation/unity-mono-2017-2019.md) for installed-game runs, original managed API checks and remaining coverage.

### Mono player native subsystems

These Unity 2017.4–2019.4 internal-call families are adopt-mode
implementations over CrySirror capabilities (`src/native/bind`):

- `video.rs`: VideoPlayer/VideoClip. The clip's external resource (or a
  scoped `url`) is decoded by `crysirror-video`, advanced with game time ×
  `playbackSpeed`, and published to the RenderTexture target; the other
  render modes use a player-owned Texture2D (`texture`): MaterialOverride
  sets it on the target renderer's `targetMaterialProperty` through the
  renderer property block, and camera far/near planes are screen layers
  just behind/in front of the target camera's world view, fitted by
  `aspectRatio` and faded by `targetCameraAlpha`. Prepare, start, frame,
  loop-point, seek and error hooks call the managed
  `Invoke*Callback_Internal` methods. The first embedded audio track is
  decoded by `crysirror-audio` (AAC/MP4 through Symphonia) on a worker and
  plays as a runtime AudioClip on the track's target AudioSource or, for
  Direct output, on a player-owned source, following Play/Pause/Stop.
  Other tracks, the APIOnly sample provider and tracks over ten minutes
  are not played.
- `terrain.rs`: Terrain/TerrainData heightmaps (16-bit samples over 32766),
  splat alphamaps from the alpha textures, detail layers, tree/prototype
  arrays, `SampleHeight` (two triangles per cell) and interpolated normals.
  Script edits are kept per asset.
- `physics2d.rs`: Physics2D queries over world-space 2D primitives
  (polygons, circles, capsules, edges; ear-clipped polygon paths) with
  ContactFilter2D trigger/layer/depth filtering. Rigidbody2D runs in a
  separate `crysirror-physics` world with shapes extruded along z and
  z/tilt locked. Results write back x/y and z rotation only. Contact
  messages are not dispatched, the same as 3D physics.
- `culling.rs`: CullingGroup frustum and distance-band states. Each frame
  reads the managed BoundingSphere array, and changes raise `onStateChanged`.
- `compute.rs`: ComputeBuffer data round-trips on the CPU. Compute kernels
  are not executed: `supportsComputeShaders` is false and Dispatch warns
  once per shader.
- `lines.rs`: Line/TrailRenderer positions and colour gradients,
  SpriteRenderer sprite. Renderer arrays (`Set*ArrayImpl`) keep their
  values for materials and property blocks.
- Audio: `GetOutputData`/`GetSpectrumData` tap the playing clip at the voice
  cursor, post-volume, through a per-clip seeking decoder. The spectrum is a
  radix-2 FFT with Unity's FFTWindow shapes.
- NavMesh: triangulation and `FindClosestEdge` over baked DNAV surfaces.
  Runtime links (`AddLink`) join surfaces during path planning. Path corners
  come from a funnel over portals oriented by the step between polygon
  centres.
- Runtime NavMesh building (`NavMeshBuilder`, `crate::navmesh::build`):
  `CollectSources` gathers enabled render meshes and terrains, or box,
  sphere, capsule, mesh and terrain colliders (no triggers), by layer and
  root or bounds, with the innermost markup's area/ignore.
  `BuildNavMeshData`/`UpdateNavMeshData` (async completes before
  returning) then build in the data's local frame:
  - voxelize the sources, Recast-style: spans walkable by agent slope and
    merged within the climb height;
  - filter low-hanging obstacles and spans without agent clearance;
  - link cells within the climb height and erode them by the agent radius;
  - drop regions smaller than `minRegionArea`;
  - mark modifier boxes' areas;
  - merge cells into rectangle polygons with portals.

  Every registered instance of that data then uses the result. Edges follow
  the voxel grid (no contour simplification). Spheres are tessellated and
  capsules approximated by their boxes. Builds larger than 4M cells use
  coarser voxels.
- Texture2DArray reuses the Texture3D volume storage, with slices kept across
  mips. `Texture2D.ReadPixels` reads the active RenderTexture. With none
  active it reads the latest presented frame: a host frame capture served
  at the host's next present (`bind/capture.rs`). Each read requests a newer
  capture, so a read after a pause gets an older frame, and the first read
  before any capture leaves the texture unchanged (reported once).
  `ScreenCapture.CaptureScreenshot` writes the next captured frame
  (super-size by pixel repetition) to the guest file system; a refused write
  is reported. Host frame captures include the 3D world and PBR views
  (`crysirror-launch` renders the presenter's full snapshot for them).
- `auto.rs` maps unbound accessors of composite Unity value types (joint
  limits and similar) field by field to their serialized structs.

- Particles: each active ParticleSystem with an enabled renderer becomes
  an engine VFX entity (`crysirror_vfx`), converted by
  `particles::convert` from its serialized modules plus script-assigned
  module values (`bind/particles.rs effective_fields`). Playback maps to
  the system's enable/pause flags; Clear and clearing Stop restart it.
  Conversions are cached per input revision, and modules or shaders
  without an engine equivalent are reported per system SubModule
  birth/collision/death children become event emitters of the parent
  system (each spawns its total burst count once per event; a birth child
  does not keep emitting over the parent's life); trigger/manual children
  are reported. Script reads (`GetParticles`, `particleCount`) replay the
  presented system on a CPU mirror to its elapsed time (catch-up bounded to
  30 s); `SetParticles` replaces the presented particles until playback
  restarts (they are not simulated further); `Emit(count)` spawns with the
  system's own initial values (EmitParams overrides are reported).
- Shaders: `shader.rs` decodes a Shader's parsed form into passes
  (fixed-function state, keyword variants, constant buffer, texture and
  sampler tables, property default textures; tag keys are stored
  upper-case) and extracts each variant's D3D11 DXBC program for
  `crysirror-dxbc`. A variant is the one matching the most enabled
  keywords, then with the fewest others, then the first listed; the pixel
  variant is chosen against the vertex variant's keywords.
- Program draws (`render/static_world/programs.rs`, opt-in with
  `CRYSIRROR_UNITY_PROGRAMS=1`): a MeshRenderer or SkinnedMeshRenderer
  whose every submesh
  material has a ForwardBase (else unlit) pass with a translatable
  vertex/pixel pair is drawn by those original programs as an engine
  `Geometry::Program`. The adapter fills Unity's constant buffers by name
  (object/camera matrices with Direct3D reversed-depth projection, time,
  brightest scene directional light, flat or trilight ambient as L0/L1
  SH, fog, colour-space constants, material and global properties,
  `_ST`/`_TexelSize`), binds Texture2D pixels bottom row first as Unity's
  Direct3D textures are laid out, maps `_CameraDepthTexture`,
  `_GrabTexture`/GrabPass targets and `_CameraOpaqueTexture` to the
  renderer's opaque depth (reversed) and colour, and converts the pass
  state and queue. Unset textures use the property's declared default
  (`white`/`black`/`gray`/`bump`/`red`), undeclared ones gray; reflection
  cubemaps fall back to the flat ambient colour. Resolved draws are cached
  per (mesh, submesh, deformed, material) and only constants are rebuilt
  per frame; uploads are bounded per frame by bytes. Shaders that cannot
  be translated or linked are reported once and drawn by the PBR
  approximation.
  - Skinned renderers deform before the vertex program, as Unity's
    skinning does: the package carries joints, weights and blend-shape
    frame deltas (`ProgramSkin`), each frame supplies the bone palette
    `root⁻¹ · bone · bindpose` and active frame weights (interpolated as
    the PBR path does), and `unity_ObjectToWorld` is the root bone (the
    renderer without bones).
  - Shadows: when the brightest directional light casts shadows, the
    quality level enables them and the renderer receives shadows,
    variants are selected with
    `SHADOWS_SCREEN`; `_ShadowMapTexture` is the engine's screen-space
    sun shadow mask (strength applied) and `_LightShadowData` is
    `(1 − strength, 0, 0, 0)` (no distance fade; the engine's cascades
    end the shadows). Casting uses the renderer's PBR form as a
    shadow-only entity (`ShadowCasting::Only`), so cast shadows follow the
    PBR geometry and alpha cutoff, not the original ShadowCaster pass.
    `Renderer.shadowCastingMode` maps Off/On/TwoSided/ShadowsOnly to
    Off/On/On/Only for all renderers.
  - Renderer property blocks (per material slot, else renderer-wide) are
    merged over the material for constants and textures, as on the PBR
    path.
  - Not yet: additional-light (ForwardAdd) and deferred passes, light
    probes beyond the ambient term, reflection probes and lightmaps,
    ShadowCaster passes.

`GetComponentFastPath`/`TryGetComponentFastPath` stay unbound. The generic
`GetComponent<T>`/`TryGetComponent<T>` definitions are bound directly, and
their CastHelper address has no reference-free native layout.

The standalone player loads Windows i386 and AMD64 IL2CPP images through
[`crysirror-il2cpp`](../crysirror-il2cpp/README.md). The loaded module stays
alive through the player session. Metadata v27 and v31 each have installed
AMD64 method execution tests. A generated PE32 player module exercises 32-bit
registration and cdecl calls. For Windows Unity 2020.3 players, the adapter
resolves the selected quality level's render pipeline or the graphics default
from `globalgamemanagers`, follows the serialized asset and MonoScript
references, and passes the actual asset type and identity to the domain.
Scene construction with IL2CPP object receivers and
Unity native API calls still requires additional implementation.

To invoke one installed method by name, build the managed CLI with
`cargo build --release -p crysirror-unity --features managed-cli --bin crysirror-unity-managed`.
For example, from the project root:

```sh
./target/release/crysirror-unity-managed --il2cpp ~/Downloads/game-illusion-Room-Girl \
  RoomGirl_Data mscorlib System.Array CombineHashCodes 7 11
```

## Unity 5.6 player data (serialized format 17)

The COM3D2 5.6.4p2 profile reads object tables with 64-bit path IDs and
32-bit relative offsets, Texture2D level zero from embedded or sibling
`.resS` data, material texture bindings, and uncompressed static mesh
channels. The [COM3D2 startup validation](../../docs/validation/com3d2.md)
uses these readers on the retail title scene.

## Unity 2020+ data (serialized format 22, UnityFS)

- `bundle.rs`: UnityFS archives (formats 6–8; LZ4/LZ4HC, LZMA and stored
  blocks; block info at the start or end, 16-byte padding). Directory nodes
  are random-access readers that decompress only the touched blocks (a small
  per-bundle cache); stored blocks are read in place.
- `SerializedFile::open` reads format 22 metadata: serialized types with
  script ids and type trees, 64-bit object offsets, script types, externals
  and `[SerializeReference]` reference types.
- `typetree.rs`: blob type trees (local and Unity common strings) and a
  generic decoder to `managed::Fields` (aligned fields, arrays, strings,
  `TypelessData`, PPtrs, `ManagedReferencesRegistry`). A decode must consume
  every byte of the object.
- `TreeRegistry`: trees harvested from bundles of the same player for files
  built without trees (player `level*`/`*.assets`), by class id and by the
  MonoBehaviour script id.
- `managed_gen.rs`: MonoBehaviour trees derived from managed metadata
  (ECMA-335 assemblies through `crysirror-dotnet`; for IL2CPP players the
  metadata-only assemblies regenerated by Cpp2IL with its attribute
  processors) under Unity's serializer rules, for scripts no bundle carries.
- `classes::resource_container_64`: `ResourceManager` with 64-bit path ids.

Owner-corpus evidence (甘夏ろけーしょん, Unity 6000.0.65f1):
`UNITY6_BUNDLES=<game> UNITY6_DATA=<game>/AmanatsuLocation_Data UNITY6_ASSEMBLIES=<cpp2il dummy dir> cargo test --release -p crysirror-unity --test unity6_bundles -- --ignored`.
All 392 `lib/` bundles (358,891 objects) and the Addressables bundles decode
byte-exactly; player files decode through the registry and generated trees
except editor-only assets (`UnityEditor.ShaderGraph.SubGraphAsset`),
MonoBehaviours without a script, `UniversalRenderPipelineGlobalSettings`
and the `globalgamemanagers` settings singletons (no trees; `BuildSettings`
and `ResourceManager` have fixed readers).

## Unity 2020+ assets, scenes and UI

- `unity6.rs`: `Texture2D` (inline or streamed `.resS` data; BCn through
  `crysirror-image`), `Mesh` vertex streams (skin weights, blend shapes,
  sub-meshes), `Sprite` render data including `SpriteAtlas` packing.
- `scene6.rs`: GameObject/Transform/RectTransform hierarchies with every
  decoded component (MonoBehaviours named by their script class);
  `subtree` instantiates one prefab root as its own scene.
- `ugui.rs`: uGUI layout of a `Scene6` into draw items and raycast targets —
  `Canvas`/`CanvasScaler`, RectTransform anchors/pivot/scale, layout groups,
  `LayoutElement`, `ContentSizeFitter`, `Image` (simple, sliced, filled),
  `TextMeshProUGUI` runs, `CanvasGroup` alpha and its `blocksRaycasts` /
  `interactable` inheritance (`ignoreParentGroups`; a group on a root Canvas
  object applies to the whole canvas). Per-node `NodeState` overrides carry
  runtime changes (including runtime images for `Image`/`RawImage`).
  `GridLayoutGroup` (cell size, spacing, start corner/axis, constraint,
  alignment); `Scene6::clone_subtree` instantiates templates at runtime.
- `world6.rs`: 3D content for the world renderer — `Material` +
  shader name → engine material (URP Lit/Simple Lit, Standard, ILLGAMES
  `AL/Map`: base colour/map, cutout/transparent, cull, metallic/smoothness
  and `_MetallicGlossMap` → glTF roughness/metal, `UnpackNormalmapRGorAG`
  normals, occlusion, emission; SpeedTree 8 foliage; unlit; particles and
  NatureManufacture water approximated; Lux FX volumes, skyboxes and
  `Hidden/` shaders skipped), MeshFilter/MeshRenderer hierarchies as GLB
  chunks under the engine's 64 MiB model limit (LOD 0 only, static batches
  from their combined mesh, shared meshes per chunk, renderers grouped by
  material), a prepared-texture budget (`fit_textures` halves the largest
  textures first), `Light` components with culling masks and
  `RenderSettings` ambient/fog; `SkinnedMeshRenderer` as glTF skins
  (`m_Bones` joints, bind poses mirrored `S·M·S`, joints/weights), with
  `Scene6::graft` parts (per-node file keys) and `Scene6::alias_bones`
  name-based rebinding onto another skeleton; a consumer `material_hook`
  (per renderer file) for runtime-composed textures, colours, alpha and
  hiding. Lightmaps, reflection probes, terrain, particle systems, blend
  shapes and shader-graph effects are not converted.
  Generic `AnimationClip` transform curves become glTF animations
  (`clip_tracks` + `scene_glb_animated`); a hook toon ramp/outline selects the
  engine toon model in its ramp-shaded mode (`cast_shadow_ramp`: cast shadows
  and outlines follow the ramp, `toon_ambient` scales the ambient);
  `gltf::image_plane_glb` places a camera-space image
  (canvas backgrounds) in the 3D view.
  `scene_lights` reports Unity lights (kind, colour, intensity, range,
  culling mask, spot angles, shadow type, bake type); `gradient` evaluates a
  serialized `UnityEngine.Gradient`.
  MagicaCloth 2 BoneCloth and BoneSpring components become spring-bone
  chains in the GLB (`magica_bone_cloths`: gravity, damping, angle
  restoration, angle limit, radius, spring power and distance limit, and
  `MagicaCapsuleCollider`/`MagicaSphereCollider` entries of `colliderList`
  resolved through bone aliases; depth curves, inertia, self collision and
  MeshCloth are not converted). `managed::Fields::set` rewrites a decoded
  field by dotted path, so adapters can apply runtime parameter changes
  before export.
- `msgpack.rs`: bounded MessagePack decoding (MessagePack-CSharp payloads).
  The native `MessagePackSerializer` binding (`native/bind/msgpack.rs`)
  covers the 1.x built-in formatters these games reach: primitives,
  strings, enums, Nullable, List/Dictionary/HashSet/Queue/Stack, one- to
  four-dimensional arrays, Unity vectors and colours, DateTime (timestamp
  extension, UTC), TimeSpan (ticks) and Version (string); other types fail
  visibly.
- `memorypack.rs`: Cysharp MemoryPack reading/writing (varints, object
  headers, version-tolerant member tables, UTF-8/UTF-16 strings, arrays).
- `animator.rs`: Mecanim without Unity — `AnimationClip` muscle clips
  (streamed cubic segments, dense samples, constants) with their generic
  bindings, `AnimatorController` layers, states, exit-time transitions and
  cross-fades, `Animator.Play(state)`; path/attribute CRC-32 resolution onto
  uGUI properties (GameObject active, CanvasGroup alpha, Graphic/TMP colour,
  anchored position, size delta, local scale, fill amount). Parameter
  conditions, blend trees beyond a single motion, root motion and humanoid
  muscles are not evaluated.
- Blend shapes: `GlbOptions.morph_targets` exports skinned meshes' blend
  shapes as named glTF morph targets (position deltas of each shape's
  full-weight frame; normal deltas and in-between frames are not exported).
- `timeline.rs`: Unity Timeline assets — the `TimelineAsset` track tree
  (`m_Tracks`, `m_Children`, `m_Muted`), each track's `TimelineClip`s
  (start, duration, clip-in, time scale, playable asset) and the timeline
  duration. Track/clip playable semantics (animation, activation, custom
  tracks), bindings from a `PlayableDirector` and blending are left to the
  consumer.
- `events.rs`: `UnityEvent` persistent calls (target, method, argument mode)
  for the consumer to invoke.
