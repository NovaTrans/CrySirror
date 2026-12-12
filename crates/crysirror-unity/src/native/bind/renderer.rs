// SPDX-License-Identifier: MPL-2.0
//! Renderer materials (shared and per-renderer instances), property blocks,
//! bounds and lightmap state; MeshFilter meshes (instanced on `mesh`
//! access, as the player does); SkinnedMeshRenderer bones, blend-shape
//! weights and local bounds.
use super::{
    on,
    material::{self, CLASS_MATERIAL},
    mesh::{self, CLASS_MESH},
    props,
    values::NativeValue,
};
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared,
    gfx::{MaterialData, TexEnv},
    host, loader,
    math::{f32_arg, put},
    world::{self, Kind},
};
use crate::PPtr;
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec2, Vec3, Vec4};

fn instance_ref(id: i32) -> managed::Value {
    managed::Value::PPtr(PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(id) })
}

/// Shared material ids of a renderer (`m_Materials`).
pub(crate) fn shared_materials(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Vec<Option<i32>>> {
    let (f, file) = props::component_fields(e, renderer)?;
    let mut out = Vec::new();
    for v in f.array("m_Materials").unwrap_or(&[]).to_vec() {
        let managed::Value::PPtr(p) = v else {
            out.push(None);
            continue;
        };
        let id = if p.file_id == props::INSTANCE_FILE {
            Some(p.path_id as i32)
        } else {
            match file {
                Some(file) => {
                    let w = loader::load_pptr(e, vm, file, p)?;
                    e.world()?.try_id(&w)
                }
                None => None,
            }
        };
        out.push(id);
    }
    Ok(out)
}

/// Assign Unity's built-in `Sprites-Default` material to a newly added
/// `SpriteRenderer` so `renderer.material` / `materials` are non-empty.
pub(crate) fn init_sprite_renderer_material(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<()> {
    if !shared_materials(e, vm, renderer)?.is_empty() {
        return Ok(());
    }
    let existing = {
        let w = e.world()?;
        w.order.iter().copied().find(|&i| {
            w.objects
                .get(&i)
                .is_some_and(|o| o.class == CLASS_MATERIAL && o.name == "Sprites-Default")
        })
    };
    let mat_id = match existing {
        Some(id) => id,
        None => {
            let shader = material::find_shader(e, vm, "Sprites/Default")?;
            let ty = e.managed_type(vm, "UnityEngine.Material")?;
            let obj = vm.new_object(&ty)?;
            let id = material::new_asset(e, vm, obj, CLASS_MATERIAL, "Sprites-Default", Fields::default())?;
            let mut data = MaterialData {
                shader,
                ..MaterialData::default()
            };
            data.colors.insert("_Color".to_owned(), Vec4::ONE);
            e.gfx()?.materials.insert(id, data.into());
            id
        }
    };
    set_shared(e, renderer, &[Some(mat_id)])
}

pub(super) fn set_shared(e: &Engine, renderer: i32, ids: &[Option<i32>]) -> R<()> {
    let values = ids.iter().map(|id| id.map_or(managed::Value::PPtr(PPtr::default()), instance_ref)).collect();
    props::update_fields(e, renderer, |f| props::set_field(f, "m_Materials", managed::Value::Array(values)))?;
    // A replaced shared material ends the renderer's instances.
    let mut g = e.gfx()?;
    g.renderer_instances.remove(&renderer);
    Ok(())
}

/// A copy of material `src` named `<name> (Instance)`.
fn instantiate_material(e: &Engine, vm: &mut Runtime, src: i32) -> R<i32> {
    let data = material::material(e, vm, src)?;
    let name = format!("{} (Instance)", e.world()?.obj(src)?.name);
    let ty = e.managed_type(vm, "UnityEngine.Material")?;
    let obj = vm.new_object(&ty)?;
    let id = material::new_asset(e, vm, obj, CLASS_MATERIAL, &name, Fields::default())?;
    e.gfx()?.materials.insert(id, data);
    Ok(id)
}

/// Per-renderer material instances, created on first `material(s)` access.
fn instanced(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Vec<Option<i32>>> {
    if let Some(v) = e.gfx()?.renderer_instances.get(&renderer) {
        return Ok(v.clone());
    }
    let shared = shared_materials(e, vm, renderer)?;
    let mut out = Vec::with_capacity(shared.len());
    for m in shared {
        out.push(match m {
            Some(m) => Some(instantiate_material(e, vm, m)?),
            None => None,
        });
    }
    set_shared(e, renderer, &out)?;
    e.gfx()?.renderer_instances.insert(renderer, out.clone());
    Ok(out)
}

fn material_array(e: &Engine, vm: &mut Runtime, ids: &[Option<i32>]) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.Material")?;
    let values = {
        let w = e.world()?;
        ids.iter().map(|&id| w.wrapper_opt(id)).collect()
    };
    Ok(Value::Object(vm.new_array(ty, values)?))
}

fn ids_of(e: &Engine, vm: &mut Runtime, array: &Value) -> R<Vec<Option<i32>>> {
    if array.is_null() {
        return Ok(Vec::new());
    }
    let values = vm.array_values(array)?;
    let w = e.world()?;
    Ok(values.iter().map(|v| w.try_id(v)).collect())
}

/// The mesh a renderer draws (MeshFilter on the same GameObject, or the
/// SkinnedMeshRenderer's own mesh).
pub(crate) fn renderer_mesh(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Option<i32>> {
    let (class, go) = {
        let w = e.world()?;
        let o = w.obj(renderer)?;
        (o.class, w.owner(renderer)?)
    };
    if class == CLASS_SKINNED_MESH_RENDERER {
        return props::object_id(e, vm, renderer, "m_Mesh");
    }
    let filter = {
        let w = e.world()?;
        w.go(go)?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == CLASS_MESH_FILTER))
    };
    match filter {
        Some(f) => props::object_id(e, vm, f, "m_Mesh"),
        None => Ok(None),
    }
}

pub(crate) const CLASS_MESH_FILTER: i32 = 33;
pub(crate) const CLASS_SKINNED_MESH_RENDERER: i32 = 137;

pub(crate) fn block_ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        _ => Err(host("MaterialPropertyBlock without native pointer")),
    }
}

pub(crate) fn block(e: &Engine, vm: &mut Runtime, this: &Value) -> R<(isize, MaterialData)> {
    let p = block_ptr(vm, this)?;
    match e.native_get(p)? {
        NativeValue::Block(b) => Ok((p, b)),
        _ => Err(host("MaterialPropertyBlock native value")),
    }
}

fn prop_name(e: &Engine, v: &Value) -> R<String> {
    Ok(e.gfx()?.property_name(v.as_i32()?))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const RE: &str = "UnityEngine.Renderer";
    on(vm, e, RE, &["GetSharedMaterial"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = shared_materials(e, vm, id)?.first().copied().flatten();
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    on(vm, e, RE, &["GetMaterial"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = instanced(e, vm, id)?.first().copied().flatten();
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    on(vm, e, RE, &["GetSharedMaterialArray"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = shared_materials(e, vm, id)?;
        material_array(e, vm, &ids).map(Some)
    });
    on(vm, e, RE, &["GetMaterialArray"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = instanced(e, vm, id)?;
        material_array(e, vm, &ids).map(Some)
    });
    for (name, instance) in [("CopySharedMaterialArray", false), ("CopyMaterialArray", true)] {
        on(vm, e, RE, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let ids = if instance { instanced(e, vm, id)? } else { shared_materials(e, vm, id)? };
            let values = {
                let w = e.world()?;
                ids.iter().map(|&m| w.wrapper_opt(m)).collect()
            };
            vm.list_assign(a[1].as_object()?, values)?;
            Ok(None)
        });
    }
    on(vm, e, RE, &["GetMaterialCount"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(shared_materials(e, vm, id)?.len() as i32)))
    });
    on(vm, e, RE, &["SetMaterial"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = e.world()?.try_id(&a[1]);
        let mut ids = shared_materials(e, vm, id)?;
        if ids.is_empty() {
            ids.push(m);
        } else {
            ids[0] = m;
        }
        set_shared(e, id, &ids)?;
        Ok(None)
    });
    on(vm, e, RE, &["SetMaterialArray", "SetMaterialArrayImpl"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = ids_of(e, vm, &a[1])?;
        set_shared(e, id, &ids)?;
        Ok(None)
    });
    // Property blocks: per renderer and optionally per material index.
    for (names, arity) in [(&["SetPropertyBlock", "Internal_SetPropertyBlock"][..], 1usize), (&["Internal_SetPropertyBlockMaterialIndex"], 2)] {
        on(vm, e, RE, names, arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let index = if arity == 2 { a[2].as_i32()? } else { -1 };
            let data = if a[1].is_null() { None } else { Some(block(e, vm, &a[1])?.1) };
            let mut g = e.gfx()?;
            match data {
                Some(d) => {
                    g.property_blocks.insert((id, index), std::sync::Arc::new(d));
                }
                None => {
                    g.property_blocks.remove(&(id, index));
                }
            }
            Ok(None)
        });
    }
    for (names, arity) in [(&["GetPropertyBlock", "Internal_GetPropertyBlock"][..], 1usize), (&["Internal_GetPropertyBlockMaterialIndex"], 2)] {
        on(vm, e, RE, names, arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let index = if arity == 2 { a[2].as_i32()? } else { -1 };
            let data = e.gfx()?.property_blocks.get(&(id, index)).map(|b| (**b).clone()).unwrap_or_default();
            let p = block_ptr(vm, &a[1])?;
            e.native_set(p, NativeValue::Block(data))?;
            Ok(None)
        });
    }
    on(vm, e, RE, &["HasPropertyBlock"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(i32::from(e.gfx()?.property_blocks.keys().any(|(r, _)| *r == id)))))
    });
    on(vm, e, RE, &["get_bounds_Injected", "INTERNAL_get_bounds"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (center, extent) = world_bounds(e, vm, id)?;
        let b = e.layouts.get(vm, "UnityEngine.Bounds")?;
        let mut s = match vm.default_value(&b.ty)? {
            Value::Struct(s) => *s,
            _ => return Err(host("Bounds layout")),
        };
        let c = e.layouts.new_vec3(vm, center)?;
        let x = e.layouts.new_vec3(vm, extent)?;
        let fields = vm.instance_fields(&b.ty)?;
        for (f, v) in fields.into_iter().zip([c, x]) {
            s.fields.insert(f, v);
        }
        put(vm, &a[1], Value::Struct(Box::new(s)))?;
        Ok(None)
    });
    on(vm, e, RE, &["GetLightmapIndex"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].as_i32()? == 0 { "m_LightmapIndex" } else { "m_LightmapIndexDynamic" };
        Ok(Some(Value::I32(props::get_num(e, id, path, 65535.0)? as i32)))
    });
    on(vm, e, RE, &["SetLightmapIndex"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[2].as_i32()? == 0 { "m_LightmapIndex" } else { "m_LightmapIndexDynamic" };
        let v = a[1].as_i32()?;
        props::update_fields(e, id, |f| props::set_field(f, path, managed::Value::Int(i64::from(v))))?;
        Ok(None)
    });
    on(vm, e, RE, &["GetLightmapST_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].as_i32()? == 0 { "m_LightmapTilingOffset" } else { "m_LightmapTilingOffsetDynamic" };
        let v = props::get_floats(e, id, path, &[1.0, 1.0, 0.0, 0.0])?;
        e.layouts.put_vec4(vm, &a[2], Vec4::new(v[0], v[1], v[2], v[3]))?;
        Ok(None)
    });
    on(vm, e, RE, &["SetLightmapST_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = e.layouts.vec4(vm, &a[1])?;
        let path = if a[2].as_i32()? == 0 { "m_LightmapTilingOffset" } else { "m_LightmapTilingOffsetDynamic" };
        props::update_fields(e, id, |f| props::set_field(f, path, managed::Value::Floats(v.to_array().to_vec())))?;
        Ok(None)
    });
    on(vm, e, RE, &["SetStaticLightmapST_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = e.layouts.vec4(vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_LightmapTilingOffset", managed::Value::Floats(v.to_array().to_vec())))?;
        Ok(None)
    });
    on(vm, e, RE, &["SetStaticBatchInfo"], 2, false, |_, _, _| Ok(None));
    props::table(
        vm,
        e,
        RE,
        &[
            ("sortingLayerID", "m_SortingLayerID", props::P::Int(0)),
            ("sortingOrder", "m_SortingOrder", props::P::Int(0)),
        ],
    );
    on(vm, e, RE, &["get_sortingLayerName"], 0, false, |e, vm, a| {
        let id = props::get_num(e, e.world()?.id(&a[0])?, "m_SortingLayerID", 0.0)? as i32;
        e.string(vm, super::misc_core::id_to_name(e, id))
    });
    on(vm, e, RE, &["set_sortingLayerName"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = if a[1].is_null() {
            String::new()
        } else {
            crate::native::text(vm, &a[1])?
        };
        let layer = super::misc_core::name_to_id(e, &name);
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_SortingLayerID", managed::Value::Int(i64::from(layer)))
        })?;
        Ok(None)
    });
    on(vm, e, RE, &["GetClosestReflectionProbesInternal"], 1, false, |_, vm, a| {
        if let Value::Object(l) = &a[1] {
            vm.list_assign(*l, Vec::new())?;
        }
        Ok(None)
    });

    const MF: &str = "UnityEngine.MeshFilter";
    on(vm, e, MF, &["get_sharedMesh"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        props::get_object(e, vm, id, "m_Mesh").map(Some)
    });
    on(vm, e, MF, &["set_sharedMesh", "set_mesh"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::set_object(e, id, "m_Mesh", &a[1])?;
        Ok(None)
    });
    on(vm, e, MF, &["get_mesh"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let Some(src) = props::object_id(e, vm, id, "m_Mesh")? else { return Ok(Some(Value::Null)) };
        if e.gfx()?.mesh_instances.contains(&src) {
            return Ok(Some(e.world()?.wrapper(src)?));
        }
        let data = mesh::mesh(e, src)?;
        let name = format!("{} Instance", e.world()?.obj(src)?.name);
        let ty = e.managed_type(vm, "UnityEngine.Mesh")?;
        let obj = vm.new_object(&ty)?;
        let copy = {
            let mut w = e.world()?;
            let copy = w.allocate_id(false);
            w.insert(vm, copy, obj, CLASS_MESH, ty, name, Kind::Asset(world::Asset { source: None, fields: None }))?;
            copy
        };
        {
            let mut g = e.gfx()?;
            g.store_mesh(copy, data);
            g.mesh_instances.insert(copy);
        }
        let v = e.world()?.wrapper(copy)?;
        props::set_object(e, id, "m_Mesh", &v)?;
        Ok(Some(v))
    });

    const SM: &str = "UnityEngine.SkinnedMeshRenderer";
    on(vm, e, SM, &["get_bones"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, file) = props::component_fields(e, id)?;
        let mut values = Vec::new();
        for v in f.array("m_Bones").unwrap_or(&[]).to_vec() {
            values.push(match (v, file) {
                (managed::Value::PPtr(p), _) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
                (managed::Value::PPtr(p), Some(file)) => loader::load_pptr(e, vm, file, p)?,
                _ => Value::Null,
            });
        }
        let ty = e.managed_type(vm, "UnityEngine.Transform")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, SM, &["set_bones"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = ids_of(e, vm, &a[1])?;
        let values = ids.iter().map(|b| b.map_or(managed::Value::PPtr(PPtr::default()), instance_ref)).collect();
        props::update_fields(e, id, |f| props::set_field(f, "m_Bones", managed::Value::Array(values)))?;
        Ok(None)
    });
    on(vm, e, SM, &["GetBlendShapeWeight"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let i = a[1].as_i32()?.max(0) as usize;
        let (f, _) = props::component_fields(e, id)?;
        let w = props::floats(f.get("m_BlendShapeWeights"), 0).and_then(|v| v.get(i).copied()).unwrap_or(0.0);
        Ok(Some(Value::F32(w)))
    });
    on(vm, e, SM, &["SetBlendShapeWeight"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let i = a[1].as_i32()?.max(0) as usize;
        let w = f32_arg(&a[2])?;
        let (f, _) = props::component_fields(e, id)?;
        let mut weights = props::floats(f.get("m_BlendShapeWeights"), 0).unwrap_or_default();
        if weights.len() <= i {
            weights.resize(i + 1, 0.0);
        }
        weights[i] = w;
        props::update_fields(e, id, |f| props::set_field(f, "m_BlendShapeWeights", managed::Value::Floats(weights)))?;
        Ok(None)
    });
    on(vm, e, SM, &["GetLocalAABB_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let aabb = f.fields("m_AABB").cloned().unwrap_or_default();
        let c = aabb.components("m_Center").unwrap_or_else(|| vec![0.0; 3]);
        let x = aabb.components("m_Extent").unwrap_or_else(|| vec![0.0; 3]);
        let b = e.layouts.get(vm, "UnityEngine.Bounds")?;
        let mut s = match vm.default_value(&b.ty)? {
            Value::Struct(s) => *s,
            _ => return Err(host("Bounds layout")),
        };
        let cv = e.layouts.new_vec3(vm, Vec3::new(c[0], c[1], c[2]))?;
        let xv = e.layouts.new_vec3(vm, Vec3::new(x[0], x[1], x[2]))?;
        for (fh, v) in vm.instance_fields(&b.ty)?.into_iter().zip([cv, xv]) {
            s.fields.insert(fh, v);
        }
        put(vm, &a[1], Value::Struct(Box::new(s)))?;
        Ok(None)
    });
    on(vm, e, SM, &["SetLocalAABB_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = crate::native::math::deref(vm, &a[1])?;
        let Value::Struct(s) = v else { return Ok(None) };
        let parts: Vec<Value> = s.fields.into_iter().map(|(_, v)| v).collect();
        if parts.len() == 2 {
            let c = e.layouts.vec3(vm, &parts[0])?;
            let x = e.layouts.vec3(vm, &parts[1])?;
            let aabb = Fields(vec![
                ("m_Center".into(), managed::Value::Floats(c.to_array().to_vec())),
                ("m_Extent".into(), managed::Value::Floats(x.to_array().to_vec())),
            ]);
            props::update_fields(e, id, |f| props::set_field(f, "m_AABB", managed::Value::Struct(aabb)))?;
        }
        Ok(None)
    });
    on(vm, e, SM, &["BakeMesh"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let Some(src) = props::object_id(e, vm, id, "m_Mesh")? else { return Ok(None) };
        let target = e.world()?.id(&a[1])?;
        let source = mesh::mesh(e, src)?;
        let baked = crate::native::render::static_world::bake_mesh(e, vm, id, std::sync::Arc::unwrap_or_clone(source))
            .map_err(crate::native::anyhow_err)?;
        e.gfx()?.store_mesh(target, baked);
        Ok(None)
    });

    const PB: &str = "UnityEngine.MaterialPropertyBlock";
    let new_block = |e: &Engine| e.native_new(NativeValue::Block(MaterialData::default()));
    on(vm, e, PB, &["CreateImpl"], 0, true, move |e, _, _| Ok(Some(Value::NativeInt(new_block(e)?))));
    on(vm, e, PB, &["InitBlock"], 0, false, move |e, vm, a| {
        let p = new_block(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, PB, &["DestroyImpl"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PB, &["DestroyBlock"], 0, false, |_, _, _| Ok(None));
    for arity in [0, 1] {
        on(vm, e, PB, &["Clear"], arity, false, |e, vm, a| {
            let p = block_ptr(vm, &a[0])?;
            e.native_set(p, NativeValue::Block(MaterialData::default()))?;
            Ok(None)
        });
    }
    on(vm, e, PB, &["get_isEmpty"], 0, false, |e, vm, a| {
        let (_, b) = block(e, vm, &a[0])?;
        Ok(Some(Value::I32(i32::from(b.floats.is_empty() && b.colors.is_empty() && b.textures.is_empty() && b.matrices.is_empty()))))
    });
    on(vm, e, PB, &["SetFloatImpl"], 2, false, |e, vm, a| {
        let (p, mut b) = block(e, vm, &a[0])?;
        b.floats.insert(prop_name(e, &a[1])?, f32_arg(&a[2])?);
        e.native_set(p, NativeValue::Block(b))
            .map(|_| None)
    });
    on(vm, e, PB, &["GetFloatImpl"], 1, false, |e, vm, a| {
        let (_, b) = block(e, vm, &a[0])?;
        Ok(Some(Value::F32(b.floats.get(&prop_name(e, &a[1])?).copied().unwrap_or(0.0))))
    });
    let set_vec = |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value, color: bool| -> R<Option<Value>> {
        let (p, mut b) = block(e, vm, this)?;
        let value = if color { Vec4::from_array(e.layouts.color(vm, v)?) } else { e.layouts.vec4(vm, v)? };
        b.colors.insert(prop_name(e, name)?, value);
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    };
    let get_vec = |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value, color: bool| -> R<Option<Value>> {
        let (_, b) = block(e, vm, this)?;
        let v = b.colors.get(&prop_name(e, name)?).copied().unwrap_or(Vec4::ZERO);
        if color { e.layouts.put_color(vm, out, v.to_array())? } else { e.layouts.put_vec4(vm, out, v)? }
        Ok(None)
    };
    for (names, color) in [(&["SetVectorImpl_Injected"][..], false), (&["SetColorImpl_Injected"], true)] {
        on(vm, e, PB, names, 2, false, move |e, vm, a| set_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    for (names, color) in [(&["INTERNAL_CALL_SetVectorImpl"][..], false), (&["INTERNAL_CALL_SetColorImpl"], true)] {
        on(vm, e, PB, names, 3, true, move |e, vm, a| set_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    for (names, color) in [(&["GetVectorImpl_Injected"][..], false), (&["GetColorImpl_Injected"], true)] {
        on(vm, e, PB, names, 2, false, move |e, vm, a| get_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    for (names, color) in [(&["INTERNAL_CALL_GetVectorImpl"][..], false), (&["INTERNAL_CALL_GetColorImpl"], true)] {
        on(vm, e, PB, names, 3, true, move |e, vm, a| get_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    let set_mat = |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value| -> R<Option<Value>> {
        let (p, mut b) = block(e, vm, this)?;
        let m = e.layouts.mat4(vm, v)?;
        b.matrices.insert(prop_name(e, name)?, m);
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    };
    on(vm, e, PB, &["SetMatrixImpl_Injected"], 2, false, move |e, vm, a| set_mat(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, PB, &["INTERNAL_CALL_SetMatrixImpl"], 3, true, move |e, vm, a| set_mat(e, vm, &a[0], &a[1], &a[2]));
    let get_mat = |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value| -> R<Option<Value>> {
        let (_, b) = block(e, vm, this)?;
        let m = b.matrices.get(&prop_name(e, name)?).copied().unwrap_or(Mat4::IDENTITY);
        e.layouts.put_mat4(vm, out, m)?;
        Ok(None)
    };
    on(vm, e, PB, &["GetMatrixImpl_Injected"], 2, false, move |e, vm, a| get_mat(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, PB, &["INTERNAL_CALL_GetMatrixImpl"], 3, true, move |e, vm, a| get_mat(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, PB, &["SetTextureImpl"], 2, false, |e, vm, a| {
        let (p, mut b) = block(e, vm, &a[0])?;
        let t = e.world()?.try_id(&a[2]);
        b.textures.insert(prop_name(e, &a[1])?, TexEnv { texture: t, scale: Vec2::ONE, offset: Vec2::ZERO });
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    });
    on(vm, e, PB, &["SetRenderTextureImpl"], 3, false, |e, vm, a| {
        let (p, mut b) = block(e, vm, &a[0])?;
        let t = e.world()?.try_id(&a[2]);
        b.textures.insert(prop_name(e, &a[1])?, TexEnv { texture: t, scale: Vec2::ONE, offset: Vec2::ZERO });
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    });
    on(vm, e, PB, &["GetTextureImpl"], 1, false, |e, vm, a| {
        let (_, b) = block(e, vm, &a[0])?;
        let t = b.textures.get(&prop_name(e, &a[1])?).and_then(|t| t.texture);
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    install_arrays(vm, e, PB, ArrayOwner::Block);
    install_arrays(vm, e, "UnityEngine.Material", ArrayOwner::Material);
    on(vm, e, PB, &["SetBufferImpl"], 2, false, |_, _, _| Ok(None));
    on(vm, e, PB, &["SetConstantBufferImpl"], 4, false, |_, _, _| Ok(None));
    // (block, source array, source start, destination start, count): the
    // per-instance probe arrays instanced shaders read.
    fn copy_rows(e: &Engine, vm: &mut Runtime, block_v: &Value, name: &str, dest: usize, rows: &[[f32; 4]]) -> R<()> {
        let mut flat = array_get(e, vm, ArrayOwner::Block, block_v, name)?;
        let need = (dest + rows.len()) * 4;
        if flat.len() < need {
            flat.resize(need, 0.0);
        }
        for (k, r) in rows.iter().enumerate() {
            flat[(dest + k) * 4..(dest + k) * 4 + 4].copy_from_slice(r);
        }
        array_set(e, vm, ArrayOwner::Block, block_v, name.to_owned(), flat)
    }
    fn range(vm: &Runtime, a: &[Value]) -> R<(Vec<Value>, usize)> {
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let (from, dest, count) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let picked = items.get(from..from.saturating_add(count)).ok_or_else(|| host("probe array range out of bounds"))?.to_vec();
        Ok((picked, dest))
    }
    on(vm, e, PB, &["Internal_CopySHCoefficientArraysFrom"], 5, true, |e, vm, a| {
        let (items, dest) = range(vm, a)?;
        let consts: Vec<[[f32; 4]; 7]> = items.iter().map(|v| super::sh::read(vm, v).map(|s| super::sh::shader_constants(&s))).collect::<R<_>>()?;
        for (k, name) in ["unity_SHArArray", "unity_SHAgArray", "unity_SHAbArray", "unity_SHBrArray", "unity_SHBgArray", "unity_SHBbArray", "unity_SHCArray"].iter().enumerate() {
            let rows: Vec<[f32; 4]> = consts.iter().map(|c| c[k]).collect();
            copy_rows(e, vm, &a[0], name, dest, &rows)?;
        }
        Ok(None)
    });
    on(vm, e, PB, &["Internal_CopyProbeOcclusionArrayFrom"], 5, true, |e, vm, a| {
        let (items, dest) = range(vm, a)?;
        let rows: Vec<[f32; 4]> = items.iter().map(|v| e.layouts.read(vm, "UnityEngine.Vector4", v).map(|f| [f[0], f[1], f[2], f[3]])).collect::<R<_>>()?;
        copy_rows(e, vm, &a[0], "unity_ProbesOcclusionArray", dest, &rows)
            .map(|_| None)
    });
}

/// Local-space bounds (center, extents) of a `SpriteRenderer` (class 212).
pub(crate) fn sprite_renderer_local_bounds(
    e: &Engine,
    vm: &mut Runtime,
    renderer: i32,
) -> R<Option<(Vec3, Vec3)>> {
    let Some(sid) = props::object_id(e, vm, renderer, "m_Sprite")? else {
        return Ok(None);
    };
    let s = material::sprite(e, vm, sid)?;
    if s.ppu <= 0.0 {
        return Ok(None);
    }
    let mode = props::get_num(e, renderer, "m_DrawMode", 0.0)? as i32;
    let (w, h) = if mode == 0 {
        (s.rect[2] / s.ppu, s.rect[3] / s.ppu)
    } else {
        let sz = props::get_floats(e, renderer, "m_Size", &[s.rect[2] / s.ppu, s.rect[3] / s.ppu])?;
        (sz[0], sz[1])
    };
    let size = Vec3::new(w, h, 0.2);
    let center = Vec3::new((0.5 - s.pivot.x) * size.x, (0.5 - s.pivot.y) * size.y, 0.0);
    Ok(Some((center, size * 0.5)))
}

/// World-space bounds (center, extents) of a renderer's mesh, sprite, or TextMesh.
pub(crate) fn world_bounds(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<(Vec3, Vec3)> {
    let (class, text_mesh) = {
        let w = e.world()?;
        let class = w.obj(renderer)?.class;
        let tm = if class == 23 {
            w.owner(renderer)
                .ok()
                .and_then(|go| w.go(go).ok())
                .and_then(|go| {
                    go.components
                        .iter()
                        .copied()
                        .find(|&cid| w.objects.get(&cid).is_some_and(|o| o.class == 102))
                })
        } else {
            None
        };
        (class, tm)
    };
    let local = if class == 212 {
        sprite_renderer_local_bounds(e, vm, renderer)?.unwrap_or((Vec3::ZERO, Vec3::ZERO))
    } else if let Some(m) = renderer_mesh(e, vm, renderer)? {
        mesh::mesh(e, m)?.bounds
    } else if let Some(tm) = text_mesh {
        super::text::text_mesh_local_bounds(e, vm, tm)?.unwrap_or((Vec3::ZERO, Vec3::ZERO))
    } else {
        (Vec3::ZERO, Vec3::ZERO)
    };
    let matrix = {
        let w = e.world()?;
        let go = w.owner(renderer)?;
        w.world_matrix(w.transform_of(go)?)?
    };
    let (c, x) = local;
    let center = matrix.transform_point3(c);
    let axes = [matrix.x_axis.truncate().abs(), matrix.y_axis.truncate().abs(), matrix.z_axis.truncate().abs()];
    let extent = axes[0] * x.x + axes[1] * x.y + axes[2] * x.z;
    Ok((center, extent))
}

#[derive(Clone, Copy)]
enum ArrayOwner {
    Material,
    Block,
}

fn array_get(e: &Engine, vm: &mut Runtime, owner: ArrayOwner, this: &Value, name: &str) -> R<Vec<f32>> {
    let data = match owner {
        ArrayOwner::Material => super::material::material(e, vm, e.world()?.id(this)?)?,
        ArrayOwner::Block => std::sync::Arc::new(block(e, vm, this)?.1),
    };
    Ok(data.arrays.get(name).cloned().unwrap_or_default())
}

fn array_set(e: &Engine, vm: &mut Runtime, owner: ArrayOwner, this: &Value, name: String, values: Vec<f32>) -> R<()> {
    match owner {
        ArrayOwner::Material => {
            let id = e.world()?.id(this)?;
            super::material::update_material(e, vm, id, |m| {
                m.arrays.insert(name, values);
            })
        }
        ArrayOwner::Block => {
            let (p, mut b) = block(e, vm, this)?;
            b.arrays.insert(name, values);
            e.native_set(p, NativeValue::Block(b))
        }
    }
}

/// Float, vector and matrix array properties of materials and blocks.
/// Unity fixes an array's size on first assignment; later sets are clamped.
fn install_arrays(vm: &mut Runtime, e: &Shared, ty: &'static str, owner: ArrayOwner) {
    const KINDS: [(&str, &str, usize); 4] = [("Float", "System.Single", 1), ("Vector", "UnityEngine.Vector4", 4), ("Color", "UnityEngine.Color", 4), ("Matrix", "UnityEngine.Matrix4x4", 16)];
    fn element_values(e: &Engine, vm: &mut Runtime, element: &str, width: usize, flat: &[f32]) -> R<Vec<Value>> {
        flat.chunks_exact(width).map(|c| if width == 1 { Ok(Value::F32(c[0])) } else { e.layouts.make(vm, element, c) }).collect()
    }
    fn element_type(e: &Engine, vm: &mut Runtime, element: &str) -> R<crysirror_dotnet::clr::TypeHandle> {
        if element == "System.Single" { Ok(vm.builtin(element)) } else { e.managed_type(vm, element) }
    }
    for (kind, element, width) in KINDS {
        let set: &'static str = Box::leak(format!("Set{kind}ArrayImpl").into_boxed_str());
        on(vm, e, ty, &[set], 3, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            let count = a[3].as_i32()?.max(0) as usize;
            let items = if a[2].is_null() { Vec::new() } else { vm.array_values(&a[2])? };
            let mut flat = Vec::with_capacity(count * width);
            for v in items.iter().take(count) {
                if width == 1 { flat.push(f32_arg(v)?) } else { flat.extend(e.layouts.read(vm, element, v)?) }
            }
            let old = array_get(e, vm, owner, &a[0], &name)?;
            if !old.is_empty() {
                flat.resize(old.len(), 0.0);
            }
            array_set(e, vm, owner, &a[0], name, flat)?;
            Ok(None)
        });
        let count: &'static str = Box::leak(format!("Get{kind}ArrayCountImpl").into_boxed_str());
        on(vm, e, ty, &[count], 1, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            Ok(Some(Value::I32((array_get(e, vm, owner, &a[0], &name)?.len() / width) as i32)))
        });
        let get: &'static str = Box::leak(format!("Get{kind}ArrayImpl").into_boxed_str());
        on(vm, e, ty, &[get], 1, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            let flat = array_get(e, vm, owner, &a[0], &name)?;
            if flat.is_empty() {
                return Ok(Some(Value::Null));
            }
            let values = element_values(e, vm, element, width, &flat)?;
            let ty = element_type(e, vm, element)?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
        let lists: [&'static str; 2] = [Box::leak(format!("Get{kind}ArrayImplList").into_boxed_str()), Box::leak(format!("Extract{kind}ArrayImpl").into_boxed_str())];
        on(vm, e, ty, &lists, 2, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            let flat = array_get(e, vm, owner, &a[0], &name)?;
            let values = element_values(e, vm, element, width, &flat)?;
            match &a[2] {
                Value::Object(l) => vm.list_assign(*l, values)?,
                // 2017: `out T[]`, null when unset.
                out @ Value::ByRef(_) => {
                    let v = if values.is_empty() {
                        Value::Null
                    } else {
                        let ty = element_type(e, vm, element)?;
                        Value::Object(vm.new_array(ty, values)?)
                    };
                    crate::native::math::put(vm, out, v)?;
                }
                _ => {}
            }
            Ok(None)
        });
    }
}
