// SPDX-License-Identifier: MPL-2.0
//! Unity renderers drawn by their original shader programs: the material's
//! Shader pass for the forward base light (or an unlit pass) is selected by
//! keywords, its D3D11 vertex and pixel programs are translated by
//! `crysirror-dxbc`, and the engine supplies the constant buffers Unity
//! fills (object/camera matrices, time, lighting, fog and material
//! properties by name) plus textures, samplers and the pass state.
//!
//! Projection matrices are Unity's Direct3D ones (reversed depth); the
//! translated vertex stage returns standard depth for the world renderer.
use super::super::super::{
    Engine,
    bind::{camera, material, mesh, props},
    gfx::MaterialData,
};
use crate::shader::{self, Param, ParamKind, Pass, ShaderInfo, SubProgram};
use anyhow::{Context, Result, bail, ensure};
use crysirror_dxbc::{Binding, Linkage, SampleType, Shader, TextureDim, Translation};
use crysirror_scene::program::{self as sp, BindingLayout, ProgramPackage, ProgramSpec};
use glam::{Mat4, Vec3, Vec4};
use crysirror_dotnet::clr::fast_hash::HashMap;
use std::collections::BTreeSet;
use std::sync::Arc;

pub(super) struct Translated {
    vertex: Translation,
    fragment: Translation,
    vs: SubProgram,
    ps: SubProgram,
    pass: Pass,
    queue_tag: Option<String>,
    /// Textures named by the subshader's GrabPasses.
    grab_names: Vec<String>,
    texture_defaults: std::collections::BTreeMap<String, String>,
}

/// Shaders, translations and uploaded packages, cached by identity.
#[derive(Default)]
pub(crate) struct Programs {
    shaders: HashMap<i32, Option<Arc<(ShaderInfo, Vec<u8>)>>>,
    translations: HashMap<(i32, Vec<String>), Option<Arc<Translated>>>,
    packages: HashMap<(i32, u64, usize, bool, i32, Vec<String>), String>,
    pub(crate) failures: BTreeSet<String>,
    draws: Draws,
    /// Program texture assets by (texture, pixel revision).
    textures: HashMap<(i32, u64), String>,
    /// Upload bytes left this frame (raw texels or package bytes); the
    /// host bounds a frame's generated assets and other layers need their
    /// share. A frame always admits one upload so large ones progress.
    pub(crate) budget: u64,
    pub(crate) uploaded_this_frame: bool,
}

/// Program texture and package upload bytes per frame.
pub(crate) const UPLOAD_BYTES_PER_FRAME: u64 = 24 << 20;

enum Upload {
    Ready(String),
    /// Over this frame's upload budget.
    Later,
    /// Not a Texture2D with pixels.
    None,
}

impl Programs {
    /// The program texture asset of a Texture2D at its current pixels:
    /// a PNG in a generated GLB (see `crysirror_scene::program::encode_texture`).
    fn texture(&mut self, e: &Engine, host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId, id: i32) -> Result<Upload> {
        let Some(pixels) = material::pixels(e, id)?.filter(|p| p.width > 0 && p.height > 0) else { return Ok(Upload::None) };
        if let Some(path) = self.textures.get(&(id, pixels.revision)) {
            return Ok(Upload::Ready(path.clone()));
        }
        if !self.reserve(pixels.rgba.len() as u64) {
            return Ok(Upload::Later);
        }
        let png = crysirror_image::encode_png(&crysirror_image::ImageSurface { width: pixels.width, height: pixels.height, rgba: std::sync::Arc::unwrap_or_clone(pixels.rgba) })?;
        let glb = sp::encode_texture(&png)?;
        let slot = 0x6200_0000u32 ^ (id as u32 & 0x00ff_ffff);
        let path = match host.upload_model(client, slot, &glb) {
            Ok(p) => p.relative().to_owned(),
            Err(crysirror_core::Error::Limit(_)) => return Ok(Upload::Later),
            Err(err) => return Err(err.into()),
        };
        // An older revision's asset is no longer drawn.
        let stale: Vec<_> = self.textures.keys().filter(|(i, r)| *i == id && *r != pixels.revision).copied().collect();
        for k in stale {
            if let Some(old) = self.textures.remove(&k) {
                host.release_model(client, &crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &old)?)?;
            }
        }
        self.textures.insert((id, pixels.revision), path.clone());
        Ok(Upload::Ready(path))
    }

    pub(crate) fn begin_frame(&mut self) {
        self.budget = UPLOAD_BYTES_PER_FRAME;
        self.uploaded_this_frame = false;
    }

    /// Reserve `bytes` of this frame's upload budget.
    fn reserve(&mut self, bytes: u64) -> bool {
        if self.uploaded_this_frame && bytes > self.budget {
            return false;
        }
        self.budget = self.budget.saturating_sub(bytes);
        self.uploaded_this_frame = true;
        true
    }
}

fn queue_of(tag: Option<&str>, custom: i32) -> u16 {
    if custom >= 0 {
        return custom.clamp(0, 5000) as u16;
    }
    let Some(tag) = tag else { return 2000 };
    let (base, rest) = match tag.find(['+', '-']) {
        Some(i) => tag.split_at(i),
        None => (tag, ""),
    };
    let base = match base.trim().to_ascii_lowercase().as_str() {
        "background" => 1000,
        "geometry" => 2000,
        "alphatest" => 2450,
        "transparent" => 3000,
        "overlay" => 4000,
        _ => 2000,
    };
    let offset: i32 = rest.replace('+', "").trim().parse().unwrap_or(0);
    (base + offset).clamp(0, 5000) as u16
}

fn factor(v: f32) -> sp::Factor {
    use sp::Factor as F;
    // UnityEngine.Rendering.BlendMode.
    match v as i32 {
        0 => F::Zero,
        1 => F::One,
        2 => F::Dst,
        3 => F::Src,
        4 => F::OneMinusDst,
        5 => F::SrcAlpha,
        6 => F::OneMinusSrc,
        7 => F::DstAlpha,
        8 => F::OneMinusDstAlpha,
        9 => F::SrcAlphaSaturated,
        10 => F::OneMinusSrcAlpha,
        _ => F::One,
    }
}

fn blend_op(v: f32) -> sp::BlendOp {
    match v as i32 {
        1 => sp::BlendOp::Subtract,
        2 => sp::BlendOp::ReverseSubtract,
        3 => sp::BlendOp::Min,
        4 => sp::BlendOp::Max,
        _ => sp::BlendOp::Add,
    }
}

fn compare(v: f32) -> sp::Compare {
    use sp::Compare as C;
    // UnityEngine.Rendering.CompareFunction (0 = disabled: always passes).
    match v as i32 {
        1 => C::Never,
        2 => C::Less,
        3 => C::Equal,
        4 => C::LessEqual,
        5 => C::Greater,
        6 => C::NotEqual,
        7 => C::GreaterEqual,
        _ => C::Always,
    }
}

fn state(pass: &Pass, m: &MaterialData) -> sp::ProgramState {
    let floats = |n: &str| m.floats.get(n).copied();
    let b = &pass.state.blend[0];
    let (src, dst, sa, da) = (b.src.resolve(&floats), b.dst.resolve(&floats), b.src_alpha.resolve(&floats), b.dst_alpha.resolve(&floats));
    let blend = (!(src == 1. && dst == 0. && sa == 1. && da == 0.)).then(|| {
        [
            sp::BlendComponent { src: factor(src), dst: factor(dst), op: blend_op(b.op.resolve(&floats)) },
            sp::BlendComponent { src: factor(sa), dst: factor(da), op: blend_op(b.op_alpha.resolve(&floats)) },
        ]
    });
    sp::ProgramState {
        blend,
        write_mask: b.mask.resolve(&floats) as u8,
        depth_compare: compare(pass.state.z_test.resolve(&floats)),
        depth_write: pass.state.z_write.resolve(&floats) != 0.,
        cull: match pass.state.cull.resolve(&floats) as i32 {
            0 => sp::Cull::None,
            1 => sp::Cull::Front,
            _ => sp::Cull::Back,
        },
        depth_bias: pass.state.offset_units.resolve(&floats) as i32,
        depth_bias_slope: pass.state.offset_factor.resolve(&floats),
    }
}

/// The pass drawn for a forward renderer: ForwardBase, else a pass with no
/// light mode (Always/Vertex/unlit).
fn select_pass(info: &ShaderInfo) -> Option<(usize, usize)> {
    for want in ["ForwardBase", ""] {
        for (si, ss) in info.sub_shaders.iter().enumerate() {
            for (pi, p) in ss.passes.iter().enumerate() {
                if p.kind != 0 || p.extra_stages {
                    continue;
                }
                let mode = p.state.tags.get("LIGHTMODE").or_else(|| p.tags.get("LIGHTMODE")).map(String::as_str).unwrap_or("");
                let mode = if mode.eq_ignore_ascii_case("Always") { "" } else { mode };
                if mode.eq_ignore_ascii_case(want) {
                    return Some((si, pi));
                }
            }
        }
    }
    None
}

impl Programs {
    fn shader(&mut self, e: &Engine, id: i32) -> Option<Arc<(ShaderInfo, Vec<u8>)>> {
        if let Some(s) = self.shaders.get(&id) {
            return s.clone();
        }
        let loaded = props::with_fields(e, id, |f, _| -> Result<(ShaderInfo, Vec<u8>)> { Ok((ShaderInfo::decode(f)?, shader::d3d11_blob(f)?)) })
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
        let value = match loaded {
            Ok(v) => Some(Arc::new(v)),
            Err(err) => {
                let msg = format!("shader {id}: {err:#}; drawn by the PBR approximation");
                if self.failures.insert(msg.clone()) {
                    e.warn(msg);
                }
                None
            }
        };
        self.shaders.insert(id, value.clone());
        value
    }

    fn translate(&mut self, e: &Engine, shader_id: i32, keywords: &BTreeSet<String>) -> Option<Arc<Translated>> {
        let key = (shader_id, keywords.iter().cloned().collect::<Vec<_>>());
        if let Some(t) = self.translations.get(&key) {
            return t.clone();
        }
        let result = (|| -> Result<Translated> {
            let s = self.shader(e, shader_id).context("shader unavailable")?;
            let (info, blob) = &*s;
            let (si, pi) = select_pass(info).with_context(|| format!("{}: no forward or unlit pass", info.name))?;
            let pass = &info.sub_shaders[si].passes[pi];
            let vs = shader::select(&pass.vertex, keywords).context("no vertex variant")?.clone();
            // The fragment variant of the chosen vertex variant: its keywords, or
            // the best subset of them (stages may strip unused keywords).
            let ps = pass.fragment.iter().find(|f| f.keywords == vs.keywords && f.tier == vs.tier).or_else(|| shader::select(&pass.fragment, &vs.keywords)).context("no fragment variant")?.clone();
            let v = Shader::parse(shader::program(blob, vs.blob_index)?)?;
            let f = Shader::parse(shader::program(blob, ps.blob_index)?)?;
            let unlinked = Linkage::unlinked(&v.outputs, &f.inputs);
            ensure!(unlinked.is_empty(), "{}: fragment variant {:?} reads {unlinked:?}, which vertex variant {:?} does not write", info.name, ps.keywords, vs.keywords);
            let varyings = Linkage::varyings(&v.outputs, &f.inputs);
            let vertex = v.to_wgsl(0, &Linkage { inputs: Default::default(), outputs: varyings.clone(), reversed_depth: true }).with_context(|| format!("{} vertex", info.name))?;
            let fragment = f.to_wgsl(1, &Linkage { inputs: varyings, outputs: Default::default(), reversed_depth: false }).with_context(|| format!("{} fragment", info.name))?;
            let queue_tag = info.sub_shaders[si].tags.get("QUEUE").or_else(|| pass.tags.get("QUEUE")).cloned();
            let grab_names = info.sub_shaders[si].passes.iter().filter(|p| p.kind == 2 && !p.texture_name.is_empty()).map(|p| p.texture_name.clone()).collect();
            Ok(Translated { vertex, fragment, vs, ps, pass: pass.clone(), queue_tag, grab_names, texture_defaults: info.texture_defaults.clone() })
        })();
        let value = match result {
            Ok(t) => Some(Arc::new(t)),
            Err(err) => {
                let msg = format!("shader {shader_id} [{}]: {err:#}; drawn by the PBR approximation", key.1.join(" "));
                if self.failures.insert(msg.clone()) {
                    e.warn(msg);
                }
                None
            }
        };
        self.translations.insert(key, value.clone());
        value
    }
}

/// Per-frame values Unity provides to every draw of a camera.
pub(crate) struct Frame {
    pub view: Mat4,
    pub projection: Mat4,
    pub camera: Vec3,
    pub near: f32,
    pub far: f32,
    pub screen: [f32; 2],
    pub time: f32,
    pub delta: f32,
    pub light_dir: Vec4,
    pub light_color: Vec4,
    /// The light casts shadows (`SHADOWS_SCREEN` draws sample the engine's
    /// screen-space sun shadow mask) at this strength.
    pub shadows: Option<f32>,
    pub ambient: [Vec4; 3],
    pub fog_color: Vec4,
    pub fog_params: Vec4,
    pub linear: bool,
    /// Hash of the global keywords and the shadow keyword.
    pub keywords: u64,
}

/// Unity's Direct3D projection: GL-style `p` remapped to reversed depth
/// (near 1, far 0).
pub(crate) fn d3d_projection(p: Mat4) -> Mat4 {
    let remap = Mat4::from_cols(Vec4::new(1., 0., 0., 0.), Vec4::new(0., 1., 0., 0.), Vec4::new(0., 0., -0.5, 0.), Vec4::new(0., 0., 0.5, 1.));
    remap * p
}

impl Frame {
    pub(crate) fn new(e: &Engine, cam: i32, screen: [f32; 2]) -> Result<Self> {
        let view = camera::view(e, cam)?;
        let near = props::get_num(e, cam, "near clip plane", 0.3)? as f32;
        let far = props::get_num(e, cam, "far clip plane", 1000.0)? as f32;
        let camera = view.world_to_camera.inverse().transform_point3(Vec3::ZERO);
        let clock = e.clock()?;
        let (time, delta) = (clock.time as f32, clock.delta);
        let (linear, quality_shadows) = {
            let s = e.settings()?;
            (s.quality.color_space == 1, s.quality.shadows() != 0)
        };
        let to_linear = |c: f32| if linear { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } } else { c };
        // Brightest active directional light.
        let mut light_dir = Vec4::new(0., 1., 0., 0.);
        let mut light_color = Vec4::ZERO;
        let mut shadows = None;
        {
            let w = e.world()?;
            let mut best = 0f32;
            // As the world environment chooses its sun: in world order,
            // scene lights only.
            for &id in &w.order {
                let Some(o) = w.objects.get(&id).filter(|o| o.class == 108) else { continue };
                let super::super::super::world::Kind::Component(c) = &o.kind else { continue };
                if !c.enabled || !w.active_in_hierarchy(c.go) || w.go(c.go).map_or(true, |g| g.scene == super::super::super::loader::ASSET_SCENE) || c.fields.int("m_Type") != Some(1) {
                    continue;
                }
                let intensity = c.fields.float("m_Intensity").unwrap_or(1.) as f32;
                if intensity <= best {
                    continue;
                }
                best = intensity;
                let color = props::floats(c.fields.get("m_Color"), 3).unwrap_or_else(|| vec![1.; 3]);
                light_color = Vec4::new(to_linear(color[0]) * intensity, to_linear(color[1]) * intensity, to_linear(color[2]) * intensity, 1.);
                let forward = w.transform_of(c.go).and_then(|t| w.world_rotation(t)).map_or(Vec3::Z, |r| r * Vec3::Z);
                light_dir = (-forward).normalize_or(Vec3::Y).extend(0.);
                let s = c.fields.fields("m_Shadows");
                shadows = s.filter(|s| s.int("m_Type").unwrap_or(0) != 0).map(|s| s.float("m_Strength").unwrap_or(1.).clamp(0., 1.) as f32);
            }
        }
        let (rs, _) = super::super::super::bind::auto::static_fields(e, "UnityEngine.RenderSettings")?;
        let rcolor = |n: &str, d: [f32; 3]| rs.components(n).filter(|c| c.len() >= 3).map_or(d, |c| [c[0], c[1], c[2]]);
        let intensity = rs.float("m_AmbientIntensity").unwrap_or(1.) as f32;
        let sky = rcolor("m_AmbientSkyColor", [0.212, 0.227, 0.259]).map(|c| to_linear(c) * intensity);
        let equator = rcolor("m_AmbientEquatorColor", [0.114, 0.125, 0.133]).map(|c| to_linear(c) * intensity);
        let ground = rcolor("m_AmbientGroundColor", [0.047, 0.043, 0.035]).map(|c| to_linear(c) * intensity);
        // unity_SHAr/g/b for a flat (or trilight) ambient: L0 in w, the
        // sky-ground gradient on the y axis.
        let trilight = rs.int("m_AmbientMode").unwrap_or(0) == 1;
        let ambient = std::array::from_fn(|c| {
            if trilight {
                Vec4::new(0., (sky[c] - ground[c]) * 0.5, 0., (sky[c] + 2. * equator[c] + ground[c]) * 0.25)
            } else {
                Vec4::new(0., 0., 0., sky[c])
            }
        });
        let fog = rs.components("m_FogColor").filter(|c| c.len() >= 4).unwrap_or_else(|| vec![0.5, 0.5, 0.5, 1.]);
        let fog_color = Vec4::new(to_linear(fog[0]), to_linear(fog[1]), to_linear(fog[2]), fog[3]);
        let density = rs.float("m_FogDensity").unwrap_or(0.01) as f32;
        let (start, end) = (rs.float("m_LinearFogStart").unwrap_or(0.) as f32, rs.float("m_LinearFogEnd").unwrap_or(300.) as f32);
        let fog_params = Vec4::new(density / std::f32::consts::LN_2.sqrt(), density / std::f32::consts::LN_2, -1. / (end - start).max(1e-4), end / (end - start).max(1e-4));
        // Unity's camera projection at the canvas aspect, as the world renderer draws.
        let aspect = screen[0] / screen[1].max(1.);
        let fov = props::get_num(e, cam, "field of view", 60.0)? as f32;
        let ortho = props::get_num(e, cam, "orthographic", 0.0)? != 0.0;
        let gl = if ortho {
            let size = props::get_num(e, cam, "orthographic size", 5.0)? as f32;
            Mat4::orthographic_rh_gl(-size * aspect, size * aspect, -size, size, near, far)
        } else {
            Mat4::perspective_rh_gl(fov.to_radians(), aspect, near, far)
        };
        let shadows = shadows.filter(|_| quality_shadows);
        Ok(Self {
            view: view.world_to_camera,
            projection: d3d_projection(gl),
            camera,
            near,
            far,
            screen,
            time,
            delta,
            light_dir,
            light_color,
            shadows,
            ambient,
            fog_color,
            fog_params,
            linear,
            keywords: {
                use std::hash::{BuildHasher, BuildHasherDefault};
                BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one((&e.gfx()?.global_keywords, shadows.is_some()))
            },
        })
    }
}

enum Value {
    V(Vec4),
    M(Mat4),
    I([i32; 4]),
}

/// A constant by Unity name for one draw.
fn builtin(name: &str, f: &Frame, object: Mat4) -> Option<Value> {
    let vp = f.projection * f.view;
    let (n, fa) = (f.near, f.far);
    let t = f.time;
    Some(match name {
        "unity_ObjectToWorld" => Value::M(object),
        "unity_WorldToObject" => Value::M(object.inverse()),
        "unity_MatrixVP" => Value::M(vp),
        "unity_MatrixV" => Value::M(f.view),
        "unity_MatrixInvV" => Value::M(f.view.inverse()),
        "glstate_matrix_projection" | "unity_CameraProjection" => Value::M(f.projection),
        "unity_CameraInvProjection" => Value::M(f.projection.inverse()),
        "unity_MatrixMVP" | "glstate_matrix_mvp" => Value::M(vp * object),
        "unity_MatrixMV" | "glstate_matrix_modelview0" => Value::M(f.view * object),
        "unity_MatrixITMV" | "glstate_matrix_invtrans_modelview0" => Value::M((f.view * object).inverse().transpose()),
        "_WorldSpaceCameraPos" => Value::V(f.camera.extend(0.)),
        "_ProjectionParams" => Value::V(Vec4::new(1., n, fa, 1. / fa)),
        "_ScreenParams" => Value::V(Vec4::new(f.screen[0], f.screen[1], 1. + 1. / f.screen[0], 1. + 1. / f.screen[1])),
        // Reversed depth: x = -1 + far/near, y = 1.
        "_ZBufferParams" => {
            let x = -1. + fa / n;
            Value::V(Vec4::new(x, 1., x / fa, 1. / fa))
        }
        "unity_OrthoParams" => Value::V(Vec4::new(0., 0., 0., 0.)),
        "_Time" => Value::V(Vec4::new(t / 20., t, t * 2., t * 3.)),
        "_SinTime" => Value::V(Vec4::new((t / 8.).sin(), (t / 4.).sin(), (t / 2.).sin(), t.sin())),
        "_CosTime" => Value::V(Vec4::new((t / 8.).cos(), (t / 4.).cos(), (t / 2.).cos(), t.cos())),
        "unity_DeltaTime" => Value::V(Vec4::new(f.delta, 1. / f.delta.max(1e-6), f.delta, 1. / f.delta.max(1e-6))),
        "_WorldSpaceLightPos0" => Value::V(f.light_dir),
        "_LightColor0" => Value::V(f.light_color),
        // x: 1 - strength; z = w = 0: no distance fade (the engine's
        // cascades end the shadows).
        "_LightShadowData" => Value::V(Vec4::new(1. - f.shadows.unwrap_or(0.), 0., 0., 0.)),
        "unity_SHAr" => Value::V(f.ambient[0]),
        "unity_SHAg" => Value::V(f.ambient[1]),
        "unity_SHAb" => Value::V(f.ambient[2]),
        "unity_SHBr" | "unity_SHBg" | "unity_SHBb" | "unity_SHC" => Value::V(Vec4::ZERO),
        "unity_FogColor" => Value::V(f.fog_color),
        "unity_FogParams" => Value::V(f.fog_params),
        // No LOD transition in progress: no fade or SpeedTree LOD morph.
        "unity_LODFade" => Value::V(Vec4::ZERO),
        "unity_WorldTransformParams" => Value::V(Vec4::new(0., 0., 0., if object.determinant() < 0. { -1. } else { 1. })),
        "unity_ColorSpaceLuminance" => Value::V(if f.linear { Vec4::new(0.0396819152, 0.458021790, 0.00609653955, 1.) } else { Vec4::new(0.22, 0.707, 0.071, 0.) }),
        "unity_ColorSpaceDouble" => Value::V(if f.linear { Vec4::new(4.59479380, 4.59479380, 4.59479380, 2.) } else { Vec4::splat(2.) }),
        "unity_ColorSpaceGrey" => Value::V(if f.linear { Vec4::new(0.214041144, 0.214041144, 0.214041144, 0.5) } else { Vec4::splat(0.5) }),
        "unity_DynamicLightmapST" | "unity_LightmapST" => Value::V(Vec4::new(1., 1., 0., 0.)),
        "unity_SpecCube0_HDR" | "unity_SpecCube1_HDR" | "unity_Lightmap_HDR" | "unity_DynamicLightmap_HDR" => Value::V(Vec4::new(1., 1., 0., 0.)),
        "unity_StereoEyeIndex" => Value::I([0; 4]),
        _ => return None,
    })
}

/// A material or global property by name (colors converted to the
/// project's color space as Unity uploads them).
fn property(name: &str, m: &MaterialData, globals: &super::super::super::gfx::Gfx, linear: bool, sizes: &dyn Fn(i32) -> Option<(u32, u32)>) -> Option<Value> {
    let to_linear = |c: f32| if linear { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } } else { c };
    if let Some(v) = m.floats.get(name).or_else(|| globals.global_floats.get(name)) {
        return Some(Value::V(Vec4::splat(*v)));
    }
    if let Some(c) = m.colors.get(name).or_else(|| globals.global_vectors.get(name)) {
        // Material colors are gamma; vectors share the map and stay as set.
        let is_color = name.to_ascii_lowercase().contains("color") || name.ends_with("Tint");
        return Some(Value::V(if is_color { Vec4::new(to_linear(c.x), to_linear(c.y), to_linear(c.z), c.w) } else { *c }));
    }
    if let Some(mx) = m.matrices.get(name) {
        return Some(Value::M(*mx));
    }
    if let Some(base) = name.strip_suffix("_ST")
        && let Some(t) = m.textures.get(base)
    {
        return Some(Value::V(Vec4::new(t.scale.x, t.scale.y, t.offset.x, t.offset.y)));
    }
    if let Some(base) = name.strip_suffix("_TexelSize") {
        let id = m.textures.get(base).and_then(|t| t.texture).or_else(|| globals.global_textures.get(base).copied());
        let (w, h) = id.and_then(sizes).unwrap_or((4, 4));
        return Some(Value::V(Vec4::new(1. / w as f32, 1. / h as f32, w as f32, h as f32)));
    }
    if name.ends_with("_HDR") {
        return Some(Value::V(Vec4::new(1., 1., 0., 0.)));
    }
    None
}

fn write(words: &mut [u32], p: &Param, v: &Value) {
    let at = (p.offset / 4) as usize;
    let float_ty = !matches!(p.ty, 1 | 2 | 4 | 5);
    let put = |words: &mut [u32], i: usize, x: f32| {
        if let Some(w) = words.get_mut(at + i) {
            *w = if float_ty { x.to_bits() } else { (x as i32) as u32 };
        }
    };
    match (v, &p.kind) {
        (Value::V(v), ParamKind::Vector { dim }) => {
            for i in 0..(*dim as usize).min(4) {
                put(words, i, v[i]);
            }
        }
        (Value::I(v), ParamKind::Vector { dim }) => {
            for i in 0..(*dim as usize).min(4) {
                if let Some(w) = words.get_mut(at + i) {
                    *w = v[i] as u32;
                }
            }
        }
        // Column-major: each 16-byte register holds one matrix column,
        // `rows` components of it.
        (Value::M(m), ParamKind::Matrix { rows }) => {
            for c in 0..4 {
                for r in 0..(*rows as usize).min(4) {
                    put(words, c * 4 + r, m.col(c)[r]);
                }
            }
        }
        (Value::V(v), ParamKind::Matrix { .. }) => put(words, 0, v.x),
        _ => {}
    }
}

/// The resource part of one (mesh, submesh, material) draw, reused while
/// its material, mesh, keywords and textures are unchanged.
struct Resolved {
    material: Arc<MaterialData>,
    /// The renderer's property block over the material, if any.
    block: Option<Arc<MaterialData>>,
    mesh_revision: u64,
    keywords: u64,
    receive_shadows: bool,
    translated: Arc<Translated>,
    /// (texture property, resolved instance and its pixel revision).
    texture_ids: Vec<(String, Option<(i32, u64)>)>,
    package: String,
    textures: Vec<sp::TextureData>,
    samplers: Vec<sp::SamplerSpec>,
    state: sp::ProgramState,
    queue: u16,
}

/// Resolved draws by (mesh, submesh, deformed, material).
#[derive(Default)]
pub(crate) struct Draws(HashMap<(i32, usize, bool, i32), Resolved>);

/// The deformation of a SkinnedMeshRenderer draw: its bone palette into
/// the draw's object space and active blend shape (channel, frame, weight).
pub(crate) struct Deformation {
    pub palette: Vec<[f32; 16]>,
    pub frames: Vec<(usize, usize, f32)>,
}

fn texture_id(e: &Engine, m: &MaterialData, name: &str) -> Option<(i32, u64)> {
    let g = e.gfx().ok()?;
    let id = m.textures.get(name).and_then(|t| t.texture).or_else(|| g.global_textures.get(name).copied())?;
    Some((id, g.textures.get(&id).map_or(0, |p| p.revision)))
}

/// The program draw of one renderer submesh, or none to keep the PBR path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    programs: &mut Programs,
    e: &Engine,
    vm: &mut crysirror_dotnet::clr::Runtime,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
    frame: &Frame,
    mesh_id: i32,
    submesh: usize,
    material_id: i32,
    object: Mat4,
    deformation: Option<&Deformation>,
    receive_shadows: bool,
    renderer: (i32, usize),
) -> Result<Option<ProgramSpec>> {
    let base = material::material(e, vm, material_id)?;
    if base.shader.is_none() {
        return Ok(None);
    }
    // The renderer's property block (for this material slot, else for all)
    // overrides the material's values, as the PBR path applies it.
    let block = {
        let gfx = e.gfx()?;
        gfx.property_blocks.get(&(renderer.0, renderer.1 as i32)).or_else(|| gfx.property_blocks.get(&(renderer.0, -1))).cloned()
    };
    let m = match &block {
        Some(b) => {
            let mut merged = (*base).clone();
            merged.colors.extend(b.colors.iter().map(|(k, v)| (k.clone(), *v)));
            merged.textures.extend(b.textures.iter().map(|(k, v)| (k.clone(), v.clone())));
            merged.floats.extend(b.floats.iter().map(|(k, v)| (k.clone(), *v)));
            merged.matrices.extend(b.matrices.iter().map(|(k, v)| (k.clone(), *v)));
            merged.arrays.extend(b.arrays.iter().map(|(k, v)| (k.clone(), v.clone())));
            Arc::new(merged)
        }
        None => base.clone(),
    };
    let data = mesh::mesh(e, mesh_id)?;
    let deformed = deformation.is_some();
    let key = (mesh_id, submesh, deformed, material_id);
    let fresh = programs.draws.0.get(&key).is_some_and(|r| {
        Arc::ptr_eq(&r.material, &base) && r.block.as_ref().map(Arc::as_ptr) == block.as_ref().map(Arc::as_ptr) && r.mesh_revision == data.revision && r.keywords == frame.keywords && r.receive_shadows == receive_shadows && r.texture_ids.iter().all(|(n, id)| texture_id(e, &m, n) == *id)
    });
    if !fresh {
        match resolve(programs, e, host, client, frame, &m, &data, mesh_id, submesh, deformed, receive_shadows)? {
            Some(mut r) => {
                r.material = base.clone();
                r.block = block.clone();
                programs.draws.0.insert(key, r);
            }
            None => return Ok(None),
        }
    }
    let r = &programs.draws.0[&key];
    let t = &r.translated;
    // Constants, per draw and frame.
    let gfx = e.gfx()?;
    let sizes = |id: i32| gfx.textures.get(&id).map(|p| (p.width, p.height));
    let mut uniforms = Vec::new();
    for (group, sub, tr) in [(0u32, &t.vs, &t.vertex), (1, &t.ps, &t.fragment)] {
        for b in &tr.bindings {
            let Binding::Uniform { slot, binding, size } = b else { continue };
            let mut words = vec![0u32; *size as usize * 4];
            if let Some(cb) = sub.buffers.iter().find(|c| c.slot == *slot) {
                for p in &cb.params {
                    let value = builtin(&p.name, frame, object).or_else(|| property(&p.name, &m, &gfx, frame.linear, &sizes));
                    if let Some(v) = value {
                        write(&mut words, p, &v);
                    }
                }
            }
            uniforms.push(sp::UniformData { group, binding: *binding, words });
        }
    }
    // Blend shape frames in the package's (channel, frame) order.
    let skin = deformation.map(|d| {
        let shapes = data.skin.as_ref().map_or(&[][..], |s| &s.shapes[..]);
        let first: Vec<usize> = shapes.iter().scan(0, |n, s| {
            let f = *n;
            *n += s.frames.len();
            Some(f)
        }).collect();
        sp::SkinPose { palette: d.palette.clone(), morphs: d.frames.iter().filter_map(|&(c, f, w)| Some(((first.get(c)? + f) as u32, w))).collect() }
    });
    Ok(Some(ProgramSpec { package: r.package.clone(), uniforms, textures: r.textures.clone(), samplers: r.samplers.clone(), state: r.state.clone(), queue: r.queue, skin }))
}

#[allow(clippy::too_many_arguments)]
fn resolve(
    programs: &mut Programs,
    e: &Engine,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
    frame: &Frame,
    m: &Arc<MaterialData>,
    data: &super::super::super::gfx::MeshData,
    mesh_id: i32,
    submesh: usize,
    deformed: bool,
    receive_shadows: bool,
) -> Result<Option<Resolved>> {
    let Some(shader_id) = m.shader else { return Ok(None) };
    let mut keywords: BTreeSet<String> = m.keywords.iter().cloned().collect();
    keywords.extend(e.gfx()?.global_keywords.iter().cloned());
    keywords.insert("DIRECTIONAL".into());
    keywords.insert("LIGHTPROBE_SH".into());
    if frame.shadows.is_some() && receive_shadows {
        keywords.insert("SHADOWS_SCREEN".into());
    }
    let Some(t) = programs.translate(e, shader_id, &keywords) else { return Ok(None) };
    let Some(sub) = data.submeshes.get(submesh) else { return Ok(None) };
    ensure!(sub.topology == 0, "program draws need triangle submeshes");
    // Package: one tight stream per vertex input, the submesh indices.
    let pkey = (mesh_id, data.revision, submesh, deformed, shader_id, keywords.iter().cloned().collect::<Vec<_>>());
    let package = match programs.packages.get(&pkey).cloned() {
        Some(p) => p,
        // Positions etc. as 16-byte streams plus 4-byte indices.
        None if !programs.reserve((data.positions.len() * 16 * t.vertex.inputs.len() + sub.indices.len() * 4 + if deformed { data.positions.len() * 32 + data.skin.as_ref().map_or(0, |k| k.shapes.iter().flat_map(|s| &s.frames).map(|(_, d)| d.len() * 40).sum()) } else { 0 }) as u64) => return Ok(None),
        None => {
            let mut bin = Vec::new();
            let mut streams = Vec::new();
            let n = data.positions.len();
            // Streams the deformation rewrites: (positions, normals, tangents).
            let mut deform_streams: [Option<u32>; 3] = [None; 3];
            for io in &t.vertex.inputs {
                let Some(location) = io.location else { continue };
                let el = &io.element;
                if el.component != crysirror_dxbc::ComponentType::Float {
                    // Integer inputs (bone indices) are not mesh channels here.
                    bail!("integer vertex input {}", el.semantic);
                }
                let channel: Vec<Vec4> = match (el.semantic.to_ascii_uppercase().as_str(), el.index) {
                    ("POSITION", _) => data.positions.iter().map(|p| p.extend(1.)).collect(),
                    ("NORMAL", _) => data.normals.iter().map(|v| v.extend(0.)).collect(),
                    ("TANGENT", _) => data.tangents.clone(),
                    ("COLOR", _) => data.colors.iter().map(|c| Vec4::from_array(*c)).collect(),
                    ("TEXCOORD", i) if (i as usize) < 8 => data.uv[i as usize].clone(),
                    _ => Vec::new(),
                };
                let semantic = el.semantic.to_ascii_uppercase();
                let deform_slot = match (semantic.as_str(), el.index) {
                    ("POSITION", 0) => Some(0),
                    ("NORMAL", 0) => Some(1),
                    ("TANGENT", 0) => Some(2),
                    _ => None,
                };
                if let Some(d) = deform_slot {
                    deform_streams[d].get_or_insert(streams.len() as u32);
                }
                let default = if el.semantic.eq_ignore_ascii_case("COLOR") { Vec4::ONE } else { Vec4::new(0., 0., 0., 1.) };
                let start = bin.len() as u32;
                for i in 0..n {
                    let v = channel.get(i).copied().unwrap_or(default);
                    bin.extend_from_slice(bytemuck::cast_slice(&v.to_array()));
                }
                streams.push(sp::VertexStream { stride: 16, attributes: vec![sp::Attribute { location, format: sp::AttributeFormat::Float32x4, offset: 0 }], bytes: [start, bin.len() as u32] });
            }
            let start = bin.len() as u32;
            for &i in &sub.indices {
                bin.extend_from_slice(&(i + sub.base_vertex).to_le_bytes());
            }
            let indices = Some([start, bin.len() as u32]);
            let skin = match (deformed, data.skin.as_ref()) {
                (true, Some(k)) => {
                    let positions = deform_streams[0].context("a deformed draw needs a position input")?;
                    let range = |bin: &mut Vec<u8>, write: &dyn Fn(&mut Vec<u8>)| {
                        let start = bin.len() as u32;
                        write(bin);
                        [start, bin.len() as u32]
                    };
                    let skinned = !k.bind_poses.is_empty() && k.joints.len() == n && k.weights.len() == n;
                    let joints = range(&mut bin, &|b| {
                        if skinned {
                            for j in &k.joints {
                                b.extend_from_slice(bytemuck::cast_slice(&j.map(u32::from)));
                            }
                        }
                    });
                    let weights = range(&mut bin, &|b| {
                        if skinned {
                            for w in &k.weights {
                                b.extend_from_slice(bytemuck::cast_slice(w));
                            }
                        }
                    });
                    let mut morphs = Vec::new();
                    for shape in &k.shapes {
                        for (_, deltas) in &shape.frames {
                            morphs.push(range(&mut bin, &|b| {
                                for d in deltas {
                                    b.extend_from_slice(&d.index.to_le_bytes());
                                    b.extend_from_slice(bytemuck::cast_slice(&d.position));
                                    b.extend_from_slice(bytemuck::cast_slice(&d.normal));
                                    b.extend_from_slice(bytemuck::cast_slice(&d.tangent));
                                }
                            }));
                        }
                    }
                    Some(sp::ProgramSkin { positions, normals: deform_streams[1], tangents: deform_streams[2], joints, weights, morphs })
                }
                _ => None,
            };
            let bindings = layouts(&t.vertex, 0).chain(layouts(&t.fragment, 1)).collect();
            let package = ProgramPackage { vertex: t.vertex.wgsl.clone(), fragment: t.fragment.wgsl.clone(), streams, indices, vertex_count: n as u32, bindings, skin };
            let glb = sp::encode_package(&package, &bin)?;
            let id = 0x6100_0000u32 ^ ((mesh_id as u32).wrapping_mul(31).wrapping_add(submesh as u32) & 0x007f_ffff) ^ (u32::from(deformed) << 23);
            let path = match host.upload_model(client, id, &glb) {
                Ok(p) => p.relative().to_owned(),
                // The host's per-frame upload budget: retry next frame.
                Err(crysirror_core::Error::Limit(_)) => return Ok(None),
                Err(err) => return Err(err.into()),
            };
            programs.packages.insert(pkey, path.clone());
            path
        }
    };
    // Textures and samplers.
    let mut textures = Vec::new();
    let mut samplers = Vec::new();
    let mut texture_ids = Vec::new();
    for (group, sub, tr) in [(0u32, &t.vs, &t.vertex), (1, &t.ps, &t.fragment)] {
        let declared: Vec<u32> = tr.bindings.iter().filter_map(|b| match b { Binding::Texture { slot, .. } => Some(*slot), _ => None }).collect();
        for (param, slot) in shader::resolve_textures(sub, &declared)? {
            let resolved = texture_id(e, m, &param.name);
            texture_ids.push((param.name.clone(), resolved));
            let id = resolved.map(|(id, _)| id);
            let image = match id {
                Some(id) => match programs.texture(e, host, client, id)? {
                    Upload::Ready(path) => Some(path),
                    Upload::Later => return Ok(None),
                    Upload::None => None,
                },
                None => None,
            };
            let (color_space, filter, wrap, aniso) = id.map_or((1, 1, 0, 1), |id| {
                props::with_fields(e, id, |f, _| {
                    let ts = f.fields("m_TextureSettings");
                    let g = |k: &str, d: i64| ts.and_then(|t| t.int(k)).unwrap_or(d);
                    (f.int("m_ColorSpace").unwrap_or(1), g("m_FilterMode", 1), g("m_WrapU", 0), g("m_Aniso", 1))
                })
                .unwrap_or((1, 1, 0, 1))
            });
            let srgb = frame.linear && id.is_some() && color_space == 1;
            let scene = match param.name.as_str() {
                "_CameraDepthTexture" => Some(sp::SceneTexture::ReversedDepth),
                "_GrabTexture" | "_CameraOpaqueTexture" => Some(sp::SceneTexture::Color),
                "_ShadowMapTexture" => Some(sp::SceneTexture::ShadowMask),
                n if t.grab_names.iter().any(|g| g == n) => Some(sp::SceneTexture::Color),
                _ => None,
            };
            // Without a reflection probe Unity reflects the ambient sky; the
            // cubemap stands in as that flat color. A declared property
            // falls back to its default texture; other (global) textures
            // are gray, ShaderLab's default for an unnamed texture (not
            // confirmed against the player for globals that are never set).
            let fallback = if param.name.starts_with("unity_SpecCube") {
                [frame.ambient[0].w, frame.ambient[1].w, frame.ambient[2].w, 1.]
            } else {
                shader::default_texture_value(t.texture_defaults.get(&param.name).map_or("gray", String::as_str))
            };
            textures.push(sp::TextureData { group, binding: crysirror_dxbc::wgsl::TEXTURE_BINDING_BASE + slot, image, srgb, fallback, scene, bottom_up: true });
            if let Some(s) = param.sampler {
                let lin = if filter == 0 { sp::Filter::Nearest } else { sp::Filter::Linear };
                let address = match wrap {
                    1 => sp::Address::Clamp,
                    2 => sp::Address::Mirror,
                    _ => sp::Address::Repeat,
                };
                samplers.push(sp::SamplerSpec { group, binding: crysirror_dxbc::wgsl::SAMPLER_BINDING_BASE + s, mag: lin, min: lin, mip: if filter == 2 { sp::Filter::Linear } else { sp::Filter::Nearest }, address: [address; 3], compare: None, anisotropy: aniso.clamp(1, 16) as u16 });
            }
        }
    }
    let queue = queue_of(t.queue_tag.as_deref(), m.render_queue);
    let state = state(&t.pass, m);
    Ok(Some(Resolved { material: m.clone(), block: None, mesh_revision: data.revision, keywords: frame.keywords, receive_shadows, translated: t, texture_ids, package, textures, samplers, state, queue }))
}

fn layouts(t: &Translation, group: u32) -> impl Iterator<Item = BindingLayout> + '_ {
    t.bindings.iter().map(move |b| match *b {
        Binding::Uniform { binding, size, .. } => BindingLayout::Uniform { group, binding, size },
        Binding::Storage { binding, .. } => BindingLayout::Storage { group, binding },
        Binding::Sampler { binding, comparison, .. } => BindingLayout::Sampler { group, binding, comparison },
        Binding::Texture { binding, dim, sample, .. } => BindingLayout::Texture {
            group,
            binding,
            dim: match dim {
                TextureDim::D1 | TextureDim::D1Array | TextureDim::Buffer => sp::TextureKind::D1,
                TextureDim::D2 => sp::TextureKind::D2,
                TextureDim::D2Ms | TextureDim::D2MsArray => sp::TextureKind::D2Multisampled,
                TextureDim::D3 => sp::TextureKind::D3,
                TextureDim::Cube => sp::TextureKind::Cube,
                TextureDim::D2Array => sp::TextureKind::D2Array,
                TextureDim::CubeArray => sp::TextureKind::CubeArray,
            },
            sample: match sample {
                SampleType::Float => sp::TextureSample::Float,
                SampleType::Sint => sp::TextureSample::Sint,
                SampleType::Uint => sp::TextureSample::Uint,
                SampleType::Depth => sp::TextureSample::Depth,
            },
        },
    })
}
