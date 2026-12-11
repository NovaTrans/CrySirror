# SATD: crysirror-puppet-live2d

Registered debt under ADR 0105. Each item fails by name or is an inference
named here; "kept" items are the original's behaviour reproduced on purpose.

| # | Item | Current behaviour | Retire when |
| --- | --- | --- | --- |
| 1 | Inference: 5.3 offscreen blend shapes | evaluated from Core 6.0.1's code (opacity clamped, then multiply and screen colours, as glue blend shapes); no sample model has one (Ren's count is 0) | a model with offscreen blend shapes is compared with the core |
| 1b | Inference: offscreen composite precision | a layer resolves to straight alpha in the premultiplied target's format (half float where renderable) and is resampled at its own pixels; the framework composites its premultiplied RGBA8 offscreen directly | compared per pixel with the framework |
| 1a | Kept: 5.3 blend-shader screen | parts with a 5.3 shader blend screen their colour as the framework's blend shader does, without scaling the screen colour by the texel alpha (straight `rgb + s/a − rgb·s`); other parts use the normal shader's `rgb + s − rgb·s` | — |
| 2 | Random eye blink | the blink interval uses a seeded xorshift instead of the browser's `Math.random` (not reproducible) | — |
| 3 | Inference: culling under mirroring | `frame`/`frame2` cull for an unmirrored presentation; hosts pass their own filters (`frame_mapped`) | — |
| 4 | Inference: Cubism 2 blend alpha | the 2.1 core's additive and multiplicative modes keep destination alpha (ZERO, ONE); frames use the shared `Add`/`Multiply` blends | checked against the renderer's alpha handling |
| 5 | Inference: trigonometry | Cubism 4 rotation uses the host's f32 `sin`/`cos`/`atan2` (the core links musl's); positions agree with the cores within 1.6e-5 units on the samples | — |
| 6 | Kept: Cubism 4.0 framework physics | X/Y outputs scale by a translation scale the 2019 framework never sets (0); inputs normalise around the middle of the range and use the first input's `Reflect`; vectors rotate in place | — |
| 7 | Kept: Cubism 4.0 framework motions | `PartOpacity` curves write the parameter with that id; curve runs end at the first curve of another target type | — |
| 8 | Kept: Cubism 2 quirks | five or more moving parameters make mesh points NaN (the mesh is not drawn); the rotation probe's fallback direction keeps its sign; total scale is scale X only; `$` lines of `.mtn` files swallow following lines up to an empty line; the saved parameters start as 32 zeros | — |
| 9 | Not implemented | motion sounds, hit areas, user data callbacks, `.mtn` values the core cannot read (logged; the original never returns) | a host needs them |
| 10 | Platforms | macOS desktop only | each host renders a model |
| 11 | Texture sampling | textures are sampled at level 0 with straight-alpha bilinear filtering; the framework premultiplies textures at upload and mipmaps them, so minified models here show aliased edges and dark fringes along transparent texels (all moc3 versions; Mao and Ren at 1280×720 against the SDK 5-r.5 demo) | frames can ask for premultiplied, mipmapped texture sampling |
