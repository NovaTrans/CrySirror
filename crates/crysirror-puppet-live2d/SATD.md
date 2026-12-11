# SATD: crysirror-puppet-live2d

Registered debt under ADR 0105. Each item fails by name or is an inference
named here; "kept" items are the original's behaviour reproduced on purpose.

| # | Item | Current behaviour | Retire when |
| --- | --- | --- | --- |
| 1 | moc3 version 6 (Cubism 5.3) | fails by version (Ren). The SDK for Web 5-r.5 core (6.0.1) reads it and adds part offscreen indices and drawable blend modes; not reversed | the 6.0.1 additions are reversed |
| 1a | Screen colours | evaluated (`Drawable::screen_color`, equal to Core 5.1.0) but not drawn: `PuppetFrame` parts carry only a multiply vertex colour | the shared frame format gains a screen colour |
| 2 | Random eye blink | the blink interval uses a seeded xorshift instead of the browser's `Math.random` (not reproducible) | — |
| 3 | Inference: culling under mirroring | `frame`/`frame2` cull for an unmirrored presentation; hosts pass their own filters (`frame_mapped`) | — |
| 4 | Inference: Cubism 2 blend alpha | the 2.1 core's additive and multiplicative modes keep destination alpha (ZERO, ONE); frames use the shared `Add`/`Multiply` blends | checked against the renderer's alpha handling |
| 5 | Inference: trigonometry | Cubism 4 rotation uses the host's f32 `sin`/`cos`/`atan2` (the core links musl's); positions agree with the cores within 1.6e-5 units on the samples | — |
| 6 | Kept: Cubism 4.0 framework physics | X/Y outputs scale by a translation scale the 2019 framework never sets (0); inputs normalise around the middle of the range and use the first input's `Reflect`; vectors rotate in place | — |
| 7 | Kept: Cubism 4.0 framework motions | `PartOpacity` curves write the parameter with that id; curve runs end at the first curve of another target type | — |
| 8 | Kept: Cubism 2 quirks | five or more moving parameters make mesh points NaN (the mesh is not drawn); the rotation probe's fallback direction keeps its sign; total scale is scale X only; `$` lines of `.mtn` files swallow following lines up to an empty line; the saved parameters start as 32 zeros | — |
| 9 | Not implemented | motion sounds, hit areas, user data callbacks, `.mtn` values the core cannot read (logged; the original never returns) | a host needs them |
| 10 | Platforms | macOS desktop only | each host renders a model |
