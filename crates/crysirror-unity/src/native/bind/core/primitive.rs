// SPDX-License-Identifier: MPL-2.0
//! GameObject.CreatePrimitive uses the player's own shared mesh assets.
use super::{Engine, R, Shared, add_component, create_game_object, host, loader, on};
use crate::native::{anyhow_err, assets::Source, bind::props, lifecycle};
use crysirror_dotnet::clr::{Runtime, Value};

const PRIMITIVES: [(&str, &str); 6] = [
    ("Sphere", "SphereCollider"),
    ("Capsule", "CapsuleCollider"),
    ("Cylinder", "CapsuleCollider"),
    ("Cube", "BoxCollider"),
    ("Plane", "MeshCollider"),
    ("Quad", "MeshCollider"),
];

fn asset(
    e: &Engine,
    vm: &mut Runtime,
    file: &str,
    id: i64,
    class: i32,
    name: &str,
) -> R<Option<i32>> {
    let mut files = e.files()?;
    let file = files.player_file(file).map_err(anyhow_err)?;
    let data = &files.files[file].file;
    let Some(info) = data.object(id).filter(|o| o.class_id == class) else {
        return Ok(None);
    };
    // The IDs are Unity built-ins. Verify the shipped object's name and type
    // before using them; do not manufacture geometry in their absence.
    let raw = data.bytes(info).map_err(anyhow_err)?;
    if crate::Reader::new(&raw).string().map_err(anyhow_err)? != name {
        return Ok(None);
    }
    drop(files);
    loader::load(e, vm, Source { file, path_id: id })
}

fn create(e: &Engine, vm: &mut Runtime, kind: i32) -> R<Value> {
    let n = usize::try_from(kind).map_err(|_| host("invalid Unity PrimitiveType"))?;
    let &(name, collider) = PRIMITIVES
        .get(n)
        .ok_or_else(|| host("invalid Unity PrimitiveType"))?;
    let pid = [10207, 10208, 10206, 10202, 10209, 10210][n];
    let mesh = asset(e, vm, "library/unity default resources", pid, 43, name)?
        .ok_or_else(|| host(format!("no built-in {name} mesh in player resources")))?;
    let mesh = e.world()?.wrapper(mesh)?;
    let filter = e.managed_type(vm, "UnityEngine.MeshFilter")?;
    let renderer = e.managed_type(vm, "UnityEngine.MeshRenderer")?;
    let physics = e.managed_type(vm, &format!("UnityEngine.{collider}"))?;
    let go = create_game_object(e, vm, None, name, false)?;
    let init = (|| -> R<()> {
        let f = add_component(e, vm, go, &filter)?;
        props::set_object(e, f, "m_Mesh", &mesh)?;
        let r = add_component(e, vm, go, &renderer)?;
        // Some stripped distributions omit the built-in default material.
        if let Some(mat) = asset(
            e,
            vm,
            "resources/unity_builtin_extra",
            10303,
            21,
            "Default-Material",
        )? {
            super::super::renderer::set_shared(e, r, &[Some(mat)])?;
        }
        let c = add_component(e, vm, go, &physics)?;
        use crate::managed::Value as Field;
        props::update_fields(e, c, |fields| {
            props::set_field(fields, "m_Enabled", Field::Bool(true));
            match collider {
                "BoxCollider" => props::set_field(fields, "m_Size", Field::Floats(vec![1.; 3])),
                "SphereCollider" | "CapsuleCollider" => {
                    props::set_field(fields, "m_Radius", Field::Float(0.5));
                    if collider == "CapsuleCollider" {
                        props::set_field(fields, "m_Height", Field::Float(2.0));
                        props::set_field(fields, "m_Direction", Field::Int(1));
                    }
                }
                _ => {}
            }
        })?;
        if collider == "MeshCollider" {
            props::set_object(e, c, "m_Mesh", &mesh)?;
        }
        Ok(())
    })();
    if let Err(err) = init {
        lifecycle::destroy_now(e, vm, go)?;
        return Err(err);
    }
    e.world()?.wrapper(go)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        "UnityEngine.GameObject",
        &["CreatePrimitive"],
        1,
        true,
        |e, vm, a| create(e, vm, a[0].as_i32()?).map(Some),
    );
}
