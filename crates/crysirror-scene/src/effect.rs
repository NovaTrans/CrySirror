// SPDX-License-Identifier: MPL-2.0
//! Logical material effects. Custom shader source remains a separate code asset.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
fn density() -> f32 {
    1.
}
fn scale() -> f32 {
    4.
}
fn speed() -> [f32; 2] {
    [0.03, 0.01]
}
fn edge() -> f32 {
    0.15
}
fn power() -> f32 {
    3.
}
fn width() -> f32 {
    0.05
}
fn color() -> [f32; 3] {
    [1., 0.25, 0.02]
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShaderEffect {
    Fog {
        #[serde(default = "density")]
        density: f32,
        #[serde(default = "scale")]
        noise_scale: f32,
        #[serde(default = "speed")]
        speed: [f32; 2],
        #[serde(default = "edge")]
        edge_fade: f32,
    },
    Fresnel {
        #[serde(default = "power")]
        power: f32,
        #[serde(default = "density")]
        intensity: f32,
    },
    Dissolve {
        #[serde(default)]
        threshold: f32,
        #[serde(default = "width")]
        edge_width: f32,
        #[serde(default = "color")]
        edge_color: [f32; 3],
    },
    /// Unlit screen-space block noise (a censor plane): the fragment's
    /// pixel position (y up) × 0.01 (+10 on x) × `scale`, shifted by
    /// `floor(time · rate) · 3` and floored to blocks, picks
    /// `mix(color_a, color_b, simplex(block) · 0.5 + 0.5)`, then
    /// `mix(·, 0.789, white)` (linear colours).
    BlockNoise {
        scale: f32,
        #[serde(default = "rate")]
        rate: f32,
        color_a: [f32; 3],
        color_b: [f32; 3],
        #[serde(default)]
        white: f32,
    },
    /// Back-face shell over a dedicated mesh. Base texture alpha is the
    /// extrusion/coverage mask. The ILLGAMES shell's depth-limited displacement
    /// is applied in object space after skinning. The base colour tints the shell.
    NormalShell {
        width: f32,
        distance_scale: f32,
        depth_limit: f32,
        dither: f32,
        cutoff: f32,
    },
    /// Directional baked diffuse radiance. The occlusion and metallic-roughness
    /// slots carry linear RGB radiance and encoded direction/normalization
    /// respectively. UV0 is mapped into the atlas independently of base UV.
    DirectionalLightmap { scale: [f32; 2], offset: [f32; 2] },
    /// Multiply the base by an RGB lightmap in the emissive slot. Secondary
    /// UVs are stored in `_AUX.xy`; the sun's shadow blends toward `shadow_color`.
    RgbLightmap {
        scale: [f32; 2],
        offset: [f32; 2],
        shadow_color: [f32; 3],
    },
    /// Two-layer blend by the primitive's `_AUX` vertex stream: the base
    /// texture weighted by `aux.x`, the emissive-slot texture by
    /// `1 − aux.x`; the emissive slot then contributes no emission.
    /// Primitives without `_AUX` show the base layer.
    VertexLayerBlend,
    /// Base colour and alpha multiplied by the `_AUX` stream as linear RGBA
    /// (per-vertex colours, `vertexColors` of WebGL materials). Primitives
    /// without `_AUX` are unchanged.
    VertexColor,
    /// Unlit materials: the view-space normal packed to RGB (`n·0.5 + 0.5`,
    /// WebGL `MeshNormalMaterial`), never tone mapped. `display_referred`
    /// writes the packed values to the display as they are under sRGB
    /// output.
    ViewNormal {
        #[serde(default)]
        display_referred: bool,
    },
    /// Lit materials: two-tone direct diffuse (0.7 where `n·l·0.5 + 0.5 <
    /// 0.7`, else 1; no specular), WebGL `MeshToonMaterial` without a
    /// gradient map.
    ToonStep,
    /// Baked diffuse irradiance from the primitive's `_AUX` vertex stream
    /// (linear RGB, scaled by `intensity`) replaces the environment and
    /// GI-volume irradiance; direct lights still apply. Primitives without
    /// `_AUX` receive white irradiance × `intensity`.
    BakedVertexIrradiance {
        /// Vertex RGB is already resolved diffuse light, not irradiance to
        /// be divided by π again. Opt in only for matching authored shaders.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        resolved_diffuse: bool,
        /// Front and back use the same authored normal; a back face adds
        /// the RGB-times-scale transmitted fraction of direct diffuse.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        back_transmission: Option<[f32;4]>,
        #[serde(default = "one")]
        intensity: f32,
        /// With a tint, also the [`ShaderEffect::SlopeLayerBlend`] layering.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slope_layer: Option<[f32; 3]>,
        /// Computed upper material: vertical surface-normal and directional-light
        /// remapping. Its two pairs are independent and use the source pass's units.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slope_response: Option<SlopeResponse>,
        /// A height-mask layering instead: the emissive-slot texture ×
        /// `tint` over the base where the vertex mask (`_AUX` w) rises
        /// above the occlusion-slot texture's green channel, weight
        /// `saturate((mask − (1 + s)·m + 2s) / 2s)` for the base with `s`
        /// the softness; the occlusion slot then gives no occlusion.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mask_layer: Option<MaskLayer>,
    },
    /// Two opaque albedo layers lit by a directional Blinn lobe and a
    /// second Blinn lobe from per-vertex irradiance (`_AUX.rgb`). The
    /// occlusion texture's green channel and vertex mask (`_AUX.w`) mix
    /// the base and emissive-slot albedos, and the green specular masks in
    /// the metallic-roughness (base) and opacity (upper layer) slots.
    LayeredBlinn {
        intensity: f32,
        softness: f32,
        mask_power: f32,
        specular_scale: f32,
        specular_exponent: f32,
    },
    /// Foreground albedo multiplied by direct + ambient light buffers; the
    /// two authored Blinn lobes are masked by the *red albedo* channel.
    DirectionalProbeBlinn { strength:f32, exponent:f32 },
    /// Legacy foreground pass multiplies accumulated local diffuse by the
    /// base colour. This changes only the local diffuse response; the imported
    /// sky, sunlight and the independent specular lobe stay on their paths.
    ScreenLocalDiffuse { #[serde(default)] normal_exponent:f32 },
    /// Foreground diffuse texture, local directional ambience and a vertex
    /// ambient accessibility value with its authored occluded color.
    ForegroundDiffuse { occluded: [f32;3] },
    /// Static colored, masked material reflection and paired direct/ambient
    /// Blinn highlights (legacy metalness tints specular, not diffuse).
    PlacedCubeBlinn { tint:[f32;3], scale:f32, exponent:f32, metalness:f32, cube_scale:f32 },
    /// Translucent late-pass glass with authored local cubemap and opacity mask.
    WindowGlass{env:f32,gloss:[f32;2],exponent:f32,clamp:[f32;2],incidence:[f32;2],sun:bool},
    /// Two-sided foliage with a masked, tinted Blinn highlight, not a
    /// reflection from the global scene environment.
    LeafBlinn {
        specular_color: [f32; 3],
        strength: f32,
        exponent: f32,
        translucency: [f32; 4],
        vertex_light: bool,
    },
    /// Shifted strand lobes; optional material-local reflection cube (packed
    /// in the emissive atlas) is lit and tinted by the hair albedo, not emissive.
    HairStrands {
        lobe1: [f32;4], lobe2: [f32;4],
        shift: [f32;2], exponent: [f32;2],
        noise_repeat: f32, noise_scale: f32, env_scale: f32, spec_saturation: f32,
    },
    /// Up to two direct-light Blinn lobes masked by the green channel of
    /// the specular map. Neither Fresnel nor a scene reflection is added.
    MaskedLocalGloss {
        tint: [f32; 3],
        strength: f32,
        exponent: f32,
        second_strength: f32,
        second_exponent: f32,
    },
    /// A material-local second UV connects the actor contact atlas to its
    /// original slope map, bump and the two diffuse snow colors. Other lighting
    /// remains in the host forward pass (not a full RSX shader emulation).
    ActorContactFrost {
        slope: [f32;4], snow_in: [f32;3], snow_out: [f32;3], diffuse: [f32;3],
        #[serde(default)] per_model_ambient:bool,
    },
    /// Original projective water reflection lobe. The primary scene
    /// behind the transparent receiver remains available as transmitted light.
    PlanarWater { brightness:f32, exponent:f32, clamp:[f32;2], incidence:[f32;2] },
    /// Material-local authored reflection plus a direct eye highlight.
    AuthoredEyeReflection {
        /// Material-local cube (3 by 2 face atlas in the emissive slot),
        /// replacing scene SSR/IBL on the eye only.
        env_scale: f32,
        #[serde(default)]
        pupil_size: f32,
        diffuse_scale: f32,
        highlight_scale: f32,
        highlight_exponent: f32,
    },
    /// Two albedo layers by surface slope: the base texture on walls, the
    /// emissive-slot texture (white when unbound) × `tint` on upward-facing
    /// surfaces, mixed as `mix(top, base, saturate(1 − n.y))` with `n` the
    /// interpolated world normal; the emissive slot then contributes no
    /// emission.
    SlopeLayerBlend {
        #[serde(default = "white")]
        tint: [f32; 3],
        /// The original slope and shading thresholds are surface data,
        /// independent of how illumination reaches each placed instance.
        #[serde(default,skip_serializing_if="Option::is_none")]
        slope_response: Option<SlopeResponse>,
    },
    Custom {
        asset: String,
        #[serde(default)]
        parameters: [[f32; 4]; 4],
    },
}
fn rate() -> f32 {
    3.
}
impl ShaderEffect {
    pub fn validate(&self) -> Result<()> {
        let range = |x: f32, a: f32, b: f32| x.is_finite() && (a..=b).contains(&x);
        match self {
            Self::Fog {
                density,
                noise_scale,
                speed,
                edge_fade,
            } => ensure!(
                range(*density, 0., 20.)
                    && range(*noise_scale, 0.01, 128.)
                    && speed.iter().all(|x| range(*x, -100., 100.))
                    && range(*edge_fade, 0., 0.5),
                "fog effect parameter range"
            ),
            Self::Fresnel { power, intensity } => ensure!(
                range(*power, 0.01, 64.) && range(*intensity, 0., 100.),
                "fresnel effect parameter range"
            ),
            Self::Dissolve {
                threshold,
                edge_width,
                edge_color,
            } => ensure!(
                range(*threshold, 0., 1.)
                    && range(*edge_width, 0.0001, 1.)
                    && edge_color.iter().all(|x| range(*x, 0., 100.)),
                "dissolve effect parameter range"
            ),
            Self::BlockNoise { scale, rate, color_a, color_b, white } => ensure!(
                range(*scale, 0.001, 1000.) && range(*rate, 0., 120.) && color_a.iter().chain(color_b).all(|x| range(*x, 0., 16.)) && range(*white, 0., 1.),
                "block noise effect parameter range"
            ),
            Self::NormalShell { width, distance_scale, depth_limit, dither, cutoff } => ensure!(
                range(*width, 0., 1.) && range(*distance_scale, 0., 1.) && range(*depth_limit, 0., 100.)
                    && range(*dither, 0., 1.) && range(*cutoff, 0., 1.),
                "normal shell parameter range"
            ),
            Self::DirectionalLightmap { scale, offset } => ensure!(
                scale.iter().chain(offset).all(|v| v.is_finite()), "non-finite lightmap transform"
            ),
            Self::RgbLightmap { scale, offset, shadow_color } => ensure!(
                scale.iter().chain(offset).all(|v| v.is_finite())
                    && shadow_color.iter().all(|v| range(*v, 0., 16.)),
                "RGB lightmap parameter range"
            ),
            Self::VertexLayerBlend | Self::VertexColor | Self::ViewNormal { .. } | Self::ToonStep => {}
            Self::BakedVertexIrradiance { intensity, slope_layer, slope_response, mask_layer, back_transmission, resolved_diffuse } => ensure!(
                (back_transmission.is_none() || (*resolved_diffuse && mask_layer.is_none() && slope_layer.is_none() && back_transmission.iter().flatten().all(|v|range(*v,0.,16.)))) && intensity.is_finite()
                    && (0. ..=64.).contains(intensity)
                    && slope_layer.iter().flatten().all(|x| range(*x, 0., 16.))
                    && mask_layer.iter().all(|m| m.tint.iter().chain(m.mix_tint.iter()).all(|x| range(*x, 0., 16.)) && range(m.mask_uv_scale,1e-4,256.) && range(m.softness, 1e-4, 16.))
                    && slope_response.as_ref().is_none_or(|s| slope_layer.is_some() && back_transmission.is_none() && s.valid())
                    && !(slope_layer.is_some() && mask_layer.is_some()),
                "baked irradiance parameter range"
            ),
            Self::LayeredBlinn { intensity, softness, mask_power, specular_scale, specular_exponent } => ensure!(
                range(*intensity, 0., 64.) && range(*softness, 1e-4, 16.) && range(*mask_power, 1e-4, 128.)
                    && range(*specular_scale, 0., 64.) && range(*specular_exponent, 1e-4, 4096.),
                "layered Blinn parameter range"
            ),
            Self::HairStrands { lobe1, lobe2, shift, exponent, noise_repeat, noise_scale, env_scale, spec_saturation } => ensure!(
                lobe1.iter().chain(lobe2).all(|v|range(*v,0.,128.)) && shift.iter().all(|v|range(*v,-16.,16.))
                && exponent.iter().all(|v|range(*v,1.,4096.)) && range(*noise_scale,-64.,64.) && range(*noise_repeat,0.,128.)
                && range(*env_scale,0.,128.) && range(*spec_saturation,0.,1.), "strand shader range"),
            Self::PlanarWater{brightness,exponent,clamp,incidence}=>ensure!(range(*brightness,0.,64.) && range(*exponent,0.,128.) && clamp.iter().chain(incidence).all(|x|x.is_finite()) && (clamp[1]-clamp[0]).abs()>1e-7,"invalid water Fresnel"),
            Self::ActorContactFrost { slope,snow_in,snow_out,diffuse,.. } => ensure!(
                slope.iter().chain(snow_in).chain(snow_out).chain(diffuse).all(|x| x.is_finite())
                && slope[0] != slope[1] && diffuse[1] != diffuse[2], "invalid contact frost gradient"),
            Self::MaskedLocalGloss { tint, strength, exponent, second_strength, second_exponent } => ensure!(
                tint.iter().all(|v| range(*v, 0., 16.)) && range(*strength, 0., 64.) && range(*second_strength, 0., 64.)
                    && range(*exponent, 1., 4096.) && range(*second_exponent, 1., 4096.), "masked local gloss range"),
            Self::WindowGlass{env,gloss,exponent,clamp,incidence,..}=>ensure!(range(*env,0.,64.) && range(gloss[0],0.,64.) && range(gloss[1],1.,4096.) && range(*exponent,0.,128.) && clamp.iter().chain(incidence).all(|x|x.is_finite()) && clamp[1]>clamp[0],"invalid window glass"),
            Self::PlacedCubeBlinn{tint,scale,exponent,metalness,cube_scale}=>ensure!(
                tint.iter().all(|x|range(*x,0.,16.)) && range(*scale,0.,128.) && range(*exponent,1.,4096.)
                    && range(*metalness,0.,1.) && range(*cube_scale,0.,128.),"placed cube Blinn range"),
            Self::ScreenLocalDiffuse{normal_exponent}=>ensure!(range(*normal_exponent,0.,4096.),"screen normal exponent"),
            Self::ForegroundDiffuse{occluded} => ensure!(occluded.iter().all(|c|range(*c,0.,1.)), "occluded light tint range"),
            Self::DirectionalProbeBlinn{strength,exponent}=>ensure!(range(*strength,0.,64.)&&range(*exponent,1.,4096.),"directional probe Blinn range"),
            Self::LeafBlinn { specular_color, strength, exponent, translucency, .. } => ensure!(
                specular_color.iter().chain(translucency).all(|x| range(*x, 0., 16.))
                    && range(*strength, 0., 64.) && range(*exponent, 1., 4096.), "leaf Blinn parameter range"),
            Self::AuthoredEyeReflection { env_scale, pupil_size, diffuse_scale, highlight_scale, highlight_exponent } => ensure!(
                range(*pupil_size, 0., 4.) && range(*diffuse_scale, 0., 64.) && range(*env_scale, 0., 64.) && range(*highlight_scale, 0., 64.) && range(*highlight_exponent, 1., 4096.), "eye reflection parameter range"),
            Self::SlopeLayerBlend { tint,slope_response } => ensure!(tint.iter().all(|x| range(*x, 0., 16.)) && slope_response.as_ref().is_none_or(SlopeResponse::valid), "slope layer tint range"),
            Self::Custom { asset, parameters } => {
                let p =
                    crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, asset)
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                ensure!(
                    p.relative() == asset && asset.ends_with(".wgsl"),
                    "custom effect requires a canonical .wgsl asset path"
                );
                ensure!(
                    parameters
                        .iter()
                        .flatten()
                        .all(|x| range(*x, -100_000., 100_000.)),
                    "custom effect parameter range"
                );
            }
        }
        Ok(())
    }
    pub fn custom_asset(&self) -> Option<&str> {
        if let Self::Custom { asset, .. } = self {
            Some(asset)
        } else {
            None
        }
    }
    pub fn uniforms(&self) -> (f32, [[f32; 4]; 4]) {
        let mut p = [[0.; 4]; 4];
        let kind = match self {
            Self::Fog {
                density,
                noise_scale,
                speed,
                edge_fade,
            } => {
                p[0] = [*density, *noise_scale, *edge_fade, 0.];
                p[1] = [speed[0], speed[1], 0., 0.];
                1.
            }
            Self::Fresnel { power, intensity } => {
                p[0] = [*power, *intensity, 0., 0.];
                2.
            }
            Self::Dissolve {
                threshold,
                edge_width,
                edge_color,
            } => {
                p[0] = [*threshold, *edge_width, 0., 0.];
                p[1] = [edge_color[0], edge_color[1], edge_color[2], 0.];
                3.
            }
            Self::BlockNoise { scale, rate, color_a, color_b, white } => {
                p[0] = [*scale, *rate, *white, 0.];
                p[1] = [color_a[0], color_a[1], color_a[2], 0.];
                p[2] = [color_b[0], color_b[1], color_b[2], 0.];
                4.
            }
            Self::NormalShell { width, distance_scale, depth_limit, dither, cutoff } => {
                p[0] = [*width, *distance_scale, *depth_limit, *dither];
                p[1][0] = *cutoff;
                5.
            }
            Self::DirectionalLightmap { scale, offset } => {
                p[0] = [scale[0], scale[1], offset[0], offset[1]];
                6.
            }
            Self::RgbLightmap { scale, offset, shadow_color } => {
                p[0] = [scale[0], scale[1], offset[0], offset[1]];
                p[1] = [shadow_color[0], shadow_color[1], shadow_color[2], 0.];
                10.
            }
            Self::WindowGlass{env,gloss,exponent,clamp,incidence,sun}=>{p[0]=[*env,gloss[0],gloss[1],*exponent];p[1]=[clamp[0],clamp[1],incidence[0],incidence[1]];p[2][0]=if *sun{1.}else{0.};22.}
            Self::PlacedCubeBlinn{tint,scale,exponent,metalness,cube_scale}=>{
                p[0]=[tint[0],tint[1],tint[2],*scale];p[1]=[*exponent,*metalness,*cube_scale,0.];24.
            }
            Self::ScreenLocalDiffuse{normal_exponent}=>{ p[0][0]=*normal_exponent;25. },
            Self::ForegroundDiffuse{occluded} => { p[0]=[occluded[0],occluded[1],occluded[2],0.]; 23. }
            Self::DirectionalProbeBlinn{strength,exponent}=>{p[0]=[*strength,*exponent,0.,0.];21.}
            Self::LeafBlinn { specular_color, strength, exponent, translucency, vertex_light } => {
                p[0] = [specular_color[0], specular_color[1], specular_color[2], *strength];
                p[1] = *translucency;
                p[2] = [*exponent, if *vertex_light { 1. } else { 0. }, 0., 0.];
                16.
            }
            Self::MaskedLocalGloss { tint, strength, exponent, second_strength, second_exponent } => {
                p[0] = [tint[0], tint[1], tint[2], *strength];
                p[1] = [*exponent, *second_strength, *second_exponent, 0.];
                17.
            }
            Self::PlanarWater{brightness,exponent,clamp,incidence}=>{
                p[0]=[*brightness,*exponent,clamp[0],clamp[1]];p[1]=[incidence[0],incidence[1],0.,0.];20.
            }
            Self::ActorContactFrost { slope,snow_in,snow_out,diffuse,per_model_ambient } => {
                p[0]=*slope; p[1]=[snow_in[0],snow_in[1],snow_in[2],diffuse[0]];
                p[2]=[snow_out[0],snow_out[1],snow_out[2],diffuse[1]];
                p[3][0]=diffuse[2];p[3][1]=if *per_model_ambient{1.}else{0.};
                19.
            }
            Self::HairStrands { lobe1, lobe2, shift, exponent, noise_repeat, noise_scale, env_scale, spec_saturation } => {
                p[0]=*lobe1; p[1]=*lobe2; p[2]=[shift[0],shift[1],exponent[0],exponent[1]];
                p[3]=[*noise_repeat,*noise_scale,*env_scale,*spec_saturation];
                18.
            }
            Self::VertexLayerBlend => 7.,
            Self::AuthoredEyeReflection { env_scale, pupil_size, diffuse_scale, highlight_scale, highlight_exponent } => {
                p[0] = [*env_scale, *highlight_scale, *highlight_exponent, *diffuse_scale];
                p[1][0] = *pupil_size;
                15.
            }
            Self::VertexColor => 12.,
            Self::ViewNormal { display_referred } => {
                p[0][0] = if *display_referred { 1. } else { 0. };
                13.
            }
            Self::ToonStep => 14.,
            Self::BakedVertexIrradiance { intensity, slope_layer, slope_response, mask_layer, resolved_diffuse, back_transmission } => {
                p[0][0] = *intensity;
                p[0][1] = u8::from(*resolved_diffuse) as f32;
                if let Some(t)=back_transmission {p[0][2]=1.;p[3]=*t;}
                if let Some(t) = slope_layer {
                    p[1] = [t[0], t[1], t[2], 1.];
                }
                if let Some(s)=slope_response {p[0][3]=u8::from(s.local_diffuse_only) as f32;p[2]=[s.tint_out[0],s.tint_out[1],s.tint_out[2],if s.angular_sheen{2.}else{1.}];p[3]=s.limits;}
                if let Some(m) = mask_layer {
                    p[1] = [m.tint[0], m.tint[1], m.tint[2], 2.];
                    p[2][0] = m.softness;
                    p[3]=[m.mix_tint[0],m.mix_tint[1],m.mix_tint[2],m.mask_uv_scale];
                }
                8.
            }
            Self::LayeredBlinn { intensity, softness, mask_power, specular_scale, specular_exponent } => {
                p[0] = [*intensity, *softness, *specular_scale, *specular_exponent];
                p[1][0] = *mask_power;
                11.
            }
            Self::SlopeLayerBlend { tint,slope_response } => {
                p[1] = [tint[0], tint[1], tint[2], 1.];
                if let Some(s)=slope_response {p[0][3]=u8::from(s.local_diffuse_only) as f32;p[2]=[s.tint_out[0],s.tint_out[1],s.tint_out[2],if s.angular_sheen{2.}else{1.}];p[3]=s.limits;}
                9.
            }
            Self::Custom { parameters, .. } => {
                p = *parameters;
                0.
            }
        };
        (kind, p)
    }
}

#[cfg(test)]
mod tests {
    use crate::material::MaterialSpec;
    #[test]
    fn effect_data_rejects_unknown_code_and_bad_parameters() {
        for bad in [
            serde_json::json!({"alpha_mode":"blend","effect":{"kind":"frog"}}),
            serde_json::json!({"effect":{"kind":"fog"}}),
            serde_json::json!({"effect":{"kind":"dissolve"}}),
            serde_json::json!({"effect":{"kind":"custom","asset":"../shader.wgsl"}}),
            serde_json::json!({"effect":{"kind":"custom","asset":"code.js"}}),
            serde_json::json!({"effect":{"kind":"custom","asset":"a.wgsl","source":"inline code"}}),
            serde_json::json!({"effect":{"kind":"fresnel","power":-1}}),
        ] {
            let parsed = serde_json::from_value::<MaterialSpec>(bad);
            assert!(parsed.is_err() || parsed.unwrap().validate_paths().is_err());
        }
        for good in [
            serde_json::json!({"alpha_mode":"blend","effect":{"kind":"fog"}}),
            serde_json::json!({"alpha_mode":"mask","effect":{"kind":"dissolve"}}),
            serde_json::json!({"effect":{"kind":"fresnel"}}),
            serde_json::json!({"effect":{"kind":"custom","asset":"fx/a.wgsl"}}),
        ] {
            serde_json::from_value::<MaterialSpec>(good)
                .unwrap()
                .validate_paths()
                .unwrap();
        }
    }
}

/// Directed slope coverage and two lighting-dependent upper colours.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlopeResponse {
    /// Only opt in when the source program explicitly reads the scene's angular snow terms.
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub angular_sheen:bool,
    /// The local light pass already resolved the cosine-weighted diffuse,
    /// and the material does not bind the separate specular accumulator.
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub local_diffuse_only:bool,
    pub tint_out:[f32;3],
    /// Rock-to-cover N.y endpoints, then shade-to-lit N.L endpoints.
    pub limits:[f32;4],
}
impl SlopeResponse {
    fn valid(&self)->bool {self.tint_out.iter().all(|v|(0.0..=16.0).contains(v)) && self.limits.iter().all(|v|(-1.0..=1.0).contains(v)) && (self.limits[0]-self.limits[1]).abs()>1e-5 && (self.limits[2]-self.limits[3]).abs()>1e-5}
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskLayer {
    /// Multiplies the mixed color by mix(white, mix_tint, base weight).
    #[serde(default = "white")]
    pub mix_tint: [f32;3],
    /// Scale of the mask coordinates relative to the base UV; not the albedos.
    #[serde(default = "one")]
    pub mask_uv_scale:f32,
    #[serde(default = "white")]
    pub tint: [f32; 3],
    pub softness: f32,
}

fn white() -> [f32; 3] {
    [1.; 3]
}
fn one() -> f32 {
    1.
}
