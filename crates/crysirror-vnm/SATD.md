# SATD: crysirror-vnm

Registered debt under ADR 0105. Each item fails by name or is an
inference named here. References are to ENGINE.js of the corpus builds
(2017, 2024 project, 2024 web).

| # | Item | Current behaviour | Retire when |
| --- | --- | --- | --- |
| 1 | Viewport `lod_blur` (inference) | read through a mipmapped backdrop (`Paint::Backdrop { mip_canvas }`): levels are 2×2 averages of the stored colour over the power-of-two canvas, as `generateMipmap`; the original filters between texels in stored (gamma) values, here in linear light. Stale levels (a mipmapped min filter left from the texture's creation, read without a fresh `generateMipmap`) are not kept: such reads use level 0 | traced against the original renderer |
| 2 | Live2D | through `crysirror-puppet-live2d` (see its SATD); checked with Cubism sample models in synthetic pages, as no corpus game has a Live2D model. Inferences: Cubism 4 culling in ENGINE's render-texture path follows the GL state (ENGINE flips y there but sets `cullFace` only for 2.1); textures drawn from canvases are not implemented (fails by name) | a game with a Live2D model is run |
| 3 | Inferences | blend 2 (SRC_ALPHA_SATURATE, ONE_MINUS_SRC_COLOR) drawn as screen; quads reaching past a texture are clipped (WebGL clamps to edge texels; equal for transparent edges); the wobble effect's per-corner texture offsets are not affine and follow the first three corners; rule-image transitions sample the mask with flipped v, as the original's bottom-up screen texture does; `drawScreenRect` draws with blending off, here with normal blending over the opaque frame (equal while the program keeps alpha 1) | traced against the original renderer |
| 4 | Video | gs.Video's element plays on the host media service; its `currentTime` follows the page clock (inferred equal to the host media clock, both driven by frames); `playbackRate` scales both clocks, with the sound time-stretched (pitch kept) by default | traced against a browser |
| 5 | Platforms | macOS desktop only | each host runs a scripted boot |
