// SPDX-License-Identifier: MPL-2.0
//! Agent, surface and link queries through the installed managed wrappers.
use super::*;

pub(super) fn verify_agent_owner(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    instance: &Value,
    expected_owner: &Value,
) -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::Vec3;
    let go = e.managed_type(vm, "UnityEngine.GameObject")?;
    let actor = vm.new_object(&go)?;
    let _actor = vm.root(actor)?;
    let ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(actor)])?;
    let transform = vm.find_method(go.assembly, "UnityEngine.GameObject", "get_transform", 0)?;
    let tr = vm
        .invoke(transform, &[Value::Object(actor)])?
        .context("agent transform")?;
    let ty = e.managed_type(vm, "UnityEngine.Transform")?;
    let move_to = vm.find_method(ty.assembly, "UnityEngine.Transform", "set_position", 1)?;
    let pos = e.layouts.new_vec3(vm, Vec3::new(-3., 0., 0.))?;
    vm.invoke(move_to.clone(), &[tr.clone(), pos])?;
    let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshAgent")?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let kind = vm.type_object(&ty)?;
    let agent = vm
        .invoke(add, &[Value::Object(actor), Value::Object(kind)])?
        .context("agent")?;
    let _agent = vm.root(agent.as_object()?)?;
    let owner = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshAgent",
        "get_navMeshOwner",
        0,
    )?;
    let on_surface = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshAgent",
        "get_isOnNavMesh",
        0,
    )?;
    let instance_ty = e.managed_type(vm, "UnityEngine.AI.NavMeshDataInstance")?;
    let boxed = vm.box_value(instance.clone(), &instance_ty)?.as_object()?;
    let _instance = vm.root(boxed)?;
    let this = Value::ByRef(ManagedByRef::Boxed(boxed));
    let assign = vm.find_method(
        instance_ty.assembly,
        "UnityEngine.AI.NavMeshDataInstance",
        "set_owner",
        1,
    )?;
    let read = vm.find_method(
        instance_ty.assembly,
        "UnityEngine.AI.NavMeshDataInstance",
        "get_owner",
        0,
    )?;
    let active = vm.find_method(go.assembly, "UnityEngine.GameObject", "SetActive", 1)?;
    ensure!(vm.invoke(on_surface.clone(), std::slice::from_ref(&agent))? == Some(Value::I32(1)));
    for expected in [Value::Null, expected_owner.clone()] {
        vm.invoke(assign.clone(), &[this.clone(), expected.clone()])?;
        ensure!(vm.invoke(read.clone(), std::slice::from_ref(&this))? == Some(expected.clone()));
        ensure!(vm.invoke(owner.clone(), std::slice::from_ref(&agent))? == Some(expected));
    }
    for enabled in [false, true] {
        vm.invoke(
            active.clone(),
            &[Value::Object(actor), Value::I32(i32::from(enabled))],
        )?;
        ensure!(
            vm.invoke(on_surface.clone(), std::slice::from_ref(&agent))?
                == Some(Value::I32(i32::from(enabled)))
        );
        ensure!(
            vm.invoke(owner.clone(), std::slice::from_ref(&agent))?
                == Some(if enabled {
                    expected_owner.clone()
                } else {
                    Value::Null
                })
        );
    }
    let outside = e.layouts.new_vec3(vm, Vec3::splat(99.))?;
    vm.invoke(move_to, &[tr, outside])?;
    ensure!(vm.invoke(on_surface, std::slice::from_ref(&agent))? == Some(Value::I32(0)));
    ensure!(vm.invoke(owner, std::slice::from_ref(&agent))? == Some(Value::Null));
    Ok(())
}

pub(super) fn verify_markup_root(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    transform: &Value,
) -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshBuildMarkup")?;
    let default = vm.default_value(&ty)?;
    let boxed = vm.box_value(default, &ty)?.as_object()?;
    let _root = vm.root(boxed)?;
    let this = Value::ByRef(ManagedByRef::Boxed(boxed));
    let getter = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshBuildMarkup",
        "get_root",
        0,
    )?;
    let setter = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshBuildMarkup",
        "set_root",
        1,
    )?;
    for expected in [Value::Null, transform.clone(), Value::Null] {
        vm.invoke(setter.clone(), &[this.clone(), expected.clone()])?;
        ensure!(vm.invoke(getter.clone(), std::slice::from_ref(&this))? == Some(expected));
    }
    Ok(())
}

pub(super) fn verify_runtime_links(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    id: i32,
    settings: &crate::navmesh::build::Settings,
    instance: Value,
    asset: Value,
) -> Result<()> {
    use crate::navmesh::build::build;
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::Vec3;
    // Three islands; each eight-metre gap needs an explicit link.
    let mut triangles = Vec::new();
    for x in [-6., 6., 18.] {
        let p = [
            Vec3::new(x - 2., 0., -2.),
            Vec3::new(x - 2., 0., 2.),
            Vec3::new(x + 2., 0., 2.),
            Vec3::new(x + 2., 0., -2.),
        ];
        triangles.extend([([p[0], p[1], p[2]], 0), ([p[0], p[2], p[3]], 0)]);
    }
    let surface = build(
        &triangles,
        &[],
        (Vec3::splat(-10.), Vec3::new(21., 10., 10.)),
        settings,
    );
    crate::native::bind::nav_settings::test_hooks::replace_surface(e, id, surface)?;
    let nav = e.managed_type(vm, "UnityEngine.AI.NavMesh")?;
    let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshLinkData")?;
    let default = vm.default_value(&ty)?;
    let link = vm.box_value(default, &ty)?.as_object()?;
    let _link = vm.root(link)?;
    let address = ManagedByRef::Boxed(link);
    let this = Value::ByRef(address.clone());
    let start = e.layouts.new_vec3(vm, Vec3::new(-6., 0., 0.))?;
    let end = e.layouts.new_vec3(vm, Vec3::new(6., 0., 0.))?;
    for (name, value) in [
        ("set_startPosition", start.clone()),
        ("set_endPosition", end.clone()),
        ("set_area", Value::I32(3)),
        ("set_bidirectional", Value::I32(0)),
    ] {
        let setter = vm.find_method(ty.assembly, "UnityEngine.AI.NavMeshLinkData", name, 1)?;
        vm.invoke(setter, &[this.clone(), value])?;
    }
    let add = vm.find_method(nav.assembly, "UnityEngine.AI.NavMesh", "AddLink", 1)?;
    let data = vm.read_byref(&address)?;
    let handle = vm.invoke(add.clone(), &[data])?.context("link instance")?;
    let link_ty = e.managed_type(vm, "UnityEngine.AI.NavMeshLinkInstance")?;
    let boxed = vm.box_value(handle, &link_ty)?.as_object()?;
    let _handle = vm.root(boxed)?;
    let handle = Value::ByRef(ManagedByRef::Boxed(boxed));
    let valid = vm.find_method(
        link_ty.assembly,
        "UnityEngine.AI.NavMeshLinkInstance",
        "get_valid",
        0,
    )?;
    ensure!(vm.invoke(valid.clone(), std::slice::from_ref(&handle))? == Some(Value::I32(1)));
    let path_ty = e.managed_type(vm, "UnityEngine.AI.NavMeshPath")?;
    let v3 = e.managed_type(vm, "UnityEngine.Vector3")?;
    let int = vm.builtin("System.Int32");
    let query = vm.find_method_by_signature(
        &nav,
        "CalculatePath",
        &[v3.clone(), v3, int, path_ty.clone()],
    )?;
    let status = vm.find_method(
        path_ty.assembly,
        "UnityEngine.AI.NavMeshPath",
        "get_status",
        0,
    )?;
    let path = Value::Object(vm.new_object(&path_ty)?);
    let _path = vm.root(path.as_object()?)?;
    let ctor = vm.find_method(path_ty.assembly, "UnityEngine.AI.NavMeshPath", ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&path))?;
    let query_status = |vm: &mut Runtime, from: &Value, to: &Value, mask: i32| -> Result<i32> {
        vm.invoke(
            query.clone(),
            &[from.clone(), to.clone(), Value::I32(mask), path.clone()],
        )?;
        Ok(vm
            .invoke(status.clone(), std::slice::from_ref(&path))?
            .context("path status")?
            .as_i32()?)
    };
    ensure!(query_status(vm, &start, &end, -1)? == 0, "one-way forward");
    ensure!(query_status(vm, &end, &start, -1)? == 1, "one-way reverse");
    ensure!(
        query_status(vm, &start, &end, 1)? == 1,
        "link area excluded"
    );
    verify_agent_link_traversal(e, vm, &handle, &start, &end)?;
    let remove = vm.find_method(
        link_ty.assembly,
        "UnityEngine.AI.NavMeshLinkInstance",
        "Remove",
        0,
    )?;
    vm.invoke(remove, std::slice::from_ref(&handle))?;
    ensure!(vm.invoke(valid.clone(), std::slice::from_ref(&handle))? == Some(Value::I32(0)));
    ensure!(query_status(vm, &start, &end, -1)? == 1);
    let setter = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshLinkData",
        "set_bidirectional",
        1,
    )?;
    vm.invoke(setter, &[this.clone(), Value::I32(1)])?;
    let data = vm.read_byref(&address)?;
    let handle = vm.invoke(add.clone(), &[data])?.context("two-way link")?;
    let boxed = vm.box_value(handle, &link_ty)?.as_object()?;
    let _handle = vm.root(boxed)?;
    let handle = Value::ByRef(ManagedByRef::Boxed(boxed));
    ensure!(query_status(vm, &end, &start, -1)? == 0, "two-way reverse");
    let far = e.layouts.new_vec3(vm, Vec3::new(18., 0., 0.))?;
    let start_pos = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshLinkData",
        "set_startPosition",
        1,
    )?;
    let end_pos = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshLinkData",
        "set_endPosition",
        1,
    )?;
    vm.invoke(start_pos.clone(), &[this.clone(), end.clone()])?;
    vm.invoke(end_pos, &[this.clone(), far.clone()])?;
    let data = vm.read_byref(&address)?;
    vm.invoke(add.clone(), &[data])?;
    ensure!(
        query_status(vm, &start, &far, -1)? == 0,
        "path crosses two gaps"
    );
    // A direct shortcut competes with those links. At cost 10 the path
    // crosses the middle island. At cost 0.5 it uses the direct shortcut.
    let get = vm.find_method(
        path_ty.assembly,
        "UnityEngine.AI.NavMeshPath",
        "get_corners",
        0,
    )?;
    let price = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshLinkData",
        "set_costModifier",
        1,
    )?;
    vm.invoke(start_pos, &[this.clone(), start.clone()])?;
    for (cost, via_middle) in [(10., true), (0.5, false)] {
        vm.invoke(price.clone(), &[this.clone(), Value::F32(cost)])?;
        let link = vm.read_byref(&address)?;
        vm.invoke(add.clone(), &[link])?;
        ensure!(query_status(vm, &start, &far, -1)? == 0);
        let points = vm
            .invoke(get.clone(), std::slice::from_ref(&path))?
            .context("link route corners")?;
        let mut middle = false;
        for point in vm.array_values(&points)? {
            middle |= (e.layouts.vec3(vm, &point)?.x - 6.).abs() < 0.5;
        }
        ensure!(
            middle == via_middle,
            "shortcut price {cost}, middle island {middle}"
        );
    }
    if let Ok(clear) = vm.find_method(
        nav.assembly,
        "UnityEngine.AI.NavMesh",
        "RemoveAllNavMeshData",
        0,
    ) {
        let instance_ty = e.managed_type(vm, "UnityEngine.AI.NavMeshDataInstance")?;
        let boxed = vm.box_value(instance, &instance_ty)?.as_object()?;
        let _instance = vm.root(boxed)?;
        let instance = Value::ByRef(ManagedByRef::Boxed(boxed));
        let data_valid = vm.find_method(
            instance_ty.assembly,
            "UnityEngine.AI.NavMeshDataInstance",
            "get_valid",
            0,
        )?;
        vm.invoke(clear, &[])?;
        ensure!(vm.invoke(valid, std::slice::from_ref(&handle))? == Some(Value::I32(0)));
        ensure!(vm.invoke(data_valid, std::slice::from_ref(&instance))? == Some(Value::I32(0)));
        ensure!(
            query_status(vm, &start, &end, -1)? == 2,
            "all surfaces removed"
        );
        let add_data =
            vm.find_method(nav.assembly, "UnityEngine.AI.NavMesh", "AddNavMeshData", 1)?;
        vm.invoke(add_data, &[asset])?;
        ensure!(
            query_status(vm, &start, &end, -1)? == 1,
            "data asset can be added again"
        );
    }
    Ok(())
}

// Drive the retail agent on two disconnected platforms. The same link is
// crossed manually with one agent and automatically with a fresh one.
fn verify_agent_link_traversal(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    handle: &Value,
    start: &Value,
    end: &Value,
) -> Result<()> {
    use crate::native::bind::nav_settings::agent_frame;
    use crysirror_dotnet::clr::value::ManagedByRef;
    let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshAgent")?;
    let go = e.managed_type(vm, "UnityEngine.GameObject")?;
    let go_ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let link_ty = e.managed_type(vm, "UnityEngine.AI.NavMeshLinkInstance")?;
    let set_owner = vm.find_method(
        link_ty.assembly,
        "UnityEngine.AI.NavMeshLinkInstance",
        "set_owner",
        1,
    )?;
    let data_ty = e.managed_type(vm, "UnityEngine.AI.OffMeshLinkData")?;
    let get_data = |vm: &mut Runtime, value: Value, prop: &str| -> Result<Value> {
        let boxed = vm.box_value(value, &data_ty)?.as_object()?;
        let _keep = vm.root(boxed)?;
        let method = vm.find_method(data_ty.assembly, "UnityEngine.AI.OffMeshLinkData", prop, 0)?;
        vm.invoke(method, &[Value::ByRef(ManagedByRef::Boxed(boxed))])?
            .context("link field")
    };
    for mode in 0..3 {
        let holder = vm.new_object(&go)?;
        let _keep = vm.root(holder)?;
        vm.invoke(go_ctor.clone(), &[Value::Object(holder)])?;
        let kind = vm.type_object(&ty)?;
        let agent = vm
            .invoke(add.clone(), &[Value::Object(holder), Value::Object(kind)])?
            .context("agent")?;
        let _root = vm.root(agent.as_object()?)?;
        let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> Result<Option<Value>> {
            let m = vm.find_method(ty.assembly, "UnityEngine.AI.NavMeshAgent", name, args.len())?;
            let mut params = vec![agent.clone()];
            params.extend_from_slice(args);
            Ok(vm.invoke(m, &params)?)
        };
        vm.invoke(set_owner.clone(), &[handle.clone(), Value::Object(holder)])?;
        ensure!(call(vm, "Warp", std::slice::from_ref(start))? == Some(Value::I32(1)));
        call(
            vm,
            "set_autoTraverseOffMeshLink",
            &[Value::I32(i32::from(mode == 1))],
        )?;
        ensure!(
            call(vm, "get_autoTraverseOffMeshLink", &[])? == Some(Value::I32(i32::from(mode == 1)))
        );
        call(vm, "set_isStopped", &[Value::I32(1)])?;
        ensure!(call(vm, "get_isStopped", &[])? == Some(Value::I32(1)));
        let requested = |vm: &mut Runtime| call(vm, "SetDestination", std::slice::from_ref(end));
        ensure!(requested(vm)? == Some(Value::I32(1)));
        ensure!(call(vm, "get_pathPending", &[])? == Some(Value::I32(1)));
        call(vm, "ResetPath", &[])?;
        ensure!(call(vm, "get_pathPending", &[])? == Some(Value::I32(0)));
        ensure!(requested(vm)? == Some(Value::I32(1)));
        agent_frame(e, 1. / 60.)?;
        ensure!(call(vm, "get_pathPending", &[])? == Some(Value::I32(0)));
        ensure!(call(vm, "get_hasPath", &[])? == Some(Value::I32(1)));
        ensure!(call(vm, "get_isPathStale", &[])? == Some(Value::I32(0)));
        call(vm, "set_autoRepath", &[Value::I32(0)])?;
        call(vm, "set_areaMask", &[Value::I32(1)])?;
        agent_frame(e, 1. / 60.)?;
        ensure!(call(vm, "get_isPathStale", &[])? == Some(Value::I32(1)));
        ensure!(call(vm, "get_areaMask", &[])? == Some(Value::I32(1)));
        let path_type = e.managed_type(vm, "UnityEngine.AI.NavMeshPath")?;
        let path = Value::Object(vm.new_object(&path_type)?);
        let _path_root = vm.root(path.as_object()?)?;
        let path_ctor = vm.find_method(path_type.assembly, "UnityEngine.AI.NavMeshPath", ".ctor", 0)?;
        vm.invoke(path_ctor, std::slice::from_ref(&path))?;
        let path_status = vm.find_method(path_type.assembly, "UnityEngine.AI.NavMeshPath", "get_status", 0)?;
        ensure!(call(vm, "CalculatePath", &[end.clone(), path.clone()])? == Some(Value::I32(1)));
        ensure!(vm.invoke(path_status.clone(), std::slice::from_ref(&path))? == Some(Value::I32(1)), "excluded link gives partial query");
        call(vm, "set_areaMask", &[Value::I32(-1)])?;
        call(vm, "set_autoRepath", &[Value::I32(1)])?;
        ensure!(call(vm, "get_autoRepath", &[])? == Some(Value::I32(1)));
        agent_frame(e, 1. / 60.)?;
        ensure!(call(vm, "get_isPathStale", &[])? == Some(Value::I32(0)));
        call(vm, "SetAreaCost", &[Value::I32(0), Value::F32(2.)])?;
        ensure!(call(vm, "get_isPathStale", &[])? == Some(Value::I32(1)));
        ensure!(call(vm, "CalculatePath", &[end.clone(), path.clone()])? == Some(Value::I32(1)));
        ensure!(vm.invoke(path_status, std::slice::from_ref(&path))? == Some(Value::I32(0)));
        ensure!(call(vm, "SetPath", std::slice::from_ref(&path))? == Some(Value::I32(1)));
        ensure!(call(vm, "get_isPathStale", &[])? == Some(Value::I32(0)));
        call(vm, "set_isStopped", &[Value::I32(0)])?;
        let next = call(vm, "get_nextOffMeshLinkData", &[])?.context("next")?;
        ensure!(get_data(vm, next, "get_valid")? == Value::I32(1));
        for _ in 0..8 {
            agent_frame(e, 1. / 60.)?;
            if call(vm, "get_isOnOffMeshLink", &[])? == Some(Value::I32(1)) {
                break;
            }
        }
        ensure!(
            call(vm, "get_isOnOffMeshLink", &[])? == Some(Value::I32(1)),
            "never entered runtime link"
        );
        let current = call(vm, "get_currentOffMeshLinkData", &[])?.context("current")?;
        ensure!(get_data(vm, current.clone(), "get_valid")? == Value::I32(1));
        ensure!(get_data(vm, current.clone(), "get_activated")? == Value::I32(1));
        ensure!(get_data(vm, current.clone(), "get_linkType")? == Value::I32(0));
        ensure!(get_data(vm, current.clone(), "get_offMeshLink")? == Value::Null);
        let actual_start = get_data(vm, current.clone(), "get_startPos")?;
        let actual_end = get_data(vm, current, "get_endPos")?;
        ensure!(e.layouts.vec3(vm, &actual_start)? == e.layouts.vec3(vm, start)?);
        ensure!(e.layouts.vec3(vm, &actual_end)? == e.layouts.vec3(vm, end)?);
        ensure!(call(vm, "get_navMeshOwner", &[])? == Some(Value::Object(holder)));
        if mode == 1 {
            let before = call(vm, "get_nextPosition", &[])?.context("before")?;
            agent_frame(e, 0.25)?;
            let after = call(vm, "get_nextPosition", &[])?.context("after")?;
            ensure!(e.layouts.vec3(vm, &after)?.x > e.layouts.vec3(vm, &before)?.x);
            for _ in 0..100 {
                agent_frame(e, 0.1)?;
            }
        } else {
            call(vm, "ActivateCurrentOffMeshLink", &[Value::I32(0)])?;
            let current = call(vm, "get_currentOffMeshLinkData", &[])?.context("waiting")?;
            ensure!(get_data(vm, current, "get_activated")? == Value::I32(0));
            let before = call(vm, "get_nextPosition", &[])?.context("before")?;
            agent_frame(e, 0.5)?;
            let after = call(vm, "get_nextPosition", &[])?.context("after")?;
            ensure!(e.layouts.vec3(vm, &after)? == e.layouts.vec3(vm, &before)?);
            call(vm, "ActivateCurrentOffMeshLink", &[Value::I32(1)])?;
            call(
                vm,
                if mode == 0 {
                    "CompleteOffMeshLink"
                } else {
                    "ResetPath"
                },
                &[],
            )?;
        }
        ensure!(call(vm, "get_isOnOffMeshLink", &[])? == Some(Value::I32(0)));
        let after = call(vm, "get_nextPosition", &[])?.context("exit")?;
        ensure!((e.layouts.vec3(vm, &after)? - e.layouts.vec3(vm, end)?).length() < 0.25);
        let current = call(vm, "get_currentOffMeshLinkData", &[])?.context("empty")?;
        ensure!(get_data(vm, current, "get_valid")? == Value::I32(0));
        call(vm, "CompleteOffMeshLink", &[])?;
    }
    Ok(())
}

// The same walkable floor has two possible routes. Only the filter cost changes.
pub(super) fn verify_filtered_corridor(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    id: i32,
    settings: &crate::navmesh::build::Settings,
) -> Result<()> {
    use crate::navmesh::build::{Modifier, build};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::{Mat4, Vec3};
    let floor = [
        Vec3::new(-5., 0., -5.),
        Vec3::new(-5., 0., 5.),
        Vec3::new(5., 0., 5.),
        Vec3::new(5., 0., -5.),
    ];
    let tris = [
        ([floor[0], floor[1], floor[2]], 0),
        ([floor[0], floor[2], floor[3]], 0),
    ];
    let strip = Modifier {
        to_box: Mat4::IDENTITY,
        half: Vec3::new(1., 1., 2.),
        area: 3,
    };
    let surface = build(
        &tris,
        &[strip],
        (Vec3::splat(-5.), Vec3::splat(5.)),
        settings,
    );
    crate::native::bind::nav_settings::test_hooks::replace_surface(e, id, surface)?;
    let v3 = e.managed_type(vm, "UnityEngine.Vector3")?;
    let nav = e.managed_type(vm, "UnityEngine.AI.NavMesh")?;
    let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshQueryFilter")?;
    let path_ty = e.managed_type(vm, "UnityEngine.AI.NavMeshPath")?;
    let calc = vm.find_method_by_signature(
        &nav,
        "CalculatePath",
        &[v3.clone(), v3, ty.clone(), path_ty.clone()],
    )?;
    let set_mask = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshQueryFilter",
        "set_areaMask",
        1,
    )?;
    let set_cost = vm.find_method(
        ty.assembly,
        "UnityEngine.AI.NavMeshQueryFilter",
        "SetAreaCost",
        2,
    )?;
    let ctor = vm.find_method(path_ty.assembly, "UnityEngine.AI.NavMeshPath", ".ctor", 0)?;
    let get = vm.find_method(
        path_ty.assembly,
        "UnityEngine.AI.NavMeshPath",
        "get_corners",
        0,
    )?;
    let path = Value::Object(vm.new_object(&path_ty)?);
    let _path = vm.root(path.as_object()?)?;
    vm.invoke(ctor, std::slice::from_ref(&path))?;
    let filter = vm.default_value(&ty)?;
    let boxed = vm.box_value(filter, &ty)?.as_object()?;
    let _filter = vm.root(boxed)?;
    let address = ManagedByRef::Boxed(boxed);
    let this = Value::ByRef(address.clone());
    vm.invoke(set_mask, &[this.clone(), Value::I32(-1)])?;
    for price in [1., 50., 1.] {
        vm.invoke(
            set_cost.clone(),
            &[this.clone(), Value::I32(3), Value::F32(price)],
        )?;
        let filter = vm.read_byref(&address)?;
        let start = e.layouts.new_vec3(vm, Vec3::new(-3., 0., 0.))?;
        let end = e.layouts.new_vec3(vm, Vec3::new(3., 0., 0.))?;
        ensure!(
            vm.invoke(calc.clone(), &[start, end, filter, path.clone()])? == Some(Value::I32(1))
        );
        let result = vm
            .invoke(get.clone(), std::slice::from_ref(&path))?
            .context("filtered corners")?;
        let mut max_z = 0.0f32;
        for value in vm.array_values(&result)? {
            max_z = max_z.max(e.layouts.vec3(vm, &value)?.z.abs());
        }
        ensure!(
            if price == 1. {
                max_z < 0.2
            } else {
                max_z > 1.7
            },
            "area cost {price}, path |z| {max_z}"
        );
    }
    Ok(())
}
