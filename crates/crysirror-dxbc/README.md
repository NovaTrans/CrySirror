# crysirror-dxbc

Shared capability: Direct3D 10/11 shader bytecode (DXBC, shader models
4.0–5.0) decoding and translation to WGSL, so original D3D programs run
through wgpu on Metal, Vulkan and D3D12.

- `container`: chunk table, ISGN/OSGN/OSG5/ISG1 signatures, SHDR/SHEX code.
- `decode`: SM4/SM5 token stream (operands, indices, modifiers, extended
  opcodes, declarations, immediate constant buffers).
- `wgsl`: emitter. Registers are typeless `vec4<u32>` lanes; each operation
  bitcasts to the type it computes in. Vertex outputs and pixel inputs link
  by semantic (`Linkage::varyings`), packed semantics are scattered into
  register lanes, and resources of one stage live in one bind group:
  `b#` at binding #, `t#` at 32 + #, `s#` at 192 + #. Comparison-sampled
  textures become depth textures. Sampling in non-uniform control flow is
  legal in D3D, so `derivative_uniformity` diagnostics are disabled.
  `Linkage::reversed_depth` converts a vertex program's reversed clip depth
  (Direct3D/Unity, near 1) to standard depth (`z' = w − z`);
  `Linkage::unlinked` lists pixel inputs a vertex program does not write,
  so callers reject such a pair instead of building an invalid pipeline.

Unsupported programs fail with an `unsupported:` error instead of being
approximated: hull/domain/geometry stages, vertex programs without
`SV_Position`, per-primitive render target or viewport selection, and UAV
writes outside compute.

## Validation (2026-12-04)

`DXBC_CORPUS=<dir> cargo test --release -p crysirror-dxbc --test corpus -- --ignored`
translates every program and validates the WGSL with naga 30. On the D3D11
programs of AI 2018.2 and EC 2017.4 player files (7,810 unique programs):
7,638 valid, 0 failed, 172 unsupported (159 hull/domain, 1 geometry, 8
layer/viewport selection, 3 geometry-feeding vertex programs, 1 pixel
UAV). Validity is WGSL/naga acceptance only; executed results still need
pixel comparison against the original programs.
