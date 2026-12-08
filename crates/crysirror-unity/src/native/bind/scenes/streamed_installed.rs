// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind::scenes, world::Kind};
use crysirror_dotnet::clr::{Value, metadata::TypeSig};
use std::{collections::BTreeSet, path::PathBuf};

#[test]
#[ignore = "set UNITY_AI_DATA and UNITY_QA_STATE for the original 2018 streamed title scenes"]
fn installed_ai_loads_streamed_title_and_map_by_name_and_path() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_AI_DATA").context("UNITY_AI_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let c = ClientId(1);
    vfs.register(c, "unity", "streamed-scene")?;
    let live = Live::start(
        prepare(
            Config {
                data_dir: data.file_name().unwrap().to_str().unwrap().to_string(),
                backend: Backend::Mono,
                canvas: None,
            },
            vfs.storage(c)?,
            Cancellation::default(),
        )?,
        0,
    )?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let class = "UnityEngine.Application";
    let ty = e.managed_type(&vm, class)?;
    let app = vm.assembly(ty.assembly)?;
    let can = app
        .type_def(ty.token)?
        .methods
        .iter()
        .find(|&&t| {
            app.method(t).is_ok_and(|m| {
                m.name == "CanStreamedLevelBeLoaded" && m.signature.params == [TypeSig::String]
            })
        })
        .copied()
        .context("original name overload")?;
    let can = MethodHandle::new(ty.assembly, can);
    let available = |vm: &mut Runtime, name: &str| -> Result<bool> {
        let n = Value::Object(vm.string(name)?);
        Ok(vm
            .invoke(can.clone(), &[n])?
            .context("availability")?
            .as_i32()?
            != 0)
    };
    let scene_path = "Assets/in-house/assetbundle/title/scene/Title_Load.unity";
    assert!(!available(&mut vm, "Title_Load")?);
    let class = "UnityEngine.AssetBundle";
    let ab = e.managed_type(&vm, class)?;
    let open = vm.find_method(ab.assembly, class, "LoadFromFile", 1)?;
    let paths = vm.find_method(ab.assembly, class, "GetAllScenePaths", 0)?;
    let close = vm.find_method(ab.assembly, class, "Unload", 1)?;
    let mut bundles = Vec::new();
    for (file, expected) in [
        ("abdata/title/scene/title_load.unity3d", scene_path),
        (
            "abdata/map/scene/map_title.unity3d",
            "Assets/in-house/assetbundle/map/scene/title/map_title.unity",
        ),
    ] {
        let p = Value::Object(vm.string(&format!("C:/game/{file}"))?);
        let obj = vm
            .invoke(open.clone(), &[p])?
            .context("loaded original bundle")?;
        ensure!(!obj.is_null(), "failed opening {file}");
        let names = vm
            .invoke(paths.clone(), std::slice::from_ref(&obj))?
            .context("scene paths")?;
        let names = vm.array_values(&names)?;
        assert!(
            names
                .iter()
                .any(|v| crate::native::text(&vm, v).ok().as_deref() == Some(expected))
        );
        bundles.push(obj);
    }
    assert!(available(&mut vm, scene_path)?);
    assert!(available(&mut vm, "map_title")?);
    assert!(!available(&mut vm, "title_load")?);
    assert!(!available(&mut vm, "no_such_scene")?);
    let sm = "UnityEngine.SceneManagement.SceneManager";
    let ty = e.managed_type(&vm, sm)?;
    let asm = vm.assembly(ty.assembly)?;
    let load = asm
        .type_def(ty.token)?
        .methods
        .iter()
        .copied()
        .find(|&t| {
            asm.method(t).is_ok_and(|m| {
                m.name == "LoadSceneAsync"
                    && m.signature.params.len() == 2
                    && m.signature.params[0] == TypeSig::String
            })
        })
        .context("LoadSceneAsync(name, mode)")?;
    let load = MethodHandle::new(ty.assembly, load);
    let before = e.world()?.active_scene;
    let mut instances = Vec::new();
    for (name, short, additive, expected) in [
        (scene_path, "Title_Load", false, 383usize),
        ("map_title", "map_title", true, 611),
        ("map_title", "map_title", true, 611),
    ] {
        let n = Value::Object(vm.string(name)?);
        let operation = vm
            .invoke(load.clone(), &[n, Value::I32(i32::from(additive))])?
            .context("load operation")?;
        ensure!(!operation.is_null(), "{name} yielded no operation");
        let op = match vm.get_field(operation.as_object()?, "m_Ptr")? {
            Value::NativeInt(p) => p,
            _ => bail!("operation handle"),
        };
        // A cached Scene struct survives activation. AI's Manager.Scene
        // reads this handle once then captures it in a WaitWhile delegate.
        let pending=e.world()?.scenes.iter().rev().find(|s|s.name==short && !s.loaded)
            .map(|s|s.handle).context("queued streamed scene handle")?;
        e.with_op(op, |o| o.allow_activation = false)?;
        scenes::process_requests(e, &mut vm)?;
        assert!(!e.with_op(op, |o| o.done)?);
        e.with_op(op, |o| o.allow_activation = true)?;
        scenes::process_requests(e, &mut vm)?;
        assert!(e.with_op(op, |o| o.done && o.progress == 1.)?);
        let w = e.world()?;
        let loaded = w
            .scenes
            .iter()
            .rev()
            .find(|s| s.name == short && s.loaded)
            .context("published scene")?;
        assert_eq!(loaded.build_index, -1);
        assert_eq!(loaded.handle,pending);
        assert_ne!(loaded.handle, before);
        if !additive {
            assert_eq!(w.active_scene, loaded.handle);
        } else {
            assert_eq!(
                w.scene(w.active_scene).map(|s| s.name.as_str()),
                Some("Title_Load")
            );
        }
        let objects: BTreeSet<_> = w
            .objects
            .iter()
            .filter_map(|(&id, o)| {
                matches!(&o.kind,Kind::GameObject(g) if g.scene==loaded.handle).then_some(id)
            })
            .collect();
        // Lifecycle may create extra objects, but all original GO records
        // originate in this scene file instead of its shared-assets sibling.
        let file = loaded.source_file.context("source scene")?;
        let object_count = e.files()?.files[file]
            .file
            .objects
            .iter()
            .filter(|i| i.class_id == 1)
            .count();
        assert_eq!(object_count, expected);
        assert!(!loaded.roots.is_empty());
        ensure!(!objects.is_empty(), "empty scene");
        if short == "map_title" {
            instances.push((loaded.handle, objects, loaded.roots.clone()));
        }
        eprintln!(
            "loaded {short}: {object_count} source GameObjects, {} roots; handle {}",
            loaded.roots.len(),
            loaded.handle
        );
    }
    assert_ne!(instances[0].0, instances[1].0);
    assert!(instances[0].1.is_disjoint(&instances[1].1));
    assert_eq!(instances[0].2.len(), instances[1].2.len());
    let ty = e.managed_type(&vm, sm)?;
    let asm = vm.assembly(ty.assembly)?;
    let unload = asm
        .type_def(ty.token)?
        .methods
        .iter()
        .copied()
        .find(|&t| {
            asm.method(t).is_ok_and(|m| {
                m.name == "UnloadSceneAsync" && m.signature.params == [TypeSig::String]
            })
        })
        .context("UnloadSceneAsync(string)")?;
    let map_name = Value::Object(vm.string("map_title")?);
    let operation = vm
        .invoke(MethodHandle::new(ty.assembly, unload), &[map_name])?
        .context("unload op")?;
    let op = match vm.get_field(operation.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => p,
        _ => bail!("unload handle"),
    };
    assert!(!e.with_op(op, |o| o.done)?);
    assert!(e.world()?.scene(instances[0].0).is_some());
    scenes::process_requests(e, &mut vm)?;
    assert!(e.with_op(op, |o| o.done)?);
    assert!(e.world()?.scene(instances[0].0).is_none());
    assert!(e.world()?.scene(instances[1].0).is_some_and(|s| s.loaded));
    vm.invoke(close, &[bundles.remove(0), Value::I32(0)])?;
    assert!(!available(&mut vm, scene_path)?);
    assert!(
        e.world()?
            .scenes
            .iter()
            .any(|s| s.name == "Title_Load" && s.loaded)
    );
    Ok(())
}

#[test]
#[ignore = "set UNITY_SCENE_DATA, UNITY_SCENE_BUNDLE, UNITY_SCENE_NAME, and UNITY_QA_STATE"]
fn installed_scene_availability_follows_the_loaded_bundle_and_build_settings() -> Result<()> {
    let data = PathBuf::from(std::env::var("UNITY_SCENE_DATA")?);
    let qa = PathBuf::from(std::env::var("UNITY_QA_STATE")?);
    let name = std::env::var("UNITY_SCENE_NAME")?;
    let filename = std::env::var("UNITY_SCENE_BUNDLE")?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "scene-availability")?;
    let boot = prepare(
        Config {
            data_dir: data.file_name().unwrap().to_str().unwrap().into(),
            backend: Backend::Mono,
            canvas: None,
        },
        vfs.storage(client)?,
        Cancellation::default(),
    )?;
    let live = Live::start(boot, 0)?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let app = e.managed_type(&vm, "UnityEngine.Application")?;
    let asm = vm.assembly(app.assembly)?;
    let methods = asm.type_def(app.token)?.methods.clone();
    let api = |sig: TypeSig| -> Result<MethodHandle> {
        let token = methods
            .iter()
            .copied()
            .find(|&t| {
                asm.method(t).is_ok_and(|m| {
                    m.name == "CanStreamedLevelBeLoaded" && m.signature.params == [sig.clone()]
                })
            })
            .context("typed CanStreamedLevelBeLoaded overload")?;
        Ok(MethodHandle::new(app.assembly, token))
    };
    let by_index = api(TypeSig::I4)?;
    let by_name = api(TypeSig::String)?;
    let by_name_native = methods
        .iter()
        .copied()
        .find(|&t| {
            asm.method(t)
                .is_ok_and(|m| m.name == "CanStreamedLevelBeLoadedByName")
        })
        .map(|t| MethodHandle::new(app.assembly, t));
    let lookup = |vm: &mut Runtime, method: &MethodHandle, arg: &Value| -> Result<bool> {
        Ok(vm
            .invoke(method.clone(), std::slice::from_ref(arg))?
            .context("result")?
            .as_i32()?
            != 0)
    };
    assert!(lookup(&mut vm, &by_index, &Value::I32(0))?);
    assert!(!lookup(&mut vm, &by_index, &Value::I32(-1))?);
    let key = Value::Object(vm.string(&name)?);
    assert!(!lookup(&mut vm, &by_name, &key)?);
    let bundle_type = e.managed_type(&vm, "UnityEngine.AssetBundle")?;
    let get = vm.find_method(
        bundle_type.assembly,
        "UnityEngine.AssetBundle",
        "LoadFromFile",
        1,
    )?;
    let path = Value::Object(vm.string(&format!("C:/game/{filename}"))?);
    let bundle = vm.invoke(get, &[path])?.context("bundle")?;
    ensure!(!bundle.is_null(), "scene bundle open failed");
    assert!(lookup(&mut vm, &by_name, &key)?);
    if let Some(native) = by_name_native {
        assert!(lookup(&mut vm, &native, &key)?);
    }
    let unload = vm.find_method(bundle_type.assembly, "UnityEngine.AssetBundle", "Unload", 1)?;
    vm.invoke(unload, &[bundle, Value::I32(0)])?;
    assert!(!lookup(&mut vm, &by_name, &key)?);
    eprintln!(
        "{} {name}: real name and build-index availability passed",
        e.unity_version
    );
    Ok(())
}
