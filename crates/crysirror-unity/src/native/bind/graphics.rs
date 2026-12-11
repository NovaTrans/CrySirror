// SPDX-License-Identifier: MPL-2.0
//! `Graphics` and `GL`: texture copies and blits on the engine's pixel
//! storage, the active render target, GL matrix state, and draw submissions
//! (DrawMesh*, GL immediate primitives) queued for the frame's presentation.
//! Recognized cooked material passes evaluate their original pixel semantics.
//! Other material blits currently copy the source and report the shader once.
mod weather;
pub(crate) mod offscreen;
pub(super) use offscreen::render_meshes_to_target;
use super::on;
use crate::native::{
    Engine, R, Shared,
    gfx::Pixels,
    math::{bool_arg, f32_arg, put},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

/// A queued mesh draw.
#[derive(Clone, Debug)]
pub(crate) struct DrawCall {
    pub mesh: i32,
    pub submesh: i32,
    pub matrix: Mat4,
    pub material: Option<i32>,
    pub layer: i32,
    pub camera: Option<i32>,
}

/// GL immediate-mode state.
#[derive(Clone, Debug)]
pub(crate) struct Gl {
    pub stack: Vec<(Mat4, Mat4)>,
    pub model_view: Mat4,
    pub projection: Mat4,
    pub viewport: [f32; 4],
    pub mode: Option<i32>,
    pub color: Vec4,
    pub uv: Vec3,
    pub vertices: Vec<(Vec3, Vec4, Vec3)>,
    /// Completed primitives: mode, model-view-projection, vertices.
    pub primitives: Vec<(i32, Mat4, Vec<(Vec3, Vec4, Vec3)>)>,
    pub wireframe: bool,
    pub srgb_write: bool,
    pub invert_culling: bool,
}

impl Default for Gl {
    fn default() -> Self {
        Self {
            stack: Vec::new(),
            model_view: Mat4::IDENTITY,
            projection: Mat4::IDENTITY,
            viewport: [0.0; 4],
            mode: None,
            color: Vec4::ONE,
            uv: Vec3::ZERO,
            vertices: Vec::new(),
            primitives: Vec::new(),
            wireframe: false,
            srgb_write: false,
            invert_culling: false,
        }
    }
}

fn sample(p: &Pixels, u: f32, v: f32) -> [u8; 4] {
    let x = ((u * p.width as f32).floor() as i64).clamp(0, i64::from(p.width) - 1) as u32;
    // Pixels are top-down; v runs bottom-up.
    let y = (((1.0 - v) * p.height as f32).floor() as i64).clamp(0, i64::from(p.height) - 1) as u32;
    let at = ((y * p.width + x) * 4) as usize;
    [p.rgba[at], p.rgba[at + 1], p.rgba[at + 2], p.rgba[at + 3]]
}

/// Copy `src` into `dst` sampling `uv * scale + offset` per destination texel.
pub(crate) fn blit(e: &Engine, src: Option<i32>, dst: Option<i32>, scale: Vec2, offset: Vec2) -> R<()> {
    let dst = match dst.or(e.gfx()?.active_render_texture) {
        Some(d) => d,
        None => return Ok(()),
    };
    let Some(src_id) = src else { return Ok(()) };
    if src_id == dst && scale == Vec2::ONE && offset == Vec2::ZERO {
        return Ok(());
    }
    // Load decoded pixels once; afterwards they are read in place.
    if super::material::pixels(e, src_id)?.is_none() {
        return Ok(());
    }
    let Some((w, h)) = ({
        if !e.gfx()?.textures.contains_key(&dst) {
            if super::rendertexture::is_render_texture(e.world()?.obj(dst)?.class) {
                super::rendertexture::ensure_pixels(e, dst)?;
            } else {
                super::material::pixels(e, dst)?;
            }
        }
        e.gfx()?.textures.get(&dst).map(|t| (t.width, t.height))
    }) else {
        return Ok(());
    };
    // A same-size copy with the identity transform samples each texel at its
    // own centre: the source pixels unchanged.
    let copied = {
        let g = e.gfx()?;
        g.textures.get(&src_id).filter(|p| p.width == w && p.height == h && scale == Vec2::ONE && offset == Vec2::ZERO).map(|p| p.rgba.clone())
    };
    if let Some(rgba) = copied {
        let mut g = e.gfx()?;
        let revision = g.revision();
        g.textures.insert(dst, Pixels { width: w, height: h, rgba, revision });
        return Ok(());
    }
    let Some(src) = super::material::pixels(e, src_id)? else { return Ok(()) };
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32 * scale.x + offset.x;
            let v = 1.0 - (y as f32 + 0.5) / h as f32;
            let v = v * scale.y + offset.y;
            let c = sample(&src, u, v);
            let at = ((y * w + x) * 4) as usize;
            out[at..at + 4].copy_from_slice(&c);
        }
    }
    let mut g = e.gfx()?;
    let revision = g.revision();
    g.textures.insert(dst, Pixels { width: w, height: h, rgba: std::sync::Arc::new(out), revision });
    Ok(())
}

/// Plain Graphics.Blit leaves an explicit destination selected. CopyTexture
/// and material overloads with a separate setRT flag have other contracts.
fn blit_target(e: &Engine, src: Option<i32>, dest: Option<i32>, scale: Vec2, offset: Vec2) -> R<()> {
    if let Some(id) = dest {
        super::rendertexture::bind_target(e, Some(id))?;
    }
    blit(e, src, dest, scale, offset)
}

pub(crate) fn note_shader(e: &Engine, material: Option<i32>) {
    let Some(m) = material else { return };
    let name = e.gfx().ok().and_then(|g| g.materials.get(&m).and_then(|md| md.shader)).and_then(|s| super::material::shader_name(e, s).ok()).unwrap_or_default();
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    if let Ok(mut seen) = SEEN.lock()
        && !seen.contains(&name)
    {
        seen.push(name.clone());
        e.warn(format!("Graphics.Blit with shader \"{name}\" copies its source (shader programs are not executed)"));
    }
}

fn id_of(e: &Engine, v: &Value) -> R<Option<i32>> {
    Ok(e.world()?.try_id(v))
}

fn region_copy(e: &Engine, src: i32, sx: i32, sy: i32, sw: i32, sh: i32, dst: i32, dx: i32, dy: i32) -> R<()> {
    let Some(s) = super::material::pixels(e, src)? else { return Ok(()) };
    let Some(mut d) = super::material::pixels(e, dst)? else { return Ok(()) };
    // Coordinates are bottom-up texels.
    for j in 0..sh {
        for i in 0..sw {
            let (x0, y0, x1, y1) = (sx + i, sy + j, dx + i, dy + j);
            if x0 < 0 || y0 < 0 || x1 < 0 || y1 < 0 || x0 >= s.width as i32 || y0 >= s.height as i32 || x1 >= d.width as i32 || y1 >= d.height as i32 {
                continue;
            }
            let a = (((s.height as i32 - 1 - y0) * s.width as i32 + x0) * 4) as usize;
            let b = (((d.height as i32 - 1 - y1) * d.width as i32 + x1) * 4) as usize;
            std::sync::Arc::make_mut(&mut d.rgba)[b..b + 4].copy_from_slice(&s.rgba[a..a + 4]);
        }
    }
    let mut g = e.gfx()?;
    d.revision = g.revision();
    g.textures.insert(dst, d);
    Ok(())
}

fn render_buffer_target(vm: &mut Runtime, v: &Value) -> R<Option<i32>> {
    let v = crate::native::math::deref(vm, v)?;
    let Value::Struct(s) = v else { return Ok(None) };
    for (f, value) in s.fields.into_iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == "m_RenderTextureInstanceID" {
            return Ok(Some(value.as_i32()?).filter(|&id| id != 0));
        }
    }
    Ok(None)
}

fn queue(e: &Engine, vm: &mut Runtime, mesh: &Value, submesh: i32, matrix: Mat4, material: &Value, layer: i32, camera: &Value) -> R<()> {
    let Some(mesh) = id_of(e, mesh)? else { return Ok(()) };
    let call = DrawCall { mesh, submesh, matrix, material: id_of(e, material)?, layer, camera: id_of(e, camera)? };
    let _ = vm;
    e.gfx()?.draw_queue.push(call);
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const G: &str = "UnityEngine.Graphics";
    on(vm, e, G, &["Blit", "Blit2"], 2, true, |e, _, a| {
        blit_target(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, G, &["Blit3"], 4, true, |e, _, a| {
        blit_target(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    for (names, arity) in [(&["Blit4_Injected", "INTERNAL_CALL_Blit"][..], 4usize), (&["Blit5_Injected"], 6)] {
        on(vm, e, G, names, arity, true, |e, vm, a| {
            let (s, o) = (e.layouts.vec2(vm, &a[2])?, e.layouts.vec2(vm, &a[3])?);
            blit_target(e, id_of(e, &a[0])?, id_of(e, &a[1])?, s, o)?;
            Ok(None)
        });
    }
    for (names, arity) in [(&["Internal_BlitMaterial", "Internal_BlitMaterial5"][..], 5usize), (&["Internal_BlitMaterial6"], 6)] {
        on(vm, e, G, names, arity, true, |e, vm, a| {
            let m = id_of(e, &a[2])?;
            let dst = id_of(e, &a[1])?;
            if !weather::try_blit(e, vm, m, dst, a[3].as_i32()?)? {
                note_shader(e, m);
                blit(e, id_of(e, &a[0])?, dst, Vec2::ONE, Vec2::ZERO)?;
            }
            if bool_arg(&a[4])? {
                e.gfx()?.active_render_texture = id_of(e, &a[1])?;
            }
            Ok(None)
        });
    }
    on(vm, e, G, &["INTERNAL_CALL_Internal_BlitMaterial"], 7, true, |e, vm, a| {
        let m = id_of(e, &a[2])?;
        note_shader(e, m);
        let (s, o) = (e.layouts.vec2(vm, &a[5])?, e.layouts.vec2(vm, &a[6])?);
        blit(e, id_of(e, &a[0])?, id_of(e, &a[1])?, s, o)?;
        if bool_arg(&a[4])? {
            e.gfx()?.active_render_texture = id_of(e, &a[1])?;
        }
        Ok(None)
    });
    on(vm, e, G, &["Internal_BlitMultiTap"], 4, true, |e, _, a| {
        note_shader(e, id_of(e, &a[2])?);
        blit(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, G, &["CopyTexture_Full", "ConvertTexture_Full"], 2, true, |e, _, a| {
        blit(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(Some(Value::I32(1)))
    });
    on(vm, e, G, &["CopyTexture_Slice_AllMips", "ConvertTexture_Slice"], 4, true, |e, _, a| {
        blit(e, id_of(e, &a[0])?, id_of(e, &a[2])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(Some(Value::I32(1)))
    });
    on(vm, e, G, &["CopyTexture_Slice"], 6, true, |e, _, a| {
        blit(e, id_of(e, &a[0])?, id_of(e, &a[3])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, G, &["CopyTexture_Region"], 12, true, |e, _, a| {
        let (Some(src), Some(dst)) = (id_of(e, &a[0])?, id_of(e, &a[7])?) else { return Ok(None) };
        let n = |i: usize| a[i].as_i32();
        region_copy(e, src, n(3)?, n(4)?, n(5)?, n(6)?, dst, n(10)?, n(11)?)?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_SetNullRT"], 0, true, |e, _, _| {
        e.gfx()?.active_render_texture = None;
        Ok(None)
    });
    on(vm, e, G, &["Internal_SetRTSimple", "Internal_SetRTSimple_Injected"], 5, true, |e, vm, a| {
        let rt = render_buffer_target(vm, &a[0])?;
        super::rendertexture::bind_target(e, rt)?;
        Ok(None)
    });
    for (names, arity) in [(&["Internal_SetMRTSimple", "Internal_SetMRTSimple_Injected"][..], 5usize), (&["Internal_SetMRTFullSetup", "Internal_SetMRTFullSetup_Injected"], 9)] {
        on(vm, e, G, names, arity, true, |e, vm, a| {
            let first = vm.array_values(&a[0]).ok().and_then(|v| v.first().cloned());
            let rt = match first {
                Some(b) => render_buffer_target(vm, &b)?,
                None => None,
            };
            super::rendertexture::bind_target(e, rt)?;
            Ok(None)
        });
    }
    for (names, depth) in [(&["GetActiveColorBuffer_Injected", "GetActiveColorBuffer"][..], false), (&["GetActiveDepthBuffer_Injected", "GetActiveDepthBuffer"], true)] {
        on(vm, e, G, names, 1, true, move |e, vm, a| {
            let rt = e.gfx()?.active_render_texture.unwrap_or(0);
            let ty = e.managed_type(vm, "UnityEngine.RenderBuffer")?;
            let mut s = match vm.default_value(&ty)? {
                Value::Struct(s) => *s,
                _ => return Ok(None),
            };
            for f in vm.instance_fields(&ty)? {
                match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                    "m_RenderTextureInstanceID" => {
                        s.fields.insert(f, Value::I32(rt));
                    }
                    "m_BufferPtr" => {
                        s.fields.insert(f, Value::NativeInt((rt as isize) << 1 | isize::from(depth)));
                    }
                    _ => {}
                }
            }
            put(vm, &a[0], Value::Struct(Box::new(s)))?;
            Ok(None)
        });
    }
    on(vm, e, G, &["Internal_SetRandomWriteTargetRT"], 2, true, |_, _, _| Ok(None));
    on(vm, e, G, &["Internal_SetRandomWriteTargetBuffer"], 3, true, |_, _, _| Ok(None));
    on(vm, e, G, &["ClearRandomWriteTargets"], 0, true, |_, _, _| Ok(None));
    on(vm, e, G, &["Internal_GetMaxDrawMeshInstanceCount"], 0, true, |_, _, _| Ok(Some(Value::I32(1023))));
    on(vm, e, G, &["GetActiveColorGamut", "get_activeColorGamut"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, G, &["GetPreserveFramebufferAlpha"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, G, &["get_activeTier"], 0, true, |_, _, _| Ok(Some(Value::I32(2))));
    on(vm, e, G, &["set_activeTier"], 1, true, |_, _, _| Ok(None));
    on(vm, e, G, &["CreateGPUFenceImpl"], 1, true, |_, _, _| Ok(Some(Value::NativeInt(1))));
    on(vm, e, G, &["CreateGPUFenceImpl"], 2, true, |_, _, _| Ok(Some(Value::NativeInt(1))));
    on(vm, e, G, &["INTERNAL_CALL_Internal_CreateGPUFence"], 2, true, |_, vm, a| {
        put(vm, &a[1], Value::NativeInt(1))?;
        Ok(None)
    });
    on(vm, e, G, &["WaitOnGPUFenceImpl", "WaitOnGPUFence_Internal"], 2, true, |_, _, _| Ok(None));
    on(vm, e, G, &["ExecuteCommandBufferAsync"], 2, true, |_, _, _| Ok(None));
    // Mesh draws for the presentation of this frame.
    on(vm, e, G, &["Internal_DrawMesh_Injected"], 12, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[2])?;
        queue(e, vm, &a[0], a[1].as_i32()?, m, &a[3], a[4].as_i32()?, &a[5])?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMeshNow1_Injected", "INTERNAL_CALL_Internal_DrawMeshNow1"], 4, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[2])?;
        let q = e.layouts.quat(vm, &a[3])?;
        queue(e, vm, &a[0], a[1].as_i32()?, Mat4::from_rotation_translation(q, p), &Value::Null, 0, &Value::Null)?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMeshNow2_Injected", "INTERNAL_CALL_Internal_DrawMeshNow2"], 3, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[2])?;
        queue(e, vm, &a[0], a[1].as_i32()?, m, &Value::Null, 0, &Value::Null)?;
        Ok(None)
    });
    for arity in [10usize, 12] {
        on(vm, e, G, &["Internal_DrawMeshInstanced"], arity, true, |e, vm, a| {
            let count = a[4].as_i32()?.max(0) as usize;
            let matrices = vm.array_values(&a[3])?;
            for m in matrices.iter().take(count) {
                let m = e.layouts.mat4(vm, m)?;
                queue(e, vm, &a[0], a[1].as_i32()?, m, &a[2], 0, &Value::Null)?;
            }
            Ok(None)
        });
    }
    for (names, arity) in [
        (&["Internal_DrawMeshInstancedIndirect_Injected"][..], 13usize),
        (&["INTERNAL_CALL_Internal_DrawMeshInstancedIndirect"], 11),
        (&["Internal_DrawMeshInstancedProcedural_Injected"], 12),
        (&["Internal_DrawProcedural", "Internal_DrawProceduralIndirect", "DrawProcedural", "DrawProceduralIndirect", "Internal_DrawProceduralNow", "Internal_DrawProceduralIndirectNow"], 3),
        (&["Internal_DrawProceduralIndexedNow", "Internal_DrawProceduralIndexedIndirectNow"], 4),
        (&["Internal_DrawProcedural_Injected", "Internal_DrawProceduralIndirect_Injected"], 10),
        (&["Internal_DrawProceduralIndexed_Injected", "Internal_DrawProceduralIndexedIndirect_Injected"], 11),
    ] {
        // GPU-generated geometry (compute buffers) is not available on the CPU.
        on(vm, e, G, names, arity, true, |_, _, _| Ok(None));
    }
    on(vm, e, G, &["Internal_DrawMeshMatrix"], 5, true, |e, vm, a| {
        let args = crate::native::math::deref(vm, &a[0])?;
        let Value::Struct(s) = args else { return Ok(None) };
        let mut matrix = Mat4::IDENTITY;
        let mut submesh = 0;
        let mut layer = 0;
        for (f, v) in s.fields.into_iter() {
            match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "matrix" => matrix = e.layouts.mat4(vm, &v)?,
                "submeshIndex" => submesh = v.as_i32()?,
                "layer" => layer = v.as_i32()?,
                _ => {}
            }
        }
        queue(e, vm, &a[3], submesh, matrix, &a[2], layer, &a[4])?;
        Ok(None)
    });

    const GL: &str = "UnityEngine.GL";
    let gl = |e: &Engine, f: &mut dyn FnMut(&mut Gl)| -> R<()> {
        f(&mut e.gfx()?.gl);
        Ok(())
    };
    on(vm, e, GL, &["PushMatrix"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            let top = (g.model_view, g.projection);
            g.stack.push(top);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["PopMatrix"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            if let Some((mv, p)) = g.stack.pop() {
                g.model_view = mv;
                g.projection = p;
            }
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadIdentity"], 0, true, move |e, _, _| {
        gl(e, &mut |g| g.model_view = Mat4::IDENTITY)?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadOrtho"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            g.model_view = Mat4::IDENTITY;
            g.projection = Mat4::orthographic_rh_gl(0.0, 1.0, 0.0, 1.0, -1.0, 100.0);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadPixelMatrix"], 0, true, move |e, _, _| {
        let s = super::core::screen_size(e);
        gl(e, &mut |g| {
            g.model_view = Mat4::IDENTITY;
            g.projection = Mat4::orthographic_rh_gl(0.0, s.x, 0.0, s.y, -1.0, 100.0);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["GLLoadPixelMatrixScript"], 4, true, move |e, _, a| {
        let (l, r, b, t) = (f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
        gl(e, &mut |g| {
            g.model_view = Mat4::IDENTITY;
            g.projection = Mat4::orthographic_rh_gl(l, r, b, t, -1.0, 100.0);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["MultMatrix_Injected", "INTERNAL_CALL_MultMatrix"], 1, true, move |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gl(e, &mut |g| g.model_view *= m)?;
        Ok(None)
    });
    on(vm, e, GL, &["SetViewMatrix_Injected", "INTERNAL_CALL_SetViewMatrix"], 1, true, move |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gl(e, &mut |g| g.model_view = m)?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadProjectionMatrix_Injected", "INTERNAL_CALL_LoadProjectionMatrix"], 1, true, move |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gl(e, &mut |g| g.projection = m)?;
        Ok(None)
    });
    on(vm, e, GL, &["GetWorldViewMatrix_Injected", "INTERNAL_CALL_GetWorldViewMatrix"], 1, true, |e, vm, a| {
        let m = e.gfx()?.gl.model_view;
        e.layouts.put_mat4(vm, &a[0], m)?;
        Ok(None)
    });
    on(vm, e, GL, &["GetGPUProjectionMatrix_Injected", "INTERNAL_CALL_GetGPUProjectionMatrix"], 3, true, |e, vm, a| {
        // D3D-style clip space: z from [-1, 1] to [0, 1]; render targets flip y.
        let p = e.layouts.mat4(vm, &a[0])?;
        let flip = bool_arg(&a[1])?;
        let fix = Mat4::from_cols(Vec4::X, Vec4::Y * if flip { -1.0 } else { 1.0 }, Vec4::new(0.0, 0.0, 0.5, 0.0), Vec4::new(0.0, 0.0, 0.5, 1.0));
        e.layouts.put_mat4(vm, &a[2], fix * p)?;
        Ok(None)
    });
    on(vm, e, GL, &["Viewport_Injected", "INTERNAL_CALL_Viewport"], 1, true, move |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        gl(e, &mut |g| g.viewport = r)?;
        Ok(None)
    });
    on(vm, e, GL, &["Begin"], 1, true, move |e, _, a| {
        let mode = a[0].as_i32()?;
        gl(e, &mut |g| {
            g.mode = Some(mode);
            g.vertices.clear();
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["End"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            if let Some(mode) = g.mode.take() {
                let verts = std::mem::take(&mut g.vertices);
                let mvp = g.projection * g.model_view;
                g.primitives.push((mode, mvp, verts));
            }
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["Vertex3"], 3, true, move |e, _, a| {
        let p = Vec3::new(f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?);
        gl(e, &mut |g| {
            let v = (p, g.color, g.uv);
            g.vertices.push(v);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["TexCoord3"], 3, true, move |e, _, a| {
        let uv = Vec3::new(f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?);
        gl(e, &mut |g| g.uv = uv)?;
        Ok(None)
    });
    on(vm, e, GL, &["MultiTexCoord3"], 4, true, move |e, _, a| {
        if a[0].as_i32()? == 0 {
            let uv = Vec3::new(f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
            gl(e, &mut |g| g.uv = uv)?;
        }
        Ok(None)
    });
    on(vm, e, GL, &["ImmediateColor"], 4, true, move |e, _, a| {
        let c = Vec4::new(f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
        gl(e, &mut |g| g.color = c)?;
        Ok(None)
    });
    on(vm, e, GL, &["GLClear_Injected", "INTERNAL_CALL_GLClear"], 4, true, |e, vm, a| {
        if !bool_arg(&a[1])? {
            return Ok(None);
        }
        let c = e.layouts.color(vm, &a[2])?;
        let Some(rt) = e.gfx()?.active_render_texture else { return Ok(None) };
        super::rendertexture::clear_color(e, rt, c)?;
        Ok(None)
    });
    on(vm, e, GL, &["ClearWithSkybox"], 2, true, |_, _, _| Ok(None));
    for (name, field) in [("get_wireframe", 0u8), ("get_sRGBWrite", 1), ("get_invertCulling", 2)] {
        on(vm, e, GL, &[name], 0, true, move |e, _, _| {
            let g = &e.gfx()?.gl;
            Ok(Some(Value::I32(i32::from(match field {
                0 => g.wireframe,
                1 => g.srgb_write,
                _ => g.invert_culling,
            }))))
        });
    }
    for (name, field) in [("set_wireframe", 0u8), ("set_sRGBWrite", 1), ("set_invertCulling", 2), ("SetRevertBackfacing", 2)] {
        on(vm, e, GL, &[name], 1, true, move |e, _, a| {
            let v = bool_arg(&a[0])?;
            gl(e, &mut |g| match field {
                0 => g.wireframe = v,
                1 => g.srgb_write = v,
                _ => g.invert_culling = v,
            })?;
            Ok(None)
        });
    }
    on(vm, e, GL, &["Flush", "RenderTargetBarrier", "InvalidateState"], 0, true, |_, _, _| Ok(None));
    on(vm, e, GL, &["IssuePluginEvent"], 1, true, |_, _, _| Ok(None));
    on(vm, e, GL, &["GLIssuePluginEvent"], 2, true, |_, _, _| Ok(None));
    let _ = Quat::IDENTITY;
}
