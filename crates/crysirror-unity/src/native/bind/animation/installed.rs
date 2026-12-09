// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{assets::Source, loader};
use crysirror_dotnet::clr::Value;
use std::path::PathBuf;

#[test]
#[ignore = "set UNITY_AI_DATA and UNITY_QA_STATE for the installed Unity 2018.2 title fixture"]
fn installed_ai_caption_animator_changes_real_tmp_color() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_AI_DATA").context("UNITY_AI_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "animator")?;
    let boot = prepare(
        Config {
            data_dir: data
                .file_name()
                .and_then(|s| s.to_str())
                .context("game data directory")?
                .to_owned(),
            backend: Backend::Mono,
            canvas: None,
        },
        vfs.storage(client)?,
        Cancellation::default(),
    )?;
    let live = Live::start(boot, 0)?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    // The serialized title component (level3:101) binds sharedassets3:157,
    // a controller whose sole clip is the four-second alpha ping-pong.
    let title = e.files()?.player_file("level3")?;
    let id = loader::load(
        e,
        &mut vm,
        Source {
            file: title,
            path_id: 101,
        },
    )?
    .context("title animator")?;
    let (wrapper, caption, assembly) = {
        let w = e.world()?;
        let obj = w.obj(id)?;
        let go = w.go(w.owner(id)?)?;
        let text = go
            .components
            .iter()
            .filter_map(|id| w.objects.get(id))
            .find(|o| vm.type_name(&o.ty).ok().as_deref() == Some("TMPro.TextMeshProUGUI"))
            .context("original title TMP caption")?;
        (w.wrapper(id)?, text.wrapper.object(), obj.ty.assembly)
    };
    let name = "UnityEngine.Animator";
    let speed = vm.find_method(assembly, name, "set_speed", 1)?;
    let update = vm.find_method(assembly, name, "Update", 1)?;
    let hash = vm.find_method(assembly, name, "StringToHash", 1)?;
    let state = Value::Object(vm.string("alpha pingpong")?);
    let hash = vm.invoke(hash, &[state])?.context("state hash")?;
    assert_eq!(hash.as_i32()? as u32, 2368187611);
    let resolve = vm.find_method(assembly, name, "ResolveHash", 1)?;
    let resolved = vm
        .invoke(
            resolve,
            &[wrapper.clone(), Value::I32(2368187611u32 as i32)],
        )?
        .context("Animator.ResolveHash")?;
    assert_eq!(crate::native::text(&vm, &resolved)?, "alpha pingpong");
    let display = vm.find_method(assembly, name, "GetAnimatorStateName", 2)?;
    let display = vm
        .invoke(display, &[wrapper.clone(), Value::I32(0), Value::I32(1)])?
        .context("release diagnostic state name")?;
    assert_eq!(crate::native::text(&vm, &display)?, "");
    let ty = vm.find_type(assembly, name)?;
    let methods = vm.assembly(assembly)?;
    let token = *methods
        .type_def(ty.token)?
        .methods
        .iter()
        .find(|&&t| {
            methods.method(t).is_ok_and(|m| {
                m.name == "Play"
                    && matches!(
                        m.signature.params.as_slice(),
                        [crysirror_dotnet::clr::metadata::TypeSig::I4, _, _]
                    )
            })
        })
        .context("native Animator.Play")?;
    vm.invoke(
        crysirror_dotnet::clr::MethodHandle::new(assembly, token),
        &[wrapper.clone(), hash, Value::I32(0), Value::F32(0.)],
    )?;
    let color = |vm: &mut crysirror_dotnet::clr::Runtime| -> Result<[f32; 4]> {
        let field = vm.get_field(caption, "m_fontColor")?;
        Ok(e.layouts.color(vm, &field)?)
    };
    vm.invoke(update.clone(), &[wrapper.clone(), Value::F32(3.)])?;
    let faded = color(&mut vm)?;
    for (actual, expected) in faded
        .into_iter()
        .zip([235. / 255., 226. / 255., 215. / 255., 0.])
    {
        assert!((actual - expected).abs() < 1e-5, "{faded:?}");
    }
    let layer = vm.find_method(assembly, name, "GetLayerIndex", 1)?;
    let base_layer = Value::Object(vm.string("Base Layer")?);
    assert_eq!(
        vm.invoke(layer, &[wrapper.clone(), base_layer])?
            .context("Base Layer")?
            .as_i32()?,
        0
    );
    let current = vm.find_method(assembly, name, "GetCurrentAnimatorStateInfo", 1)?;
    let Some(Value::Struct(info)) = vm.invoke(current, &[wrapper.clone(), Value::I32(0)])? else {
        anyhow::bail!("current state info")
    };
    let field = |name: &str| {
        info.fields.iter().find_map(|(f, v)| {
            (vm.assembly(f.assembly).ok()?.field(f.token).ok()?.name == name).then_some(v)
        })
    };
    assert!(matches!(field("m_NormalizedTime"),Some(Value::F32(v)) if (*v-0.75).abs()<1e-5));
    assert!(matches!(field("m_Length"),Some(Value::F32(v)) if (*v-4.).abs()<1e-5));
    assert!(matches!(field("m_Loop"), Some(Value::I32(1))));
    vm.invoke(speed.clone(), &[wrapper.clone(), Value::F32(0.)])?;
    vm.invoke(update.clone(), &[wrapper.clone(), Value::F32(1.)])?;
    assert_eq!(color(&mut vm)?, faded);
    vm.invoke(speed, &[wrapper.clone(), Value::F32(1.)])?;
    vm.invoke(update, &[wrapper, Value::F32(1.)])?;
    assert!((color(&mut vm)?[3] - 1.).abs() < 1e-5);
    // Director 206 has a serialized binding from its track 256 to animator 99.
    let object = |vm: &mut crysirror_dotnet::clr::Runtime, file, path_id| -> Result<Value> {
        let id = loader::load(e, vm, Source { file, path_id })?.context("scene binding object")?;
        Ok(e.world()?.wrapper(id)?)
    };
    let director = object(&mut vm, title, 206)?;
    let shared = e.files()?.player_file("sharedassets3.assets")?;
    let key = object(&mut vm, shared, 256)?;
    let original = object(&mut vm, title, 99)?;
    let ty = vm.runtime_type(&director)?;
    let get = vm.find_method(
        ty.assembly,
        "UnityEngine.Playables.PlayableDirector",
        "GetGenericBinding",
        1,
    )?;
    let set = vm.find_method(
        ty.assembly,
        "UnityEngine.Playables.PlayableDirector",
        "Internal_SetGenericBinding",
        2,
    )?;
    let has = vm.find_method(
        ty.assembly,
        "UnityEngine.Playables.PlayableDirector",
        "HasGenericBinding",
        1,
    )?;
    let args = [director.clone(), key.clone()];
    assert_eq!(
        vm.invoke(get.clone(), &args)?.and_then(|v| v.object_ref()),
        original.object_ref()
    );
    vm.invoke(set.clone(), &[director.clone(), key.clone(), Value::Null])?;
    assert_eq!(
        vm.invoke(has, &args)?
            .context("binding presence")?
            .as_i32()?,
        1
    );
    assert!(
        vm.invoke(get.clone(), &args)?
            .context("null track value")?
            .is_null()
    );
    vm.invoke(set, &[director, key, original.clone()])?;
    assert_eq!(
        vm.invoke(get, &args)?.and_then(|v| v.object_ref()),
        original.object_ref()
    );
    let owner = "UnityEngine.Playables.PlayableDirector";
    let duration = vm.find_method(ty.assembly, owner, "get_duration", 0)?;
    let director = args[0].clone();
    let Some(Value::F64(length)) = vm.invoke(duration, std::slice::from_ref(&director))? else {
        anyhow::bail!("Timeline duration")
    };
    assert!(length > 0.0);
    let play = vm.find_method(ty.assembly, owner, "Play", 0)?;
    let set_time = vm.find_method(ty.assembly, owner, "set_time", 1)?;
    let eval = vm.find_method(ty.assembly, owner, "Evaluate", 0)?;
    let state = vm.find_method(ty.assembly, owner, "GetPlayState", 0)?;
    let stop = vm.find_method(ty.assembly, owner, "Stop", 0)?;
    let bound = vm.find_method(assembly, name, "get_hasBoundPlayables", 0)?;
    assert_eq!(
        vm.invoke(bound.clone(), std::slice::from_ref(&original))?
            .context("inactive graph")?
            .as_i32()?,
        0
    );
    vm.invoke(play, std::slice::from_ref(&director))?;
    assert_eq!(
        vm.invoke(state.clone(), std::slice::from_ref(&director))?
            .context("playing")?
            .as_i32()?,
        1
    );
    assert_eq!(
        vm.invoke(bound.clone(), std::slice::from_ref(&original))?
            .context("bound graph")?
            .as_i32()?,
        1
    );
    let initial = color(&mut vm)?;
    let mut changed = false;
    for step in 1..=8 {
        vm.invoke(
            set_time.clone(),
            &[director.clone(), Value::F64(length * step as f64 / 9.)],
        )?;
        vm.invoke(eval.clone(), std::slice::from_ref(&director))?;
        changed |= color(&mut vm)? != initial;
    }
    assert!(
        changed,
        "original Timeline track 257 did not animate the bound title caption"
    );
    vm.invoke(stop, std::slice::from_ref(&director))?;
    assert_eq!(
        vm.invoke(bound, std::slice::from_ref(&original))?
            .context("released graph")?
            .as_i32()?,
        0
    );
    assert_eq!(
        vm.invoke(state, std::slice::from_ref(&director))?
            .context("stopped")?
            .as_i32()?,
        0
    );
    // Real ordinary animal prefab and controller used by AI's locomotion scripts.
    // The animator on the fairy prefab starts unbound, so assign the shipped
    // controller just as scripts do through the public Animator API.
    let storage = vfs.storage(client)?;
    let open = |name: &str| -> Result<usize> {
        let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, name)?;
        let bundle = crate::bundle::Bundle::open(storage.open_asset(&path)?)?;
        let mut files = e.files()?;
        let ix = files.open_bundle(&path, bundle)?;
        Ok(files.bundles[ix].files[0])
    };
    let motion_file = open("abdata/animator/action/animal/00.unity3d")?;
    let fairy_file = open("abdata/prefabs/chara/animal/00.unity3d")?;
    let fairy = object(&mut vm, fairy_file, 6444719282507911545)?;
    let control = object(&mut vm, motion_file, -8802891869768218737)?;
    let controller = vm.find_method(assembly, name, "set_runtimeAnimatorController", 1)?;
    vm.invoke(controller, &[fairy.clone(), control])?;
    let count = vm.find_method(assembly, name, "get_parameterCount", 0)?;
    assert_eq!(
        vm.invoke(count, std::slice::from_ref(&fairy))?
            .context("parameter count")?
            .as_i32()?,
        1
    );
    let params = vm.find_method(assembly, name, "get_parameters", 0)?;
    let array = vm
        .invoke(params, std::slice::from_ref(&fairy))?
        .context("Animator parameters")?;
    let values = vm.array_values(&array)?;
    let param = values[0].as_object()?;
    let param_name = vm.get_field(param, "m_Name")?;
    assert_eq!(crate::native::text(&vm, &param_name)?, "locomotion");
    assert!(matches!(
        vm.get_field(param, "m_DefaultFloat")?,
        Value::F32(0.)
    ));
    assert_eq!(vm.get_field(param, "m_Type")?.as_i32()?, 1);
    let get = vm.find_method(assembly, name, "GetFloatID", 1)?;
    let set = vm.find_method(assembly, name, "SetFloatID", 2)?;
    let parameter = Value::I32(crate::animator::crc32("locomotion") as i32);
    let bone_ids = [
        5044357732562877114,
        7774388514645714573,
        8389487418233457117,
        4570097777556313723,
        -8531463869099478630,
        -9202614390342433517,
        -7643017853455347169,
    ];
    let mut bones = Vec::new();
    for path_id in bone_ids {
        let tr = object(&mut vm, fairy_file, path_id)?;
        bones.push(e.world()?.id(&tr)?);
    }
    let play = crysirror_dotnet::clr::MethodHandle::new(assembly, token);
    let update = vm.find_method(assembly, name, "Update", 1)?;
    let sample = |vm: &mut crysirror_dotnet::clr::Runtime,
                  param: f32|
     -> Result<Vec<(glam::Vec3, glam::Quat)>> {
        vm.invoke(
            set.clone(),
            &[fairy.clone(), parameter.clone(), Value::F32(param)],
        )?;
        assert!(
            matches!(vm.invoke(get.clone(),&[fairy.clone(),parameter.clone()])?,Some(Value::F32(v)) if v==param)
        );
        vm.invoke(
            play.clone(),
            &[
                fairy.clone(),
                parameter.clone(),
                Value::I32(0),
                Value::F32(0.37),
            ],
        )?;
        vm.invoke(update.clone(), &[fairy.clone(), Value::F32(0.)])?;
        let w = e.world()?;
        bones
            .iter()
            .map(|&id| {
                let bone = w.tr(id)?;
                Ok((bone.position, bone.rotation))
            })
            .collect()
    };
    let filter = vm.find_method(assembly, name, "SetFloatIDDamp", 4)?;
    vm.invoke(
        filter.clone(),
        &[
            fairy.clone(),
            parameter.clone(),
            Value::F32(1.),
            Value::F32(0.75),
            Value::F32(-0.25),
        ],
    )?;
    assert!(
        matches!(vm.invoke(get.clone(),&[fairy.clone(),parameter.clone()])?,Some(Value::F32(v)) if (v-0.25).abs()<1e-6)
    );
    vm.invoke(
        filter,
        &[
            fairy.clone(),
            parameter.clone(),
            Value::F32(0.8),
            Value::F32(0.),
            Value::F32(0.),
        ],
    )?;
    assert!(
        matches!(vm.invoke(get.clone(),&[fairy.clone(),parameter.clone()])?,Some(Value::F32(v)) if (v-0.8).abs()<1e-6)
    );
    let idle = sample(&mut vm, 0.)?;
    let moving = sample(&mut vm, 1.)?;
    let halfway = sample(&mut vm, 0.5)?;
    let mut different = 0;
    for ((a, b), mid) in idle.iter().zip(moving.iter()).zip(halfway.iter()) {
        if a.0.distance(b.0) > 0.001 || a.1.dot(b.1).abs() < 0.9999 {
            different += 1
        }
        assert!(a.0.lerp(b.0, 0.5).distance(mid.0) < 0.001);
        assert!(a.1.lerp(b.1, 0.5).dot(mid.1).abs() > 0.9999);
    }
    assert!(
        different > 0,
        "original locomotion endpoints have identical bone poses"
    );
    let clips = vm.find_method(assembly, name, "GetCurrentAnimatorClipInfo", 1)?;
    let array = vm
        .invoke(clips, &[fairy.clone(), Value::I32(0)])?
        .context("fairy clip info")?;
    let infos = vm.array_values(&array)?;
    let mut contributing = Vec::new();
    for info in infos {
        let Value::Struct(info) = info else {
            anyhow::bail!("AnimatorClipInfo")
        };
        let mut clip = None;
        let mut weight = None;
        for (f, v) in &info.fields {
            match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "m_ClipInstanceID" => clip = Some(v.as_i32()?),
                "m_Weight" => {
                    if let Value::F32(w) = v {
                        weight = Some(*w)
                    }
                }
                _ => (),
            }
        }
        let w = e.world()?;
        contributing.push((
            w.obj(clip.context("clip id")?)?.name.clone(),
            weight.context("clip weight")?,
        ));
    }
    assert_eq!(
        contributing,
        vec![
            ("fairy_Idle".to_string(), 0.5),
            ("fairy_move".to_string(), 0.5)
        ]
    );
    let current = vm.find_method(assembly, name, "GetCurrentAnimatorStateInfo", 1)?;
    let Some(Value::Struct(info)) = vm.invoke(current, &[fairy, Value::I32(0)])? else {
        anyhow::bail!("fairy state")
    };
    let len = info
        .fields
        .iter()
        .find_map(|(f, v)| {
            if vm.assembly(f.assembly).ok()?.field(f.token).ok()?.name == "m_Length" {
                if let Value::F32(len) = v {
                    return Some(*len);
                }
            }
            None
        })
        .context("fairy cycle duration")?;
    // Both clips run 50/30 seconds. The move node's reciprocal speed
    // is 2/3, the idle node's is 1, and each contributes half.
    assert!((len - (50. / 30.) * (1. + 2. / 3.) * 0.5).abs() < 1e-4);
    Ok(())
}

#[test]
#[ignore = "set UNITY_AI_DATA and UNITY_QA_STATE for the 2018 title-to-map startup"]
fn installed_ai_title_logo_and_caption_visible_after_managed_map_load() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_AI_DATA").context("UNITY_AI_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(2);
    vfs.register(client, "unity", "title-animation")?;
    let mut live = Live::start(
        prepare(
            Config {
                data_dir: data
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("game data")?
                    .to_owned(),
                backend: Backend::Mono,
                canvas: None,
            },
            vfs.storage(client)?,
            Cancellation::default(),
        )?,
        0,
    )?;
    let session = live.session.as_mut().context("Mono session")?;
    let e = session.engine.clone();
    let mut vm = live.domain.lock()?;
    let mut seen = [false; 3];
    let mut last = [0.; 3];
    // The original plays its title Director after the logo and map loads,
    // then starts a four-second caption ping-pong from TitleScene.Update.
    let mut caption_min_after_intro = 1.0f32;
    let mut caption_max_after_intro = 0.0f32;
    for frame in 1..=1500 {
        session.update(&mut vm, frame * 16)?;
        if frame % 15 != 0 {
            continue;
        }
        let w = e.world()?;
        if !w
            .scenes
            .iter()
            .any(|s| s.loaded && s.name.to_ascii_lowercase().contains("map_title"))
        {
            continue;
        }
        for &id in &w.order {
            let Some(o) = w.objects.get(&id) else {
                continue;
            };
            if o.class != 1 || !w.active_in_hierarchy(id) {
                continue;
            }
            let (i, property) = match o.name.as_str() {
                "imgTitle" => (0, "m_Color"),
                "PressInductionCaption" => (1, "m_fontColor"),
                "imgSeparate" => (2, ""),
                _ => continue,
            };
            if !w.path(id).contains("/Canvas/Title/") {
                continue;
            }
            let value = if property.is_empty() {
                w.tr(w.transform_of(id)?)?.scale.x
            } else {
                let Some(val) = w
                    .go(id)?
                    .components
                    .iter()
                    .filter_map(|c| w.objects.get(c))
                    .find_map(|s| vm.get_field(s.wrapper.object(), property).ok())
                else {
                    continue;
                };
                e.layouts.color(&mut vm, &val)?[3]
            };
            last[i] = value;
            seen[i] |= value > 0.5;
            if i == 1 && frame >= 1150 {
                caption_min_after_intro = caption_min_after_intro.min(value);
                caption_max_after_intro = caption_max_after_intro.max(value);
            }
        }
    }
    assert_eq!(
        seen,
        [true; 3],
        "original title output, latest logo alpha, caption alpha, separator x = {last:?}; {:?}",
        session
            .take_log()
            .into_iter()
            .filter(|s| s.contains("TitleScene") || s.contains("unbound") || s.contains("Director"))
            .collect::<Vec<_>>()
    );
    assert!(
        caption_max_after_intro - caption_min_after_intro > 0.5,
        "caption alpha after title intro: {caption_min_after_intro}..{caption_max_after_intro}"
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE for a standalone Mono player"]
fn installed_legacy_animation_drives_transform_and_preserves_independent_states() -> Result<()> {
    use crate::managed::{Fields, Value as F};
    use crate::native::{
        bind::core,
        world::{Asset, Kind},
    };
    use crysirror_dotnet::clr::TypeHandle;
    let (live, _) = super::installed_profiles::boot("legacy-animation")?;
    let e = &live.session.as_ref().context("native session")?.engine;
    let mut vm = live.domain.lock()?;
    let go = core::create_game_object(e, &mut vm, None, "Animated", false)?;
    let animation = e.managed_type(&vm, "UnityEngine.Animation")?;
    let state = e.managed_type(&vm, "UnityEngine.AnimationState")?;
    for (ty, expected) in [(&animation, 35), (&state, 24)] {
        let assembly = vm.assembly(ty.assembly)?;
        let name = vm.type_name(ty)?;
        let mut count = 0;
        for &token in &assembly.type_def(ty.token)?.methods {
            let method = assembly.method(token)?;
            if method.impl_flags & 0x1000 == 0 {
                continue;
            }
            ensure!(
                vm.has_any_binding(
                    &name,
                    &method.name,
                    method.signature.params.len(),
                    !method.signature.has_this
                ),
                "unbound {name}::{}",
                method.name
            );
            count += 1;
        }
        ensure!(count == expected, "{name} has {count} internal calls");
    }
    let clip_ty = e.managed_type(&vm, "UnityEngine.AnimationClip")?;
    let component = core::add_component(e, &mut vm, go, &animation)?;
    let object = e.world()?.wrapper(component)?;
    let layout = e.managed_type(&vm, "UnityEngine.UI.LayoutElement")?;
    let receiver = core::add_component(e, &mut vm, go, &layout)?;
    let receiver = e.world()?.wrapper(receiver)?;
    let get_priority = vm.find_method_by_signature(&layout, "get_layoutPriority", &[])?;
    ensure!(
        vm.invoke(get_priority.clone(), std::slice::from_ref(&receiver))? != Some(Value::I32(37))
    );
    let make_clip =
        |vm: &mut crysirror_dotnet::clr::Runtime, name: &str, end: f32| -> Result<Value> {
            let keys = [(0., 0.), (1., end)].map(|(t, x)| {
                F::Struct(Fields(vec![
                    ("time".into(), F::Float(t)),
                    ("value".into(), F::Floats(vec![x, 0., 0.])),
                    ("inSlope".into(), F::Floats(vec![end, 0., 0.])),
                    ("outSlope".into(), F::Floats(vec![end, 0., 0.])),
                ]))
            });
            let curve = F::Struct(Fields(vec![("m_Curve".into(), F::Array(keys.into()))]));
            let track = F::Struct(Fields(vec![
                ("path".into(), F::String(String::new())),
                ("curve".into(), curve),
            ]));
            let fields = Fields(vec![
                ("m_Legacy".into(), F::Bool(true)),
                ("m_WrapMode".into(), F::Int(1)),
                ("m_SampleRate".into(), F::Float(30.)),
                ("m_PositionCurves".into(), F::Array(vec![track])),
                (
                    "m_Events".into(),
                    F::Array(vec![F::Struct(Fields(vec![
                        ("time".into(), F::Float(0.125)),
                        (
                            "functionName".into(),
                            F::String("set_layoutPriority".into()),
                        ),
                        ("intParameter".into(), F::Int(37)),
                    ]))]),
                ),
            ]);
            let obj = vm.new_object(&clip_ty)?;
            let mut w = e.world()?;
            let id = w.allocate_id(false);
            w.insert(
                vm,
                id,
                obj,
                74,
                clip_ty.clone(),
                name.into(),
                Kind::Asset(Asset {
                    source: None,
                    fields: Some(fields),
                }),
            )?;
            Ok(Value::Object(obj))
        };
    let add = vm.find_method_by_signature(
        &animation,
        "AddClip",
        &[clip_ty.clone(), TypeHandle::builtin(14)],
    )?;
    let get = vm.find_method_by_signature(&animation, "get_Item", &[TypeHandle::builtin(14)])?;
    let play = vm.find_method_by_signature(&animation, "Play", &[TypeHandle::builtin(14)])?;
    let sample = vm.find_method_by_signature(&animation, "Sample", &[])?;
    let time =
        vm.find_method_by_signature(&state, "set_normalizedTime", &[TypeHandle::builtin(12)])?;
    let a = Value::Object(vm.string("First")?);
    let b = Value::Object(vm.string("Second")?);
    for (name, end) in [(&a, 4.), (&b, 12.)] {
        let c = make_clip(&mut vm, "Fixture", end)?;
        vm.invoke(add.clone(), &[object.clone(), c, name.clone()])?;
    }
    let first = vm
        .invoke(get.clone(), &[object.clone(), a.clone()])?
        .context("first")?;
    let second = vm
        .invoke(get.clone(), &[object.clone(), b.clone()])?
        .context("second")?;
    ensure!(
        first != second && vm.invoke(get, &[object.clone(), a.clone()])? == Some(first.clone())
    );
    ensure!(vm.invoke(play.clone(), &[object.clone(), a.clone()])? == Some(Value::I32(1)));
    vm.invoke(time.clone(), &[first.clone(), Value::F32(0.5)])?;
    vm.invoke(sample.clone(), std::slice::from_ref(&object))?;
    let tr = e.world()?.transform_of(go)?;
    ensure!((e.world()?.local_position(tr)?.x - 2.).abs() < 1e-4);
    let queue =
        vm.find_method_by_signature(&animation, "PlayQueued", &[TypeHandle::builtin(14)])?;
    let queued = vm
        .invoke(queue, &[object.clone(), b.clone()])?
        .context("queued")?;
    ensure!(queued != second);
    let count = vm.find_method_by_signature(&animation, "GetClipCount", &[])?;
    ensure!(vm.invoke(count, std::slice::from_ref(&object))? == Some(Value::I32(2)));
    let enabled = vm.find_method_by_signature(&state, "get_enabled", &[])?;
    ensure!(vm.invoke(enabled.clone(), std::slice::from_ref(&queued))? == Some(Value::I32(0)));
    vm.invoke(time.clone(), &[first, Value::F32(1.)])?;
    e.clock.lock().unwrap().delta = 0.25;
    crate::native::bind::animation::frame(e, &mut vm)?;
    ensure!(vm.invoke(enabled.clone(), std::slice::from_ref(&queued))? == Some(Value::I32(1)));
    crate::native::bind::animation::frame(e, &mut vm)?;
    ensure!((e.world()?.local_position(tr)?.x - 3.).abs() < 1e-4);
    // Play addresses the named state rather than the queued temporary instance.
    ensure!(vm.invoke(play, &[object.clone(), b])? == Some(Value::I32(1)));
    vm.invoke(time, &[second, Value::F32(0.25)])?;
    vm.invoke(sample, std::slice::from_ref(&object))?;
    ensure!((e.world()?.local_position(tr)?.x - 3.).abs() < 1e-4);
    let cross = vm.find_method_by_signature(
        &animation,
        "CrossFade",
        &[TypeHandle::builtin(14), TypeHandle::builtin(12)],
    )?;
    vm.invoke(cross, &[object.clone(), a, Value::F32(0.5)])?;
    crate::native::bind::animation::frame(e, &mut vm)?;
    ensure!(
        vm.invoke(get_priority, std::slice::from_ref(&receiver))? == Some(Value::I32(37)),
        "original LayoutElement did not receive AnimationEvent"
    );
    let blended = e.world()?.local_position(tr)?.x;
    ensure!(
        (blended - 3.5).abs() < 1e-4,
        "expected halfway blended Translation.x=3.5, got {blended}"
    );
    let get_cull = vm.find_method(
        animation.assembly,
        "UnityEngine.Animation",
        "get_cullingType",
        0,
    )?;
    let set_cull = vm.find_method(
        animation.assembly,
        "UnityEngine.Animation",
        "set_cullingType",
        1,
    )?;
    let get_flag = vm.find_method(
        animation.assembly,
        "UnityEngine.Animation",
        "get_animateOnlyIfVisible",
        0,
    )?;
    let set_flag = vm.find_method(
        animation.assembly,
        "UnityEngine.Animation",
        "set_animateOnlyIfVisible",
        1,
    )?;
    for mode in [2, 3] {
        vm.invoke(set_cull.clone(), &[object.clone(), Value::I32(mode)])?;
        ensure!(vm.invoke(get_cull.clone(), std::slice::from_ref(&object))? == Some(Value::I32(1)));
        ensure!(vm.invoke(get_flag.clone(), std::slice::from_ref(&object))? == Some(Value::I32(1)));
    }
    vm.invoke(set_flag.clone(), &[object.clone(), Value::I32(0)])?;
    ensure!(vm.invoke(get_cull, std::slice::from_ref(&object))? == Some(Value::I32(0)));
    let bounds = e.managed_type(&vm, "UnityEngine.Bounds")?;
    let zero = vm.default_value(&bounds)?;
    let Value::Struct(mut changed) = zero.clone() else {
        anyhow::bail!("Bounds value")
    };
    let center = vm.instance_fields(&bounds)?[0].clone();
    changed
        .fields
        .insert(center, e.layouts.new_vec3(&mut vm, glam::Vec3::ONE)?);
    let set_bounds = vm.find_method(
        animation.assembly,
        "UnityEngine.Animation",
        "set_localBounds",
        1,
    )?;
    let get_bounds = vm.find_method(
        animation.assembly,
        "UnityEngine.Animation",
        "get_localBounds",
        0,
    )?;
    vm.invoke(set_bounds, &[object.clone(), Value::Struct(changed)])?;
    ensure!(vm.invoke(get_bounds, std::slice::from_ref(&object))? == Some(zero));
    let camera = e.managed_type(&vm, "UnityEngine.Camera")?;
    let mask = vm.find_method(camera.assembly, "UnityEngine.Camera", "set_cullingMask", 1)?;
    for existing in crate::native::bind::camera::cameras(e)? {
        let existing = e.world()?.wrapper(existing)?;
        vm.invoke(mask.clone(), &[existing, Value::I32(0)])?;
    }
    let camera_go = core::create_game_object(e, &mut vm, None, "VisibilityCamera", false)?;
    let camera_id = core::add_component(e, &mut vm, camera_go, &camera)?;
    let camera_wrapper = e.world()?.wrapper(camera_id)?;
    let camera_tr = e.world()?.transform_of(camera_go)?;
    e.world()?
        .set_world_position(camera_tr, glam::Vec3::new(2., 0., -8.))?;
    let game_object = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let cube = vm
        .invoke_static(
            game_object.assembly,
            "UnityEngine.GameObject",
            "CreatePrimitive",
            &[Value::I32(3)],
        )?
        .context("original cube")?;
    {
        let mut w = e.world()?;
        let cube = w.id(&cube)?;
        let cube_tr = w.transform_of(cube)?;
        w.set_parent(cube_tr, Some(tr), false)?;
        w.go_mut(cube)?.layer = 27;
    }
    let stop = vm.find_method_by_signature(&animation, "Stop", &[])?;
    vm.invoke(stop, std::slice::from_ref(&object))?;
    let first = Value::Object(vm.string("First")?);
    let play = vm.find_method_by_signature(&animation, "Play", &[TypeHandle::builtin(14)])?;
    vm.invoke(play, &[object.clone(), first])?;
    vm.invoke(set_flag, &[object.clone(), Value::I32(1)])?;
    e.clock.lock().unwrap().delta = 0.125;
    vm.invoke(mask.clone(), &[camera_wrapper.clone(), Value::I32(1 << 27)])?;
    let tick = |vm: &mut crysirror_dotnet::clr::Runtime| -> Result<f32> {
        crate::native::bind::animation::frame(e, vm)?;
        Ok(e.world()?.local_position(tr)?.x)
    };
    ensure!(
        (tick(&mut vm)? - 0.5).abs() < 1e-4,
        "visible cube should advance the parent clip"
    );
    vm.invoke(mask.clone(), &[camera_wrapper.clone(), Value::I32(1 << 26)])?;
    ensure!((tick(&mut vm)? - 0.5).abs() < 1e-4, "camera layer culling");
    vm.invoke(mask, &[camera_wrapper, Value::I32(1 << 27)])?;
    e.world()?
        .set_world_position(camera_tr, glam::Vec3::new(202., 0., -8.))?;
    ensure!(
        (tick(&mut vm)? - 0.5).abs() < 1e-4,
        "offscreen cube culling"
    );
    e.world()?
        .set_world_position(camera_tr, glam::Vec3::new(2., 0., -8.))?;
    ensure!(
        (tick(&mut vm)? - 2.).abs() < 1e-4,
        "visibility restoration must catch up two culled frames"
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA for the installed AI 2018.2 player, UNITY_QA_STATE for isolated storage"]
fn installed_legacy_blue_flap_animates_original_bird_bones() -> Result<()> {
    let (live, _) = super::installed_profiles::boot("legacy-bird")?;
    let e = &live.session.as_ref().context("native session")?.engine;
    let mut vm = live.domain.lock()?;
    let path = crysirror_core::path::VfsPath::new(
        crysirror_core::path::Mount::Asset,
        "abdata/prefabs/chara/animal/00.unity3d",
    )?;
    let bundle = crate::bundle::Bundle::open(e.storage.open_asset(&path)?)?;
    let mut files = e.files()?;
    let index = files.open_bundle(&path, bundle)?;
    let file = files.bundles[index].files[0];
    let clip = -6460123427804037695i64;
    let f = files.decode(Source {
        file,
        path_id: clip,
    })?;
    ensure!(f.string("m_Name") == Some("BlueFlap") && f.bool("m_Legacy") == Some(true));
    let owner = files.files[file]
        .file
        .objects
        .iter()
        .filter(|o| o.class_id == 111)
        .filter_map(|o| {
            files
                .decode(Source {
                    file,
                    path_id: o.path_id,
                })
                .ok()
        })
        .find(|f| {
            f.pptr("m_Animation").is_some_and(|p| p.path_id == clip)
                || f.array("m_Animations").is_some_and(|v| {
                    v.iter()
                        .any(|v| matches!(v,crate::managed::Value::PPtr(p) if p.path_id==clip))
                })
        })
        .context("original Animation component referencing BlueFlap")?
        .pptr("m_GameObject")
        .context("bird")?;
    let names: Vec<_> = [
        "m_RotationCurves",
        "m_EulerCurves",
        "m_PositionCurves",
        "m_ScaleCurves",
        "m_FloatCurves",
        "m_CompressedRotationCurves",
    ]
    .iter()
    .map(|n| (*n, f.array(n).map_or(0, |a| a.len())))
    .collect();
    eprintln!(
        "BlueFlap legacy curves {names:?}, original GameObject {}",
        owner.path_id
    );
    drop(files);
    let root = loader::load_pptr(e, &mut vm, file, owner)?;
    let id = e.world()?.id(&root)?;
    let clip = loader::load_pptr(
        e,
        &mut vm,
        file,
        crate::PPtr {
            file_id: 0,
            path_id: clip,
        },
    )?;
    let ty = e.managed_type(&vm, "UnityEngine.AnimationClip")?;
    let sample = vm.find_method(
        ty.assembly,
        "UnityEngine.AnimationClip",
        "SampleAnimation",
        2,
    )?;
    let snapshot = || -> Result<Vec<(i32, glam::Quat, glam::Vec3)>> {
        let w = e.world()?;
        w.hierarchy(id)
            .into_iter()
            .map(|go| {
                let t = w.tr(w.transform_of(go)?)?;
                Ok((go, t.rotation, t.position))
            })
            .collect()
    };
    vm.invoke(
        sample.clone(),
        &[clip.clone(), root.clone(), Value::F32(0.)],
    )?;
    let before = snapshot()?;
    vm.invoke(sample, &[clip, root, Value::F32(0.13)])?;
    let after = snapshot()?;
    let moving = before
        .iter()
        .zip(&after)
        .filter(|(a, b)| a.1.dot(b.1).abs() < 0.99999 || a.2.distance(b.2) > 0.0001)
        .count();
    ensure!(moving > 1, "no sampled wing/body hierarchy movement");
    // Independent direct read of the installed quaternion key table: frame
    // 0.13 is between the 0.125000 and 0.166668 second Hermite keys.
    let w = e.world()?;
    for (name, expected) in [
        ("Head", [-0.0937898, 0.43026999, -0.36971876, 0.81815601]),
        (
            "Wing_R_1",
            [0.20997652, -0.63837037, 0.41923329, -0.61043966],
        ),
        (
            "Wing_L_1",
            [-0.19320005, 0.65587185, 0.41288367, -0.60169173],
        ),
    ] {
        let (_, q, _) = after
            .iter()
            .find(|(id, _, _)| w.obj(*id).is_ok_and(|o| o.name == name))
            .context("original bird bone")?;
        ensure!(
            q.dot(glam::Quat::from_array(expected)).abs() > 0.999999,
            "{name} sampled {q:?}"
        );
    }
    eprintln!(
        "BlueFlap {} moving original transforms of {}",
        moving,
        before.len()
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and isolated UNITY_QA_STATE for a 2017–2019 standalone player"]
fn installed_override_controller_managed_list_and_sample_replacement() -> Result<()> {
    use crate::managed::{Fields, Value as F};
    use crate::native::bind::{material, props};
    use crysirror_dotnet::clr::TypeHandle;
    let (live, _) = super::installed_profiles::boot("animator-override")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.AnimatorOverrideController")?;
    let asm = vm.assembly(ty.assembly)?;
    let mut calls = 0usize;
    for &token in &asm.type_def(ty.token)?.methods {
        let method = asm.method(token)?;
        if method.impl_flags & 0x1000 != 0 {
            ensure!(
                vm.has_any_binding(
                    "UnityEngine.AnimatorOverrideController",
                    &method.name,
                    method.signature.params.len(),
                    !method.signature.has_this
                ),
                "unbound AnimatorOverrideController::{}",
                method.name
            );
            calls += 1;
        }
    }
    ensure!(
        calls
            == if e.unity_version.starts_with("2017.") {
                11
            } else {
                12
            }
    );
    let base_type = e.managed_type(&vm, "UnityEngine.RuntimeAnimatorController")?;
    let clip_type = e.managed_type(&vm, "UnityEngine.AnimationClip")?;
    let root = vm.new_object(&ty)?;
    let _keep = vm.root(root)?;
    let controller = Value::Object(root);
    let mut kv = vm.builtin("System.Collections.Generic.KeyValuePair`2");
    kv.generic_args = (vec![clip_type.clone(), clip_type.clone()]).into();
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = (vec![kv.clone()]).into();
    let mut mono_list = e.managed_type(&vm, "System.Collections.Generic.List`1")?;
    mono_list.generic_args = list.generic_args.clone();
    let original_constructor = vm.find_method_by_signature(&mono_list, ".ctor", &[])?;
    let raw = vm.new_object(&mono_list)?;
    let _keep_raw = vm.root(raw)?;
    vm.invoke(original_constructor, &[Value::Object(raw)])?;
    let obj = vm.new_list(&list, Vec::new())?;
    ensure!(vm.list_backing(raw)? == vm.list_backing(obj)?);
    let _keep_list = vm.root(obj)?;
    let values = Value::Object(obj);
    let get_all = vm.find_method(
        ty.assembly,
        "UnityEngine.AnimatorOverrideController",
        "GetOverrides",
        1,
    )?;
    let apply = vm.find_method(
        ty.assembly,
        "UnityEngine.AnimatorOverrideController",
        "ApplyOverrides",
        1,
    )?;
    let count = vm.find_method_by_signature(&ty, "get_overridesCount", &[])?;
    let init = vm.find_method_by_signature(&ty, ".ctor", &[])?;
    vm.invoke(init, std::slice::from_ref(&controller))?;
    vm.invoke(get_all.clone(), &[controller.clone(), values.clone()])?;
    vm.invoke(apply.clone(), &[controller.clone(), values.clone()])?;
    ensure!(vm.list_values(obj)?.is_empty());
    ensure!(vm.invoke(count.clone(), std::slice::from_ref(&controller))? == Some(Value::I32(0)));
    let mut fs = e.files()?;
    // Every installed profile tests a controller with a genuine player clip.
    // AI additionally uses the level3:101 title caption as the pose oracle.
    let ai = e.unity_version == "2018.2.21f1";
    let animator = if ai {
        let level = fs.player_file("level3")?;
        drop(fs);
        Some(
            loader::load(
                e,
                &mut vm,
                Source {
                    file: level,
                    path_id: 101,
                },
            )?
            .context("title Animator")?,
        )
    } else {
        drop(fs);
        None
    };
    let base = if let Some(id) = animator {
        props::get_object(e, &mut vm, id, "m_Controller")?
    } else {
        let (file, path_id) = if e.unity_version.starts_with("2017.4.") {
            ("sharedassets11.assets", 56)
        } else {
            ("sharedassets13.assets", 87)
        };
        let file = e.files()?.player_file(file)?;
        let id = loader::load(e, &mut vm, Source { file, path_id })?
            .context("original controller asset")?;
        e.world()?.wrapper(id)?
    };
    let constructed = vm.new_object(&ty)?;
    let _keep_constructed = vm.root(constructed)?;
    let ctor = vm.find_method_by_signature(&ty, ".ctor", std::slice::from_ref(&base_type))?;
    let constructed = Value::Object(constructed);
    vm.invoke(ctor, &[constructed.clone(), base.clone()])?;
    let get_base = vm.find_method_by_signature(&ty, "get_runtimeAnimatorController", &[])?;
    ensure!(vm.invoke(get_base, &[constructed])? == Some(base.clone()));
    let set_base =
        vm.find_method_by_signature(&ty, "set_runtimeAnimatorController", &[base_type.clone()])?;
    vm.invoke(set_base, &[controller.clone(), base.clone()])?;
    vm.invoke(get_all.clone(), &[controller.clone(), values.clone()])?;
    let length = vm
        .invoke(count, std::slice::from_ref(&controller))?
        .context("overrides count")?
        .as_i32()?;
    ensure!(length > 0 && vm.list_values(obj)?.len() == length as usize);
    let Value::Struct(pair) = vm
        .list_values(obj)?
        .into_iter()
        .next()
        .context("original overrides entry")?
    else {
        anyhow::bail!("expected KeyValuePair")
    };
    let original = pair
        .fields
        .iter()
        .find_map(|(_, v)| matches!(v, Value::Object(_)).then_some(v.clone()))
        .context("original clip field")?;
    let val = pair
        .fields
        .iter()
        .find_map(|(k, v)| (v == &Value::Null).then_some(k.clone()))
        .context("empty override field")?;
    let replacement = vm.new_object(&clip_type)?;
    let f = |v: Vec<(&str, F)>| {
        F::Struct(Fields(
            v.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        ))
    };
    let flds = Fields(vec![
        (
            "m_MuscleClip".into(),
            f(vec![
                ("m_StopTime", F::Float(4.)),
                (
                    "m_Clip",
                    f(vec![(
                        "m_ConstantClip",
                        f(vec![("data", F::Floats(vec![11., 22., 33.]))]),
                    )]),
                ),
            ]),
        ),
        (
            "m_ClipBindingConstant".into(),
            f(vec![(
                "genericBindings",
                F::Array(vec![f(vec![
                    ("typeID", F::Int(4)),
                    ("attribute", F::Int(1)),
                    ("path", F::Int(0)),
                ])]),
            )]),
        ),
    ]);
    material::new_asset(e, &mut vm, replacement, 74, "Override position", flds)?;
    let replacement = Value::Object(replacement);
    let mut replaced = pair.clone();
    replaced.fields.insert(val.clone(), replacement.clone());
    vm.list_assign(obj, vec![Value::Struct(replaced)])?;
    vm.invoke(apply.clone(), &[controller.clone(), values.clone()])?;
    let get = vm.find_method_by_signature(&ty, "get_Item", &[clip_type.clone()])?;
    ensure!(
        vm.invoke(get.clone(), &[controller.clone(), original.clone()])?
            == Some(replacement.clone())
    );
    let name = {
        let w = e.world()?;
        w.obj(w.id(&original)?)?.name.clone()
    };
    let text = Value::Object(vm.string(&name)?);
    let by_name = vm.find_method_by_signature(&ty, "get_Item", &[TypeHandle::builtin(14)])?;
    ensure!(vm.invoke(by_name, &[controller.clone(), text])? == Some(replacement.clone()));
    if let Some(id) = animator {
        let wrapper = e.world()?.wrapper(id)?;
        let anim = e.managed_type(&vm, "UnityEngine.Animator")?;
        let update = vm.find_method_by_signature(&anim, "Update", &[TypeHandle::builtin(12)])?;
        vm.invoke(update.clone(), &[wrapper.clone(), Value::F32(3.)])?;
        let go = e.world()?.owner(id)?;
        let tr = e.world()?.transform_of(go)?;
        let caption = {
            let w = e.world()?;
            w.go(go)?
                .components
                .iter()
                .find_map(|id| {
                    let o = w.obj(*id).ok()?;
                    (vm.type_name(&o.ty).ok()?.as_str() == "TMPro.TextMeshProUGUI")
                        .then_some(o.wrapper.object())
                })
                .context("original caption")?
        };
        let alpha = |vm: &mut crysirror_dotnet::clr::Runtime| -> Result<f32> {
            let value = vm.get_field(caption, "m_fontColor")?;
            Ok(e.layouts.color(vm, &value)?[3])
        };
        ensure!(alpha(&mut vm)?.abs() < 1e-5);
        let set =
            vm.find_method_by_signature(&anim, "set_runtimeAnimatorController", &[base_type])?;
        vm.invoke(set, &[wrapper.clone(), controller.clone()])?;
        vm.invoke(update.clone(), &[wrapper.clone(), Value::F32(0.)])?;
        ensure!(
            e.world()?
                .local_position(tr)?
                .distance(glam::Vec3::new(11., 22., 33.))
                < 1e-5
        );
        let get_info = vm.find_method(
            anim.assembly,
            "UnityEngine.Animator",
            "GetCurrentAnimatorClipInfo",
            1,
        )?;
        let info_array = vm
            .invoke(get_info, &[wrapper.clone(), Value::I32(0)])?
            .context("active caption clip info")?;
        let infos = vm.array_values(&info_array)?;
        let [Value::Struct(info)] = infos.as_slice() else {
            anyhow::bail!("expected one active caption clip")
        };
        let id_field = info
            .fields
            .iter()
            .find_map(|(field, v)| {
                (vm.assembly(field.assembly)
                    .ok()?
                    .field(field.token)
                    .ok()?
                    .name
                    == "m_ClipInstanceID")
                    .then_some(v)
            })
            .context("active clip instance id")?;
        ensure!(id_field.as_i32()? == e.world()?.id(&replacement)?);
        vm.list_assign(obj, vec![Value::Struct(pair.clone())])?;
        vm.invoke(apply.clone(), &[controller.clone(), values.clone()])?;
        vm.invoke(update.clone(), &[wrapper.clone(), Value::F32(0.)])?;
        ensure!(
            alpha(&mut vm)?.abs() < 1e-5,
            "same-base swap must retain original state time"
        );
        vm.invoke(update, &[wrapper, Value::F32(1.)])?;
        ensure!(
            (alpha(&mut vm)? - 1.).abs() < 1e-5,
            "original caption curve resumes"
        );
    }
    vm.list_assign(obj, vec![Value::Struct(pair)])?;
    vm.invoke(apply, &[controller.clone(), values])?;
    ensure!(vm.invoke(get, &[controller, original.clone()])? == Some(original));
    Ok(())
}
