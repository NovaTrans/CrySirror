// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::bind::core::{add_component, create_game_object};
use crysirror_dotnet::clr::Value;
use std::path::PathBuf;

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_physics_raycast_and_overlap() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_MONO_DATA").context("UNITY_MONO_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let client = ClientId(1);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    vfs.register(client, "unity", "physics")?;
    let config = Config {
        data_dir: data
            .file_name()
            .and_then(|n| n.to_str())
            .context("data dir")?
            .into(),
        backend: Backend::Mono,
        canvas: None,
    };
    let live = Live::start(
        prepare(config, vfs.storage(client)?, Cancellation::default())?,
        0,
    )?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let go = create_game_object(e, &mut vm, None, "Physics query fixture", false)?;
    let tr = e.world()?.transform_of(go)?;
    {
        let mut w = e.world()?;
        w.go_mut(go)?.layer = 31;
        w.tr_mut(tr)?.position = glam::Vec3::new(10000., 0., 0.);
    }
    let box_ty = e.managed_type(&vm, "UnityEngine.BoxCollider")?;
    let collider = add_component(e, &mut vm, go, &box_ty)?;
    let origin = e
        .layouts
        .new_vec3(&mut vm, glam::Vec3::new(10000., 0., -3.))?;
    let inside = e
        .layouts
        .new_vec3(&mut vm, glam::Vec3::new(10000., 0., 0.))?;
    let direction = e.layouts.new_vec3(&mut vm, glam::Vec3::Z)?;
    let phys = e.managed_type(&vm, "UnityEngine.Physics")?;
    let query = |vm: &mut Runtime, origin: &Value| -> Result<Vec<Value>> {
        let value = vm
            .invoke_static(
                phys.assembly,
                "UnityEngine.Physics",
                "RaycastAll",
                &[
                    origin.clone(),
                    direction.clone(),
                    Value::F32(10.),
                    Value::I32(i32::MIN),
                    Value::I32(1),
                ],
            )?
            .context("RaycastAll returned void")?;
        Ok(vm.array_values(&value)?)
    };
    let hits = query(&mut vm, &origin)?;
    ensure!(hits.len() == 1, "expected one hit, got {}", hits.len());
    let Value::Struct(hit) = &hits[0] else {
        bail!("missing RaycastHit")
    };
    let field = |name: &str| {
        hit.fields.iter().find_map(|(f, v)| {
            vm.assembly(f.assembly)
                .ok()?
                .field(f.token)
                .ok()
                .filter(|d| d.name == name)
                .map(|_| v)
        })
    };
    ensure!(
        matches!(field("m_Distance"), Some(Value::F32(x)) if (*x-2.5).abs()<0.0001),
        "wrong hit distance"
    );
    let identity = field("m_Collider").context("collider field")?;
    ensure!(
        matches!(identity,Value::I32(x) if *x==collider)
            || e.world()?.try_id(identity) == Some(collider),
        "wrong collider identity"
    );
    ensure!(
        query(&mut vm, &inside)?.is_empty(),
        "origin within box hit itself"
    );
    crate::native::bind::props::update_fields(e, collider, |f| {
        crate::native::bind::props::set_field(f, "m_IsTrigger", crate::managed::Value::Bool(true))
    })?;
    ensure!(
        query(&mut vm, &origin)?.is_empty(),
        "ignore-trigger query hit trigger"
    );
    let array = vm
        .invoke_static(
            phys.assembly,
            "UnityEngine.Physics",
            "OverlapSphere",
            &[inside, Value::F32(0.2), Value::I32(i32::MIN), Value::I32(2)],
        )?
        .context("OverlapSphere returned void")?;
    let overlaps = vm.array_values(&array)?;
    ensure!(
        overlaps.len() == 1 && e.world()?.try_id(&overlaps[0]) == Some(collider),
        "trigger overlap identity"
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE select a retail profile and isolated storage"]
fn installed_rigidbody_fixed_step() -> Result<()> {
    use crate::native::bind::physics::body;
    use glam::Vec3;
    let (live, _) = super::installed_profiles::boot("rigidbody")?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let rb = e.managed_type(&vm, "UnityEngine.Rigidbody")?;
    let col = e.managed_type(&vm, "UnityEngine.BoxCollider")?;
    let floor = create_game_object(e, &mut vm, None, "Rigid floor", false)?;
    let actor = create_game_object(e, &mut vm, None, "Rigid actor", false)?;
    let tr = e.world()?.transform_of(actor)?;
    {
        let mut w = e.world()?;
        let floor_tr = w.transform_of(floor)?;
        w.tr_mut(floor_tr)?.position = Vec3::new(10000., -0.5, 0.);
        w.tr_mut(floor_tr)?.scale = Vec3::new(100., 1., 100.);
        w.tr_mut(tr)?.position = Vec3::new(10000., 3., 0.);
    }
    add_component(e, &mut vm, floor, &col)?;
    let actor_collider = add_component(e, &mut vm, actor, &col)?;
    let id = add_component(e, &mut vm, actor, &rb)?;
    let receiver = e.world()?.wrapper(id)?;
    let collider_ty = e.managed_type(&vm, "UnityEngine.Collider")?;
    let attached = vm.find_method(
        collider_ty.assembly,
        "UnityEngine.Collider",
        "get_attachedRigidbody",
        0,
    )?;
    let col_receiver = e.world()?.wrapper(actor_collider)?;
    let attached = vm
        .invoke(attached, &[col_receiver])?
        .context("collider owner")?;
    ensure!(e.world()?.id(&attached)? == id);
    let physics = e.managed_type(&vm, "UnityEngine.Physics")?;
    let global = |vm: &mut Runtime, name: &str, args: &[Value]| -> Result<Option<Value>> {
        Ok(vm.invoke_static(physics.assembly, "UnityEngine.Physics", name, args)?)
    };
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let m = vm.find_method(rb.assembly, "UnityEngine.Rigidbody", name, args.len())?;
        let mut values = vec![receiver.clone()];
        values.extend_from_slice(args);
        Ok(vm.invoke(m, &values)?)
    };
    let get_vec = |vm: &mut Runtime, name: &str| -> Result<Vec3> {
        let v = call(vm, name, &[])?.context("null Rigidbody vector")?;
        Ok(e.layouts.vec3(vm, &v)?)
    };
    let vec = |vm: &mut Runtime, v| -> Result<Value> { Ok(e.layouts.new_vec3(vm, v)?) };
    let zero = vec(&mut vm, Vec3::ZERO)?;
    let force = vec(&mut vm, Vec3::X * 10.)?;
    let dt = e.clock()?.fixed_delta;
    call(&mut vm, "set_useGravity", &[Value::I32(0)])?;
    call(&mut vm, "set_mass", &[Value::F32(2.)])?;
    for (mode, expected) in [(0, 5. * dt), (1, 5.), (2, 10.), (5, 10. * dt)] {
        call(&mut vm, "set_velocity", std::slice::from_ref(&zero))?;
        call(&mut vm, "AddForce", &[force.clone(), Value::I32(mode)])?;
        ensure!(
            get_vec(&mut vm, "get_velocity")?.length() < 1e-5,
            "force applied before fixed step"
        );
        for _ in 0..2 {
            body::fixed(e, &mut vm)?;
            let actual = get_vec(&mut vm, "get_velocity")?;
            ensure!(
                actual.abs_diff_eq(Vec3::X * expected, 1e-4),
                "mode {mode}: {actual:?}, expected {expected}"
            );
        }
    }
    // Source lies three units from the nearest box face. Radius six gives
    // exactly half the input magnitude independent of this actor's mass.
    call(&mut vm, "set_velocity", std::slice::from_ref(&zero))?;
    let center = get_vec(&mut vm, "get_position")?;
    let source = vec(&mut vm, center - Vec3::X * 3.5)?;
    let nearest = call(
        &mut vm,
        "ClosestPointOnBounds",
        std::slice::from_ref(&source),
    )?
    .context("closest bounds")?;
    ensure!(
        e.layouts
            .vec3(&mut vm, &nearest)?
            .abs_diff_eq(center - Vec3::X * 0.5, 1e-4)
    );
    call(
        &mut vm,
        "AddExplosionForce",
        &[
            Value::F32(8.),
            source,
            Value::F32(6.),
            Value::F32(0.),
            Value::I32(2),
        ],
    )?;
    body::fixed(e, &mut vm)?;
    ensure!(
        get_vec(&mut vm, "get_velocity")?.abs_diff_eq(Vec3::X * 4., 1e-4),
        "explosion attenuation"
    );
    let quarter = e.layouts.make(
        &mut vm,
        "UnityEngine.Quaternion",
        &glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2).to_array(),
    )?;
    call(&mut vm, "set_rotation", &[quarter.clone()])?;
    call(&mut vm, "set_velocity", std::slice::from_ref(&zero))?;
    let local_force = vec(&mut vm, Vec3::Z * 2.)?;
    call(&mut vm, "AddRelativeForce", &[local_force, Value::I32(1)])?;
    body::fixed(e, &mut vm)?;
    ensure!(
        get_vec(&mut vm, "get_velocity")?.abs_diff_eq(Vec3::X, 1e-4),
        "relative impulse axes"
    );
    let pos = get_vec(&mut vm, "get_position")? + Vec3::Y;
    let above = vec(&mut vm, pos)?;
    call(
        &mut vm,
        "AddForceAtPosition",
        &[force.clone(), above, Value::I32(1)],
    )?;
    body::fixed(e, &mut vm)?;
    ensure!(
        get_vec(&mut vm, "get_angularVelocity")?.z < -1.,
        "off-center impulse lost torque"
    );
    call(&mut vm, "set_rotation", &[quarter.clone()])?;
    call(&mut vm, "set_angularDrag", &[Value::F32(0.)])?;
    call(&mut vm, "set_angularVelocity", std::slice::from_ref(&zero))?;
    let torque = vec(&mut vm, Vec3::Z)?;
    call(&mut vm, "AddRelativeTorque", &[torque, Value::I32(2)])?;
    body::fixed(e, &mut vm)?;
    ensure!(
        get_vec(&mut vm, "get_angularVelocity")?.abs_diff_eq(Vec3::X, 1e-4),
        "relative torque axes"
    );
    let spin = vec(&mut vm, Vec3::Y * 2.)?;
    let advect = vec(&mut vm, Vec3::X * 3.)?;
    let tip = vec(&mut vm, Vec3::Z)?;
    call(&mut vm, "set_velocity", &[advect])?;
    call(&mut vm, "set_angularVelocity", &[spin])?;
    let point =
        call(&mut vm, "GetRelativePointVelocity", &[tip])?.context("relative point velocity")?;
    ensure!(
        e.layouts
            .vec3(&mut vm, &point)?
            .abs_diff_eq(Vec3::X * 5., 1e-4)
    );
    call(&mut vm, "Sleep", &[])?;
    call(&mut vm, "AddForce", &[zero.clone(), Value::I32(1)])?;
    ensure!(call(&mut vm, "IsSleeping", &[])? == Some(Value::I32(1)));
    call(&mut vm, "AddForce", &[force, Value::I32(1)])?;
    ensure!(call(&mut vm, "IsSleeping", &[])? == Some(Value::I32(0)));
    call(&mut vm, "Sleep", &[])?;
    call(&mut vm, "WakeUp", &[])?;
    call(&mut vm, "set_useGravity", &[Value::I32(1)])?;
    for _ in 0..180 {
        body::fixed(e, &mut vm)?;
    }
    let p = get_vec(&mut vm, "get_position")?;
    ensure!((p.y - 0.5).abs() < 0.025, "resting body was at {p:?}");
    ensure!((e.world()?.world_matrix(tr)?.w_axis.y - p.y).abs() < 1e-5);
    ensure!(
        get_vec(&mut vm, "get_velocity")?.y.abs() < 0.02,
        "box did not rest on floor"
    );
    call(&mut vm, "set_isKinematic", &[Value::I32(1)])?;
    let dest = vec(&mut vm, p + Vec3::Y * 2.)?;
    call(&mut vm, "MovePosition", &[dest])?;
    call(&mut vm, "MoveRotation", &[quarter.clone()])?;
    ensure!(
        get_vec(&mut vm, "get_position")?.abs_diff_eq(p, 1e-3),
        "kinematic target applied before step"
    );
    body::fixed(e, &mut vm)?;
    ensure!(get_vec(&mut vm, "get_position")?.abs_diff_eq(p + Vec3::Y * 2., 1e-3));
    let rot = call(&mut vm, "get_rotation", &[])?.context("kinematic rotation")?;
    let actual = e.layouts.quat(&mut vm, &rot)?;
    let goal = e.layouts.quat(&mut vm, &quarter)?;
    ensure!(actual.dot(goal).abs() > 0.9999, "kinematic rotation target");
    call(&mut vm, "set_isKinematic", &[Value::I32(0)])?;
    call(&mut vm, "set_useGravity", &[Value::I32(0)])?;
    let up = vec(&mut vm, Vec3::Y)?;
    call(&mut vm, "set_velocity", &[up])?;
    global(&mut vm, "set_autoSimulation", &[Value::I32(0)])?;
    let before = get_vec(&mut vm, "get_position")?;
    body::fixed(e, &mut vm)?;
    ensure!(get_vec(&mut vm, "get_position")?.abs_diff_eq(before, 1e-5));
    global(&mut vm, "Simulate", &[Value::F32(0.125)])?;
    ensure!(
        get_vec(&mut vm, "get_position")?.abs_diff_eq(before + Vec3::Y * 0.125, 1e-3),
        "manual step size"
    );
    global(&mut vm, "set_autoSimulation", &[Value::I32(1)])?;
    global(
        &mut vm,
        "IgnoreLayerCollision",
        &[Value::I32(0), Value::I32(0), Value::I32(1)],
    )?;
    ensure!(
        global(
            &mut vm,
            "GetIgnoreLayerCollision",
            &[Value::I32(0), Value::I32(0)]
        )? == Some(Value::I32(1))
    );
    call(&mut vm, "set_useGravity", &[Value::I32(1)])?;
    for _ in 0..120 {
        body::fixed(e, &mut vm)?;
    }
    ensure!(
        get_vec(&mut vm, "get_position")?.y < -2.,
        "ignored layer still collided with floor"
    );
    Ok(())
}
