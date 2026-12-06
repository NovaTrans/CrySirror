// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_dotnet::clr::Value;
use std::path::PathBuf;

#[path = "bind/nav_settings/installed.rs"]
mod installed_baked_nav;
#[path = "bind/nav_settings/installed_paths.rs"]
mod installed_paths;
use installed_paths::{verify_agent_owner, verify_filtered_corridor, verify_markup_root, verify_runtime_links};
#[path = "bind/runtime/installed_ime.rs"]
mod installed_ime;
#[path = "bind/material/installed_mips.rs"]
mod installed_mips;
#[path = "bind/material/installed_sprite.rs"]
mod installed_sprite;
#[path = "bind/installed_memory.rs"]
mod installed_memory;

pub(super) fn boot(profile: &str) -> Result<(Live, PathBuf)> {
    let data = PathBuf::from(std::env::var_os("UNITY_MONO_DATA").context("UNITY_MONO_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", profile)?;
    let dir = data
        .file_name()
        .and_then(|s| s.to_str())
        .context("data directory")?;
    let live = Live::start(
        prepare(
            Config {
                data_dir: dir.to_owned(),
                backend: Backend::Mono,
                canvas: None,
            },
            vfs.storage(client)?,
            Cancellation::default(),
        )?,
        0,
    )?;
    Ok((live, data))
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_nav_and_quality_settings_match_project() -> Result<()> {
    let (live, _) = boot("settings")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let nav = e.managed_type(&vm, "UnityEngine.AI.NavMesh")?;
    let manager = |class: i32| -> Result<crate::managed::Fields> {
        let files = e.files()?;
        let (idx, f) = files
            .files
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == "globalgamemanagers")
            .context("global managers")?;
        let obj = f
            .file
            .objects
            .iter()
            .find(|o| o.class_id == class)
            .context("manager class")?;
        files.decode(crate::native::assets::Source {
            file: idx,
            path_id: obj.path_id,
        })
    };
    let fields = manager(126)?;
    let agents = fields.array("m_Settings").context("agent table")?;
    let names = fields.array("m_SettingNames").context("agent names")?;
    let count = vm.invoke_static(
        nav.assembly,
        "UnityEngine.AI.NavMesh",
        "GetSettingsCount",
        &[],
    )?;
    ensure!(
        count == Some(Value::I32(agents.len() as i32)) && !agents.is_empty(),
        "wrong agent count"
    );
    for (i, _) in agents.iter().enumerate() {
        let crate::managed::Value::Struct(orig) = &agents[i] else {
            anyhow::bail!("bad agent")
        };
        let id = orig.int("agentTypeID").context("agent ID")? as i32;
        let named = vm
            .invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                "GetSettingsNameFromID",
                &[Value::I32(id)],
            )?
            .context("null agent name")?;
        ensure!(names[i] == crate::managed::Value::String(crate::native::text(&mut vm, &named)?));
        for (method, idx) in [("GetSettingsByIndex", i as i32), ("GetSettingsByID", id)] {
            let Some(Value::Struct(s)) = vm.invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                method,
                &[Value::I32(idx)],
            )?
            else {
                anyhow::bail!("bad returned agent")
            };
            for (field, val) in &s.fields {
                match vm
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .name
                    .as_str()
                {
                    "m_AgentTypeID" => ensure!(val == &Value::I32(id)),
                    "m_AgentRadius" => ensure!(
                        val == &Value::F32(orig.float("agentRadius").context("radius")? as f32)
                    ),
                    _ => {}
                }
            }
        }
    }
    for (i, orig) in fields.array("areas").context("areas")?.iter().enumerate() {
        let crate::managed::Value::Struct(area) = orig else {
            continue;
        };
        let Some(name) = area.string("name").filter(|s| !s.is_empty()) else {
            continue;
        };
        let n = Value::Object(vm.string(name)?);
        ensure!(
            vm.invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                "GetAreaFromName",
                &[n]
            )? == Some(Value::I32(i as i32))
        );
        ensure!(
            vm.invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                "GetAreaCost",
                &[Value::I32(i as i32)]
            )? == Some(Value::F32(area.float("cost").context("cost")? as f32))
        );
    }
    let quality = manager(47)?;
    let qs = e.managed_type(&vm, "UnityEngine.QualitySettings")?;
    let levels = quality
        .array("m_QualitySettings")
        .context("quality levels")?;
    let raw = vm
        .invoke_static(qs.assembly, "UnityEngine.QualitySettings", "get_names", &[])?
        .context("quality names")?;
    let array = vm.array_values(&raw)?;
    ensure!(array.len() == levels.len() && !array.is_empty());
    for (i, n) in array.iter().enumerate() {
        let crate::managed::Value::Struct(fields) = &levels[i] else {
            anyhow::bail!("quality level")
        };
        ensure!(Some(crate::native::text(&mut vm, n)?.as_str()) == fields.string("name"));
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_audio_clip_round_trips_interleaved_frames_across_end() -> Result<()> {
    use crysirror_dotnet::clr::TypeHandle;
    let (live, _) = boot("clip")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let clip = e.managed_type(&vm, "UnityEngine.AudioClip")?;
    let name = Value::Object(vm.string("Stereo ring")?);
    let int = TypeHandle::builtin(8);
    let create = vm.find_method_by_signature(
        &clip,
        "Create",
        &[
            TypeHandle::builtin(14),
            int.clone(),
            int.clone(),
            int.clone(),
            TypeHandle::builtin(2),
        ],
    )?;
    let value = vm
        .invoke(
            create,
            &[
                name,
                Value::I32(3),
                Value::I32(2),
                Value::I32(8000),
                Value::I32(0),
            ],
        )?
        .context("AudioClip.Create")?;
    let _root = vm.root(value.as_object()?)?;
    for (method, n) in [
        ("get_channels", 2),
        ("get_frequency", 8000),
        ("get_samples", 3),
    ] {
        let method = vm.find_method_by_signature(&clip, method, &[])?;
        ensure!(vm.invoke(method, std::slice::from_ref(&value))? == Some(Value::I32(n)));
    }
    let float = TypeHandle::builtin(12);
    let array = vm.sz_array_type(&float)?;
    let write = vm.find_method_by_signature(&clip, "SetData", &[array.clone(), int.clone()])?;
    let read = vm.find_method_by_signature(&clip, "GetData", &[array, int])?;
    let source = Value::Object(vm.new_array(
        float.clone(),
        [0.25, -0.25, 0.5, -0.5].map(Value::F32).into(),
    )?);
    ensure!(vm.invoke(write, &[value.clone(), source, Value::I32(2)])? == Some(Value::I32(1)));
    let dst = Value::Object(vm.new_array(float, vec![Value::F32(1.); 6])?);
    let _root = vm.root(dst.as_object()?)?;
    ensure!(vm.invoke(read, &[value.clone(), dst.clone(), Value::I32(0)])? == Some(Value::I32(1)));
    ensure!(vm.array_values(&dst)? == [0.5, -0.5, 0., 0., 0.25, -0.25].map(Value::F32));
    let ty = e.managed_type(&vm, "UnityEngine.AudioSource")?;
    let go = crate::native::bind::core::create_game_object(e, &mut vm, None, "One-shot", false)?;
    let id = crate::native::bind::core::add_component(e, &mut vm, go, &ty)?;
    let source = e.world()?.wrapper(id)?;
    let once = vm.find_method_by_signature(&ty, "PlayOneShot", &[clip])?;
    vm.invoke(once, &[source.clone(), value])?;
    let playing = vm.find_method_by_signature(&ty, "get_isPlaying", &[])?;
    let args = std::slice::from_ref(&source);
    ensure!(vm.invoke(playing.clone(), args)? == Some(Value::I32(1)));
    for (name, expected) in [("Pause", 0), ("UnPause", 1), ("Stop", 0)] {
        let method = vm.find_method_by_signature(&ty, name, &[])?;
        vm.invoke(method, args)?;
        ensure!(
            vm.invoke(playing.clone(), args)? == Some(Value::I32(expected)),
            "{name}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_system_sound_bundle_supplies_audible_pcm() -> Result<()> {
    let (live, _) = boot("system-sound")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let path = crysirror_core::path::VfsPath::new(
        crysirror_core::path::Mount::Asset,
        "abdata/sound/data/systemse/00.unity3d",
    )?;
    let bundle = crate::bundle::Bundle::open(e.storage.open_asset(&path)?)?;
    let (file, id, rate, channels, load_type) = {
        let mut f = e.files()?;
        let bi = f.open_bundle(&path, bundle)?;
        let file = f.bundles[bi]
            .files
            .iter()
            .copied()
            .find(|&k| f.files[k].file.objects.iter().any(|o| o.class_id == 83))
            .context("sound file")?;
        let id = f.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 83)
            .context("AudioClip")?
            .path_id;
        let meta = f.decode(crate::native::assets::Source { file, path_id: id })?;
        (
            file,
            id,
            meta.int("m_Frequency").context("sample rate")?,
            meta.int("m_Channels").context("source channels")?,
            meta.int("m_LoadType").context("load mode")?,
        )
    };
    let clip = crate::native::loader::load_pptr(
        e,
        &mut vm,
        file,
        crate::PPtr {
            file_id: 0,
            path_id: id,
        },
    )?;
    let id = e.world()?.id(&clip)?;
    let (actual_rate, n, peak) = crate::native::bind::audio::output::decoded_clip_sample(e, id)?;
    ensure!(
        i64::from(actual_rate) == rate && n > 0 && peak > 1e-5,
        "inaudible AudioClip {n} frames at {actual_rate} Hz, peak {peak}"
    );
    eprintln!("installed system sound: {n} decoded frames at {actual_rate} Hz, peak {peak}");
    let ty = e.managed_type(&vm, "UnityEngine.AudioClip")?;
    let float = crysirror_dotnet::clr::TypeHandle::builtin(12);
    let array = vm.sz_array_type(&float)?;
    let get = vm.find_method_by_signature(
        &ty,
        "GetData",
        &[array, crysirror_dotnet::clr::TypeHandle::builtin(8)],
    )?;
    let len = n * usize::try_from(channels)?;
    let dst = Value::Object(vm.new_array(float, vec![Value::F32(0.75); len])?);
    let _keep = vm.root(dst.as_object()?)?;
    let result = vm.invoke(get, &[clip.clone(), dst.clone(), Value::I32(0)])?;
    let samples = vm.array_values(&dst)?;
    let mut actual = 0.0f32;
    for value in &samples {
        let Value::F32(sample) = value else {
            anyhow::bail!("not a PCM float")
        };
        actual = actual.max(sample.abs());
    }
    ensure!(result == Some(Value::I32(i32::from(load_type == 0))));
    ensure!((actual - if load_type == 0 { peak } else { 0. }).abs() < 0.00001);
    eprintln!(
        "installed public AudioClip.GetData: load type {load_type}, {channels} channels, peak {actual}"
    );
    let unload = vm.find_method_by_signature(&ty, "UnloadAudioData", &[])?;
    let load = vm.find_method_by_signature(&ty, "LoadAudioData", &[])?;
    let state = vm.find_method_by_signature(&ty, "get_loadState", &[])?;
    let args = std::slice::from_ref(&clip);
    ensure!(vm.invoke(unload, args)? == Some(Value::I32(1)));
    ensure!(vm.invoke(state.clone(), args)? == Some(Value::I32(0)));
    ensure!(vm.invoke(load, args)? == Some(Value::I32(1)));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match vm.invoke(state.clone(), args)? {
            Some(Value::I32(2)) => break,
            Some(Value::I32(1)) if std::time::Instant::now() < until => std::thread::yield_now(),
            n => anyhow::bail!("unexpected reloaded AudioClip state {n:?}"),
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_primitives_reference_real_meshes_after_game_object_destruction() -> Result<()> {
    use crate::native::{
        bind::{mesh, props, renderer},
        lifecycle,
    };
    let (live, _) = boot("primitives")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let obj = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let mut saved_sphere = None;
    for (i, (name, collider)) in [
        ("Sphere", 135),
        ("Capsule", 136),
        ("Cylinder", 136),
        ("Cube", 65),
        ("Plane", 64),
        ("Quad", 64),
        ("Sphere", 135),
    ]
    .into_iter()
    .enumerate()
    {
        let go = vm
            .invoke_static(
                obj.assembly,
                "UnityEngine.GameObject",
                "CreatePrimitive",
                &[Value::I32((i % 6) as i32)],
            )?
            .context("primitive")?;
        let id = e.world()?.id(&go)?;
        let (filter, render, col) = {
            let w = e.world()?;
            ensure!(w.obj(id)?.name == name);
            let components = &w.go(id)?.components;
            let find = |cl| {
                components
                    .iter()
                    .copied()
                    .find(|&c| w.obj(c).is_ok_and(|o| o.class == cl))
                    .context("component")
            };
            (find(33)?, find(23)?, find(collider)?)
        };
        let m = props::object_id(e, &mut vm, filter, "m_Mesh")?.context("mesh filter")?;
        ensure!(renderer::renderer_mesh(e, &mut vm, render)? == Some(m));
        if collider == 64 {
            ensure!(props::object_id(e, &mut vm, col, "m_Mesh")? == Some(m));
        }
        if name == "Sphere" {
            if let Some(old) = saved_sphere {
                ensure!(old == m);
            } else {
                saved_sphere = Some(m);
            }
        }
        lifecycle::destroy_now(e, &mut vm, id)?;
        let data = mesh::mesh(e, m)?;
        ensure!(
            data.positions.len() >= 4 && data.submeshes.iter().any(|s| s.indices.len() >= 6),
            "empty built-in {name}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_bounds_wrapper_includes_edges_and_projects_to_translated_box() -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::Vec3;
    let (live, _) = boot("bounds")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Bounds")?;
    let vec_ty = e.managed_type(&vm, "UnityEngine.Vector3")?;
    let init = vm.find_method_by_signature(&ty, ".ctor", &[vec_ty.clone(), vec_ty.clone()])?;
    let contains = vm.find_method_by_signature(&ty, "Contains", std::slice::from_ref(&vec_ty))?;
    let project =
        vm.find_method_by_signature(&ty, "ClosestPoint", std::slice::from_ref(&vec_ty))?;
    let distance =
        vm.find_method_by_signature(&ty, "SqrDistance", std::slice::from_ref(&vec_ty))?;
    let default = vm.default_value(&ty)?;
    let object = vm.box_value(default, &ty)?.as_object()?;
    let _root = vm.root(object)?;
    let this = Value::ByRef(ManagedByRef::Boxed(object));
    let center = e.layouts.new_vec3(&mut vm, Vec3::new(10., 20., 30.))?;
    let size = e.layouts.new_vec3(&mut vm, Vec3::new(2., 4., 6.))?;
    vm.invoke(init, &[this.clone(), center, size])?;
    let corner = Vec3::new(11., 18., 33.);
    let edge = e.layouts.new_vec3(&mut vm, corner)?;
    ensure!(vm.invoke(contains.clone(), &[this.clone(), edge])? == Some(Value::I32(1)));
    let outside = e.layouts.new_vec3(&mut vm, Vec3::new(14., 14., 33.))?;
    let args = [this.clone(), outside];
    ensure!(vm.invoke(contains, &args)? == Some(Value::I32(0)));
    ensure!(vm.invoke(distance, &args)? == Some(Value::F32(25.)));
    let nearest = vm.invoke(project, &args)?.context("Bounds.ClosestPoint")?;
    ensure!(e.layouts.vec3(&mut vm, &nearest)? == corner);
    let ray = e.managed_type(&vm, "UnityEngine.Ray")?;
    let create_ray = vm.find_method_by_signature(&ray, ".ctor", &[vec_ty.clone(), vec_ty])?;
    let default = vm.default_value(&ray)?;
    let boxed = vm.box_value(default, &ray)?.as_object()?;
    let _keep_ray = vm.root(boxed)?;
    let address = ManagedByRef::Boxed(boxed);
    let start = e.layouts.new_vec3(&mut vm, Vec3::new(10., 20., 30.))?;
    let dir = e.layouts.new_vec3(&mut vm, Vec3::X)?;
    vm.invoke(create_ray, &[Value::ByRef(address.clone()), start, dir])?;
    let original_ray = vm.read_byref(&address)?;
    let call = vm.find_method(ty.assembly, "UnityEngine.Bounds", "IntersectRay", 2)?;
    let out = vm
        .box_value(
            Value::F32(123.),
            &crysirror_dotnet::clr::TypeHandle::builtin(12),
        )?
        .as_object()?;
    let _keep_out = vm.root(out)?;
    let result = ManagedByRef::Boxed(out);
    ensure!(
        vm.invoke(call, &[this, original_ray, Value::ByRef(result.clone())])?
            == Some(Value::I32(1))
    );
    ensure!(vm.read_byref(&result)? == Value::F32(-1.));
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_rect_offset_preserves_asymmetric_signed_padding() -> Result<()> {
    let (live, _) = boot("rect-offset")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.RectOffset")?;
    let rty = e.managed_type(&vm, "UnityEngine.Rect")?;
    let object = vm.new_object(&ty)?;
    let _root = vm.root(object)?;
    let padding = Value::Object(object);
    let ctor = vm.find_method(ty.assembly, "UnityEngine.RectOffset", ".ctor", 4)?;
    vm.invoke(
        ctor,
        &[
            padding.clone(),
            Value::I32(3),
            Value::I32(5),
            Value::I32(-2),
            Value::I32(1),
        ],
    )?;
    let add = vm.find_method_by_signature(&ty, "Add", std::slice::from_ref(&rty))?;
    let remove = vm.find_method_by_signature(&ty, "Remove", &[rty])?;
    let original = [10.5, -3.0, 2.0, 4.0];
    let input = e.layouts.new_rect(&mut vm, original)?;
    let enlarged = vm
        .invoke(add, &[padding.clone(), input])?
        .context("expanded Rect")?;
    ensure!(e.layouts.rect(&mut vm, &enlarged)? == [7.5, -1.0, 10.0, 3.0]);
    let restored = vm
        .invoke(remove, &[padding, enlarged])?
        .context("restored Rect")?;
    ensure!(e.layouts.rect(&mut vm, &restored)? == original);
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_imgui_style_children_copy_by_value() -> Result<()> {
    let (live, _) = boot("imgui-child-owners")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let style_name = "UnityEngine.GUIStyle";
    let offset_name = "UnityEngine.RectOffset";
    let state_name = "UnityEngine.GUIStyleState";
    let style = e.managed_type(&vm, style_name)?;
    let offset = e.managed_type(&vm, offset_name)?;
    let state = e.managed_type(&vm, state_name)?;
    let new_style = vm.find_method(style.assembly, style_name, ".ctor", 0)?;
    let copy_style = vm.find_method_by_signature(&style, ".ctor", std::slice::from_ref(&style))?;
    let new_offset = vm.find_method(offset.assembly, offset_name, ".ctor", 4)?;
    let set_padding = vm.find_method(style.assembly, style_name, "set_padding", 1)?;
    let get_padding = vm.find_method(style.assembly, style_name, "get_padding", 0)?;
    let set_left = vm.find_method(offset.assembly, offset_name, "set_left", 1)?;
    let get_left = vm.find_method(offset.assembly, offset_name, "get_left", 0)?;
    let get_state = vm.find_method(style.assembly, style_name, "get_normal", 0)?;
    let set_hover = vm.find_method(style.assembly, style_name, "set_hover", 1)?;
    let get_hover = vm.find_method(style.assembly, style_name, "get_hover", 0)?;
    let set_color = vm.find_method(state.assembly, state_name, "set_textColor", 1)?;
    let get_color = vm.find_method(state.assembly, state_name, "get_textColor", 0)?;
    let src = vm.new_object(&style)?;
    let _src_root = vm.root(src)?;
    let src = Value::Object(src);
    let other = vm.new_object(&style)?;
    let _other_root = vm.root(other)?;
    let other = Value::Object(other);
    let pad = vm.new_object(&offset)?;
    let _pad_root = vm.root(pad)?;
    let pad = Value::Object(pad);

    vm.invoke(new_style, std::slice::from_ref(&src))?;
    vm.invoke(
        new_offset,
        &[
            pad.clone(),
            Value::I32(11),
            Value::I32(12),
            Value::I32(13),
            Value::I32(14),
        ],
    )?;
    let old_handle = vm
        .invoke(get_padding.clone(), std::slice::from_ref(&src))?
        .context("padding")?;
    vm.invoke(set_padding, &[src.clone(), pad.clone()])?;
    vm.invoke(set_left.clone(), &[pad, Value::I32(-7)])?;
    ensure!(
        vm.invoke(get_left.clone(), std::slice::from_ref(&old_handle))? == Some(Value::I32(11))
    );

    let normal = vm
        .invoke(get_state, std::slice::from_ref(&src))?
        .context("normal state")?;
    let color_ty = e.managed_type(&vm, "UnityEngine.Color")?;
    let color = e.layouts.new_color(&mut vm, [0.75, 0.25, 0.5, 1.0])?;
    vm.invoke(set_color.clone(), &[normal.clone(), color.clone()])?;
    vm.invoke(set_hover, &[src.clone(), normal.clone()])?;
    vm.invoke(copy_style, &[other.clone(), src])?;
    let other_pad = vm
        .invoke(get_padding, std::slice::from_ref(&other))?
        .context("copied padding")?;
    vm.invoke(set_left, &[old_handle, Value::I32(33)])?;
    ensure!(vm.invoke(get_left, &[other_pad])? == Some(Value::I32(11)));
    let clear = vm.default_value(&color_ty)?;
    vm.invoke(set_color, &[normal, clear])?;
    let copied_hover = vm
        .invoke(get_hover, &[other])?
        .context("copied hover state")?;
    ensure!(vm.invoke(get_color, &[copied_hover])? == Some(color));
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_geometry_projects_planes_and_bounds() -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::{Mat4, Vec3};
    let (live, _) = boot("geometry-utility")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let name = "UnityEngine.GeometryUtility";
    let geometry = e.managed_type(&vm, name)?;
    let mat = e.managed_type(&vm, "UnityEngine.Matrix4x4")?;
    let vec_ty = e.managed_type(&vm, "UnityEngine.Vector3")?;
    let extract = vm.find_method_by_signature(&geometry, "CalculateFrustumPlanes", &[mat])?;
    let test = vm.find_method(geometry.assembly, name, "TestPlanesAABB", 2)?;
    let calc = vm.find_method(geometry.assembly, name, "CalculateBounds", 2)?;
    let proj = Mat4::orthographic_rh_gl(-2., 6., -4., 2., 1., 9.);
    let projection = e
        .layouts
        .make(&mut vm, "UnityEngine.Matrix4x4", &proj.to_cols_array())?;
    let planes = vm.invoke(extract, &[projection])?.context("frustum")?;
    let _keep_planes = vm.root(planes.as_object()?)?;
    let plane_ty = e.managed_type(&vm, "UnityEngine.Plane")?;
    let normal = vm.find_method(plane_ty.assembly, "UnityEngine.Plane", "get_normal", 0)?;
    let distance = vm.find_method(plane_ty.assembly, "UnityEngine.Plane", "get_distance", 0)?;
    for (index, (axis, offset)) in [
        (Vec3::X, 2.),
        (-Vec3::X, 6.),
        (Vec3::Y, 4.),
        (-Vec3::Y, 2.),
        (-Vec3::Z, -1.),
        (Vec3::Z, 9.),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Value::ByRef(ManagedByRef::ArrayElement {
            array: planes.as_object()?,
            index,
        });
        let vector = vm
            .invoke(normal.clone(), std::slice::from_ref(&p))?
            .context("plane normal")?;
        ensure!(e.layouts.vec3(&mut vm, &vector)?.abs_diff_eq(axis, 1e-5));
        let Some(Value::F32(measured)) = vm.invoke(distance.clone(), &[p])? else {
            anyhow::bail!("plane distance");
        };
        ensure!((measured - offset).abs() < 1e-5);
    }
    let low = e.layouts.new_vec3(&mut vm, Vec3::new(-0.5, -1., -3.))?;
    let high = e.layouts.new_vec3(&mut vm, Vec3::new(0.5, 1., 3.))?;
    let vertices = Value::Object(vm.new_array(vec_ty, vec![low, high])?);
    let _keep_vertices = vm.root(vertices.as_object()?)?;
    for (x, expected) in [(1.0, 1), (6.4, 1), (6.6, 0)] {
        let trans = Mat4::from_translation(Vec3::new(x, 0., -4.));
        let matrix = e
            .layouts
            .make(&mut vm, "UnityEngine.Matrix4x4", &trans.to_cols_array())?;
        let bounds = vm
            .invoke(calc.clone(), &[vertices.clone(), matrix])?
            .context("bounds")?;
        ensure!(vm.invoke(test.clone(), &[planes.clone(), bounds])? == Some(Value::I32(expected)));
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_orthonormalize_preserves_tangent_sign_and_degenerate_axes() -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::Vec3;
    let (live, _) = boot("basis")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let name = "UnityEngine.Vector3";
    let ty = e.managed_type(&vm, name)?;
    for (inputs, expected) in [
        (vec![Vec3::ZERO, Vec3::ZERO], vec![Vec3::X, Vec3::Y]),
        (
            vec![Vec3::Z, Vec3::Z, Vec3::Z],
            vec![Vec3::Z, -Vec3::Y, Vec3::X],
        ),
        (
            vec![Vec3::X * 2., Vec3::X + Vec3::Y, -Vec3::Z + Vec3::Y],
            vec![Vec3::X, Vec3::Y, -Vec3::Z],
        ),
    ] {
        let method = vm.find_method(ty.assembly, name, "OrthoNormalize", inputs.len())?;
        let mut roots = Vec::new();
        let mut args = Vec::new();
        for v in inputs {
            let vector = e.layouts.new_vec3(&mut vm, v)?;
            let boxed = vm.box_value(vector, &ty)?.as_object()?;
            roots.push(vm.root(boxed)?);
            args.push(Value::ByRef(ManagedByRef::Boxed(boxed)));
        }
        vm.invoke(method, &args)?;
        for (byref, target) in args.iter().zip(expected) {
            ensure!(e.layouts.vec3(&mut vm, byref)?.abs_diff_eq(target, 1e-6));
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_animation_curve_mutation_changes_evaluated_values() -> Result<()> {
    let (live, _) = boot("curve-keys")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let name = "UnityEngine.AnimationCurve";
    let ty = e.managed_type(&vm, name)?;
    let ctor = vm.find_method(ty.assembly, name, ".ctor", 0)?;
    let add = vm.find_method(ty.assembly, name, "AddKey", 2)?;
    let get = vm.find_method(ty.assembly, name, "get_Item", 1)?;
    let smooth = vm.find_method(ty.assembly, name, "SmoothTangents", 2)?;
    let move_key = vm.find_method(ty.assembly, name, "MoveKey", 2)?;
    let eval = vm.find_method(ty.assembly, name, "Evaluate", 1)?;
    let curve = vm.new_object(&ty)?;
    let _keep = vm.root(curve)?;
    let curve = Value::Object(curve);
    vm.invoke(ctor, std::slice::from_ref(&curve))?;
    for (time, val, expected) in [(0., 0., 0), (2., 8., 1), (1., 2., 1), (1., 40., -1)] {
        ensure!(
            vm.invoke(
                add.clone(),
                &[curve.clone(), Value::F32(time), Value::F32(val)]
            )? == Some(Value::I32(expected))
        );
    }
    let get_wrap = vm.find_method(ty.assembly, name, "get_preWrapMode", 0)?;
    let set_wrap = vm.find_method(ty.assembly, name, "set_preWrapMode", 1)?;
    ensure!(vm.invoke(get_wrap.clone(), std::slice::from_ref(&curve))? == Some(Value::I32(8)));
    vm.invoke(set_wrap, &[curve.clone(), Value::I32(2)])?;
    ensure!(vm.invoke(get_wrap, std::slice::from_ref(&curve))? == Some(Value::I32(2)));
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(-1.)])? == Some(Value::F32(2.)));
    // Endpoints slope at 2 and 6, midpoint at (2+6)/2.
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(0.5)])? == Some(Value::F32(0.75)));
    vm.invoke(smooth, &[curve.clone(), Value::I32(1), Value::F32(1.)])?;
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(0.5)])? == Some(Value::F32(1.0)));
    let k = vm
        .invoke(get.clone(), &[curve.clone(), Value::I32(1)])?
        .context("curve key")?;
    let mut fields = e.layouts.read(&mut vm, "UnityEngine.Keyframe", &k)?;
    ensure!(fields[2] == 2. && fields[3] == 2.);
    fields[0] = 3.;
    fields[1] = 12.;
    let new = e.layouts.make(&mut vm, "UnityEngine.Keyframe", &fields)?;
    ensure!(
        vm.invoke(move_key.clone(), &[curve.clone(), Value::I32(1), new])? == Some(Value::I32(2))
    );
    fields[0] = 2.;
    fields[1] = 17.;
    let overlap = e.layouts.make(&mut vm, "UnityEngine.Keyframe", &fields)?;
    ensure!(vm.invoke(move_key, &[curve.clone(), Value::I32(2), overlap])? == Some(Value::I32(2)));
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(3.)])? == Some(Value::F32(17.)));
    if fields.len() == 7 {
        let ky = e.managed_type(&vm, "UnityEngine.Keyframe")?;
        let first = e.layouts.make(
            &mut vm,
            "UnityEngine.Keyframe",
            &[0., 0., 0., 3., 2., 0., 1.],
        )?;
        let last = e.layouts.make(
            &mut vm,
            "UnityEngine.Keyframe",
            &[2., 4., 0., 0., 1., 0., 0.],
        )?;
        let keys = Value::Object(vm.new_array(ky, vec![first, last])?);
        let set_keys = vm.find_method(ty.assembly, name, "set_keys", 1)?;
        vm.invoke(set_keys, &[curve.clone(), keys])?;
        let Some(Value::F32(sample)) = vm.invoke(eval, &[curve.clone(), Value::F32(1.75)])? else {
            anyhow::bail!("weighted sample");
        };
        ensure!((sample - 4.25).abs() < 1e-5);
    }
    ensure!(
        vm.invoke(get, &[curve, Value::I32(-1)])
            .unwrap_err()
            .to_string()
            .contains("IndexOutOfRangeException")
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_imgui_font_measures_glyphs_and_padding() -> Result<()> {
    use crate::managed::{Fields, Value as Field};
    let (live, _) = boot("imgui-font-fit")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let st = e.managed_type(&vm, "UnityEngine.GUIStyle")?;
    let method = |name: &str, n| vm.find_method(st.assembly, "UnityEngine.GUIStyle", name, n);
    let ctor = method(".ctor", 0)?;
    let line = method("get_lineHeight", 0)?;
    let fit = method("GetNumCharactersThatFitWithinWidth", 2)?;
    let default_font = method("SetDefaultFont", 1)?;
    let set_font = method("set_font", 1)?;
    let get_font = method("get_font", 0)?;
    let set_size = method("set_fontSize", 1)?;
    let get_pad = method("get_padding", 0)?;
    let style = vm.new_object(&st)?;
    let _root = vm.root(style)?;
    let style = Value::Object(style);
    vm.invoke(ctor, std::slice::from_ref(&style))?;
    let ft = e.managed_type(&vm, "UnityEngine.Font")?;
    let wrapper = vm.new_object(&ft)?;
    let glyph = |ch: char, advance| Field::Struct(Fields(vec![
        ("index".into(), Field::Int(ch as i64)), ("advance".into(), Field::Float(advance)),
    ]));
    let fields = Fields(vec![
        ("m_FontSize".into(), Field::Int(10)), ("m_LineSpacing".into(), Field::Float(13.)),
        ("m_Ascent".into(), Field::Float(9.)), ("m_ConvertCase".into(), Field::Int(0)),
        ("m_CharacterRects".into(), Field::Array(vec![glyph('i', 2.), glyph('界', 7.)])),
    ]);
    crate::native::bind::material::new_asset(e, &mut vm, wrapper, 128, "fixture bitmap", fields)?;
    let font = Value::Object(wrapper);
    vm.invoke(default_font, std::slice::from_ref(&font))?;
    ensure!(vm.invoke(get_font.clone(), std::slice::from_ref(&style))? == Some(Value::Null));
    ensure!(vm.invoke(line.clone(), std::slice::from_ref(&style))? == Some(Value::F32(13.)));
    vm.invoke(set_font, &[style.clone(), font.clone()])?;
    ensure!(vm.invoke(get_font, std::slice::from_ref(&style))? == Some(font));
    vm.invoke(set_size.clone(), &[style.clone(), Value::I32(20)])?;
    ensure!(vm.invoke(line.clone(), std::slice::from_ref(&style))? == Some(Value::F32(26.)));
    vm.invoke(set_size.clone(), &[style.clone(), Value::I32(1000)])?;
    ensure!(vm.invoke(line, std::slice::from_ref(&style))? == Some(Value::F32(650.)));
    vm.invoke(set_size, &[style.clone(), Value::I32(10)])?;
    let padding = vm.invoke(get_pad, std::slice::from_ref(&style))?.context("padding")?;
    let rt = e.managed_type(&vm, "UnityEngine.RectOffset")?;
    let left = vm.find_method(rt.assembly, "UnityEngine.RectOffset", "set_left", 1)?;
    vm.invoke(left, &[padding, Value::I32(3)])?;
    let text = Value::Object(vm.string("i界i")?);
    for (width, count) in [(4., 0), (5., 1), (11., 1), (12., 2), (14., 3)] {
        ensure!(vm.invoke(fit.clone(), &[style.clone(), text.clone(), Value::F32(width)])? == Some(Value::I32(count)));
    }
    let missing = Value::Object(vm.string("i?")?);
    ensure!(vm.invoke(fit, &[style.clone(), missing, Value::F32(20.)])? == Some(Value::I32(-1)));
    verify_cursor_repaint(e, &mut vm, &style)?;
    Ok(())
}

// Enter through the installed DrawCursor IL, including its Repaint and flash checks.
fn verify_cursor_repaint(e: &crate::native::Engine, vm: &mut Runtime, style: &Value) -> Result<()> {
    use crate::native::bind::imgui::{presented, test_hooks};
    let gui = e.managed_type(vm, "UnityEngine.GUI")?;
    let skin = e.managed_type(vm, "UnityEngine.GUISkin")?;
    let settings = e.managed_type(vm, "UnityEngine.GUISettings")?;
    let st = e.managed_type(vm, "UnityEngine.GUIStyle")?;
    let ct = e.managed_type(vm, "UnityEngine.GUIContent")?;
    let text = vm.string("i界\ni")?;
    let content = vm.new_object(&ct)?;
    let _content = vm.root(content)?;
    vm.set_field(content, "m_Text", Value::Object(text))?;
    let get_skin = vm.find_method(gui.assembly, "UnityEngine.GUI", "get_skin", 0)?;
    let get_settings = vm.find_method(skin.assembly, "UnityEngine.GUISkin", "get_settings", 0)?;
    let set_color = vm.find_method(
        settings.assembly,
        "UnityEngine.GUISettings",
        "set_cursorColor",
        1,
    )?;
    let set_flash = vm.find_method(
        settings.assembly,
        "UnityEngine.GUISettings",
        "set_cursorFlashSpeed",
        1,
    )?;
    let draw = vm.find_method(st.assembly, "UnityEngine.GUIStyle", "DrawCursor", 4)?;
    test_hooks::layout_and_repaint(e, vm, &mut |e, vm| {
        let current = vm
            .invoke(get_skin.clone(), &[])?
            .ok_or_else(|| crate::native::host("skin"))?;
        let config = vm
            .invoke(get_settings.clone(), &[current])?
            .ok_or_else(|| crate::native::host("settings"))?;
        vm.invoke(set_flash.clone(), &[config.clone(), Value::F32(0.)])?;
        for (index, alpha) in [(2, 0.5), (4, 0.5), (0, 0.)] {
            let color = e.layouts.new_color(vm, [1., 0., 0., alpha])?;
            vm.invoke(set_color.clone(), &[config.clone(), color])?;
            let rect = e.layouts.new_rect(vm, [10., 20., 100., 50.])?;
            vm.invoke(
                draw.clone(),
                &[
                    style.clone(),
                    rect,
                    Value::Object(content),
                    Value::I32(42),
                    Value::I32(index),
                ],
            )?;
        }
        Ok(())
    })?;
    let parts = presented(e, crate::native::bind::core::screen_size(e))?;
    let quads: Vec<_> = parts
        .iter()
        .flat_map(|part| part.part.vertices.chunks_exact(4))
        .collect();
    ensure!(
        quads.len() == 2,
        "expected two visible carets, saw {}",
        quads.len()
    );
    for (vertices, (x, y)) in quads.iter().zip([(22., 20.), (15., 33.)]) {
        let xs: Vec<_> = vertices.iter().map(|v| v.position[0]).collect();
        let ys: Vec<_> = vertices.iter().map(|v| v.position[1]).collect();
        ensure!(
            xs.contains(&x) && xs.contains(&(x + 1.)) && ys.contains(&y) && ys.contains(&(y + 13.)),
            "caret vertices {xs:?} {ys:?}"
        );
        ensure!(
            vertices.iter().all(|v| v.color == [1., 0., 0., 0.5]),
            "caret colour"
        );
    }
    let select = vm.find_method(
        st.assembly,
        "UnityEngine.GUIStyle",
        "DrawWithTextSelection",
        5,
    )?;
    let utility = e.managed_type(vm, "UnityEngine.GUIUtility")?;
    let keyboard = vm.find_method(
        utility.assembly,
        "UnityEngine.GUIUtility",
        "set_keyboardControl",
        1,
    )?;
    let set_highlight = vm.find_method(
        settings.assembly,
        "UnityEngine.GUISettings",
        "set_selectionColor",
        1,
    )?;
    for (active, anchor, focused) in [(1, 4, true), (4, 1, true), (2, 2, true), (4, 1, false)] {
        test_hooks::layout_and_repaint(e, vm, &mut |e, vm| {
            let current = vm
                .invoke(get_skin.clone(), &[])?
                .ok_or_else(|| crate::native::host("skin"))?;
            let config = vm
                .invoke(get_settings.clone(), &[current])?
                .ok_or_else(|| crate::native::host("settings"))?;
            let color = e.layouts.new_color(vm, [0., 1., 0., 0.75])?;
            vm.invoke(set_highlight.clone(), &[config, color])?;
            vm.invoke(
                keyboard.clone(),
                &[Value::I32(if focused { 42 } else { 0 })],
            )?;
            let rect = e.layouts.new_rect(vm, [10., 20., 100., 50.])?;
            vm.invoke(
                select.clone(),
                &[
                    style.clone(),
                    rect,
                    Value::Object(content),
                    Value::I32(42),
                    Value::I32(active),
                    Value::I32(anchor),
                ],
            )?;
            Ok(())
        })?;
        let parts = presented(e, crate::native::bind::core::screen_size(e))?;
        let highlights: Vec<_> = parts
            .iter()
            .flat_map(|p| p.part.vertices.chunks_exact(4))
            .filter(|q| q.iter().all(|v| v.color == [0., 1., 0., 0.75]))
            .collect();
        if focused && active != anchor {
            ensure!(
                highlights.len() == 2,
                "expected 2 highlighted lines, found {}",
                highlights.len()
            );
            for (q, [left, right, top, bottom]) in highlights
                .iter()
                .zip([[15., 22., 20., 33.], [13., 15., 33., 46.]])
            {
                let xs: Vec<_> = q.iter().map(|v| v.position[0]).collect();
                let ys: Vec<_> = q.iter().map(|v| v.position[1]).collect();
                ensure!(
                    xs.contains(&left)
                        && xs.contains(&right)
                        && ys.contains(&top)
                        && ys.contains(&bottom)
                );
            }
        } else {
            ensure!(highlights.is_empty());
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE select a retail Unity player"]
fn installed_runtime_navmesh_build_paths_around_an_obstacle() -> Result<()> {
    use crate::native::bind::nav_settings::test_hooks;
    use glam::Vec3;
    let (live, _) = boot("nav-build")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let create = vm.find_method(go.assembly, "UnityEngine.GameObject", "CreatePrimitive", 1)?;
    // A 10 m plane (PrimitiveType.Plane) and a 1 x 2 x 6 m cube (Cube) on it.
    let plane = vm.invoke(create.clone(), &[Value::I32(4)])?.context("plane")?;
    let cube = vm.invoke(create, &[Value::I32(3)])?.context("cube")?;
    let _roots = (vm.root(plane.as_object()?)?, vm.root(cube.as_object()?)?);
    let transform = vm.find_method(go.assembly, "UnityEngine.GameObject", "get_transform", 0)?;
    let t = vm.invoke(transform, std::slice::from_ref(&cube))?.context("transform")?;
    let tr = e.managed_type(&vm, "UnityEngine.Transform")?;
    let scale = vm.find_method(tr.assembly, "UnityEngine.Transform", "set_localScale", 1)?;
    let position = vm.find_method(tr.assembly, "UnityEngine.Transform", "set_position", 1)?;
    let v = e.layouts.new_vec3(&mut vm, Vec3::new(1., 2., 6.))?;
    vm.invoke(scale, &[t.clone(), v])?;
    let v = e.layouts.new_vec3(&mut vm, Vec3::new(0., 1., 0.))?;
    vm.invoke(position, &[t.clone(), v])?;
    verify_markup_root(e, &mut vm, &t)?;
    let d = e.managed_type(&vm, "UnityEngine.AI.NavMeshData")?;
    let data = vm.new_object(&d)?;
    let _data_root = vm.root(data)?;
    let ctor = vm.find_method(d.assembly, "UnityEngine.AI.NavMeshData", ".ctor", 1)?;
    vm.invoke(ctor, &[Value::Object(data), Value::I32(0)])?;
    let id = e.world()?.id(&Value::Object(data))?;
    let settings = crate::navmesh::build::Settings { radius: 0.5, height: 2.0, slope_degrees: 45.0, climb: 0.4, cell: 0.5 / 3., min_region_area: 2.0 };
    let sources = test_hooks::build_scene(e, &mut vm, id, (Vec3::splat(-10.), Vec3::splat(10.)), &settings, Vec3::new(0., 2., 0.), Vec3::new(6., 4., 6.))?;
    ensure!(sources >= 2, "{sources} sources");
    let nav = e.managed_type(&vm, "UnityEngine.AI.NavMesh")?;
    let add = vm.find_method(nav.assembly, "UnityEngine.AI.NavMesh", "AddNavMeshData", 1)?;
    let instance = vm.invoke(add.clone(), &[Value::Object(data)])?.context("NavMeshDataInstance")?;
    verify_agent_owner(e, &mut vm, &instance, &plane)?;
    let p = test_hooks::project(e, Vec3::new(3., 0.2, 3.), 0.5, None, u32::MAX)?.context("floor sample")?;
    ensure!(p.y.abs() < 0.2, "{p}");
    let top = test_hooks::project(e, Vec3::new(0., 2.0, 0.), 0.3, None, u32::MAX)?;
    ensure!(top.is_none(), "cube top is too narrow to walk: {top:?}");
    let (corners, complete) = test_hooks::plan(e, Vec3::new(-3., 0., 0.), Vec3::new(3., 0., 0.), None, u32::MAX, 1.0)?.context("path")?;
    // Around the cube's end (z = 3 plus the radius), not along the plane edge.
    ensure!(complete && corners.iter().any(|c| c.z.abs() > 3.) && corners.iter().all(|c| c.z.abs() < 4.), "{corners:?}");
    // Exercise the shipped managed wrappers and the actual guest output arrays.
    let path_ty = e.managed_type(&vm, "UnityEngine.AI.NavMeshPath")?;
    let path = vm.new_object(&path_ty)?;
    let _path_root = vm.root(path)?;
    let path = Value::Object(path);
    let path_method = |name, arity| vm.find_method(path_ty.assembly, "UnityEngine.AI.NavMeshPath", name, arity);
    let (ctor, status, get, copy, clear) = (path_method(".ctor", 0)?, path_method("get_status", 0)?,
        path_method("get_corners", 0)?, path_method("GetCornersNonAlloc", 1)?, path_method("ClearCorners", 0)?);
    vm.invoke(ctor, std::slice::from_ref(&path))?;
    let vec3 = e.managed_type(&vm, "UnityEngine.Vector3")?;
    let calculate = vm.find_method_by_signature(&nav, "CalculatePath", &[vec3.clone(), vec3.clone(), crysirror_dotnet::clr::TypeHandle::builtin(8), path_ty])?;
    let start = e.layouts.new_vec3(&mut vm, Vec3::new(-3., 0., 0.))?;
    let end = e.layouts.new_vec3(&mut vm, Vec3::new(3., 0., 0.))?;
    ensure!(vm.invoke(calculate, &[start, end, Value::I32(-1), path.clone()])? == Some(Value::I32(1)));
    ensure!(vm.invoke(status, std::slice::from_ref(&path))? == Some(Value::I32(0)));
    let array = vm.invoke(get.clone(), std::slice::from_ref(&path))?.context("path corners")?;
    let values = vm.array_values(&array)?;
    let observed: Vec<_> = values.iter().map(|v| e.layouts.vec3(&mut vm, v)).collect::<std::result::Result<_,_>>()?;
    ensure!(observed == corners, "managed corners {observed:?}, baked path {corners:?}");
    let sentinel = e.layouts.new_vec3(&mut vm, Vec3::splat(123.))?;
    let dest = Value::Object(vm.new_array(vec3, vec![sentinel.clone(); values.len() + 1])?);
    let _dest = vm.root(dest.as_object()?)?;
    ensure!(vm.invoke(copy.clone(), &[path.clone(), dest.clone()])? == Some(Value::I32(values.len() as i32)));
    let copied = vm.array_values(&dest)?;
    ensure!(copied[..values.len()] == values && copied.last() == Some(&sentinel));
    vm.invoke(clear, std::slice::from_ref(&path))?;
    let empty = vm.invoke(get, std::slice::from_ref(&path))?.context("cleared path corners")?;
    ensure!(vm.array_values(&empty)?.is_empty());
    ensure!(vm.invoke(copy, &[path, dest.clone()])? == Some(Value::I32(0)));
    ensure!(vm.array_values(&dest)? == copied);
    verify_filtered_corridor(e, &mut vm, id, &settings)?;
    verify_runtime_links(e, &mut vm, id, &settings, instance, Value::Object(data))?;
    eprintln!("{sources} sources, path {corners:?}");
    Ok(())
}



#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE select a retail Unity player"]
fn installed_particle_reads_follow_the_presented_system_and_scripts_set_them() -> Result<()> {
    use crate::native::bind::particles::{publish, test_hooks};
    let (live, _) = boot("particles")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.ParticleSystem")?;
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let holder = vm.new_object(&go)?;
    let _holder = vm.root(holder)?;
    let ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(holder)])?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let t = vm.type_object(&ty)?;
    let component = vm.invoke(add, &[Value::Object(holder), Value::Object(t)])?.context("AddComponent")?;
    let _component = vm.root(component.as_object()?)?;
    let ps = e.world()?.id(&component)?;
    // A point emitter, 10/s for 10 s, 10 s lifetime, 1 m/s along engine +y.
    let mut system = crysirror_vfx::SystemSpec { fixed_step_hz: 30, ..Default::default() };
    let main = &mut system.emitters[0];
    main.capacity = 256;
    main.spawn.rate = 10.0.into();
    main.spawn.duration = 10.;
    main.initialize.lifetime = [10.; 2];
    main.initialize.speed = [1.; 2];
    main.initialize.spread_degrees = 0.;
    let at = glam::Vec3::new(1., 2., 3.);
    publish(e, ps, &system, glam::Mat4::from_translation(glam::Vec3::from(crate::gltf::mirror_point(at.to_array()))), glam::Mat4::from_translation(at), false)?;
    test_hooks::freeze(e, ps, 2.0)?;
    let count = vm.find_method(ty.assembly, "UnityEngine.ParticleSystem", "get_particleCount", 0)?;
    let particle = e.managed_type(&vm, "UnityEngine.ParticleSystem+Particle").or_else(|_| e.managed_type(&vm, "UnityEngine.ParticleSystem/Particle"))?;
    let particles = vm.sz_array_type(&particle)?;
    let get = vm.find_method_by_signature(&ty, "GetParticles", std::slice::from_ref(&particles))?;
    let set = vm.find_method_by_signature(&ty, "SetParticles", &[particles, crysirror_dotnet::clr::TypeHandle::builtin(8)])?;
    let this = e.world()?.wrapper(ps)?;
    let n = vm.invoke(count, std::slice::from_ref(&this))?.context("count")?.as_i32()?;
    ensure!((19..=21).contains(&n), "{n} live particles after 2 s");
    let emit = vm.find_method_by_signature(&ty, "Emit", &[crysirror_dotnet::clr::TypeHandle::builtin(8)])?;
    vm.invoke(emit, &[this.clone(), Value::I32(5)])?;
    let count = vm.find_method(ty.assembly, "UnityEngine.ParticleSystem", "get_particleCount", 0)?;
    let emitted = vm.invoke(count, std::slice::from_ref(&this))?.context("count")?.as_i32()?;
    ensure!(emitted == n + 5, "{emitted} after Emit(5) on {n}");
    let n = emitted;
    let array = vm.new_array(particle, vec![Value::Null; 64].into_iter().map(|_| Value::Null).collect())?;
    let _root = vm.root(array)?;
    let read = vm.invoke(get.clone(), &[this.clone(), Value::Object(array)])?.context("read")?.as_i32()?;
    ensure!(read == n, "{read} read of {n}");
    let first = vm.array_values(&Value::Object(array))?[0].clone();
    let layout = e.layouts.get(&mut vm, "UnityEngine.ParticleSystem+Particle").or_else(|_| e.layouts.get(&mut vm, "UnityEngine.ParticleSystem/Particle"))?;
    let field = |vm: &mut Runtime, v: &Value, name: &str| -> Result<Value> {
        let Value::Struct(s) = v else { anyhow::bail!("particle value {v:?}") };
        for f in &layout.fields {
            if vm.assembly(f.assembly)?.field(f.token)?.name == name {
                return Ok(s.fields.get(f).cloned().context("field")?);
            }
        }
        anyhow::bail!("no {name}")
    };
    let v = field(&mut vm, &first, "m_Position")?;
    let pos = e.layouts.vec3(&mut vm, &v)?;
    // The oldest particle moved about 2 m up (Unity +y) from the emitter.
    ensure!((pos - at - glam::Vec3::Y * 2.).length() < 0.2, "oldest at {pos}");
    vm.invoke(set, &[this.clone(), Value::Object(array), Value::I32(5)])?;
    let n = vm.invoke(vm.find_method(ty.assembly, "UnityEngine.ParticleSystem", "get_particleCount", 0)?, std::slice::from_ref(&this))?.context("count")?.as_i32()?;
    ensure!(n == 5, "{n} after SetParticles(5)");
    vm.invoke(get, &[this, Value::Object(array)])?;
    let first = vm.array_values(&Value::Object(array))?[0].clone();
    let v = field(&mut vm, &first, "m_Position")?;
    let again = e.layouts.vec3(&mut vm, &v)?;
    ensure!((again - pos).length() < 1e-4, "{again} != {pos}");
    eprintln!("ParticleSystem {ps}: oldest at {pos}");
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA, UNITY_QA_STATE and UNITY_QA_VIDEO (a small H.264 MP4) select a retail Unity player"]
fn installed_video_player_targets_texture_material_and_camera_plane() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    let movie = std::fs::read(std::env::var_os("UNITY_QA_VIDEO").context("UNITY_QA_VIDEO")?)?;
    let (live, _) = boot("video")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let dir = VfsPath::new(Mount::Save, "installed/UserData")?;
    if e.storage.metadata(Mount::Save, dir.relative())?.is_none() {
        e.storage.create_directory(&dir)?;
    }
    e.storage.write_atomic(&VfsPath::new(Mount::Save, "installed/UserData/crysirror_video_test.mp4")?, &movie)?;
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let create = vm.find_method(go.assembly, "UnityEngine.GameObject", "CreatePrimitive", 1)?;
    let cube = vm.invoke(create, &[Value::I32(3)])?.context("cube")?;
    let _cube = vm.root(cube.as_object()?)?;
    let renderer_id = {
        let w = e.world()?;
        let go = w.go(w.id(&cube)?)?;
        go.components.iter().copied().find(|c| w.objects.get(c).is_some_and(|o| o.class == crate::class_id::MESH_RENDERER)).context("cube renderer")?
    };
    let renderer = e.world()?.wrapper(renderer_id)?;
    let vp = e.managed_type(&vm, "UnityEngine.Video.VideoPlayer")?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let vp_type = vm.type_object(&vp)?;
    let player = vm.invoke(add, &[cube.clone(), Value::Object(vp_type)])?.context("AddComponent")?;
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let method = vm.find_method(vp.assembly, "UnityEngine.Video.VideoPlayer", name, args.len())?;
        let mut all = vec![player.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(method, &all)?)
    };
    call(&mut vm, "set_source", &[Value::I32(1)])?;
    let url = Value::Object(vm.string("C:/game/UserData/crysirror_video_test.mp4")?);
    call(&mut vm, "set_url", &[url])?;
    // APIOnly: the picture is the player's own texture.
    call(&mut vm, "set_renderMode", &[Value::I32(4)])?;
    call(&mut vm, "set_audioOutputMode", &[Value::I32(2)])?;
    call(&mut vm, "Play", &[])?;
    call(&mut vm, "StepForward", &[])?;
    // Direct audio: the decoded track plays on a player-owned source.
    let video_id = e.world()?.id(&player)?;
    let started = std::time::Instant::now();
    let source = loop {
        crate::native::bind::video::frame(e, &mut vm)?;
        let (decoding, source) = crate::native::bind::video::test_hooks::audio(video_id)?;
        if !decoding || started.elapsed().as_secs() > 10 {
            break source;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let source = source.context("video audio source")?;
    let source_id = e.world()?.id(&source)?;
    ensure!(crate::native::bind::audio::is_playing(e, source_id)?, "video audio is not playing");
    let clip = props_clip(e, &mut vm, source_id)?;
    let length = crate::native::bind::audio::clip_length(e, clip)?;
    ensure!((length - 2.0).abs() < 0.1, "audio clip {length} s");
    let texture = call(&mut vm, "get_texture", &[])?.context("texture")?;
    ensure!(!texture.is_null(), "APIOnly player has no texture");
    let texture_id = e.world()?.id(&texture)?;
    let (w, h, lit) = {
        let g = e.gfx()?;
        let p = g.textures.get(&texture_id).context("video pixels")?;
        (p.width, p.height, p.rgba.iter().any(|&b| b > 16))
    };
    ensure!((w, h) == (64, 48) && lit, "{w}x{h} lit={lit}");
    // MaterialOverride: the renderer's property block carries the texture.
    call(&mut vm, "set_renderMode", &[Value::I32(3)])?;
    call(&mut vm, "set_targetMaterialRenderer", &[renderer])?;
    call(&mut vm, "StepForward", &[])?;
    let bound = e.gfx()?.property_blocks.get(&(renderer_id, -1)).and_then(|b| b.textures.get("_MainTex")).and_then(|t| t.texture);
    ensure!(bound == Some(texture_id), "material override {bound:?}");
    // Camera far plane: a layer fitted in the camera's view.
    if crate::native::bind::camera::cameras(e)?.is_empty() {
        let holder = vm.new_object(&go)?;
        let _holder = vm.root(holder)?;
        let ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
        vm.invoke(ctor, &[Value::Object(holder)])?;
        let ty = e.managed_type(&vm, "UnityEngine.Camera")?;
        let t = vm.type_object(&ty)?;
        let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
        vm.invoke(add, &[Value::Object(holder), Value::Object(t)])?;
    }
    let camera = *crate::native::bind::camera::cameras(e)?.first().context("a camera")?;
    let camera_value = e.world()?.wrapper(camera)?;
    call(&mut vm, "set_renderMode", &[Value::I32(0)])?;
    call(&mut vm, "set_targetCamera", &[camera_value])?;
    call(&mut vm, "set_aspectRatio", &[Value::I32(3)])?;
    call(&mut vm, "StepForward", &[])?;
    let planes = crate::native::bind::video::camera_planes(e, &mut vm)?;
    let plane = planes.first().context("camera plane")?;
    ensure!(plane.camera == camera && !plane.near && plane.texture == texture_id, "plane");
    let rect = crate::native::bind::video::fit([0., 0., 1920., 1080.], plane.size, plane.aspect);
    ensure!((rect[3] - 1080.).abs() < 0.5 && (rect[2] - 1440.).abs() < 0.5, "{rect:?}");
    eprintln!("video {w}x{h}, plane {rect:?}, audio {length} s");
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE select a retail Unity player"]
fn installed_imgui_runs_on_gui_and_presents_repaint_draws() -> Result<()> {
    use crate::native::bind::imgui::{on_gui, presented, test_hooks};
    use crysirror_dotnet::clr::TypeHandle;
    let (live, _) = boot("imgui-draw")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let screen = crate::native::bind::core::screen_size(e);
    // A shipped OnGUI script: GUI.color = color; GUILayout.Label(text).
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let holder = vm.new_object(&go)?;
    let _holder = vm.root(holder)?;
    let ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(holder)])?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let ty = e.managed_type(&vm, "RootMotion.DemoGUIMessage")?;
    let t = vm.type_object(&ty)?;
    let script = vm.invoke(add, &[Value::Object(holder), Value::Object(t)])?.context("AddComponent")?;
    let _script = vm.root(script.as_object()?)?;
    let text = Value::Object(vm.string("Hello")?);
    vm.set_field(script.as_object()?, "text", text)?;
    let red = e.layouts.new_color(&mut vm, [1., 0., 0., 1.])?;
    vm.set_field(script.as_object()?, "color", red)?;
    let font = crate::native::bind::text::test_hooks::register_game_font(e, &mut vm)?.context("a player font with face data")?;
    println!("glyph face from {font}");
    crate::native::lifecycle::run_starts(e, &mut vm)?;
    on_gui(e, &mut vm)?;
    let parts = presented(e, screen)?;
    let glyphs: usize = parts.iter().map(|p| p.part.vertices.len() / 4).sum();
    ensure!(glyphs == 5, "{glyphs} glyph quads for \"Hello\" in {} draws", parts.len());
    for p in &parts {
        for v in &p.part.vertices {
            // The built-in label's 0.9 grey text colour times GUI.color red.
            ensure!((v.color[0] - 0.9).abs() < 0.01 && v.color[1] == 0. && v.color[2] == 0. && v.color[3] == 1., "label colour {:?}", v.color);
            ensure!(v.position[1] < 60., "label vertex {:?} below the layout's first row", v.position);
        }
    }

    // GUI.DrawTexture, GUI.Box from the built-in skin, and GUI.matrix.
    let gui_ty = e.managed_type(&vm, "UnityEngine.GUI")?;
    let rect_ty = e.managed_type(&vm, "UnityEngine.Rect")?;
    let tex_ty = e.managed_type(&vm, "UnityEngine.Texture")?;
    let draw = vm.find_method_by_signature(&gui_ty, "DrawTexture", &[rect_ty.clone(), tex_ty])?;
    let boxed = vm.find_method_by_signature(&gui_ty, "Box", &[rect_ty, TypeHandle::builtin(0x0e)])?;
    let set_color = vm.find_method(gui_ty.assembly, "UnityEngine.GUI", "set_color", 1)?;
    let set_matrix = vm.find_method(gui_ty.assembly, "UnityEngine.GUI", "set_matrix", 1)?;
    let t2 = e.managed_type(&vm, "UnityEngine.Texture2D")?;
    let tex = vm.new_object(&t2)?;
    let _tex = vm.root(tex)?;
    let t2_ctor = vm.find_method(t2.assembly, "UnityEngine.Texture2D", ".ctor", 2)?;
    vm.invoke(t2_ctor, &[Value::Object(tex), Value::I32(4), Value::I32(4)])?;
    let tex_id = e.world()?.id(&Value::Object(tex))?;
    test_hooks::layout_and_repaint(e, &mut vm, &mut |e, vm| {
        let half = e.layouts.new_color(vm, [1., 1., 1., 0.5])?;
        vm.invoke(set_color.clone(), &[half])?;
        let r = e.layouts.new_rect(vm, [10., 20., 30., 40.])?;
        vm.invoke(draw.clone(), &[r, Value::Object(tex)])?;
        let white = e.layouts.new_color(vm, [1.; 4])?;
        vm.invoke(set_color.clone(), &[white])?;
        let r = e.layouts.new_rect(vm, [100., 100., 50., 50.])?;
        let empty = Value::Object(vm.string("")?);
        vm.invoke(boxed.clone(), &[r, empty])?;
        let m = glam::Mat4::from_scale(glam::Vec3::new(2., 2., 1.));
        let m = e.layouts.make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())?;
        vm.invoke(set_matrix.clone(), &[m])?;
        let r = e.layouts.new_rect(vm, [5., 5., 10., 10.])?;
        vm.invoke(draw.clone(), &[r, Value::Object(tex)])?;
        Ok(())
    })?;
    let parts = presented(e, screen)?;
    ensure!(parts.len() == 3, "{} draws", parts.len());
    let bounds = |p: &crate::native::render::DrawPart| {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for v in &p.part.vertices {
            b = [b[0].min(v.position[0]), b[1].min(v.position[1]), b[2].max(v.position[0]), b[3].max(v.position[1])];
        }
        b
    };
    ensure!(parts[0].texture == Some(tex_id) && bounds(&parts[0]) == [10., 20., 40., 60.], "texture draw {:?}", bounds(&parts[0]));
    // 2017.4 passes the colour as Color32 (one 8-bit step of tolerance).
    ensure!(parts[0].part.vertices.iter().all(|v| v.color.iter().zip([1., 1., 1., 0.5]).all(|(a, b)| (a - b).abs() <= 1. / 255.)), "GUI colour {:?}", parts[0].part.vertices[0].color);
    ensure!(parts[1].texture.is_some_and(|t| t != tex_id), "box background {:?}", parts[1].texture);
    let b = bounds(&parts[1]);
    ensure!(b[0] <= 100. && b[1] <= 100. && b[2] >= 150. && b[3] >= 150., "box bounds {b:?}");
    ensure!(bounds(&parts[2]) == [10., 10., 30., 30.], "scaled draw {:?}", bounds(&parts[2]));
    println!("label + box + scaled draw ok; box slices {}", parts[1].part.indices.len() / 6);
    Ok(())
}

fn props_clip(e: &crate::native::Engine, vm: &mut Runtime, source: i32) -> Result<i32> {
    crate::native::bind::props::object_id(e, vm, source, "m_audioClip")?.context("source clip")
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE select a retail Unity player"]
fn installed_ui_stencil_material_uses_shader_declarations() -> Result<()> {
    let (live, _) = boot("ui-stencil")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let canvas = e.managed_type(&vm, "UnityEngine.Canvas")?;
    let mat = e.managed_type(&vm, "UnityEngine.Material")?;
    let stencil = e.managed_type(&vm, "UnityEngine.UI.StencilMaterial")?;
    let get = vm.find_method(
        canvas.assembly,
        "UnityEngine.Canvas",
        "GetDefaultCanvasMaterial",
        0,
    )?;
    let material = vm.invoke(get, &[])?.context("default material")?;
    let _material = vm.root(material.as_object()?)?;
    let shader = vm.find_method(mat.assembly, "UnityEngine.Material", "get_shader", 0)?;
    let shader = vm
        .invoke(shader, std::slice::from_ref(&material))?
        .context("shader")?;
    ensure!(
        !shader.is_null(),
        "the default canvas material has no shader"
    );
    let has = vm.find_method_by_signature(
        &mat,
        "HasProperty",
        &[crysirror_dotnet::clr::TypeHandle::builtin(14)],
    )?;
    let read = vm.find_method_by_signature(
        &mat,
        "GetFloat",
        &[crysirror_dotnet::clr::TypeHandle::builtin(14)],
    )?;
    let defaults = [
        ("_Stencil", 0.),
        ("_StencilOp", 0.),
        ("_StencilComp", 8.),
        ("_StencilReadMask", 255.),
        ("_StencilWriteMask", 255.),
        ("_ColorMask", 15.),
    ];
    for (name, value) in defaults {
        let key = Value::Object(vm.string(name)?);
        ensure!(
            vm.invoke(has.clone(), &[material.clone(), key.clone()])? == Some(Value::I32(1)),
            "missing {name}"
        );
        ensure!(
            vm.invoke(read.clone(), &[material.clone(), key])? == Some(Value::F32(value)),
            "default {name}"
        );
    }
    let get_int = vm.find_method_by_signature(
        &mat,
        "GetInt",
        &[crysirror_dotnet::clr::TypeHandle::builtin(14)],
    )?;
    let mask_key = Value::Object(vm.string("_StencilReadMask")?);
    ensure!(vm.invoke(get_int, &[material.clone(), mask_key])? == Some(Value::I32(255)));
    let get_color = vm.find_method_by_signature(
        &mat,
        "GetColor",
        &[crysirror_dotnet::clr::TypeHandle::builtin(14)],
    )?;
    let tint = Value::Object(vm.string("_Color")?);
    let value = vm
        .invoke(get_color, &[material.clone(), tint])?
        .context("UI tint")?;
    ensure!(e.layouts.color(&mut vm, &value)? == [1.; 4]);
    let key = Value::Object(vm.string("_CrySirrorAbsentProperty")?);
    ensure!(vm.invoke(has, &[material.clone(), key])? == Some(Value::I32(0)));
    let add = vm.find_method(stencil.assembly, "UnityEngine.UI.StencilMaterial", "Add", 7)?;
    let args = [
        material.clone(),
        Value::I32(3),
        Value::I32(2),
        Value::I32(8),
        Value::I32(0),
        Value::I32(3),
        Value::I32(7),
    ];
    let variant = vm.invoke(add.clone(), &args)?.context("stencil variant")?;
    ensure!(
        variant != material,
        "original UI assembly returned its unmasked base material"
    );
    let _variant = vm.root(variant.as_object()?)?;
    ensure!(
        vm.invoke(add, &args)? == Some(variant.clone()),
        "cached material"
    );
    for (name, value) in [
        ("_Stencil", 3.),
        ("_StencilOp", 2.),
        ("_StencilReadMask", 3.),
        ("_StencilWriteMask", 7.),
        ("_ColorMask", 0.),
    ] {
        let key = Value::Object(vm.string(name)?);
        ensure!(
            vm.invoke(read.clone(), &[variant.clone(), key])? == Some(Value::F32(value)),
            "variant {name}"
        );
    }
    let key = Value::Object(vm.string("_Stencil")?);
    ensure!(
        vm.invoke(read, &[material, key])? == Some(Value::F32(0.)),
        "base remains independent"
    );
    let remove = vm.find_method(
        stencil.assembly,
        "UnityEngine.UI.StencilMaterial",
        "Remove",
        1,
    )?;
    vm.invoke(remove.clone(), std::slice::from_ref(&variant))?;
    vm.invoke(remove, &[variant])?;
    Ok(())
}


#[test]
#[ignore = "requires installed UGUI and isolated QA state"]
fn installed_animated_raycast_target_follows_clip_and_rest_pose() -> Result<()> {
    let (live,_) = boot("raycast-clip")?;
    let e=&live.session.as_ref().context("session")?.engine;
    let mut vm=live.domain.lock()?;
    crate::native::bind::animation::verify_raycast_target(e,&mut vm)
}

#[test]
#[ignore = "requires installed Mono assemblies and isolated writable QA state"]
fn installed_xml_settings_file_uses_guest_newlines_and_scoped_storage() -> Result<()> {
    let (live, data) = boot("settings-xml-writer")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../crysirror-dotnet/tests/fixtures/XmlSettingsFile.exe.bytes"
    )))?;
    let stream_probe = vm.load_assembly(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"), "/../crysirror-dotnet/tests/fixtures/FileStreamMode.exe.bytes"
    )))?;
    let path = Value::Object(vm.string("UserData/qa-stream-mode.bin")?);
    let result = vm.invoke_static(stream_probe, "FileStreamMode", "Probe", &[path.clone(), Value::I32(1)])?;
    ensure!(result == Some(Value::I32(0)), "FileStream mode check {result:?}");
    let result = vm.invoke_static(stream_probe, "FileStreamMode", "AsyncRoundTrip", &[path])?;
    ensure!(result == Some(Value::I32(0)), "async guest cursor check {result:?}");
    let directory = data.file_name().and_then(|n| n.to_str()).context("game data directory")?;
    let asset = Value::Object(vm.string(&format!("{directory}/Managed/Assembly-CSharp.dll"))?);
    let result = vm.invoke_static(stream_probe, "FileStreamMode", "ReadAssembly", &[asset])?;
    ensure!(result == Some(Value::I32(0)), "async installed asset check {result:?}");
    let name = Value::Object(vm.string("UserData/qa-settings.xml")?);
    let newline = Value::Object(vm.string("\r\n")?);
    let result = vm.invoke_static(asm, "XmlSettingsFile", "WriteAndRead", &[name, newline])?;
    ensure!(result == Some(Value::I32(0)), "XML setting check {result:?}");
    Ok(())
}

#[test]
#[ignore = "requires an installed Mono class library"]
fn installed_marshal_fixed_field_layout_matches_mono() -> Result<()> {
    let (live, _) = boot("fixed-field-sizes")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../../crysirror-dotnet/tests/fixtures/FixedFieldSizes.exe.bytes"))?;
    let result = vm.invoke_static(asm, "FixedFieldSizes", "Run", &[])?.context("fixed field sizes")?;
    ensure!(vm.array_values(&result)? == [134001132, 10002008, 22002020, 20004016, 264002262, 8004004, 4002002].map(Value::I32), "Mono fixed-field size/offsets");
    Ok(())
}

#[test]
#[ignore = "requires the original particle and core modules"]
fn installed_sub_emitter_list_updates_the_render_event_source() -> Result<()> {
    let (live, _) = boot("sub-emitter-events")?;
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.ParticleSystem")?;
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let ctor = vm.find_method(go.assembly,"UnityEngine.GameObject",".ctor",0)?;
    let add = vm.find_method(go.assembly,"UnityEngine.GameObject","AddComponent",1)?;
    let mut components = Vec::new();
    for _ in 0..3 {
        let obj = Value::Object(vm.new_object(&go)?);
        vm.invoke(ctor.clone(),std::slice::from_ref(&obj))?;
        let kind = Value::Object(vm.type_object(&ty)?);
        components.push(vm.invoke(add.clone(),&[obj,kind])?.context("particle component")?);
    }
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/SubEmitterLists.dll.bytes"))?;
    let result = vm.invoke_static(asm,"SubEmitterLists","Arrange",&components)?;
    ensure!(result == Some(Value::I32(0)), "ordered sub-emitter list {result:?}");
    let ids = { let w = e.world()?; components.iter().map(|c| w.id(c)).collect::<Result<Vec<_>,_>>()? };
    let refs = crate::native::render::static_world::sub_emitters(e,&mut vm,ids[0])?;
    ensure!(refs == [(ids[1],2,1.)], "expected death child {refs:?}");
    let mt = e.managed_type(&vm,"UnityEngine.ParticleSystem+SubEmittersModule")?;
    if vm.find_method(mt.assembly,"UnityEngine.ParticleSystem+SubEmittersModule","GetSubEmitterEmitProbability",1).is_ok() {
        let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/SubEmitterProbability.dll.bytes"))?;
        let result = vm.invoke_static(asm,"SubEmitterProbability","Set",&[components[0].clone(),components[2].clone()])?;
        ensure!(result == Some(Value::I32(0)), "event probability {result:?}");
        let refs = crate::native::render::static_world::sub_emitters(e,&mut vm,ids[0])?;
        ensure!(refs == [(ids[1],2,0.25),(ids[2],0,0.75)],"event probability was lost: {refs:?}");
    }
    Ok(())
}

#[test]
#[ignore = "uses installed mesh API and original value type definitions"]
fn installed_mesh_ranges_bounds_and_buffer_writes_reach_renderer_state() -> Result<()> {
    let (live,_) = boot("mesh-ranges")?;
    let e=&live.session.as_ref().context("session")?.engine;
    let mut vm=live.domain.lock()?;
    let ty=e.managed_type(&vm,"UnityEngine.Mesh")?;
    let ctor=vm.find_method(ty.assembly,"UnityEngine.Mesh",".ctor",0)?;
    let m=Value::Object(vm.new_object(&ty)?);
    vm.invoke(ctor,std::slice::from_ref(&m))?;
    let asm=vm.load_assembly(include_bytes!("../../tests/fixtures/MeshRanges.dll.bytes"))?;
    let result=vm.invoke_static(asm,"MeshRanges","Run",std::slice::from_ref(&m))?;
    ensure!(result==Some(Value::I32(0)),"mesh ranges {result:?}");
    let id=e.world()?.id(&m)?;
    let mesh=crate::native::bind::mesh::mesh(e,id)?;
    ensure!(mesh.positions.len()==5 && mesh.submeshes.len()==1 && mesh.submeshes[0].indices.is_empty());
    if vm.find_method(ty.assembly,"UnityEngine.Mesh","SetIndexBufferParams",2).is_ok() {
        let asm=vm.load_assembly(include_bytes!("../../tests/fixtures/MeshBuffers.dll.bytes"))?;
        let result=vm.invoke_static(asm,"MeshBuffers","Run",std::slice::from_ref(&m))?;
        ensure!(result==Some(Value::I32(0)),"mesh raw buffers {result:?}");
        let newer=crate::native::bind::mesh::mesh(e,id)?;
        ensure!(newer.submeshes[1].indices==[2,1,0] && newer.index_start(0)==1 && newer.index_start(1)==4);
        let cleared = vm.invoke_static(asm, "MeshBuffers", "ClearRanges", std::slice::from_ref(&m))?;
        ensure!(cleared == Some(Value::I32(0)), "mesh clear and dropped submesh {cleared:?}");
        ensure!(newer.submeshes[1].indices == [2, 1, 0], "clearing mutated the retained snapshot");
        ensure!(!e.gfx()?.mesh_buffers.contains_key(&id), "cleared buffers retained");
        ensure!(mesh.positions.len()==5 && mesh.submeshes[0].indices.is_empty(),"retained reader snapshot changed");
    }
    let surface = vm.load_assembly(include_bytes!("../../tests/fixtures/MeshSurface.dll.bytes"))?;
    let result = vm.invoke_static(surface, "MeshSurface", "Run", std::slice::from_ref(&m))?;
    ensure!(result == Some(Value::I32(0)), "recalculated surface {result:?}");
    let rendered = crate::native::bind::mesh::mesh(e, id)?;
    ensure!(rendered.normals[4] == -glam::Vec3::Z && rendered.tangents[4].w == -1.);
    Ok(())
}

#[test]
#[ignore = "uses installed Mono MidpointRounding and exception types"]
fn installed_midpoint_rounding_matches_mono() -> Result<()> {
    let (live,_) = boot("midpoint-rounding")?;
    let mut vm=live.domain.lock()?;
    let asm=vm.load_assembly(include_bytes!("../../../crysirror-dotnet/tests/fixtures/RoundDouble.exe.bytes"))?;
    let result=vm.invoke_static(asm,"RoundDouble","Run",&[])?;
    ensure!(result==Some(Value::I64(-2311452540596053843)),"Mono rounding signature {result:?}");
    Ok(())
}

#[test]
#[ignore = "requires an installed Mono class library and isolated player storage"]
fn installed_directory_mutations_are_visible_after_prior_lookups() -> Result<()> {
    let (live, _) = boot("directory-mutations")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!(
        "../../../crysirror-dotnet/tests/fixtures/DirectoryMutation.exe.bytes"
    ))?;
    let root = Value::Object(vm.string("C:/game/UserData/qa-directory-mutations")?);
    let result = vm.invoke_static(asm, "DirectoryMutation", "Run", &[root])?;
    ensure!(result == Some(Value::I32(0)), "directory mutation stage {result:?}");
    Ok(())
}

#[test]
#[ignore = "uses the installed Unity particle modules and managed AnimationCurve layout"]
fn installed_particle_motion_curves_change_displacement_and_velocity_with_age() -> Result<()> {
    let (live, _) = boot("particle-motion")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/ParticleMotion.dll.bytes"))?;
    let component = vm.invoke_static(asm, "ParticleMotion", "Create", &[])?.context("ParticleSystem")?;
    let _root = vm.root(component.as_object()?)?;
    let result = vm.invoke_static(asm, "ParticleMotion", "Configure", std::slice::from_ref(&component))?;
    ensure!(result == Some(Value::I32(0)), "particle module configuration {result:?}");
    let id = e.world()?.id(&component)?;
    let fields = crate::native::bind::particles::effective_fields(e, &mut vm, id)?;
    let material = crate::world6::UnityMaterial { shader: "Custom/FX Add".into(), ..Default::default() };
    let import = crate::particles::convert(&fields, None, glam::Mat4::IDENTITY, Some(&material), 13, 0.)?;
    let spec = &import.system.emitters[0];
    ensure!(spec.update.iter().any(|m| matches!(m, crysirror_vfx::Module::AccelerationOverLife { field }
        if field.randomize_each_tick && field.space == crysirror_vfx::SimulationSpace::World)));
    let compiled = spec.compile(&Default::default())?.specialize()?;
    let tick = |id, age| -> Result<crysirror_vfx::Particle> {
        let mut particle = crysirror_vfx::Particle {
            id, position: [0.;3], previous_position: [0.;3], velocity: [0.;3],
            age, lifetime: 1., color: [1.;4], size: [1.;2], rotation: 0., ribbon_id: 0,
        };
        crysirror_vfx::update_particle(&mut particle, &compiled, glam::Mat4::IDENTITY.to_cols_array_2d(), 0.02, 3.)?;
        Ok(particle)
    };
    let mut widths = Vec::new();
    for id in [29,33] {
        let birth = crysirror_vfx::spawn_particle(&compiled,id,glam::Mat4::IDENTITY.to_cols_array_2d())?;
        let aged = tick(id,0.48)?;
        ensure!((aged.size[0]-birth.size[0]*0.5).abs()<1e-5
            && (aged.size[1]-birth.size[1]*0.5).abs()<1e-5,
            "size for {id}: {:?} from {:?}, {:?}", aged.size, birth.size, spec.update);
        ensure!((aged.color[0]-birth.color[0]*0.5).abs()<1e-5
            && (aged.color[2]-birth.color[2]*0.75).abs()<1e-5 && (aged.color[3]-0.375).abs()<1e-5,
            "tint {:?} from {:?}",aged.color,birth.color);
        let young = tick(id,0.23)?;
        ensure!((young.size[0]-birth.size[0]*0.25).abs()<1e-5
            && (young.size[1]-birth.size[1]*0.5).abs()<1e-5);
        widths.push(birth.size[0]);
    }
    ensure!(widths[0]!=widths[1], "birth sizes {widths:?}");
    let young = tick(29, 0.24)?;
    let old = tick(29, 0.74)?;
    ensure!((young.rotation+0.08).abs()<1e-5 && (old.rotation-0.08).abs()<1e-5,
        "signed angle increments {} {}",young.rotation,old.rotation);
    // Mid-step age is .25/.75. The X motion is velocity without acceleration,
    // the independent Z force changes persistent velocity before integration.
    ensure!((young.position[0]+0.04).abs()<1e-5 && (old.position[0]+0.12).abs()<1e-5, "displacements {:?} {:?}", young.position, old.position);
    ensure!(young.velocity[0]==0. && (young.velocity[2]-0.04).abs()<1e-5 && (old.velocity[2]-0.12).abs()<1e-5, "velocity {:?} {:?}, modules {:?}", young.velocity, old.velocity, spec.update);
    ensure!((old.position[2]-0.0024).abs()<1e-5);
    ensure!((0.02..=0.10).contains(&young.position[1]) && young.position[1] == old.position[1]);
    ensure!(tick(33, 0.24)?.position[1] != young.position[1]);
    Ok(())
}

#[test]
#[ignore = "uses installed player file APIs and isolated writable storage"]
fn installed_file_moves_preserve_occupied_names_and_update_file_info() -> Result<()> {
    let (live, _) = boot("file-moves")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../../crysirror-dotnet/tests/fixtures/FileMove.exe.bytes"))?;
    let root = Value::Object(vm.string("C:/game/UserData/qa-exclusive-move")?);
    let result = vm.invoke_static(asm, "FileMove", "Run", &[root])?;
    ensure!(result == Some(Value::I32(0)), "file move stage {result:?}");
    Ok(())
}

#[test]
#[ignore = "reads the original player and build settings and calls its Application API"]
fn installed_application_build_identity_matches_serialized_managers() -> Result<()> {
    let (live,_) = boot("build-identity")?;
    let e = &live.session.as_ref().context("session")?.engine;
    let files = e.files()?;
    let index = files.files.iter().position(|file| file.name == "globalgamemanagers").context("global managers")?;
    let file = &files.files[index].file;
    let build = file.objects.iter().find(|x| x.class_id==141).context("BuildSettings")?;
    let player = file.objects.iter().find(|x| x.class_id==129).context("PlayerSettings")?.path_id;
    let bytes = file.bytes(build)?;
    let mut reader=crate::Reader::new(&bytes);
    // Each of these three standalone player layouts has four string lists,
    // a 16-byte GUID and the build flag. Decode independently of the type tree.
    for _ in 0..4 { for _ in 0..reader.count(4)? { reader.bytes()?; } }
    let raw=reader.take(16)?;
    let guid: String=raw.iter().map(|b|format!("{:02x}", b.rotate_left(4))).collect();
    let pro=reader.bool()?;
    let settings=files.decode(crate::native::assets::Source{file:index,path_id:player})?;
    let version=settings.string("bundleVersion").context("bundleVersion")?;
    let cloud=settings.string("cloudProjectId").context("cloudProjectId")?;
    ensure!(!version.is_empty() && raw.iter().any(|&b| b!=0),"fixture has no distinct build identity");
    drop(files);
    let mut vm=live.domain.lock()?;
    let asm=vm.load_assembly(include_bytes!("../../tests/fixtures/PlayerBuildInfo.dll.bytes"))?;
    let args=[Value::Object(vm.string(&guid)?),Value::I32(i32::from(pro)),Value::Object(vm.string(version)?),Value::Object(vm.string(cloud)?)];
    let result=vm.invoke_static(asm,"PlayerBuildInfo","Check",&args)?;
    ensure!(result==Some(Value::I32(0)), "Application build identity stage {result:?}");
    Ok(())
}

#[test]
#[ignore = "loads the installed render target and texture assemblies"]
fn installed_render_target_first_use_and_readback() -> Result<()> {
    let (live, _) = boot("render-target-first-use")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/RenderTargetBinding.dll.bytes"))?;
    let result = vm.invoke_static(asm, "RenderTargetBinding", "Run", &[])?;
    ensure!(result == Some(Value::I32(0)), "render target stage {result:?}");
    Ok(())
}

#[test]
#[ignore = "calls the installed ImageConversion module and decodes its output"]
fn installed_png_texture_channels_and_rows() -> Result<()> {
    let (live, _) = boot("texture-png")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/PngTexture.dll.bytes"))?;
    for alpha in [false, true] {
        let output = vm.invoke_static(asm, "PngTexture", "Encode", &[Value::I32(i32::from(alpha))])?.context("PNG result")?;
        let bytes = vm.byte_array(output.as_object()?)?;
        ensure!(bytes.get(25) == Some(if alpha { &6 } else { &2 }), "PNG IHDR color type");
        let surface = crysirror_image::decode_standard(&bytes)?;
        ensure!((surface.width, surface.height) == (1, 2));
        ensure!(surface.rgba == [85, 98, 123, if alpha {16} else {255}, 23, 38, 47, if alpha {50} else {255}], "decoded texture rows: {:?}", surface.rgba);
    }
    Ok(())
}

#[test]
#[ignore = "requires the 2019 ImageConversion array API"]
fn installed_png_array_stride_and_channels() -> Result<()> {
    let (live, _) = boot("array-png")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/ArrayImage.dll.bytes"))?;
    for (name, args, color, width, pixels) in [
        ("Rgba", vec![Value::I32(0)], 6, 1, vec![50,60,70,80,1,2,3,4]),
        ("Rgba", vec![Value::I32(1)], 6, 1, vec![50,60,70,80,1,2,3,4]),
        ("Rgb", Vec::new(), 2, 1, vec![4,5,6,255,1,2,3,255]),
        ("Gray", Vec::new(), 0, 2, vec![31,31,31,255,79,79,79,255,5,5,5,255,19,19,19,255]),
    ] {
        let output = vm.invoke_static(asm, "ArrayImage", name, &args)?.context("encoded array")?;
        let bytes = vm.byte_array(output.as_object()?)?;
        ensure!(bytes.get(25)==Some(&color), "{name} IHDR");
        let image = crysirror_image::decode_standard(&bytes)?;
        ensure!((image.width, image.height)==(width, 2) && image.rgba==pixels, "{name} decoded rows {:?}", image.rgba);
    }
    Ok(())
}

#[test]
#[ignore = "uses the original PNG/JPEG LoadImage wrappers and texture accessors"]
fn installed_load_image_replaces_format_and_mips() -> Result<()> {
    let (live, _) = boot("load-image-formats")?;
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/LoadImageFormats.dll.bytes"))?;
    let png = crysirror_image::encode_png(&crysirror_image::ImageSurface {
        width: 2, height: 2, rgba: vec![1,2,3,4, 5,6,7,8, 50,60,70,80, 90,100,110,120],
    })?;
    let jpeg = crysirror_image::encode_jpeg(&crysirror_image::ImageSurface {
        width: 4, height: 2, rgba: [128,32,64,255].repeat(8),
    }, 95)?;
    let args = [Value::Object(vm.new_byte_array(png)?), Value::Object(vm.new_byte_array(jpeg)?)];
    let result = vm.invoke_static(asm, "LoadImageFormats", "Read", &args)?;
    ensure!(result == Some(Value::I32(0)), "LoadImage stage {result:?}");
    Ok(())
}

#[test]
#[ignore = "calls both original generic component entry points on installed scene objects"]
fn installed_component_generic_lookup() -> Result<()> {
    let (live, _) = boot("component-generic-lookup")?;
    let session = live.session.as_ref().context("session")?;
    let has_try = session.engine.unity_version.starts_with("2019.4.");
    let mut vm = live.domain.lock()?;
    let asm = vm.load_assembly(include_bytes!("../../tests/fixtures/ComponentLookup.dll.bytes"))?;
    for name in if has_try { &["Get", "Try"][..] } else { &["Get"][..] } {
        let result = vm.invoke_static(asm, "ComponentLookup", name, &[])?;
        ensure!(result == Some(Value::I32(0)), "{name} lookup stage {result:?}");
    }
    Ok(())
}
