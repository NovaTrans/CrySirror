// SPDX-License-Identifier: MPL-2.0
//! Material, Shader, Texture, Texture2D, Sprite (and `Sprites.DataUtility`),
//! ImageConversion and the presentation-only Graphics/RenderTexture calls.
pub(crate) mod volume;
mod introspection;
pub(crate) mod textures;
pub(crate) use volume::array_bytes;
use super::{on, props::{self, P, table}};
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared, anyhow_err,
    gfx::{MaterialData, Pixels, TexEnv},
    host, loader,
    math::{bool_arg, boolean, f32_arg},
    text,
    world::{self, Kind},
};
use crysirror_dotnet::clr::{Runtime, Value, value::ObjectData};
use glam::{Vec2, Vec4};

pub(crate) const CLASS_MATERIAL: i32 = 21;
pub(crate) const CLASS_TEXTURE_2D: i32 = 28;
pub(crate) const CLASS_SHADER: i32 = 48;
pub(crate) const CLASS_SPRITE: i32 = 213;

pub(crate) fn asset_fields(e: &Engine, id: i32) -> R<(Fields, Option<usize>)> {
    let w = e.world()?;
    match &w.obj(id)?.kind {
        Kind::Asset(a) => Ok((a.fields.clone().unwrap_or_default(), a.source.map(|s| s.file))),
        _ => Err(host("not an asset")),
    }
}

pub(crate) fn new_asset(e: &Engine, vm: &mut Runtime, wrapper: crysirror_dotnet::clr::ObjectRef, class: i32, name: &str, fields: Fields) -> R<i32> {
    if let Some(id) = e.world()?.try_id(&Value::Object(wrapper)) {
        return Ok(id);
    }
    let ty = vm.runtime_type(&Value::Object(wrapper))?;
    let mut w = e.world()?;
    let id = w.allocate_id(false);
    w.insert(vm, id, wrapper, class, ty, name.to_owned(), Kind::Asset(world::Asset { source: None, fields: Some(fields) }))?;
    Ok(id)
}

/// Material state, initialized from the serialized material on first use.
pub(crate) fn material(e: &Engine, vm: &mut Runtime, id: i32) -> R<std::sync::Arc<MaterialData>> {
    if let Some(m) = e.gfx()?.materials.get(&id) {
        return Ok(m.clone());
    }
    let (fields, file) = asset_fields(e, id)?;
    let mut refs = Vec::new();
    let mut probe = |p: crate::PPtr| {
        refs.push(p);
        Some(refs.len() as i32 - 1)
    };
    let mut m = crate::native::gfx::material_from_fields(&fields, &mut probe);
    // Resolve the collected pointers to instance ids.
    let mut ids = Vec::new();
    for p in refs {
        let v = match file {
            Some(f) => loader::load_pptr(e, vm, f, p)?,
            None => Value::Null,
        };
        ids.push(e.world()?.try_id(&v));
    }
    m.shader = m.shader.and_then(|i| ids.get(i as usize).copied().flatten());
    for t in m.textures.values_mut() {
        t.texture = t.texture.and_then(|i| ids.get(i as usize).copied().flatten());
    }
    let m = std::sync::Arc::new(m);
    e.gfx()?.materials.insert(id, m.clone());
    Ok(m)
}

pub(crate) fn update_material(e: &Engine, vm: &mut Runtime, id: i32, f: impl FnOnce(&mut MaterialData)) -> R<()> {
    let mut m = material(e, vm, id)?;
    f(std::sync::Arc::make_mut(&mut m));
    e.gfx()?.materials.insert(id, m);
    Ok(())
}

pub(crate) fn shader_name(e: &Engine, id: i32) -> R<String> {
    Ok(e.world()?.obj(id)?.name.clone())
}

/// `Shader.Find`: loaded shaders, the build's ScriptMapper, then built-ins.
pub(crate) fn find_shader(e: &Engine, vm: &mut Runtime, name: &str) -> R<Option<i32>> {
    let found = {
        let w = e.world()?;
        w.order.iter().copied().find(|&i| w.objects.get(&i).is_some_and(|o| o.class == CLASS_SHADER && o.name == name))
    };
    if found.is_some() {
        return Ok(found);
    }
    let registered = e.files()?.registered_shader(name).map_err(anyhow_err)?;
    if let Some((file, p)) = registered {
        let value = loader::load_pptr(e, vm, file, p)?;
        return Ok(e.world()?.try_id(&value));
    }
    for file in ["resources/unity_builtin_extra", "library/unity default resources", "globalgamemanagers.assets"] {
        let Ok(index) = e.files()?.player_file(file) else { continue };
        let ids: Vec<i64> = e.files()?.files[index].file.objects.iter().filter(|o| o.class_id == CLASS_SHADER).map(|o| o.path_id).collect();
        for pid in ids {
            let n = e.files()?.decode(crate::native::assets::Source { file: index, path_id: pid }).ok().map(|f| shader_field_name(&f));
            if n.as_deref() == Some(name) {
                let v = loader::load_pptr(e, vm, index, crate::PPtr { file_id: 0, path_id: pid })?;
                return Ok(e.world()?.try_id(&v));
            }
        }
    }
    Ok(None)
}

pub(crate) fn shader_field_name(f: &Fields) -> String {
    f.fields("m_ParsedForm")
        .and_then(|p| p.string("m_Name"))
        .or_else(|| f.string("m_Name"))
        .unwrap_or("")
        .to_owned()
}

/// Pixels of a texture (decoding serialized data once).
pub(crate) fn pixels(e: &Engine, id: i32) -> R<Option<Pixels>> {
    if let Some(p) = e.gfx()?.textures.get(&id) {
        return Ok(Some(p.clone()));
    }
    let (class, fields, file) = {
        let w = e.world()?;
        let o = w.obj(id)?;
        let (f, file) = match &o.kind {
            Kind::Asset(a) => (a.fields.clone(), a.source.map(|s| s.file)),
            _ => (None, None),
        };
        (o.class, f, file)
    };
    if class != CLASS_TEXTURE_2D {
        return Ok(None);
    }
    let Some(fields) = fields else { return Ok(None) };
    let surface = {
        let files = e.files()?;
        // Streams beside the texture's own file (bundle nodes or `.resS`).
        let resolve = |p: &str| -> Option<std::sync::Arc<dyn crysirror_core::service::AssetReader>> {
            let name = crate::native::assets::key(p);
            let short = name.rsplit('/').next().unwrap_or(&name).to_owned();
            let own = file.and_then(|f| files.files.get(f));
            own.into_iter()
                .chain(files.files.iter())
                .find_map(|lf| lf.streams.get(&name).or_else(|| lf.streams.get(&short)).cloned())
        };
        crate::unity6::texture_2d(&fields, &resolve)
    };
    match surface {
        Ok(s) => {
            let mut g = e.gfx()?;
            let revision = g.revision();
            let p = Pixels { width: s.width, height: s.height, rgba: std::sync::Arc::new(s.rgba), revision };
            g.textures.insert(id, p.clone());
            Ok(Some(p))
        }
        Err(err) => {
            e.warn(format!("texture {}: {err:#}", e.world()?.obj(id)?.name));
            Ok(None)
        }
    }
}

pub(crate) fn texture_size(e: &Engine, id: i32) -> R<(i32, i32)> {
    if let Some(p) = e.gfx()?.textures.get(&id) {
        return Ok((p.width as i32, p.height as i32));
    }
    let (f, _) = asset_fields(e, id)?;
    Ok((f.int("m_Width").unwrap_or(0) as i32, f.int("m_Height").unwrap_or(0) as i32))
}

fn colors_in(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec<[u8; 4]>> {
    let (ty, rows) = crate::native::bind::mesh::elements(e, vm, v, None)?;
    let scale = if ty == "UnityEngine.Color32" { 1.0 } else { 255.0 };
    Ok(rows.iter().map(|c| std::array::from_fn(|i| (c.get(i).copied().unwrap_or(1.0) * scale).round().clamp(0.0, 255.0) as u8)).collect())
}

fn is_readable(e: &Engine, id: i32) -> R<bool> {
    let world = e.world()?;
    let object = world.obj(id)?;
    Ok(match &object.kind {
        Kind::Asset(asset) => asset.fields.as_ref().and_then(|f| f.bool("m_IsReadable")).unwrap_or(false),
        _ => false,
    })
}

fn require_readable(e: &Engine, id: i32) -> R<()> {
    if is_readable(e, id)? { return Ok(()); }
    Err(crysirror_dotnet::clr::Error::Managed {
        type_name: "UnityEngine.UnityException".into(),
        message: format!("Texture '{}' is not readable, the texture memory can not be accessed from scripts.", e.world()?.obj(id)?.name),
        stack_trace: Vec::new(),
    })
}

fn cpu_pixels(e: &Engine, id: i32) -> R<Pixels> {
    require_readable(e, id)?;
    if let Some(p) = e.gfx()?.texture_edits.get(&id) { return Ok(p.clone()); }
    pixels(e, id)?.ok_or_else(|| host("texture has no pixel data"))
}

/// Write a block in Unity (bottom-up) coordinates.
fn write_block(e: &Engine, id: i32, x: i32, y: i32, bw: i32, bh: i32, colors: &[[u8; 4]]) -> R<()> {
    require_readable(e, id)?;
    if !e.gfx()?.texture_edits.contains_key(&id) {
        let data = pixels(e, id)?.ok_or_else(|| host("texture has no pixel storage"))?;
        e.gfx()?.texture_edits.insert(id, data);
    }
    let mut g = e.gfx()?;
    let p = g.texture_edits.get_mut(&id).ok_or_else(|| host("texture edit storage"))?;
    let (w, h) = (p.width as i32, p.height as i32);
    for j in 0..bh {
        for i in 0..bw {
            let (tx, ty) = (x + i, y + j);
            if tx < 0 || ty < 0 || tx >= w || ty >= h {
                continue;
            }
            let Some(c) = colors.get((j * bw + i) as usize) else { continue };
            let at = (((h - 1 - ty) * w + tx) * 4) as usize;
            std::sync::Arc::make_mut(&mut p.rgba)[at..at + 4].copy_from_slice(c);
        }
    }
    Ok(())
}

fn read_block(e: &Engine, id: i32, x: i32, y: i32, bw: i32, bh: i32) -> R<Vec<[u8; 4]>> {
    let p = cpu_pixels(e, id)?;
    let (w, h) = (p.width as i32, p.height as i32);
    let mut out = Vec::with_capacity((bw * bh).max(0) as usize);
    if w == 0 || h == 0 {
        out.resize((bw * bh).max(0) as usize, [0; 4]);
        return Ok(out);
    }
    for j in 0..bh {
        for i in 0..bw {
            let (tx, ty) = ((x + i).clamp(0, w - 1), (y + j).clamp(0, h - 1));
            let at = (((h - 1 - ty) * w + tx) * 4) as usize;
            out.push([p.rgba[at], p.rgba[at + 1], p.rgba[at + 2], p.rgba[at + 3]]);
        }
    }
    Ok(out)
}

fn color_array(e: &Engine, vm: &mut Runtime, colors: &[[u8; 4]], c32: bool) -> R<Value> {
    let name = if c32 { "UnityEngine.Color32" } else { "UnityEngine.Color" };
    let mut values = Vec::with_capacity(colors.len());
    for c in colors {
        let f: Vec<f32> = c.iter().map(|&b| if c32 { f32::from(b) } else { f32::from(b) / 255.0 }).collect();
        values.push(e.layouts.make(vm, name, &f)?);
    }
    let ty = e.layouts.get(vm, name)?.ty;
    Ok(Value::Object(vm.new_array(ty, values)?))
}

pub(crate) fn create_texture(e: &Engine, vm: &mut Runtime, wrapper: &Value, w: i32, h: i32, format: i32) -> R<i32> {
    let (width,height) = (u32::try_from(w).ok(),u32::try_from(h).ok());
    // Zero sizes are valid: scripts create `new Texture2D(0, 0)` and load
    // an image into it.
    let count = width.zip(height).filter(|(w,h)| *w <= 16384 && *h <= 16384)
        .and_then(|(w,h)| usize::try_from(u64::from(w)*u64::from(h)*4).ok())
        .ok_or_else(|| host(format!("invalid Texture2D dimensions {w}x{h}")))?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(count).map_err(|_| host("Texture2D pixel allocation failed"))?;
    rgba.resize(count,0);
    let mut f = Fields::default();
    f.0.push(("m_IsReadable".into(), managed::Value::Bool(true)));
    f.0.push(("m_Width".into(), managed::Value::Int(i64::from(w))));
    f.0.push(("m_Height".into(), managed::Value::Int(i64::from(h))));
    f.0.push(("m_TextureFormat".into(), managed::Value::Int(i64::from(format))));
    let id = new_asset(e, vm, wrapper.as_object()?, CLASS_TEXTURE_2D, "", f)?;
    let mut g = e.gfx()?;
    let revision = g.revision();
    g.textures.insert(id, Pixels { width: w as u32, height: h as u32, rgba: rgba.into(), revision });
    Ok(id)
}

/// A built-in solid texture (white/black), created once.
fn solid_texture(e: &Engine, vm: &mut Runtime, white: bool) -> R<Value> {
    let existing = { let g = e.gfx()?; if white { g.white } else { g.black } };
    if let Some(id) = existing {
        return e.world()?.wrapper(id);
    }
    let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
    let obj = vm.new_object(&ty)?;
    let id = create_texture(e, vm, &Value::Object(obj), 4, 4, 4)?;
    {
        let mut g = e.gfx()?;
        if let Some(p) = g.textures.get_mut(&id) {
            let c = if white { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
            for px in std::sync::Arc::make_mut(&mut p.rgba).chunks_mut(4) {
                px.copy_from_slice(&c);
            }
        }
        if white { g.white = Some(id) } else { g.black = Some(id) }
    }
    e.world()?.obj_mut(id)?.name = if white { "UnityWhite".into() } else { "UnityBlack".into() };
    e.world()?.wrapper(id)
}

pub(crate) struct SpriteInfo {
    pub rect: [f32; 4],
    pub texture_rect: [f32; 4],
    pub texture_offset: Vec2,
    pub border: Vec4,
    pub pivot: Vec2,
    pub ppu: f32,
    pub texture: Option<i32>,
    pub packed: bool,
}

pub(crate) fn sprite(e: &Engine, vm: &mut Runtime, id: i32) -> R<SpriteInfo> {
    let (f, file) = asset_fields(e, id)?;
    let fl = |path: &str, d: &[f32]| props::floats(props::field(&f, path), d.len()).unwrap_or_else(|| d.to_vec());
    let rect = fl("m_Rect", &[0.0, 0.0, 0.0, 0.0]);
    let tex_rect = fl("m_RD.textureRect", &rect);
    let off = fl("m_RD.textureRectOffset", &[0.0, 0.0]);
    let border = fl("m_Border", &[0.0; 4]);
    let pivot = fl("m_Pivot", &[0.5, 0.5]);
    let ppu = props::floats(props::field(&f, "m_PixelsToUnits"), 1).map_or(100.0, |v| v[0]);
    let texture = match props::field(&f, "m_RD.texture") {
        Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => Some(p.path_id as i32),
        Some(managed::Value::PPtr(p)) => match file {
            Some(file) => {
                let v = loader::load_pptr(e, vm, file, *p)?;
                e.world()?.try_id(&v)
            }
            None => None,
        },
        _ => None,
    };
    let settings = props::field(&f, "m_RD.settingsRaw").and_then(|v| match v {
        managed::Value::Int(i) => Some(*i),
        _ => None,
    });
    Ok(SpriteInfo {
        rect: [rect[0], rect[1], rect[2], rect[3]],
        texture_rect: [tex_rect[0], tex_rect[1], tex_rect[2], tex_rect[3]],
        texture_offset: Vec2::new(off[0], off[1]),
        border: Vec4::new(border[0], border[1], border[2], border[3]),
        pivot: Vec2::new(pivot[0], pivot[1]),
        ppu,
        texture,
        packed: settings.is_some_and(|s| s & 1 != 0),
    })
}

fn sprite_uv(e: &Engine, s: &SpriteInfo, inner: bool) -> R<Vec4> {
    let (w, h) = match s.texture {
        Some(t) => texture_size(e, t)?,
        None => (1, 1),
    };
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let r = s.texture_rect;
    let mut uv = Vec4::new(r[0] / w, r[1] / h, (r[0] + r[2]) / w, (r[1] + r[3]) / h);
    if inner {
        let pad_l = s.texture_offset.x;
        let pad_b = s.texture_offset.y;
        uv += Vec4::new((s.border.x - pad_l).max(0.0) / w, (s.border.y - pad_b).max(0.0) / h, -(s.border.z).max(0.0) / w, -(s.border.w).max(0.0) / h);
    }
    Ok(uv)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    volume::install(vm, e);
    volume::install_array(vm, e);
    volume::install_cube(vm, e);
    textures::install(vm, e);
    const MA: &str = "UnityEngine.Material";
    let create = |e: &Engine, vm: &mut Runtime, this: &Value, source: Option<MaterialData>, shader: Option<i32>| -> R<Option<Value>> {
        let name = match shader {
            Some(s) => shader_name(e, s)?,
            None => String::new(),
        };
        let id = new_asset(e, vm, this.as_object()?, CLASS_MATERIAL, &name, Fields::default())?;
        let mut m = source.unwrap_or_default();
        if shader.is_some() {
            m.shader = shader;
        }
        e.gfx()?.materials.insert(id, m.into());
        Ok(None)
    };
    on(vm, e, MA, &["Internal_CreateWithShader", "CreateWithShader"], 2, true, move |e, vm, a| {
        let shader = e.world()?.try_id(&a[1]);
        create(e, vm, &a[0], None, shader)
    });
    on(vm, e, MA, &["Internal_CreateWithMaterial", "CreateWithMaterial"], 2, true, move |e, vm, a| {
        let src = e.world()?.id(&a[1])?;
        let m = material(e, vm, src)?;
        let name = e.world()?.obj(src)?.name.clone();
        create(e, vm, &a[0], Some((*m).clone()), m.shader)?;
        let id = e.world()?.id(&a[0])?;
        e.world()?.obj_mut(id)?.name = name;
        Ok(None)
    });
    on(vm, e, MA, &["Internal_CreateWithString", "CreateWithString"], 2, true, move |e, vm, a| create(e, vm, &a[0], None, None));
    on(vm, e, MA, &["Internal_CreateWithString", "CreateWithString"], 1, true, move |e, vm, a| create(e, vm, &a[0], None, None));
    on(vm, e, MA, &["get_shader"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = material(e, vm, id)?.shader;
        Ok(Some(e.world()?.wrapper_opt(s)))
    });
    on(vm, e, MA, &["set_shader"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = e.world()?.try_id(&a[1]);
        update_material(e, vm, id, |m| m.shader = s)?;
        Ok(None)
    });
    on(vm, e, MA, &["get_renderQueue"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let q = material(e, vm, id)?.render_queue;
        Ok(Some(Value::I32(if q < 0 { 3000 } else { q })))
    });
    on(vm, e, MA, &["set_renderQueue"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let q = a[1].as_i32()?;
        update_material(e, vm, id, |m| m.render_queue = q)?;
        Ok(None)
    });
    let pname = |e: &Engine, v: &Value| -> R<String> { Ok(e.gfx()?.property_name(v.as_i32()?)) };
    on(vm, e, MA, &["HasProperty"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = match &a[1] {
            Value::I32(_) => pname(e, &a[1])?,
            v => text(vm, v)?,
        };
        let m = material(e, vm, id)?;
        Ok(boolean(m.floats.contains_key(&n) || m.colors.contains_key(&n) || m.textures.contains_key(&n) || m.matrices.contains_key(&n)))
    });
    on(vm, e, MA, &["GetFloatImpl", "GetIntImpl"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let v = material(e, vm, id)?.floats.get(&n).copied().unwrap_or(0.0);
        Ok(Some(Value::F32(v)))
    });
    on(vm, e, MA, &["SetFloatImpl", "SetIntImpl"], 2, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let v = match &a[2] {
            Value::I32(i) => *i as f32,
            v => f32_arg(v)?,
        };
        update_material(e, vm, id, |m| {
            m.floats.insert(n, v);
        })?;
        Ok(None)
    });
    let get_color = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value, vector: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let c = material(e, vm, id)?.colors.get(&n).copied().unwrap_or(if vector { Vec4::ZERO } else { Vec4::ZERO });
        if vector { e.layouts.put_vec4(vm, out, c)? } else { e.layouts.put_color(vm, out, c.to_array())? }
        Ok(None)
    };
    let set_color = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value, vector: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let c = if vector { e.layouts.vec4(vm, v)? } else { Vec4::from(e.layouts.color(vm, v)?) };
        update_material(e, vm, id, |m| {
            m.colors.insert(n, c);
        })?;
        Ok(None)
    };
    on(vm, e, MA, &["GetColorImpl_Injected"], 2, false, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["INTERNAL_CALL_GetColorImpl"], 3, true, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["GetVectorImpl_Injected"], 2, false, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, MA, &["INTERNAL_CALL_GetVectorImpl"], 3, true, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, MA, &["SetColorImpl_Injected"], 2, false, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["INTERNAL_CALL_SetColorImpl"], 3, true, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["SetVectorImpl_Injected"], 2, false, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, MA, &["INTERNAL_CALL_SetVectorImpl"], 3, true, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], true));
    let set_matrix = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let m4 = e.layouts.mat4(vm, v)?;
        update_material(e, vm, id, |m| {
            m.matrices.insert(n, m4);
        })?;
        Ok(None)
    };
    on(vm, e, MA, &["SetMatrixImpl_Injected"], 2, false, move |e, vm, a| set_matrix(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["INTERNAL_CALL_SetMatrixImpl"], 3, true, move |e, vm, a| set_matrix(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["GetTextureImpl"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let t = material(e, vm, id)?.textures.get(&n).and_then(|t| t.texture);
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    on(vm, e, MA, &["SetTextureImpl", "SetRenderTextureImpl"], 2, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        update_material(e, vm, id, |m| {
            m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO }).texture = t;
        })?;
        Ok(None)
    });
    on(vm, e, MA, &["SetRenderTextureImpl"], 3, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        update_material(e, vm, id, |m| {
            m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO }).texture = t;
        })?;
        Ok(None)
    });
    let scale_offset = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let t = material(e, vm, id)?.textures.get(&n).cloned().unwrap_or(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO });
        e.layouts.put_vec4(vm, out, Vec4::new(t.scale.x, t.scale.y, t.offset.x, t.offset.y))?;
        Ok(None)
    };
    on(vm, e, MA, &["GetTextureScaleAndOffsetImpl_Injected"], 2, false, move |e, vm, a| scale_offset(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["INTERNAL_CALL_GetTextureScaleAndOffsetImpl"], 3, true, move |e, vm, a| scale_offset(e, vm, &a[0], &a[1], &a[2]));
    for (names, scale) in [(&["SetTextureScaleImpl_Injected"][..], true), (&["SetTextureOffsetImpl_Injected"], false)] {
        on(vm, e, MA, names, 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let n = pname(e, &a[1])?;
            let v = e.layouts.vec2(vm, &a[2])?;
            update_material(e, vm, id, |m| {
                let t = m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO });
                if scale { t.scale = v } else { t.offset = v }
            })?;
            Ok(None)
        });
    }
    for (names, scale) in [(&["INTERNAL_CALL_SetTextureScaleImpl"][..], true), (&["INTERNAL_CALL_SetTextureOffsetImpl"], false)] {
        on(vm, e, MA, names, 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let n = pname(e, &a[1])?;
            let v = e.layouts.vec2(vm, &a[2])?;
            update_material(e, vm, id, |m| {
                let t = m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO });
                if scale { t.scale = v } else { t.offset = v }
            })?;
            Ok(None)
        });
    }
    for (name, enable) in [("EnableKeyword", true), ("DisableKeyword", false)] {
        on(vm, e, MA, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let k = text(vm, &a[1])?;
            update_material(e, vm, id, |m| {
                m.keywords.retain(|x| *x != k);
                if enable {
                    m.keywords.push(k);
                }
            })?;
            Ok(None)
        });
    }
    on(vm, e, MA, &["IsKeywordEnabled"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let k = text(vm, &a[1])?;
        Ok(boolean(material(e, vm, id)?.keywords.contains(&k)))
    });
    on(vm, e, MA, &["get_shaderKeywords", "GetShaderKeywords"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let k = material(e, vm, id)?.keywords.clone();
        Ok(Some(crate::player_bindings::string_array(vm, k.into_iter())?))
    });
    on(vm, e, MA, &["set_shaderKeywords", "SetShaderKeywords"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut ks = Vec::new();
        for v in crate::native::serial::array_items(vm, &a[1])? {
            if !v.is_null() {
                ks.push(text(vm, &v)?);
            }
        }
        update_material(e, vm, id, |m| m.keywords = ks)?;
        Ok(None)
    });
    on(vm, e, MA, &["CopyPropertiesFromMaterial"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let src = e.world()?.id(&a[1])?;
        let m = material(e, vm, src)?;
        update_material(e, vm, id, |d| {
            let shader = d.shader;
            *d = (*m).clone();
            d.shader = shader;
        })?;
        Ok(None)
    });
    on(vm, e, MA, &["get_passCount"], 0, false, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, MA, &["SetPass"], 1, false, |_, _, _| Ok(boolean(true)));
    on(vm, e, MA, &["get_enableInstancing", "get_doubleSidedGI"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, MA, &["set_enableInstancing", "set_doubleSidedGI", "set_globalIlluminationFlags"], 1, false, |_, _, _| Ok(None));
    on(vm, e, MA, &["GetTagImpl", "GetTag"], 3, false, |_, _, a| Ok(Some(a[3].clone())));
    on(vm, e, MA, &["GetFirstPropertyNameIdByAttribute"], 1, false, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, MA, &["SetBufferImpl"], 2, false, |_, _, _| Ok(None));

    const SH: &str = "UnityEngine.Shader";
    on(vm, e, SH, &["Find"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let s = find_shader(e, vm, &name)?;
        if s.is_none() {
            e.warn(format!("Shader.Find(\"{name}\") found no shader"));
        }
        Ok(Some(e.world()?.wrapper_opt(s)))
    });
    on(vm, e, SH, &["PropertyToID"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(Some(Value::I32(e.gfx()?.property_id(&name))))
    });
    on(vm, e, SH, &["get_isSupported"], 0, false, |_, _, _| Ok(boolean(true)));
    on(vm, e, SH, &["get_renderQueue"], 0, false, |_, _, _| Ok(Some(Value::I32(2000))));
    on(vm, e, SH, &["get_maximumLOD", "get_globalMaximumLOD"], 0, false, |_, _, _| Ok(Some(Value::I32(i32::MAX))));
    on(vm, e, SH, &["set_maximumLOD"], 1, false, |_, _, _| Ok(None));
    on(vm, e, SH, &["set_globalMaximumLOD", "set_maximumLOD"], 1, true, |_, _, _| Ok(None));
    on(vm, e, SH, &["EnableKeyword"], 1, true, |e, vm, a| {
        let k = text(vm, &a[0])?;
        let mut g = e.gfx()?;
        if !g.global_keywords.contains(&k) {
            g.global_keywords.push(k);
        }
        Ok(None)
    });
    on(vm, e, SH, &["DisableKeyword"], 1, true, |e, vm, a| {
        let k = text(vm, &a[0])?;
        e.gfx()?.global_keywords.retain(|x| *x != k);
        Ok(None)
    });
    on(vm, e, SH, &["IsKeywordEnabled"], 1, true, |e, vm, a| {
        let k = text(vm, &a[0])?;
        Ok(boolean(e.gfx()?.global_keywords.contains(&k)))
    });
    on(vm, e, SH, &["SetGlobalFloatImpl", "SetGlobalIntImpl"], 2, true, |e, _, a| {
        let mut g = e.gfx()?;
        let n = g.property_name(a[0].as_i32()?);
        let v = match &a[1] {
            Value::I32(i) => *i as f32,
            v => f32_arg(v)?,
        };
        g.global_floats.insert(n, v);
        Ok(None)
    });
    let set_global_vec = |e: &Engine, vm: &mut Runtime, name: &Value, v: &Value, color: bool| -> R<Option<Value>> {
        let c = if color { Vec4::from(e.layouts.color(vm, v)?) } else { e.layouts.vec4(vm, v)? };
        let mut g = e.gfx()?;
        let n = g.property_name(name.as_i32()?);
        g.global_vectors.insert(n, c);
        Ok(None)
    };
    on(vm, e, SH, &["SetGlobalVectorImpl_Injected", "INTERNAL_CALL_SetGlobalVectorImpl"], 2, true, move |e, vm, a| set_global_vec(e, vm, &a[0], &a[1], false));
    on(vm, e, SH, &["SetGlobalColorImpl_Injected", "INTERNAL_CALL_SetGlobalColorImpl"], 2, true, move |e, vm, a| set_global_vec(e, vm, &a[0], &a[1], true));
    on(vm, e, SH, &["SetGlobalMatrixImpl_Injected", "INTERNAL_CALL_SetGlobalMatrixImpl", "SetGlobalBufferImpl"], 2, true, |_, _, _| Ok(None));
    on(vm, e, SH, &["SetGlobalTextureImpl", "SetGlobalRenderTextureImpl"], 2, true, |e, _, a| {
        let t = e.world()?.try_id(&a[1]);
        let mut g = e.gfx()?;
        let n = g.property_name(a[0].as_i32()?);
        if let Some(t) = t {
            g.global_textures.insert(n, t);
        }
        Ok(None)
    });
    on(vm, e, SH, &["SetGlobalRenderTextureImpl"], 3, true, |_, _, _| Ok(None));
    on(vm, e, SH, &["GetGlobalFloatImpl", "GetGlobalIntImpl"], 1, true, |e, _, a| {
        let g = e.gfx()?;
        Ok(Some(Value::F32(g.global_floats.get(&g.property_name(a[0].as_i32()?)).copied().unwrap_or(0.0))))
    });
    on(vm, e, SH, &["WarmupAllShaders"], 0, true, |_, _, _| Ok(None));

    const TX: &str = "UnityEngine.Texture";
    table(vm, e, TX, &[
        ("filterMode", "m_TextureSettings.m_FilterMode", P::Int(1)),
        ("anisoLevel", "m_TextureSettings.m_Aniso", P::Int(1)),
        ("wrapMode", "m_TextureSettings.m_WrapU", P::Int(0)),
        ("wrapModeU", "m_TextureSettings.m_WrapU", P::Int(0)),
        ("wrapModeV", "m_TextureSettings.m_WrapV", P::Int(0)),
        ("wrapModeW", "m_TextureSettings.m_WrapW", P::Int(0)),
        ("mipMapBias", "m_TextureSettings.m_MipBias", P::Float(0.0)),
    ]);
    on(vm, e, TX, &["Internal_GetWidth"], 1, true, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.0))) });
    on(vm, e, TX, &["Internal_GetHeight"], 1, true, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.1))) });
    on(vm, e, TX, &["GetDataWidth", "get_width"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.0))) });
    on(vm, e, TX, &["GetDataHeight", "get_height"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.1))) });
    let dimension = |e: &Engine, _: &mut Runtime, a: &[Value]| {
        let w = e.world()?;
        let obj = w.obj(w.id(&a[0])?)?;
        let dimension = match obj.class {
            volume::CLASS => 3, // Tex3D
            89 => 4,           // Cube
            187 => 5,          // Tex2DArray
            188 => 6,          // CubeArray
            _ => 2,
        };
        Ok(Some(Value::I32(dimension)))
    };
    on(vm, e, TX, &["Internal_GetDimension"], 1, true, dimension);
    on(vm, e, TX, &["GetDimension", "get_dimension"], 0, false, dimension);
    for owner in [TX, "UnityEngine.Texture2D"] {
        on(vm, e, owner, &["get_isReadable", "IsReadable"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(boolean(is_readable(e, id)?))
        });
    }
    on(vm, e, TX, &["get_mipmapCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(asset_fields(e, id)?.0.int("m_MipCount").unwrap_or(1).max(1) as i32)))
    });
    on(vm, e, TX, &["get_updateCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["IncrementUpdateCount"], 0, false, |_, _, _| Ok(None));
    on(vm, e, TX, &["INTERNAL_get_texelSize", "get_texelSize_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = texture_size(e, id)?;
        e.layouts.put_vec2(vm, &a[1], Vec2::new(1.0 / w.max(1) as f32, 1.0 / h.max(1) as f32))?;
        Ok(None)
    });
    on(vm, e, TX, &["GetNativeTexturePtr"], 0, false, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, TX, &["GetNativeTextureID"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["get_masterTextureLimit", "get_anisotropicFiltering"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["set_masterTextureLimit", "set_anisotropicFiltering"], 1, true, |_, _, _| Ok(None));
    on(vm, e, TX, &["SetGlobalAnisotropicFilteringLimits"], 2, true, |_, _, _| Ok(None));

    const T2: &str = "UnityEngine.Texture2D";
    on(vm, e, T2, &["Internal_Create"], 7, true, |e, vm, a| {
        create_texture(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?)?;
        Ok(None)
    });
    // 2018+: Internal_CreateImpl(mono, w, h, mipCount, format, flags, nativeTex).
    on(vm, e, T2, &["Internal_CreateImpl"], 7, true, |e, vm, a| {
        create_texture(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, super::graphics_format::texture_id(a[4].as_i32()?)?)?;
        Ok(boolean(true))
    });
    on(vm, e, T2, &["Internal_CreateImpl"], 6, true, |e, vm, a| {
        create_texture(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, super::graphics_format::texture_id(a[3].as_i32()?)?)?;
        Ok(boolean(true))
    });
    on(vm, e, T2, &["get_whiteTexture"], 0, true, |e, vm, _| solid_texture(e, vm, true).map(Some));
    on(vm, e, T2, &["get_blackTexture"], 0, true, |e, vm, _| solid_texture(e, vm, false).map(Some));
    on(vm, e, T2, &["get_format"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(asset_fields(e, id)?.0.int("m_TextureFormat").unwrap_or(4) as i32)))
    });
    on(vm, e, T2, &["get_mipmapCount"], 0, false, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, T2, &["Apply", "ApplyImpl"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        {
            let mut g = e.gfx()?;
            if let Some(mut pending) = g.texture_edits.remove(&id) {
                pending.revision = g.revision();
                g.textures.insert(id, pending);
            }
        }
        if bool_arg(&a[2])? {
            props::update_fields(e, id, |f| props::set_field(f, "m_IsReadable", managed::Value::Bool(false)))?;
        }
        Ok(None)
    });
    on(vm, e, T2, &["SetPixels", "SetPixelsImpl"], 6, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let colors = colors_in(e, vm, &a[5])?;
        write_block(e, id, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, &colors)?;
        Ok(None)
    });
    on(vm, e, T2, &["SetPixelsImpl"], 7, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let colors = colors_in(e, vm, &a[5])?;
        write_block(e, id, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, &colors)?;
        Ok(None)
    });
    on(vm, e, T2, &["SetAllPixels32"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = texture_size(e, id)?;
        let colors = colors_in(e, vm, &a[1])?;
        write_block(e, id, 0, 0, w, h, &colors)?;
        Ok(None)
    });
    on(vm, e, T2, &["SetBlockOfPixels32"], 6, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let colors = colors_in(e, vm, &a[5])?;
        write_block(e, id, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, &colors)?;
        Ok(None)
    });
    let set_pixel = |e: &Engine, vm: &mut Runtime, this: &Value, x: &Value, y: &Value, c: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let c = e.layouts.color(vm, c)?;
        let px = c.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8);
        write_block(e, id, x.as_i32()?, y.as_i32()?, 1, 1, &[px])?;
        Ok(None)
    };
    on(vm, e, T2, &["SetPixelImpl_Injected"], 4, false, move |e, vm, a| set_pixel(e, vm, &a[0], &a[2], &a[3], &a[4]));
    on(vm, e, T2, &["INTERNAL_CALL_SetPixel"], 4, true, move |e, vm, a| set_pixel(e, vm, &a[0], &a[1], &a[2], &a[3]));
    let get_pixel = |e: &Engine, vm: &mut Runtime, this: &Value, x: i32, y: i32, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let c = read_block(e, id, x, y, 1, 1)?[0];
        e.layouts.put_color(vm, out, c.map(|b| f32::from(b) / 255.0))?;
        Ok(None)
    };
    on(vm, e, T2, &["GetPixelImpl_Injected"], 4, false, move |e, vm, a| get_pixel(e, vm, &a[0], a[2].as_i32()?, a[3].as_i32()?, &a[4]));
    on(vm, e, T2, &["INTERNAL_CALL_GetPixel"], 4, true, move |e, vm, a| get_pixel(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, &a[3]));
    let bilinear = |e: &Engine, vm: &mut Runtime, this: &Value, u: &Value, v: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let (w, h) = texture_size(e, id)?;
        let x = (f32_arg(u)? * w as f32).floor() as i32;
        let y = (f32_arg(v)? * h as f32).floor() as i32;
        let c = read_block(e, id, x, y, 1, 1)?[0];
        e.layouts.put_color(vm, out, c.map(|b| f32::from(b) / 255.0))?;
        Ok(None)
    };
    on(vm, e, T2, &["GetPixelBilinearImpl_Injected"], 4, false, move |e, vm, a| bilinear(e, vm, &a[0], &a[2], &a[3], &a[4]));
    on(vm, e, T2, &["INTERNAL_CALL_GetPixelBilinear"], 4, true, move |e, vm, a| bilinear(e, vm, &a[0], &a[1], &a[2], &a[3]));
    on(vm, e, T2, &["GetPixels"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let c = read_block(e, id, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?)?;
        color_array(e, vm, &c, false).map(Some)
    });
    on(vm, e, T2, &["GetPixels32"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = texture_size(e, id)?;
        let c = read_block(e, id, 0, 0, w, h)?;
        color_array(e, vm, &c, true).map(Some)
    });
    on(vm, e, T2, &["Resize", "ResizeImpl", "Internal_ResizeWH", "ResizeWithFormatImpl"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = (a[1].as_i32()?.max(1), a[2].as_i32()?.max(1));
        require_readable(e, id)?;
        let mut g = e.gfx()?;
        let revision = g.revision();
        g.texture_edits.remove(&id);
        g.textures.insert(id, Pixels { width: w as u32, height: h as u32, rgba: vec![0; (w * h * 4) as usize].into(), revision });
        drop(g);
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_Width", managed::Value::Int(i64::from(w)));
            props::set_field(f, "m_Height", managed::Value::Int(i64::from(h)));
        })?;
        Ok(boolean(true))
    });
    for arity in [3, 4] {
        on(vm, e, T2, &["Resize", "ResizeWithFormatImpl"], arity, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            require_readable(e, id)?;
            let (w, h) = (a[1].as_i32()?.max(1), a[2].as_i32()?.max(1));
            let mut g = e.gfx()?;
            let revision = g.revision();
            g.texture_edits.remove(&id);
            g.textures.insert(id, Pixels { width: w as u32, height: h as u32, rgba: vec![0; (w * h * 4) as usize].into(), revision });
            drop(g);
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_Width", managed::Value::Int(i64::from(w)));
                props::set_field(f, "m_Height", managed::Value::Int(i64::from(h)));
            })?;
            Ok(boolean(true))
        });
    }
    on(vm, e, T2, &["LoadRawTextureData_ImplArray", "LoadRawTextureDataImplArray"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        let bytes: Vec<u8> = crate::native::serial::array_items(vm, &a[1])?.iter().map(|v| v.as_i32().unwrap_or(0) as u8).collect();
        load_raw(e, id, bytes)
    });
    // From native memory (NativeArray and Marshal allocations).
    on(vm, e, T2, &["LoadRawTextureDataImpl", "LoadRawTextureData_ImplPointer"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        let (address, size) = (a[1].as_native_int()? as usize, a[2].as_i32()?.max(0) as usize);
        let bytes = vm.read_native(address, size)?;
        load_raw(e, id, bytes)
    });
    fn load_raw(e: &Engine, id: i32, bytes: Vec<u8>) -> R<Option<Value>> {
        let mut f = asset_fields(e, id)?.0;
        f.0.retain(|(n, _)| n != "image data" && n != "m_StreamData");
        f.0.push(("image data".into(), managed::Value::Bytes(bytes)));
        props::update_fields(e, id, |d| *d = f)?;
        e.gfx()?.texture_edits.remove(&id);
        e.gfx()?.textures.remove(&id);
        let _ = pixels(e, id)?;
        Ok(boolean(true))
    }
    on(vm, e, T2, &["Compress", "INTERNAL_CALL_Compress"], 1, false, |_, _, _| Ok(None));
    // ReadPixels copies from the active RenderTexture (Unity coordinates,
    // origin bottom-left) into the CPU copy; Apply uploads it.
    fn read_pixels(e: &Engine, vm: &mut Runtime, this: &Value, rect: &Value, dx: &Value, dy: &Value) -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let r = e.layouts.rect(vm, rect)?;
        let (dx, dy) = (dx.as_i32()?, dy.as_i32()?);
        let source = e.gfx()?.active_render_texture;
        // Without an active RenderTexture: the latest presented frame.
        let src = match source {
            Some(source) => {
                let Some(src) = e.gfx()?.textures.get(&source).cloned() else { return Ok(None) };
                src
            }
            None => {
                let mut c = e.captures.lock().map_err(|_| host("capture lock"))?;
                let Some((size, rgba)) = c.frame() else {
                    if c.first_miss() {
                        e.warn("Texture2D.ReadPixels from the back buffer: no frame has been presented yet; the texture is unchanged");
                    }
                    return Ok(None);
                };
                Pixels { width: size[0], height: size[1], rgba: std::sync::Arc::new(rgba.to_vec()), revision: 0 }
            }
        };
        let (sw, sh) = (src.width as i32, src.height as i32);
        let (x0, y0, bw, bh) = (r[0].round() as i32, r[1].round() as i32, r[2].round() as i32, r[3].round() as i32);
        let mut colors = Vec::with_capacity((bw.max(0) * bh.max(0)) as usize);
        for j in 0..bh {
            for i in 0..bw {
                let (sx, sy) = (x0 + i, y0 + j);
                colors.push(if sx < 0 || sy < 0 || sx >= sw || sy >= sh {
                    [0, 0, 0, 0]
                } else {
                    let at = (((sh - 1 - sy) * sw + sx) * 4) as usize;
                    [src.rgba[at], src.rgba[at + 1], src.rgba[at + 2], src.rgba[at + 3]]
                });
            }
        }
        write_block(e, id, dx, dy, bw, bh, &colors)?;
        Ok(None)
    }
    on(vm, e, T2, &["ReadPixels", "ReadPixelsImpl_Injected"], 4, false, |e, vm, a| read_pixels(e, vm, &a[0], &a[1], &a[2], &a[3]));
    on(vm, e, T2, &["INTERNAL_CALL_ReadPixels"], 5, true, |e, vm, a| read_pixels(e, vm, &a[0], &a[1], &a[2], &a[3]));

    const IC: &str = "UnityEngine.ImageConversion";
    for arity in [2, 3] {
        on(vm, e, IC, &["LoadImage"], arity, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let bytes: Vec<u8> = crate::native::serial::array_items(vm, &a[1])?.iter().map(|v| v.as_i32().unwrap_or(0) as u8).collect();
            let Ok(img) = crysirror_image::decode_standard(&bytes) else { return Ok(boolean(false)) };
            let readable = !a.get(2).map(bool_arg).transpose()?.unwrap_or(false);
            let mut g = e.gfx()?;
            let revision = g.revision();
            g.texture_edits.remove(&id);
            g.textures.insert(id, Pixels { width: img.width, height: img.height, rgba: std::sync::Arc::new(img.rgba), revision });
            drop(g);
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_IsReadable", managed::Value::Bool(readable));
                props::set_field(f, "m_Width", managed::Value::Int(i64::from(img.width)));
                props::set_field(f, "m_Height", managed::Value::Int(i64::from(img.height)));
            })?;
            Ok(boolean(true))
        });
    }
    on(vm, e, IC, &["EncodeToPNG"], 1, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let p = cpu_pixels(e, id)?;
        let png = crysirror_image::encode_png(&crysirror_image::ImageSurface { width: p.width, height: p.height, rgba: std::sync::Arc::unwrap_or_clone(p.rgba) }).map_err(anyhow_err)?;
        Ok(Some(Value::Object(vm.new_byte_array(png)?)))
    });

    const SP: &str = "UnityEngine.Sprite";
    let rect_out = |e: &Engine, vm: &mut Runtime, this: &Value, out: &Value, which: u8| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_rect(vm, out, if which == 0 { s.rect } else { s.texture_rect })?;
        Ok(None)
    };
    on(vm, e, SP, &["INTERNAL_get_rect", "get_rect_Injected"], 1, false, move |e, vm, a| rect_out(e, vm, &a[0], &a[1], 0));
    on(vm, e, SP, &["INTERNAL_get_textureRect", "get_textureRect_Injected", "GetTextureRect_Injected"], 1, false, move |e, vm, a| rect_out(e, vm, &a[0], &a[1], 1));
    on(vm, e, SP, &["INTERNAL_get_border", "get_border_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec4(vm, &a[1], s.border)?;
        Ok(None)
    });
    let pivot = |e: &Engine, vm: &mut Runtime, sprite_v: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(sprite_v)?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec2(vm, out, Vec2::new(s.pivot.x * s.rect[2], s.pivot.y * s.rect[3]))?;
        Ok(None)
    };
    on(vm, e, SP, &["get_pivot_Injected"], 1, false, move |e, vm, a| pivot(e, vm, &a[0], &a[1]));
    on(vm, e, SP, &["Internal_GetPivot"], 2, true, move |e, vm, a| pivot(e, vm, &a[0], &a[1]));
    let offset = |e: &Engine, vm: &mut Runtime, sprite_v: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(sprite_v)?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec2(vm, out, s.texture_offset)?;
        Ok(None)
    };
    on(vm, e, SP, &["get_textureRectOffset_Injected", "GetTextureRectOffset_Injected"], 1, false, move |e, vm, a| offset(e, vm, &a[0], &a[1]));
    on(vm, e, SP, &["Internal_GetTextureRectOffset"], 2, true, move |e, vm, a| offset(e, vm, &a[0], &a[1]));
    on(vm, e, SP, &["get_pixelsPerUnit"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(sprite(e, vm, id)?.ppu)))
    });
    on(vm, e, SP, &["get_texture", "GetTexture"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let t = sprite(e, vm, id)?.texture;
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    on(vm, e, SP, &["get_associatedAlphaSplitTexture"], 0, false, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, SP, &["get_packed", "IsPacked"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(sprite(e, vm, id)?.packed))
    });
    on(vm, e, SP, &["GetPacked"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(i32::from(sprite(e, vm, id)?.packed))))
    });
    on(vm, e, SP, &["get_spriteAtlasTextureScale"], 0, false, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, SP, &["Internal_GetPhysicsShapePointCount"], 1, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SP, &["GetPhysicsShapeImpl"], 3, true, |_, vm, a| {
        if let Value::Object(l) = &a[2] {
            vm.list_assign(*l, Vec::new())?;
        }
        Ok(None)
    });
    on(vm, e, SP, &["OverridePhysicsShape"], 3, true, |_, _, _| Ok(None));
    on(vm, e, SP, &["OverridePhysicsShapeCount"], 2, true, |_, _, _| Ok(None));
    on(vm, e, SP, &["get_packingMode", "get_packingRotation", "GetPackingMode", "GetPackingRotation"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SP, &["INTERNAL_get_bounds", "get_bounds_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        let size = glam::Vec3::new(s.rect[2] / s.ppu, s.rect[3] / s.ppu, 0.2);
        let center = glam::Vec3::new((0.5 - s.pivot.x) * size.x, (0.5 - s.pivot.y) * size.y, 0.0);
        let layout = e.layouts.get(vm, "UnityEngine.Bounds")?;
        let mut b = crysirror_dotnet::clr::value::StructValue::new(layout.ty.clone());
        let c = e.layouts.new_vec3(vm, center)?;
        let x = e.layouts.new_vec3(vm, size * 0.5)?;
        for (f, v) in layout.fields.iter().zip([c, x]) {
            b.fields.insert(f.clone(), v);
        }
        crate::native::math::put(vm, &a[1], Value::Struct(Box::new(b)))?;
        Ok(None)
    });
    let quad = |e: &Engine, vm: &mut Runtime, this: &Value, what: u8| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let s = sprite(e, vm, id)?;
        if what == 2 {
            let ty = vm.builtin("System.UInt16");
            let v = [0, 1, 2, 2, 3, 0].into_iter().map(Value::I32).collect();
            return Ok(Some(Value::Object(vm.new_array(ty, v)?)));
        }
        let pts: Vec<Vec2> = if what == 0 {
            let (w, h) = (s.rect[2] / s.ppu, s.rect[3] / s.ppu);
            let o = Vec2::new(-s.pivot.x * w, -s.pivot.y * h);
            vec![o, o + Vec2::new(0.0, h), o + Vec2::new(w, h), o + Vec2::new(w, 0.0)]
        } else {
            let uv = sprite_uv(e, &s, false)?;
            vec![Vec2::new(uv.x, uv.y), Vec2::new(uv.x, uv.w), Vec2::new(uv.z, uv.w), Vec2::new(uv.z, uv.y)]
        };
        let mut values = Vec::new();
        for p in pts {
            values.push(e.layouts.new_vec2(vm, p)?);
        }
        let ty = e.layouts.get(vm, "UnityEngine.Vector2")?.ty;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    };
    on(vm, e, SP, &["get_vertices", "GetVertices"], 0, false, move |e, vm, a| quad(e, vm, &a[0], 0));
    on(vm, e, SP, &["get_uv", "GetUV"], 0, false, move |e, vm, a| quad(e, vm, &a[0], 1));
    on(vm, e, SP, &["get_triangles", "GetTriangles"], 0, false, move |e, vm, a| quad(e, vm, &a[0], 2));
    on(vm, e, SP, &["GetPhysicsShapeCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    let create_sprite = |e: &Engine, vm: &mut Runtime, texture: &Value, rect: &Value, pivot: &Value, ppu: f32, border: Option<&Value>| -> R<Option<Value>> {
        let tex = e.world()?.try_id(texture);
        let r = e.layouts.rect(vm, rect)?;
        let p = e.layouts.vec2(vm, pivot)?;
        let b = match border {
            Some(v) => e.layouts.vec4(vm, v)?.to_array().to_vec(),
            None => vec![0.0; 4],
        };
        let mut f = Fields::default();
        f.0.push(("m_Rect".into(), managed::Value::Floats(r.to_vec())));
        f.0.push(("m_Pivot".into(), managed::Value::Floats(vec![p.x, p.y])));
        f.0.push(("m_Border".into(), managed::Value::Floats(b)));
        f.0.push(("m_PixelsToUnits".into(), managed::Value::Float(f64::from(ppu))));
        let mut rd = Fields::default();
        rd.0.push(("textureRect".into(), managed::Value::Floats(r.to_vec())));
        rd.0.push(("textureRectOffset".into(), managed::Value::Floats(vec![0.0, 0.0])));
        rd.0.push((
            "texture".into(),
            managed::Value::PPtr(crate::PPtr { file_id: props::INSTANCE_FILE, path_id: tex.map_or(0, i64::from) }),
        ));
        f.0.push(("m_RD".into(), managed::Value::Struct(rd)));
        let ty = e.managed_type(vm, "UnityEngine.Sprite")?;
        let obj = vm.new_object(&ty)?;
        let id = new_asset(e, vm, obj, CLASS_SPRITE, "", f)?;
        let _ = id;
        Ok(Some(Value::Object(obj)))
    };
    // 2017.4: INTERNAL_CALL_Create(texture, ref rect, ref pivot, ppu, extrude, meshType, ref border, generateFallbackPhysicsShape)
    on(vm, e, SP, &["INTERNAL_CALL_Create"], 8, true, move |e, vm, a| create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, Some(&a[6])));
    on(vm, e, SP, &["CreateSprite_Injected"], 8, true, move |e, vm, a| create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, Some(&a[6])));
    on(vm, e, SP, &["CreateSprite_Injected", "CreateSpriteWithoutTextureScripting_Injected"], 7, true, move |e, vm, a| create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, None));
    on(vm, e, SP, &["CreateSpriteWithoutTextureScripting_Injected"], 4, true, move |e, vm, a| create_sprite(e, vm, &a[3], &a[0], &a[1], f32_arg(&a[2])?, None));

    const DU: &str = "UnityEngine.Sprites.DataUtility";
    // 2017: static DataUtility calls; 2018+: Sprite instance calls.
    for (owner, names, which) in [
        (DU, &["INTERNAL_CALL_GetInnerUV", "GetInnerUV_Injected"][..], 0u8),
        (DU, &["INTERNAL_CALL_GetOuterUV", "GetOuterUV_Injected"], 1),
        (DU, &["INTERNAL_CALL_GetPadding", "GetPadding_Injected"], 2),
        (SP, &["GetInnerUVs_Injected"], 0),
        (SP, &["GetOuterUVs_Injected"], 1),
        (SP, &["GetPadding_Injected"], 2),
    ] {
        on(vm, e, owner, names, if owner == DU { 2 } else { 1 }, owner == DU, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let s = sprite(e, vm, id)?;
            let v = match which {
                0 => sprite_uv(e, &s, true)?,
                1 => sprite_uv(e, &s, false)?,
                _ => Vec4::new(
                    s.texture_offset.x,
                    s.texture_offset.y,
                    s.rect[2] - s.texture_rect[2] - s.texture_offset.x,
                    s.rect[3] - s.texture_rect[3] - s.texture_offset.y,
                ),
            };
            e.layouts.put_vec4(vm, &a[1], v)?;
            Ok(None)
        });
    }
    on(vm, e, DU, &["Internal_GetMinSize", "GetMinSize_Injected"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec2(vm, &a[1], Vec2::new(s.border.x + s.border.z, s.border.y + s.border.w))?;
        Ok(None)
    });

    const TA: &str = "UnityEngine.TextAsset";
    let script_bytes = |e: &Engine, this: &Value| -> R<Vec<u8>> {
        let id = e.world()?.id(this)?;
        let (f, _) = asset_fields(e, id)?;
        Ok(match f.get("m_Script") {
            Some(managed::Value::String(s)) => s.as_bytes().to_vec(),
            Some(managed::Value::Bytes(b)) => b.clone(),
            _ => Vec::new(),
        })
    };
    on(vm, e, TA, &["get_bytes", "GetPreviewBytes"], 0, false, move |e, vm, a| {
        let b = script_bytes(e, &a[0])?;
        let ty = vm.builtin("System.Byte");
        let values = b.into_iter().map(|x| Value::I32(i32::from(x))).collect();
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, TA, &["get_text"], 0, false, move |e, vm, a| {
        let b = script_bytes(e, &a[0])?;
        let b = b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&b);
        e.string(vm, &String::from_utf8_lossy(b))
    });
    on(vm, e, TA, &["get_dataSize"], 0, false, move |e, _, a| Ok(Some(Value::I64(script_bytes(e, &a[0])?.len() as i64))));
    on(vm, e, TA, &["Internal_CreateInstance"], 2, true, |e, vm, a| {
        let t = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let mut f = Fields::default();
        f.0.push(("m_Script".into(), managed::Value::String(t)));
        new_asset(e, vm, a[0].as_object()?, 49, "", f)?;
        Ok(None)
    });
    // Presentation-only operations of off-screen rendering paths.
    const GR: &str = "UnityEngine.Graphics";
    for (name, arity) in [
        ("Blit", 2), ("Blit", 3), ("Blit2", 2), ("Blit3", 3), ("Blit4_Injected", 4), ("Blit5_Injected", 4),
        ("INTERNAL_CALL_Blit", 2), ("INTERNAL_CALL_Internal_BlitMaterial", 5), ("Internal_BlitMaterial5", 5), ("Internal_BlitMaterial6", 6),
        ("Internal_BlitMultiTap", 4), ("Internal_BlitMultiTap4", 4), ("Internal_BlitMultiTap5", 5), ("ClearRandomWriteTargets", 0),
        ("Internal_SetNullRT", 0), ("ExecuteCommandBuffer", 1),
    ] {
        on(vm, e, GR, &[name], arity, true, |_, _, _| Ok(None));
    }
    const RT: &str = "UnityEngine.RenderTexture";
    on(vm, e, RT, &["get_active", "GetActive"], 0, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, RT, &["set_active", "SetActive"], 1, true, |_, _, _| Ok(None));
    let _ = (bool_arg, ObjectData::String(Vec::new()));
    // Registered last: refines the fixed pass/tag/global answers above.
    introspection::install(vm, e);
}
