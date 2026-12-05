// SPDX-License-Identifier: MPL-2.0
use super::boot;
use crate::native::{assets::Source, loader};
use anyhow::{Context, Result, ensure};
use crysirror_dotnet::clr::{Value, value::ManagedByRef};
use glam::{Quat, Vec3};

#[test]
#[ignore = "UNITY_MONO_DATA, UNITY_QA_STATE and UNITY_QA_NAV_BUNDLE select a retail baked navigation asset"]
fn installed_baked_map_projects_to_transformed_surface() -> Result<()> {
    let (live, _) = boot("baked-nav")?;
    let file = std::env::var("UNITY_QA_NAV_BUNDLE")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ab = e.managed_type(&vm, "UnityEngine.AssetBundle")?;
    let load = vm.find_method(ab.assembly, "UnityEngine.AssetBundle", "LoadFromFile", 1)?;
    let path = Value::Object(vm.string(&format!("C:/game/{file}"))?);
    let bundle = vm.invoke(load, &[path])?.context("AssetBundle")?;
    ensure!(!bundle.is_null());
    let (src, vertex, mask, tiles, agent) = {
        let files = e.files()?;
        let b = files
            .bundles
            .iter()
            .find(|b| !b.unloaded && b.path.ends_with(&file))
            .context("resident navigation bundle")?;
        let mut source = None;
        for &index in &b.files {
            let Some(obj) = files.files[index]
                .file
                .objects
                .iter()
                .find(|i| i.class_id == 238)
            else {
                continue;
            };
            let src = Source {
                file: index,
                path_id: obj.path_id,
            };
            let f = files.decode(src)?;
            let tiles = f.array("m_NavMeshTiles").context("tiles")?;
            let Some(crate::managed::Value::Struct(t)) = tiles.first() else {
                continue;
            };
            let Some(crate::managed::Value::Bytes(bytes)) = t.get("m_MeshData") else {
                anyhow::bail!("tile payload");
            };
            let u32at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
            let poly = 72 + u32at(24) as usize * 12;
            let first = u16::from_le_bytes(bytes[poly..poly + 2].try_into().unwrap()) as usize;
            let vertex =
                Vec3::from_array([0, 4, 8].map(|n| f32::from_bits(u32at(72 + first * 12 + n))));
            source = Some((
                src,
                vertex,
                u32at(poly + 24),
                tiles.len(),
                f.int("m_AgentTypeID").context("agentTypeID")? as i32,
            ));
            break;
        }
        source.context("original baked NavMeshData")?
    };
    let id = loader::load(e, &mut vm, src)?.context("load NavMeshData")?;
    let asset = e.world()?.wrapper(id)?;
    let navname = "UnityEngine.AI.NavMesh";
    let nav = e.managed_type(&vm, navname)?;
    let add = vm.find_method(nav.assembly, navname, "AddNavMeshData", 3)?;
    let remove = vm.find_method(nav.assembly, navname, "RemoveNavMeshData", 1)?;
    let sample = {
        let asm = vm.assembly(nav.assembly)?;
        let token = *asm
            .type_def(nav.token)?
            .methods
            .iter()
            .find(|&&t| {
                asm.method(t).is_ok_and(|m| {
                    m.name == "SamplePosition"
                        && m.signature.params.last()
                            == Some(&crysirror_dotnet::clr::metadata::TypeSig::I4)
                })
            })
            .context("public area SamplePosition")?;
        crysirror_dotnet::clr::MethodHandle::new(nav.assembly, token)
    };
    let translation = Vec3::new(1420., 8192., -390.);
    let rotation = Quat::from_rotation_y(0.8);
    let location = translation + rotation * vertex;
    let translation_value = e.layouts.new_vec3(&mut vm, translation)?;
    let rotation_value = e.layouts.new_quat(&mut vm, rotation)?;
    let handle = vm
        .invoke(add, &[asset, translation_value, rotation_value])?
        .context("navmesh data handle")?;
    let ty = e.managed_type(&vm, "UnityEngine.AI.NavMeshHit")?;
    let raw = vm.default_value(&ty)?;
    let out = vm.box_value(raw, &ty)?.as_object()?;
    let _out_root = vm.root(out)?;
    let out = ManagedByRef::Boxed(out);
    let query = e.layouts.new_vec3(&mut vm, location + Vec3::Y * 0.125)?;
    let test = |vm: &mut crysirror_dotnet::clr::Runtime, areas: u32| -> Result<bool> {
        Ok(vm
            .invoke(
                sample.clone(),
                &[
                    query.clone(),
                    Value::ByRef(out.clone()),
                    Value::F32(0.25),
                    Value::I32(areas as i32),
                ],
            )?
            .context("sample")?
            .as_i32()?
            != 0)
    };
    ensure!(test(&mut vm, mask)?);
    let prop = |vm: &mut crysirror_dotnet::clr::Runtime, name: &str| -> Result<Value> {
        let get = vm.find_method(ty.assembly, "UnityEngine.AI.NavMeshHit", name, 0)?;
        Ok(vm
            .invoke(get, &[Value::ByRef(out.clone())])?
            .context("hit property")?)
    };
    let p = prop(&mut vm, "get_position")?;
    let p = e.layouts.vec3(&mut vm, &p)?;
    ensure!(
        p.distance(location) < 0.005,
        "sampled {p:?}, expected {location:?}"
    );
    ensure!(prop(&mut vm, "get_mask")?.as_i32()? as u32 == mask);
    ensure!(matches!(prop(&mut vm,"get_distance")?, Value::F32(d) if (d-0.125).abs()<0.005));
    let filter_name = "UnityEngine.AI.NavMeshQueryFilter";
    let filter_ty = e.managed_type(&vm, filter_name)?;
    let initial = vm.default_value(&filter_ty)?;
    let filter = vm.box_value(initial, &filter_ty)?.as_object()?;
    let _keep_filter = vm.root(filter)?;
    let filter = ManagedByRef::Boxed(filter);
    let set_agent = vm.find_method(filter_ty.assembly, filter_name, "set_agentTypeID", 1)?;
    let set_area = vm.find_method(filter_ty.assembly, filter_name, "set_areaMask", 1)?;
    vm.invoke(
        set_area,
        &[Value::ByRef(filter.clone()), Value::I32(mask as i32)],
    )?;
    let asm = vm.assembly(nav.assembly)?;
    let filter_token = *asm
        .type_def(nav.token)?
        .methods
        .iter()
        .find(|&&t| {
            asm.method(t).is_ok_and(|m| {
                m.name == "SamplePosition"
                    && m.signature.params.last()
                        != Some(&crysirror_dotnet::clr::metadata::TypeSig::I4)
            })
        })
        .context("filter overload")?;
    let sample_filter = crysirror_dotnet::clr::MethodHandle::new(nav.assembly, filter_token);
    for (agent, expected) in [(agent, 1), (-1, 1), (agent.wrapping_add(1), 0)] {
        vm.invoke(
            set_agent.clone(),
            &[Value::ByRef(filter.clone()), Value::I32(agent)],
        )?;
        let filter_value = vm.read_byref(&filter)?;
        ensure!(
            vm.invoke(
                sample_filter.clone(),
                &[
                    query.clone(),
                    Value::ByRef(out.clone()),
                    Value::F32(0.25),
                    filter_value
                ]
            )? == Some(Value::I32(expected))
        );
    }
    ensure!(!test(&mut vm, 0)?);
    vm.invoke(remove, &[handle])?;
    ensure!(!test(&mut vm, mask)?);
    let missed = prop(&mut vm, "get_position")?;
    ensure!(e.layouts.vec3(&mut vm, &missed)? == Vec3::splat(f32::INFINITY));
    ensure!(prop(&mut vm, "get_distance")? == Value::F32(f32::INFINITY));
    eprintln!(
        "{file}: {} tiles, retail vertex {vertex:?}, world hit {p:?}, area mask {mask:#x}, sample rejected after removal",
        tiles
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE select a retail Unity player"]
fn installed_nav_data_instance_owns_an_independent_pose_and_handle() -> Result<()> {
    let (live, _) = boot("nav-data-instance")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let dataname = "UnityEngine.AI.NavMeshData";
    let d = e.managed_type(&vm, dataname)?;
    let obj = vm.new_object(&d)?;
    let _root = vm.root(obj)?;
    let obj = Value::Object(obj);
    let ctor = vm.find_method(d.assembly, dataname, ".ctor", 1)?;
    vm.invoke(ctor, &[obj.clone(), Value::I32(412)])?;
    let reset = vm.find_method(d.assembly, dataname, "get_rotation", 0)?;
    let q = vm
        .invoke(reset, std::slice::from_ref(&obj))?
        .context("rotation")?;
    ensure!(e.layouts.quat(&mut vm, &q)? == Quat::IDENTITY);
    let set = vm.find_method(d.assembly, dataname, "set_position", 1)?;
    let get = vm.find_method(d.assembly, dataname, "get_position", 0)?;
    let pos = Vec3::new(13., -1., 6.);
    let v = e.layouts.new_vec3(&mut vm, pos)?;
    vm.invoke(set, &[obj.clone(), v])?;
    let got = vm
        .invoke(get, std::slice::from_ref(&obj))?
        .context("position")?;
    ensure!(e.layouts.vec3(&mut vm, &got)? == pos);
    let bounds = vm.find_method(d.assembly, dataname, "get_sourceBounds", 0)?;
    let res = vm
        .invoke(bounds, std::slice::from_ref(&obj))?
        .context("bounds")?;
    let ty = e.managed_type(&vm, "UnityEngine.Bounds")?;
    ensure!(res == vm.default_value(&ty)?);
    let n = "UnityEngine.AI.NavMesh";
    let nav = e.managed_type(&vm, n)?;
    let add = vm.find_method(nav.assembly, n, "AddNavMeshData", 1)?;
    let hand = vm
        .invoke(add, std::slice::from_ref(&obj))?
        .context("handle")?;
    let h = "UnityEngine.AI.NavMeshDataInstance";
    let instance = e.managed_type(&vm, h)?;
    let this = vm.box_value(hand, &instance)?.as_object()?;
    let _keep = vm.root(this)?;
    let this = Value::ByRef(ManagedByRef::Boxed(this));
    let valid = vm.find_method(instance.assembly, h, "get_valid", 0)?;
    let owner = vm.find_method(instance.assembly, h, "set_owner", 1)?;
    let get_owner = vm.find_method(instance.assembly, h, "get_owner", 0)?;
    let remove = vm.find_method(instance.assembly, h, "Remove", 0)?;
    ensure!(vm.invoke(valid.clone(), std::slice::from_ref(&this))? == Some(Value::I32(1)));
    vm.invoke(owner, &[this.clone(), obj.clone()])?;
    ensure!(vm.invoke(get_owner.clone(), std::slice::from_ref(&this))? == Some(obj));
    vm.invoke(remove, std::slice::from_ref(&this))?;
    ensure!(vm.invoke(valid, std::slice::from_ref(&this))? == Some(Value::I32(0)));
    ensure!(vm.invoke(get_owner, &[this])? == Some(Value::Null));
    Ok(())
}
