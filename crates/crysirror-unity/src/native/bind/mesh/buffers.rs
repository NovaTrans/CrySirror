// SPDX-License-Identifier: MPL-2.0
//! The advanced Mesh API (2019): vertex-attribute layouts, raw vertex and
//! index buffer writes, sub-mesh descriptors, non-allocating index reads and
//! NativeArray channel/index/bone-weight uploads.
//!
//! Meshes keep decoded channels; a script-defined layout (SetVertexBufferParams)
//! says how raw stream bytes decode into them. Attributes of a stream are
//! packed in descriptor order. Without a script layout the reported layout
//! is the decoded channels as Float32 (blend indices as UInt32) in stream 0.
//! Optimize* keep the data order, which is a valid result of those calls.
use super::*;
use crate::native::gfx::{MeshSkin, SubMesh};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Attr {
    /// VertexAttribute: Position 0, Normal 1, Tangent 2, Color 3,
    /// TexCoord0-7 4..=11, BlendWeight 12, BlendIndices 13.
    attr: i32,
    /// VertexAttributeFormat: Float32 0, Float16 1, UNorm8 2, SNorm8 3,
    /// UNorm16 4, SNorm16 5, UInt8 6, SInt8 7, UInt16 8, SInt16 9, UInt32 10,
    /// SInt32 11.
    format: i32,
    dim: i32,
    pub(super) stream: i32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Descriptor {
    bounds: (Vec3, Vec3),
    index_start: i32,
    index_count: i32,
    topology: i32,
    base_vertex: i32,
    first_vertex: i32,
    vertex_count: i32,
}

impl Descriptor {
    fn recalculate(&mut self, positions: &[Vec3], indices: &[u32]) {
        let mut first = i64::MAX;
        let mut last = i64::MIN;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for &index in indices {
            let vertex = i64::from(index) + i64::from(self.base_vertex);
            first = first.min(vertex);
            last = last.max(vertex);
            if let Some(position) = usize::try_from(vertex).ok().and_then(|i| positions.get(i)) {
                min = min.min(*position);
                max = max.max(*position);
            }
        }
        self.first_vertex = if indices.is_empty() { 0 } else { first as i32 };
        self.vertex_count = if indices.is_empty() { 0 } else { (last - first + 1) as i32 };
        self.bounds = if min.x <= max.x {
            ((min + max) * 0.5, (max - min) * 0.5)
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        };
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Buffers {
    layout: Vec<Attr>,
    indices: Vec<u32>,
    descriptors: HashMap<i32, Descriptor>,
}

pub(super) fn repack_existing(e:&Engine,id:i32) -> R<()> {
    if !e.gfx()?.mesh_buffers.get(&id).is_some_and(|b| !b.indices.is_empty()) {
        return Ok(());
    }
    let mesh=mesh(e,id)?;
    let mut gfx=e.gfx()?;
    let b=gfx.mesh_buffers.get_mut(&id).ok_or_else(||host("missing mesh buffers"))?;
    b.indices.clear();
    b.descriptors.clear();
    for (i,sub) in mesh.submeshes.iter().enumerate() {
        let start=b.indices.len() as i32;
        b.indices.extend_from_slice(&sub.indices);
        let mut d = Descriptor {
            index_start: start,
            index_count: sub.indices.len() as i32,
            topology: sub.topology,
            base_vertex: sub.base_vertex as i32,
            ..Descriptor::default()
        };
        d.recalculate(&mesh.positions, &sub.indices);
        b.descriptors.insert(i as i32, d);
    }
    Ok(())
}

pub(super) fn truncate_descriptors(e: &Engine, id: i32, count: usize) -> R<()> {
    if let Some(b) = e.gfx()?.mesh_buffers.get_mut(&id) {
        b.descriptors.retain(|index, _| (*index as usize) < count);
    }
    Ok(())
}

pub(super) fn retain_vertex_layout(e: &Engine, id: i32) -> R<()> {
    let attrs = layout(e, id)?;
    if !attrs.is_empty() {
        e.gfx()?.mesh_buffers.entry(id).or_default().layout = attrs;
    }
    Ok(())
}

pub(super) fn clear_indices(e: &Engine, id: i32) -> R<()> {
    if let Some(b) = e.gfx()?.mesh_buffers.get_mut(&id) {
        b.indices = Vec::new();
        b.descriptors.clear();
    }
    Ok(())
}

fn format_size(format: i32) -> R<usize> {
    Ok(match format {
        0 | 10 | 11 => 4,
        1 | 4 | 5 | 8 | 9 => 2,
        2 | 3 | 6 | 7 => 1,
        _ => return Err(host(format!("invalid VertexAttributeFormat {format}"))),
    })
}

fn read_component(b: &[u8], format: i32) -> f32 {
    match format {
        0 => f32::from_le_bytes(b[..4].try_into().unwrap()),
        1 => half::f16::from_le_bytes([b[0], b[1]]).to_f32(),
        2 => f32::from(b[0]) / 255.0,
        3 => (f32::from(b[0] as i8) / 127.0).max(-1.0),
        4 => f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0,
        5 => (f32::from(i16::from_le_bytes([b[0], b[1]])) / 32767.0).max(-1.0),
        6 => f32::from(b[0]),
        7 => f32::from(b[0] as i8),
        8 => f32::from(u16::from_le_bytes([b[0], b[1]])),
        9 => f32::from(i16::from_le_bytes([b[0], b[1]])),
        10 => u32::from_le_bytes(b[..4].try_into().unwrap()) as f32,
        _ => i32::from_le_bytes(b[..4].try_into().unwrap()) as f32,
    }
}

fn stride(layout: &[Attr], stream: i32) -> R<usize> {
    layout.iter().filter(|a| a.stream == stream).map(|a| Ok(format_size(a.format)? * a.dim as usize)).sum()
}

/// The layout a mesh reports when no script layout is set.
fn default_layout(m: &MeshData) -> Vec<Attr> {
    let mut out = Vec::new();
    if !m.positions.is_empty() {
        out.push(Attr { attr: 0, format: 0, dim: 3, stream: 0 });
    }
    if !m.normals.is_empty() { out.push(Attr { attr: 1, format: 0, dim: 3, stream: 0 }); }
    if !m.tangents.is_empty() { out.push(Attr { attr: 2, format: 0, dim: 4, stream: 0 }); }
    if !m.colors.is_empty() { out.push(Attr { attr: 3, format: 0, dim: 4, stream: 0 }); }
    for (i, uv) in m.uv.iter().enumerate() {
        if !uv.is_empty() { out.push(Attr { attr: 4 + i as i32, format: 0, dim: 2, stream: 0 }); }
    }
    if m.skin.as_ref().is_some_and(|s| !s.weights.is_empty()) {
        out.push(Attr { attr: 12, format: 0, dim: 4, stream: 0 });
        out.push(Attr { attr: 13, format: 10, dim: 4, stream: 0 });
    }
    out
}

pub(super) fn layout(e: &Engine, id: i32) -> R<Vec<Attr>> {
    if let Some(b) = e.gfx()?.mesh_buffers.get(&id).filter(|b| !b.layout.is_empty()) {
        return Ok(b.layout.clone());
    }
    let m = mesh(e, id)?;
    Ok(default_layout(&m))
}

/// Decode `count` vertices of `stream` from `bytes` into channels at `first`.
fn decode_stream(m: &mut MeshData, layout: &[Attr], stream: i32, bytes: &[u8], first: usize, count: usize) -> R<()> {
    let s = stride(layout, stream)?;
    if s == 0 {
        return Err(host(format!("mesh vertex stream {stream} has no attributes")));
    }
    if bytes.len() < count * s {
        return Err(host("mesh vertex data is shorter than the requested vertices"));
    }
    let n = m.positions.len();
    if first + count > n {
        return Err(host(format!("mesh vertex range {first}+{count} exceeds the vertex count {n}")));
    }
    let mut offset = 0;
    for a in layout.iter().filter(|a| a.stream == stream) {
        let size = format_size(a.format)?;
        for v in 0..count {
            let at = v * s + offset;
            let c: Vec<f32> = (0..a.dim as usize).map(|k| read_component(&bytes[at + k * size..], a.format)).collect();
            let get = |k: usize, d: f32| c.get(k).copied().unwrap_or(d);
            let i = first + v;
            match a.attr {
                0 => m.positions[i] = Vec3::new(get(0, 0.0), get(1, 0.0), get(2, 0.0)),
                1 => { m.normals.resize(n, Vec3::ZERO); m.normals[i] = Vec3::new(get(0, 0.0), get(1, 0.0), get(2, 0.0)) }
                2 => { m.tangents.resize(n, Vec4::ZERO); m.tangents[i] = Vec4::new(get(0, 0.0), get(1, 0.0), get(2, 0.0), get(3, 1.0)) }
                3 => { m.colors.resize(n, [1.0; 4]); m.colors[i] = [get(0, 0.0), get(1, 0.0), get(2, 0.0), get(3, 1.0)] }
                4..=11 => { let set = &mut m.uv[(a.attr - 4) as usize]; set.resize(n, Vec4::ZERO); set[i] = Vec4::new(get(0, 0.0), get(1, 0.0), get(2, 0.0), get(3, 0.0)) }
                12 | 13 => {
                    let skin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
                    skin.weights.resize(n, [0.0; 4]);
                    skin.joints.resize(n, [0; 4]);
                    for k in 0..(a.dim as usize).min(4) {
                        if a.attr == 12 { skin.weights[i][k] = c[k] } else { skin.joints[i][k] = c[k] as u16 }
                    }
                }
                other => return Err(host(format!("invalid VertexAttribute {other}"))),
            }
        }
        offset += size * a.dim as usize;
    }
    Ok(())
}

fn data_bytes(vm: &mut Runtime, data: &Value, start: i32, count: i32, elem: i32) -> R<Vec<u8>> {
    let bytes = crate::native::bind::material::array_bytes(vm, data)?;
    let (start, len) = (start.max(0) as usize * elem.max(0) as usize, count.max(0) as usize * elem.max(0) as usize);
    bytes.get(start..start + len).map(<[u8]>::to_vec).ok_or_else(|| host("mesh data range exceeds the source array"))
}

fn native_bytes(vm: &mut Runtime, ptr: &Value, start: i32, count: i32, elem: i32) -> R<Vec<u8>> {
    let base = match ptr { Value::NativeInt(p) => *p as usize, v => v.as_i32()? as usize };
    let offset = start.max(0) as usize * elem.max(0) as usize;
    Ok(vm.read_native(base + offset, count.max(0) as usize * elem.max(0) as usize)?)
}

fn indices_from(bytes: &[u8], elem: usize) -> Vec<u32> {
    if elem == 2 {
        bytes.chunks_exact(2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))).collect()
    } else {
        bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
    }
}

fn set_vertex_data(e: &Engine, id: i32, stream: i32, bytes: &[u8], first: i32, count: i32) -> R<()> {
    let layout = layout(e, id)?;
    let mut result = Ok(());
    update(e, id, |m| result = decode_stream(m, &layout, stream, bytes, first.max(0) as usize, count.max(0) as usize))?;
    result
}

fn set_index_data(e: &Engine, id: i32, values: Vec<u32>, first: i32) -> R<()> {
    let first = usize::try_from(first).map_err(|_|host("negative index buffer offset"))?;
    let end = first.checked_add(values.len()).ok_or_else(||host("index range overflow"))?;
    let ranges = {
        let mut gfx = e.gfx()?;
        let buffer = gfx.mesh_buffers.get_mut(&id).ok_or_else(||host("mesh has no allocated index buffer"))?;
        buffer.indices.get_mut(first..end).ok_or_else(||host("mesh index upload exceeds the buffer"))?.copy_from_slice(&values);
        buffer.descriptors.iter().map(|(&i,d)| (i as usize, d.index_start as usize)).collect::<Vec<_>>()
    };
    update(e,id,|m| {
        for (i,start) in ranges {
            let Some(sub)=m.submeshes.get_mut(i) else {continue};
            let a=first.max(start);
            let b=end.min(start + sub.indices.len());
            if a<b {sub.indices[a-start..b-start].copy_from_slice(&values[a-first..b-first]);}
        }
    })
}

/// A submesh's indices, optionally with its base vertex applied.
fn submesh_indices(e: &Engine, id: i32, submesh: i32, base: bool) -> R<Vec<u32>> {
    let m = mesh(e, id)?;
    let s = usize::try_from(submesh).ok().and_then(|i| m.submeshes.get(i)).ok_or_else(|| host(format!("submesh index {submesh} out of range")))?;
    Ok(s.indices.iter().map(|i| if base { i + s.base_vertex } else { *i }).collect())
}

fn fill_ints(vm: &mut Runtime, target: &Value, values: &[u32], u16_out: bool) -> R<()> {
    let element = vm.builtin(if u16_out { "System.UInt16" } else { "System.Int32" });
    let items: Vec<Value> = values.iter().map(|&v| Value::I32(if u16_out { (v & 0xffff) as i32 } else { v as i32 })).collect();
    match target {
        // 2018 `out T[]`: a new array.
        Value::ByRef(_) => {
            let array = Value::Object(vm.new_array(element, items)?);
            crate::native::math::put(vm, target, array)
        }
        // A caller array sized by the managed wrapper.
        Value::Object(array) => {
            let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get_mut(*array)? else {
                return Err(host("mesh index output is not an array"));
            };
            let n = items.len().min(elements.len());
            elements.write_range(0, &items[..n])?;
            Ok(())
        }
        _ => Err(host("mesh index output")),
    }
}

fn descriptor_value(e: &Engine, vm: &mut Runtime, d: Descriptor) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.Rendering.SubMeshDescriptor")?;
    let Value::Struct(mut s) = vm.default_value(&ty)? else { return Err(host("SubMeshDescriptor layout")) };
    let names: Vec<(crysirror_dotnet::clr::value::FieldHandle, String)> = s.fields.iter().map(|(f, _)| (f.clone(), vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default())).collect();
    for (f, name) in names {
        let v = match name.as_str() {
            "<bounds>k__BackingField" | "bounds" => {
                super::bounds_value(e, vm, d.bounds.0, d.bounds.1)?
            }
            n if n.contains("topology") => Value::I32(d.topology),
            n if n.contains("indexStart") => Value::I32(d.index_start),
            n if n.contains("indexCount") => Value::I32(d.index_count),
            n if n.contains("baseVertex") => Value::I32(d.base_vertex),
            n if n.contains("firstVertex") => Value::I32(d.first_vertex),
            n if n.contains("vertexCount") => Value::I32(d.vertex_count),
            _ => continue,
        };
        s.fields.insert(f, v);
    }
    Ok(Value::Struct(s))
}

fn descriptor_from(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Descriptor> {
    let v = crate::native::math::deref(vm, v)?;
    let Value::Struct(s) = v else { return Err(host("SubMeshDescriptor argument")) };
    let mut d = Descriptor::default();
    for (f, value) in s.fields.iter() {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if name == "<bounds>k__BackingField" || name == "bounds" {
            d.bounds = super::read_bounds(e, vm, value)?;
            continue;
        }
        let Value::I32(x) = value else { continue };
        match name.as_str() {
            n if n.contains("topology") => d.topology = *x,
            n if n.contains("indexStart") => d.index_start = *x,
            n if n.contains("indexCount") => d.index_count = *x,
            n if n.contains("baseVertex") => d.base_vertex = *x,
            n if n.contains("firstVertex") => d.first_vertex = *x,
            n if n.contains("vertexCount") => d.vertex_count = *x,
            _ => {}
        }
    }
    Ok(d)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const M: &str = "UnityEngine.Mesh";
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    on(vm, e, M, &["FromInstanceID"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.objects.get(&id).filter(|o| o.class == 43).map(|_| id))))
    });
    on(vm, e, M, &["MarkModified"], 0, false, |e, _, a| { let id = me(e, a)?; update(e, id, |_| {})?; Ok(None) });
    on(vm, e, M, &["OptimizeImpl", "OptimizeIndexBuffersImpl", "OptimizeReorderVertexBufferImpl"], 0, false, |_, _, _| Ok(None));
    // No native graphics buffers are exposed.
    on(vm, e, M, &["GetNativeIndexBufferPtr"], 0, false, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, M, &["GetNativeVertexBufferPtr"], 1, false, |_, _, _| Ok(Some(Value::NativeInt(0))));

    // ---- Layout ----
    on(vm, e, M, &["SetVertexBufferParams"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let count = a[1].as_i32()?.max(0) as usize;
        let items = if a[2].is_null() { Vec::new() } else { vm.array_values(&a[2])? };
        let mut attrs = Vec::with_capacity(items.len());
        for item in &items {
            let f = e.layouts.read(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", item)?;
            attrs.push(Attr { attr: f[0] as i32, format: f[1] as i32, dim: f[2] as i32, stream: f[3] as i32 });
        }
        for a in &attrs {
            format_size(a.format)?;
            if !(1..=4).contains(&a.dim) {
                return Err(host(format!("vertex attribute dimension {} out of range", a.dim)));
            }
        }
        e.gfx()?.mesh_buffers.entry(id).or_default().layout = attrs.clone();
        update(e, id, |m| {
            m.positions.resize(count, Vec3::ZERO);
            let has = |x: i32| attrs.iter().any(|a| a.attr == x);
            if has(1) { m.normals.resize(count, Vec3::ZERO) } else { m.normals.clear() }
            if has(2) { m.tangents.resize(count, Vec4::ZERO) } else { m.tangents.clear() }
            if has(3) { m.colors.resize(count, [1.0; 4]) } else { m.colors.clear() }
            for (i, uv) in m.uv.iter_mut().enumerate() {
                if has(4 + i as i32) { uv.resize(count, Vec4::ZERO) } else { uv.clear() }
            }
            if has(12) || has(13) {
                let skin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
                skin.weights.resize(count, [0.0; 4]);
                skin.joints.resize(count, [0; 4]);
            }
        })?;
        Ok(None)
    });
    let descriptors = |e: &Engine, vm: &mut Runtime, id: i32| -> R<Vec<Value>> {
        layout(e, id)?.iter().map(|a| e.layouts.make(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", &[a.attr as f32, a.format as f32, a.dim as f32, a.stream as f32])).collect()
    };
    on(vm, e, M, &["GetVertexAttributesAlloc"], 0, false, move |e, vm, a| {
        let id = me(e, a)?;
        let values = descriptors(e, vm, id)?;
        let ty = e.managed_type(vm, "UnityEngine.Rendering.VertexAttributeDescriptor")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, M, &["GetVertexAttributesArray"], 1, false, move |e, vm, a| {
        let id = me(e, a)?;
        let values = descriptors(e, vm, id)?;
        let n = values.len() as i32;
        if let Value::Object(array) = &a[1] {
            let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get_mut(*array)? else { return Err(host("descriptor array")) };
            let k = values.len().min(elements.len());
            elements.write_range(0, &values[..k])?;
        }
        Ok(Some(Value::I32(n)))
    });
    on(vm, e, M, &["GetVertexAttributesList"], 1, false, move |e, vm, a| {
        let id = me(e, a)?;
        let values = descriptors(e, vm, id)?;
        let n = values.len() as i32;
        if let Value::Object(l) = &a[1] {
            vm.list_assign(*l, values)?;
        }
        Ok(Some(Value::I32(n)))
    });
    on(vm, e, M, &["GetVertexAttribute_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let l = layout(e, id)?;
        let at = l.get(a[1].as_i32()? as usize).ok_or_else(|| host("vertex attribute index out of range"))?;
        let v = e.layouts.make(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", &[at.attr as f32, at.format as f32, at.dim as f32, at.stream as f32])?;
        crate::native::math::put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, M, &["GetVertexAttributeDimension"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let want = a[1].as_i32()?;
        Ok(Some(Value::I32(layout(e, id)?.iter().find(|x| x.attr == want).map_or(0, |x| x.dim))))
    });
    on(vm, e, M, &["GetVertexAttributeFormat"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let want = a[1].as_i32()?;
        Ok(Some(Value::I32(layout(e, id)?.iter().find(|x| x.attr == want).map_or(0, |x| x.format))))
    });

    // ---- Raw vertex and index data ----
    on(vm, e, M, &["InternalSetVertexBufferDataFromArray"], 7, false, |e, vm, a| {
        let id = me(e, a)?;
        let bytes = data_bytes(vm, &a[2], a[3].as_i32()?, a[5].as_i32()?, a[6].as_i32()?)?;
        set_vertex_data(e, id, a[1].as_i32()?, &bytes, a[4].as_i32()?, a[5].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, M, &["InternalSetVertexBufferData"], 7, false, |e, vm, a| {
        let id = me(e, a)?;
        let bytes = native_bytes(vm, &a[2], a[3].as_i32()?, a[5].as_i32()?, a[6].as_i32()?)?;
        set_vertex_data(e, id, a[1].as_i32()?, &bytes, a[4].as_i32()?, a[5].as_i32()?)?;
        Ok(None)
    });
    // IndexFormat: UInt16 0, UInt32 1.
    on(vm, e, M, &["SetIndexBufferParams"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let count = usize::try_from(a[1].as_i32()?).map_err(|_|host("negative mesh index count"))?;
        let format = a[2].as_i32()?;
        if !matches!(format,0|1) || vm.resource_limits().max_native_allocation_bytes.is_some_and(|limit| count > limit / 4) {
            return Err(host("mesh index buffer format or size out of range"));
        }
        let mut indices = Vec::new();
        indices.try_reserve_exact(count).map_err(|_|host("mesh index allocation failed"))?;
        indices.resize(count,0);
        update(e,id,|m| {
            m.index_format = format;
            m.index_starts.clear();
            m.submeshes.clear();
            m.submeshes.push(SubMesh::default());
        })?;
        let mut gfx=e.gfx()?;
        let b=gfx.mesh_buffers.entry(id).or_default();
        b.indices=indices;
        b.descriptors.clear();
        Ok(None)
    });
    on(vm, e, M, &["InternalSetIndexBufferDataFromArray"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let elem = a[5].as_i32()?;
        let bytes = data_bytes(vm, &a[1], a[2].as_i32()?, a[4].as_i32()?, elem)?;
        set_index_data(e, id, indices_from(&bytes, elem as usize), a[3].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, M, &["InternalSetIndexBufferData"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let elem = a[5].as_i32()?;
        let bytes = native_bytes(vm, &a[1], a[2].as_i32()?, a[4].as_i32()?, elem)?;
        set_index_data(e, id, indices_from(&bytes, elem as usize), a[3].as_i32()?)?;
        Ok(None)
    });
    // A submesh takes its indices from the index buffer range it names.
    on(vm, e, M, &["SetSubMesh_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let index = a[1].as_i32()?;
        let mut d = descriptor_from(e, vm, &a[2])?;
        let start = usize::try_from(d.index_start).map_err(|_| host("negative submesh index start"))?;
        let count = usize::try_from(d.index_count).map_err(|_| host("negative submesh index count"))?;
        let recalculate = a[3].as_i32()? & 8 == 0; // MeshUpdateFlags.DontRecalculateBounds
        let indices = {
            let gfx = e.gfx()?;
            let b = gfx.mesh_buffers.get(&id).ok_or_else(|| host("SetSubMesh requires SetIndexBufferParams"))?;
            b.indices.get(start..start + count).ok_or_else(|| host("submesh index range exceeds the index buffer"))?.to_vec()
        };
        if index < 0 || index as usize >= mesh(e, id)?.submeshes.len() {
            return Err(host(format!("submesh index {index} out of range")));
        }
        update(e, id, |m| {
            if recalculate {
                d.recalculate(&m.positions, &indices);
            }
            if m.index_starts.len() != m.submeshes.len() {
                m.index_starts = (0..m.submeshes.len()).map(|i| m.index_start(i)).collect();
            }
            m.index_starts[index as usize] = d.index_start as u32;
            m.submeshes[index as usize] = SubMesh { topology: d.topology, indices, base_vertex: d.base_vertex as u32 };
        })?;
        e.gfx()?.mesh_buffers.entry(id).or_default().descriptors.insert(index, d);
        Ok(None)
    });
    on(vm, e, M, &["GetSubMesh_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let index = a[1].as_i32()?;
        let m = mesh(e, id)?;
        let s = m.submeshes.get(index as usize).ok_or_else(|| host(format!("submesh index {index} out of range")))?;
        let stored = e.gfx()?.mesh_buffers.get(&id).and_then(|b| b.descriptors.get(&index).copied());
        let start = m.index_start(index as usize);
        let d = stored.unwrap_or_else(|| {
            let mut d = Descriptor {
                index_start: start as i32,
                index_count: s.indices.len() as i32,
                topology: s.topology,
                base_vertex: s.base_vertex as i32,
                ..Descriptor::default()
            };
            d.recalculate(&m.positions, &s.indices);
            d
        });
        let v = descriptor_value(e, vm, d)?;
        crate::native::math::put(vm, &a[2], v)?;
        Ok(None)
    });
    for (names, u16_out) in [(&["GetIndicesNonAllocImpl", "GetTrianglesNonAllocImpl"][..], false), (&["GetIndicesNonAllocImpl16", "GetTrianglesNonAllocImpl16"], true)] {
        on(vm, e, M, names, 3, false, move |e, vm, a| {
            let id = me(e, a)?;
            let values = submesh_indices(e, id, a[2].as_i32()?, bool_arg(&a[3])?)?;
            fill_ints(vm, &a[1], &values, u16_out)?;
            Ok(None)
        });
    }

    // ---- NativeArray uploads ----
    on(vm, e, M, &["SetNativeArrayForChannelImpl"], 7, false, |e, vm, a| {
        let id = me(e, a)?;
        let (attr, format, dim) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?);
        let elem = format_size(format)? as i32 * dim;
        let (start, count) = (a[6].as_i32()?, a[7].as_i32()?);
        let bytes = native_bytes(vm, &a[4], start, count, elem)?;
        let layout = [Attr { attr, format, dim, stream: 0 }];
        let mut result = Ok(());
        update(e, id, |m| {
            if attr == 0 {
                m.positions.resize(count.max(0) as usize, Vec3::ZERO);
            }
            result = decode_stream(m, &layout, 0, &bytes, 0, count.max(0) as usize);
        })?;
        result?;
        Ok(None)
    });
    on(vm, e, M, &["SetIndicesNativeArrayImpl"], 8, false, |e, vm, a| {
        let id = me(e, a)?;
        let (submesh, topology, u16_format) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()? == 0);
        let elem = if u16_format { 2 } else { 4 };
        let bytes = native_bytes(vm, &a[4], a[5].as_i32()?, a[6].as_i32()?, elem)?;
        let indices = indices_from(&bytes, elem as usize);
        let base = a[8].as_i32()?.max(0) as u32;
        let recalc = bool_arg(&a[7])?;
        let mut result = Ok(());
        update(e, id, |m| {
            match m.submeshes.get_mut(submesh as usize) {
                Some(s) => { *s = SubMesh { topology, indices, base_vertex: base }; m.index_starts.clear(); },
                None => result = Err(host(format!("submesh index {submesh} out of range"))),
            }
            if recalc {
                m.recalculate_bounds();
            }
        })?;
        result?;
        repack_existing(e,id)?;
        Ok(None)
    });
    // InternalSetBoneWeights: a byte count per vertex and BoneWeight1
    // records (float weight, int index); the four largest are kept.
    on(vm, e, M, &["InternalSetBoneWeights"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let counts = native_bytes(vm, &a[1], 0, a[2].as_i32()?, 1)?;
        let weights = native_bytes(vm, &a[3], 0, a[4].as_i32()?, 8)?;
        let mut joints = Vec::with_capacity(counts.len());
        let mut w4 = Vec::with_capacity(counts.len());
        let mut at = 0usize;
        for &n in &counts {
            let mut list: Vec<(f32, u16)> = (0..n as usize)
                .filter_map(|k| weights.get((at + k) * 8..(at + k) * 8 + 8))
                .map(|b| (f32::from_le_bytes(b[..4].try_into().unwrap()), i32::from_le_bytes(b[4..].try_into().unwrap()) as u16))
                .collect();
            at += n as usize;
            list.sort_by(|x, y| y.0.total_cmp(&x.0));
            let mut j = [0u16; 4];
            let mut w = [0f32; 4];
            for (k, (weight, bone)) in list.into_iter().take(4).enumerate() {
                j[k] = bone;
                w[k] = weight;
            }
            joints.push(j);
            w4.push(w);
        }
        update(e, id, |m| {
            let skin: &mut MeshSkin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
            skin.joints = joints;
            skin.weights = w4;
        })?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_stream_decodes_into_channels() {
        let mut m = MeshData { positions: vec![Vec3::ZERO; 2], ..Default::default() };
        let layout = [Attr { attr: 0, format: 0, dim: 3, stream: 0 }, Attr { attr: 3, format: 2, dim: 4, stream: 0 }, Attr { attr: 4, format: 1, dim: 2, stream: 0 }];
        let mut bytes = Vec::new();
        for v in 0..2 {
            for c in [1.0f32 + v as f32, 2.0, 3.0] {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
            bytes.extend_from_slice(&[255, 0, 51, 255]);
            for c in [0.5f32, 0.25] {
                bytes.extend_from_slice(&half::f16::from_f32(c).to_le_bytes());
            }
        }
        decode_stream(&mut m, &layout, 0, &bytes, 0, 2).unwrap();
        assert_eq!(m.positions[1], Vec3::new(2.0, 2.0, 3.0));
        assert!((m.colors[0][2] - 0.2).abs() < 1e-6);
        assert_eq!(m.uv[0][1].truncate().truncate(), glam::Vec2::new(0.5, 0.25));
        assert!(decode_stream(&mut m, &layout, 0, &bytes, 1, 2).is_err());
    }
}
