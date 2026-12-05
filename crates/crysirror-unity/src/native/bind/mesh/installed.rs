// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    bundle::Bundle,
    native::{assets::Source, loader, text},
};
use crysirror_dotnet::clr::Value;
use std::path::PathBuf;

/// Reads one owner's original skinned Mesh, then edits the transient object
/// via its installed UnityEngine.Mesh assembly. No player frames or user saves.
#[test]
#[ignore = "set UNITY_SKIN_DATA, UNITY_SKIN_BUNDLE and UNITY_QA_STATE"]
fn installed_skin_channels_round_trip_through_managed_mesh() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_SKIN_DATA").context("UNITY_SKIN_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "mesh")?;
    let storage = vfs.storage(client)?;
    let path = VfsPath::new(Mount::Asset, &std::env::var("UNITY_SKIN_BUNDLE")?)?;
    let bundle = Bundle::open(storage.open_asset(&path)?)?;
    let boot = prepare(
        Config {
            data_dir: data.file_name().unwrap().to_str().unwrap().to_owned(),
            backend: Backend::Mono,
            canvas: None,
        },
        storage,
        Cancellation::default(),
    )?;
    let live = Live::start(boot, 0)?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let (src, vertices, bones, name) = {
        let mut files = e.files()?;
        let index = files.open_bundle(&path, bundle)?;
        let mut result = None;
        for &file in &files.bundles[index].files {
            let sf = &files.files[file].file;
            for info in sf.objects.iter().filter(|i| i.class_id == 43) {
                let f = sf.decode(info)?;
                let n = f.array("m_BindPose").unwrap_or_default().len();
                if n > 0 {
                    let count = f
                        .fields("m_VertexData")
                        .and_then(|v| v.int("m_VertexCount"))
                        .context("vertex count")?;
                    result = Some((
                        Source {
                            file,
                            path_id: info.path_id,
                        },
                        count as usize,
                        n,
                        f.string("m_Name").unwrap_or("").to_owned(),
                    ));
                    break;
                }
            }
            if result.is_some() {
                break;
            }
        }
        result.context("bundle has no mesh with inverse bind matrices")?
    };
    let id = loader::load(e, &mut vm, src)?.context("mesh")?;
    let (w, assembly) = {
        let world = e.world()?;
        (world.wrapper(id)?, world.obj(id)?.ty.assembly)
    };
    let call = |vm: &mut Runtime, method: &str, params: &[Value]| -> Result<Value> {
        let m = vm.find_method(assembly, "UnityEngine.Mesh", method, params.len())?;
        let mut args = vec![w.clone()];
        args.extend_from_slice(params);
        Ok(vm.invoke(m, &args)?.unwrap_or(Value::Null))
    };
    let poses = call(&mut vm, "get_bindposes", &[])?;
    assert_eq!(vm.array_values(&poses)?.len(), bones);
    assert_eq!(
        call(&mut vm, "GetBindposeCount", &[])?.as_i32()? as usize,
        bones
    );
    let weights = call(&mut vm, "get_boneWeights", &[])?;
    let values = vm.array_values(&weights)?;
    assert_eq!(values.len(), vertices);
    let mut used = std::collections::BTreeSet::new();
    for v in &values {
        let row = e.layouts.read(&mut vm, "UnityEngine.BoneWeight", v)?;
        assert!((row[..4].iter().sum::<f32>() - 1.).abs() < 0.002);
        for i in 0..4 {
            if row[i] > 0. {
                assert!((0. ..bones as f32).contains(&row[4 + i]));
                used.insert(row[4 + i] as i32);
            }
        }
    }
    assert!(used.len() > 1);
    call(&mut vm, "set_boneWeights", &[weights])?;
    call(&mut vm, "set_bindposes", &[poses])?;
    call(&mut vm, "ClearBlendShapes", &[])?;
    assert_eq!(call(&mut vm, "get_blendShapeCount", &[])?.as_i32()?, 0);
    let ty = e.layouts.get(&mut vm, "UnityEngine.Vector3")?.ty;
    let zero = e.layouts.new_vec3(&mut vm, glam::Vec3::ZERO)?;
    let mut delta = vec![zero.clone(); vertices];
    delta[vertices - 1] = e.layouts.new_vec3(&mut vm, glam::Vec3::Y)?;
    let input = Value::Object(vm.new_array(ty.clone(), delta)?);
    let output = Value::Object(vm.new_array(ty, vec![zero; vertices])?);
    let label = Value::Object(vm.string("mesh-test")?);
    call(
        &mut vm,
        "AddBlendShapeFrame",
        &[
            label.clone(),
            Value::F32(100.),
            input,
            Value::Null,
            Value::Null,
        ],
    )?;
    assert_eq!(call(&mut vm, "get_blendShapeCount", &[])?.as_i32()?, 1);
    assert_eq!(call(&mut vm, "GetBlendShapeIndex", &[label])?.as_i32()?, 0);
    let result = call(&mut vm, "GetBlendShapeName", &[Value::I32(0)])?;
    assert_eq!(text(&vm, &result)?, "mesh-test");
    assert_eq!(
        call(&mut vm, "GetBlendShapeFrameCount", &[Value::I32(0)])?.as_i32()?,
        1
    );
    assert!(matches!(
        call(
            &mut vm,
            "GetBlendShapeFrameWeight",
            &[Value::I32(0), Value::I32(0)]
        )?,
        Value::F32(100.)
    ));
    call(
        &mut vm,
        "GetBlendShapeFrameVertices",
        &[
            Value::I32(0),
            Value::I32(0),
            output.clone(),
            Value::Null,
            Value::Null,
        ],
    )?;
    let v = vm.array_values(&output)?;
    assert_eq!(e.layouts.vec3(&mut vm, &v[0])?, glam::Vec3::ZERO);
    assert_eq!(e.layouts.vec3(&mut vm, &v[vertices - 1])?, glam::Vec3::Y);
    eprintln!(
        "{} {}: {vertices} original weighted vertices, {bones} bind poses, {} active joints; managed shape read/write passed",
        e.unity_version,
        name,
        used.len()
    );
    Ok(())
}
