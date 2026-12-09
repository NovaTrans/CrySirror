# Effekseer playback, 8 December 2026

[`crysirror-effekseer`](../../crates/crysirror-effekseer/README.md) against the
Effekseer 1.70e runtime it ports, and its use by RPG Maker MZ in
[`crysirror-rmmv`](../../crates/crysirror-rmmv/README.md). Host: Apple M4 Max,
macOS 27.2, release builds.

## Sample data

Local reference only, not distributed:

- the Effekseer repository at tag `170e` (`92fdeb34`): the 23 sample effects
  under `Examples/Resources` and `Dev/Cpp` (extracted from the tree);
- its `TestData` submodule at the pinned `4bd1c4c5` (82 effects and their
  textures).

Of the 105 files, 99 are runtime data. Six are development-format files that
the 1.70e runtime cannot read either, and no 1.70e runtime test loads them:
- the four `Effects/17_Dependency` files, version 1700 without the trigger
  byte, used only by the dependency-listing scripts;
- `culling.efk`, version 9 without the normal/distortion image lists;
- `Simple_Ring_Shape2.efk`, version 7 with a 24-byte UV scroll block.

## Implementation checks

| Check | Result |
| --- | --- |
| `cargo test --release -p crysirror-effekseer` | 8 unit tests and 4 sample tests pass. The 99 runtime effects load with the reader ending on the last byte of each body, and the six files above fail. All 99 play to their end, or for 600 frames, without non-finite matrices, on both runtimes. Every TestData material outside `Materials_17` loads. |
| `cargo test --release -p crysirror-rmmv` | 4 passed, including the translation of the unlit, lit and TestData material programs. |
| `cargo test --release -p crysirror-shaders --lib`, `-p crysirror-scene --lib projected_mesh` | 6 and 2 passed (mesh program varyings, clipping interpolation, varying-count validation). |
| `cargo test --release --no-fail-fast -p crysirror-scene -p crysirror-wgpu -p crysirror-runtime` | 69 failing tests, the identical set on a clean worktree of `5af8a215` (Siglus/native-adapter runtime tests, native audio tests, `input_routes::…menu_collision…`, `canvas_draw_subtree`, `canvas_subtree_snapshot::unsupported_blend…`); none new. |

## Parity with the original

**Build.** The original core (`Dev/Cpp/Effekseer`, 50 sources) and the five
renderer-base headers with `EffekseerRenderer.Renderer*.cpp`, `CommonUtils.cpp`
and `ModelLoader.cpp` were compiled locally:
- `-O2 -ffp-contract=off`;
- the generic SIMD path (`-U__ARM_NEON`), so `Rsqrt` is an exact `1/sqrt`
  as in the port.

The harnesses are scratch files and were not added to the repository.

Both harnesses play each effect from the origin for up to 600 frames, with
`Update(1)` per frame and the same fixed seed function. The port prints the
same text with `examples/efk_dump.rs` and `examples/efk_vdump.rs`.

| Comparison | Harness | Result over the 99 runtime effects |
| --- | --- | --- |
| Renderer instance parameters | Capturing `Sprite/Ring/Model/Ribbon/TrackRenderer` implementations. Per instance: the SRT matrix, colours, UV, ring locations/angles/ratio, ribbon positions, track colours/sizes, model time; per frame, the instance count. | 1,408,179 lines. 83 effects identical as text. The other 16 differ by at most 1.0e-5 relative (last-digit rounding). |
| Generated vertices | The original `Sprite/Ring/Ribbon/TrackRendererBase` templates on a stub `EffekseerRenderer::Renderer` that captures the vertex buffers. Camera matrix: identity with z = −10, MZ's. | Positions, colours and UVs of every sprite, ring, ribbon (including splines) and track vertex match within 1e-4 relative, for all frames of all 99 effects. |

Not compared at vertex level against 1.70e: model vertices (the model
renderer draws through shaders; the port transforms them with the matrices
compared above). They are compared against MZ's 1.52 runtime below.

Findings fixed during the comparison:
- Effekseer's polynomial `SinCos` in Euler rotation matrices;
- the file order of track colours;
- bind type values 4/5 (follow parent);
- the default `SuppressionOfScalingByDepth` of 1 for files before version 15;
- the LOD viewer position, left at the origin as in the core.

## RPG Maker MZ runtime (1.52)

MZ's `effekseer.min.js`/`effekseer.wasm` (1.52n, from the local
`rmmz-corescript` checkout, not distributed) ran in Node with a recording
WebGL 1 context: it records each draw's uniforms and vertex attributes, and
dumps the generated shader text. Its `compileShader` always succeeds. The
same effects ran through `efk_vdump` with `EFK_V152` (the 1.52 runtime, musl
`rand()` seeds), camera at z = 10.

| Comparison | Result |
| --- | --- |
| Renderer parameters against a local 1.52m build with `__EFFEKSEER_BUILD_VERSION16__` (harness as above) | 85 of 88 comparable effects identical. Two are bodies 1.52 itself misreads (`Flip01`, `ProcedualModel01`, extra `InterpolationType`); the port fails them visibly. `ForceFieldLocal03` drifts at float level (about 1e-3 relative by frame 110). |
| Vertices against the wasm, 99 runtime effects, 120 frames | The wasm cannot load 14: seven trap on 17xx first bodies; the rest use 1.6 features it crashes on, or a model path it cannot resolve. Of the other 85, 83 match: positions, colours and UVs of sprites, rings, ribbons and tracks; model world positions and UV offsets; the lighting frame (normal, tangent) of lit and material vertices; UV2 of material sprites. Two differ: `BasicRenderSettings_Inherit_Color` (the 1.52m build gives the port's colours; only the wasm differs) and `Flip01` (above). |
| Material fragment stages | For the 21 materials of the `15`/`16` material effects, `main()` of the stage the port generates (`efk_info <file>.efkmat`) equals the wasm's text after macro expansion. This includes `Lighting1`, which passes `pixelNormalDir` to the GGX term where 1.52m passes `worldNormal`. |
| Material draw rules | `Parameter_Num17` (17 node uniforms, capped at 16) draws nothing in both; `Material_Img6` (7 material textures, 6 node textures) draws in both, matching the newer loader's slot cap. |

Reading the 1.52 renderer source established these points, which the stub
context cannot show:
- a material whose shader fails to compile is null;
- a null-material node draws with the standard unlit shader over the white
  proxy texture;
- the refraction pass returns without a background;
- distortion batches likewise.

`$EFFECTSCALE$` and `screenUV` materials (`EffectScale`, `DepthFade`) generate
such uncompilable text in the wasm, and the port falls back the same way.
`cargo test --release -p crysirror-rmmv` checks that every other
TestData material translates.

### Player

`crates/crysirror-rmmv/tests/fixtures/replay.py` (MZ project built from the
local `rmmz-corescript` checkout as in
[rmmv-2026-12-08](rmmv-2026-12-08.md)) plays TestData effects through MZ's
own `Sprite_Animation` from a title plugin at (408, 300). The plugin adds the
animation after the title's window layer. The release player ran each case
headless for 70 frames and compared the capture with the project without
the plugin. All checks held:

| Effect | Observed |
| --- | --- |
| `15/BasicRenderSettings_Blend.efkefc` with `Particle03.png` | Pixels changed in (270, 285)–(545, 314). The Mul sprite blackens the texture's transparent corners; Sub lowers the background's red and keeps its blue; Add raises red by more than 80. The Opacity sprite replaces colour wherever the texel alpha is positive (a hard disc). |
| `15/Lighing_Parameters1.efkefc` with `Block.efkmodel` (lit models) | 5620 changed pixels inside the command window frame, so the later sibling draws over the window layer. Faces turned from the light read exactly (40, 40, 40), the 40/255 ambient. Axis-facing lit faces read 187–190, 255 × (1/√3 + 40/255). |
| `15/Material_UV1.efkefc` with `UV1.efkmat` | The material program draws UV as colour: 2101 red, 2373 green and 29690 yellow pixels among 46351 changed. |

Development captures also showed these drawing without warnings:
- `Material_Sampler1` (two scrolling textures);
- `Material_Lighting` (the PBR term);
- `ForceFieldLocal_Turbulence1.efkefc` (turbulence) on the MZ title.

## Procedural models, position offsets and depth

| Check | Result |
| --- | --- |
| Procedural models against the 1.70e build (`harness3`: `Effect::GetProceduralModel`) and `efk_info` with `EFK_PROCEDURAL` | The 4 TestData effects with procedural models match. Positions agree within 2e-3; normals, binormals, tangents and UVs within 3e-3; colours within 1. Face lists are identical, including the zero faces the original leaves for point cross-sections and its NaN vertices. |
| `material_eval` | Unit test of the GLSL subset (textures through a sampler, swizzles, `?:`, `MOD`); every TestData material that offsets positions (`WorldPositionOffset.efkmat`) evaluates. `Material_WorldPositionOffset.efkefc` on the MZ title moves its sprite and deforms its sphere between frames 40 and 70, without warnings. |
| `cargo test --release -p crysirror-wgpu --test mesh_programs -- --ignored` (Apple M4 Max, Metal) | Passes. With depth, a near part drawn before a far one keeps its colour; without depth, drawing order wins. A far part alone draws in the next frame (the depth buffer is cleared). The same parts inside a render target are not tested. `image_sampling` and `subtree_effects` (ignored GPU suites) also pass. |
| MZ depth | MZ scenes carry a `ColorFilter`, so animations draw into a filter render texture without a depth attachment (pixi.js 5.2.4 `RenderTexturePool`), as here. The lit title capture is pixel-identical with depth enabled. |
| Switch shaders | `capture -- OUT --effekseer-programs` on the deko3d null driver, then `crysirror-shader-tools cook-switch` with devkitPro's UAM: 25 entries cooked, 0 failures, including the unlit and lit fragment programs and the 2- and 5-varying mesh vertex stages. Not run on a console or emulator. |

## Left-handed coordinate system

The 1.70e harnesses (`harness`, `harness2`) gained
`Manager::SetCoordinateSystem(LH)` under `EFK_LH`, and so did `efk_dump`
and `efk_vdump`. In 36 of the 99 runtime effects the original's parameters
differ between RH and LH.

| Comparison | RH | LH |
| --- | --- | --- |
| Renderer parameters, 200 frames | 99 of 99 identical within 1e-3 | 99 of 99 |
| Sprite/ring/ribbon/track vertices, 200 frames | 97 of 99 | 97 of 99, the same two |

The two vertex differences come from the harness and occur in both systems.
- `Parameter_Num17`: the stub renderer captures vertex buffers before 1.70e's
  material uniform-count check drops the batch; the port applies the check.
- `SpawnMethodParameter1`: the harness does not load the model the effect
  spawns on; `efk_vdump` does.

Lighting-frame normals in LH were not compared: the harness prints positions,
colours and UVs only. `cargo test --release -p crysirror-effekseer`
plays every sample left-handed.

## Not checked

- No original MZ game or MZ default effect was run; none is present.
- GPU output was compared with the original's arithmetic, not with a WebGL
  rendering of the wasm; texture filtering runs on linear-decoded texels.
- The CPU-evaluated position offsets were not compared with a WebGL
  rendering. Frame seeking is not implemented.
- Hosts other than desktop wgpu were not run. Switch has the fixed programs
  cooked but no material programs. PS Vita has no mesh programs: its GXP
  programs need the platform compiler.
