// SPDX-License-Identifier: MPL-2.0
use crate::LoadedModule;
use anyhow::{Context, Result};
use std::{fs, path::PathBuf};

fn player() -> Result<LoadedModule> {
    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    LoadedModule::load(
        fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?,
        fs::read(root.join("GameAssembly.dll"))?,
    )
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT"]
fn installed_static_boolean_setter_and_getter_are_domain_local() -> Result<()> {
    let mut first = player()?;
    let mut second = player()?;
    // TriangleNet.Behavior has no .cctor. Both methods address the same
    // Boolean FieldDef 0x04005472 at static offset zero.
    let get = |module: &mut LoadedModule| {
        module.invoke_static(
            "Assembly-CSharp",
            "TriangleNet",
            "Behavior",
            "get_NoExact",
            &[],
        )
    };
    let set = |module: &mut LoadedModule, value| {
        module.invoke_static(
            "Assembly-CSharp",
            "TriangleNet",
            "Behavior",
            "set_NoExact",
            &[value],
        )
    };

    assert_eq!(get(&mut first)?, Some(0));
    assert_eq!(set(&mut first, 1)?, None);
    assert_eq!(get(&mut first)?, Some(1));
    assert_eq!(get(&mut second)?, Some(0));
    assert_eq!(set(&mut second, 1)?, None);
    assert_eq!(set(&mut first, 0)?, None);
    assert_eq!(get(&mut first)?, Some(0));
    assert_eq!(get(&mut second)?, Some(1));
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT"]
fn installed_constructor_initializes_both_backlog_limits_on_first_access() -> Result<()> {
    let mut first = player()?;
    let mut second = player()?;
    // ADV.BackLog..cctor stores Int32 100 and 2 at native static offsets
    // 0 and 4 (GameAssembly.dll RVAs 0xbbd47e and 0xbbd492).
    let get = |module: &mut LoadedModule, method| {
        module.invoke_static("Assembly-CSharp", "ADV", "BackLog", method, &[])
    };
    assert_eq!(get(&mut first, "get_LOG_MAX")?, Some(100));
    assert_eq!(get(&mut first, "get_LOG_PAGE_NUM")?, Some(2));
    assert_eq!(get(&mut second, "get_LOG_PAGE_NUM")?, Some(2));
    assert_eq!(get(&mut second, "get_LOG_MAX")?, Some(100));
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT"]
fn installed_object_new_allocates_distinct_zeroed_resolvers() -> Result<()> {
    use crate::managed_objects::FieldValue;
    use crysirror_resource::pe::PeData;

    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    let mut image = fs::read(root.join("GameAssembly.dll"))?;
    let metadata = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
    // Keep StaticCompositeResolver..cctor's original metadata guard, class
    // load, and its call to Object::New. End the fixture before the original
    // constructor starts assigning empty arrays to the new object's fields.
    let call = 0x0134_5da9;
    let pe = PeData::parse_with_file_limit(&image, crate::code::PLAYER_IMAGE_LIMIT)?;
    let file_offset = |rva, len| -> Result<usize> {
        let section = pe
            .sections()
            .iter()
            .find(|s| crate::code::within_section(s, rva, len))
            .context("test RVA outside the game image")?;
        Ok((section.file_offset + rva - section.rva) as usize)
    };
    let at = file_offset(call, 11)?;
    let setup = file_offset(0x00d3_0a28, 11)?;
    let after_guard = file_offset(0x00d3_0a94, 5)?;
    assert_eq!(
        &image[at..at + 7],
        &[0xe8, 0xa2, 0xec, 0x03, 0xff, 0x80, 0x3d]
    );
    image[at + 5..at + 11].copy_from_slice(&[0x48, 0x83, 0xc4, 0x20, 0x5b, 0xc3]);
    // The second shortened method keeps RG.Setup.Initialize's installed usage
    // guard and the actual StaticCompositeResolver class-init check. Jump
    // directly to that check from the end of the method's metadata prologue.
    assert_eq!(&image[setup..setup + 3], &[0x48, 0x8b, 0x0d]);
    // xor eax,eax; test eax,eax; je original guard; otherwise return.
    image[setup..setup + 11].copy_from_slice(&[
        0x31, 0xc0, 0x85, 0xc0, 0x74, 0x3e, 0x48, 0x83, 0xc4, 0x28, 0xc3,
    ]);
    assert_eq!(&image[after_guard..after_guard + 3], &[0x48, 0x8b, 0x80]);
    image[after_guard..after_guard + 5].copy_from_slice(&[0x48, 0x83, 0xc4, 0x28, 0xc3]);

    let mut module = LoadedModule::load(metadata, image)?;
    let resolver = 6148;
    let run_guard = |module: &mut LoadedModule| {
        module.invoke_static("Assembly-CSharp", "RG", "Setup", "Initialize", &[])
    };
    assert!(module.managed_instances(resolver)?.is_empty());
    assert_eq!(run_guard(&mut module)?, None);
    let initial = module.managed_instances(resolver)?;
    assert_eq!(initial.len(), 1);
    assert_eq!(run_guard(&mut module)?, None);
    assert_eq!(module.managed_instances(resolver)?, initial);
    assert_eq!(
        module.invoke_static(
            "MessagePack",
            "MessagePack.Resolvers",
            "StaticCompositeResolver",
            ".cctor",
            &[]
        )?,
        None
    );
    let handles = module.managed_instances(resolver)?;
    assert_eq!(handles.len(), 2);
    assert_ne!(handles[0], handles[1]);
    assert!(handles.contains(&initial[0]));
    for handle in handles {
        let instance = module.inspect_managed_instance(handle)?;
        assert_eq!(instance.type_def, resolver);
        assert_eq!(instance.fields.len(), 3);
        let field = |token, offset| {
            instance
                .fields
                .iter()
                .find(|f| f.owner == resolver && f.token == token && f.offset == offset)
                .map(|f| &f.value)
        };
        assert_eq!(field(0x0400_018e, 16), Some(&FieldValue::Scalar(vec![0])));
        assert_eq!(field(0x0400_018f, 24), Some(&FieldValue::Reference(None)));
        assert_eq!(field(0x0400_0190, 32), Some(&FieldValue::Reference(None)));
    }
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; executes the original MessagePack constructor"]
fn installed_static_composite_resolver_publishes_typed_empty_arrays() -> Result<()> {
    use crate::managed_objects::FieldValue;

    let mut game = player()?;
    let owner = 6148; // MessagePack.dll, MessagePack.Resolvers.StaticCompositeResolver
    let instance = 0x0400_018d;
    assert_eq!(game.static_reference(owner, instance)?, None);
    let inspect = |game: &mut LoadedModule| -> Result<_> {
        assert_eq!(
            game.invoke_static(
                "MessagePack",
                "MessagePack.Resolvers",
                "StaticCompositeResolver",
                ".cctor",
                &[]
            )?,
            None
        );
        let handle = game
            .static_reference(owner, instance)?
            .context("Instance was not published")?;
        let snapshot = game.inspect_managed_instance(handle)?;
        assert_eq!(snapshot.type_def, owner);
        let field = |token| {
            snapshot
                .fields
                .iter()
                .find(|f| (f.owner, f.token) == (owner, token))
                .map(|f| &f.value)
        };
        assert_eq!(field(0x0400_018e), Some(&FieldValue::Scalar(vec![0])));
        let Some(FieldValue::Reference(Some(formatters))) = field(0x0400_018f) else {
            anyhow::bail!("StaticCompositeResolver.formatters has no managed array")
        };
        let Some(FieldValue::Reference(Some(resolvers))) = field(0x0400_0190) else {
            anyhow::bail!("StaticCompositeResolver.resolvers has no managed array")
        };
        // The original MethodSpecs for Array.Empty<T>() are different. The
        // expected Il2CppType indices are from the installation's TypeDefs.
        assert_eq!(game.vector(*formatters)?, (29643, 0)); // IMessagePackFormatter[]
        assert_eq!(game.vector(*resolvers)?, (29522, 0)); // IFormatterResolver[]
        assert_ne!(formatters, resolvers);
        Ok((handle, *formatters, *resolvers))
    };
    let (first, formatters, resolvers) = inspect(&mut game)?;
    let (next, again_formatters, again_resolvers) = inspect(&mut game)?;
    assert_ne!(first, next);
    assert_eq!(formatters, again_formatters);
    assert_eq!(resolvers, again_resolvers);
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; executes the original generated resolver constructor"]
fn installed_generated_resolver_publishes_its_concrete_instance() -> Result<()> {
    let mut game = player()?;
    let owner = 13004; // The resolver generated into Assembly-CSharp.dll.
    let field = 0x0400_3fe5; // static readonly MessagePack.IFormatterResolver Instance
    assert_eq!(game.static_reference(owner, field)?, None);
    game.invoke_static(
        "Assembly-CSharp",
        "MessagePack.Resolvers",
        "GeneratedResolver",
        ".cctor",
        &[],
    )?;
    let handle = game
        .static_reference(owner, field)?
        .context("GeneratedResolver.Instance was not published")?;
    let instance = game.inspect_managed_instance(handle)?;
    assert_eq!(instance.type_def, owner);
    assert!(instance.fields.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; executes an installed RG.Setup prefix"]
fn original_rg_setup_allocates_two_resolver_slots_and_stores_generated_resolver() -> Result<()> {
    use crysirror_resource::pe::PeData;
    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    let mut image = fs::read(root.join("GameAssembly.dll"))?;
    let metadata = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
    let pe = PeData::parse_with_file_limit(&image, crate::code::PLAYER_IMAGE_LIMIT)?;
    let offset = |rva, len| -> Result<usize> {
        let s = pe
            .sections()
            .iter()
            .find(|s| crate::code::within_section(s, rva, len))
            .context("invalid fixture range")?;
        Ok((s.file_offset + rva - s.rva) as usize)
    };
    // Stop after the first checked store to inspect the real backing array.
    // Preserve the original prologue, both resolver initializers, the array
    // creation, null/type/bounds checks, and the original epilogue.
    let normal = offset(0xd30b20, 20)?;
    let restore = offset(0xd30d07, 20)?;
    let epilogue = image[restore..restore + 19].to_vec();
    assert_eq!(&image[normal..normal + 3], &[0x48, 0x8b, 0x05]);
    assert_eq!(image[restore + 19], 0xe9);
    image[normal..normal + 19].copy_from_slice(&epilogue);
    image[normal + 19] = 0xc3;
    image[restore + 19] = 0xc3;
    let mut game = LoadedModule::load(metadata, image)?;
    game.invoke_static("Assembly-CSharp", "RG", "Setup", "Initialize", &[])?;
    game.shared_runtime().lock()?.collect_garbage()?;
    let generated = game
        .static_reference(13004, 0x0400_3fe5)?
        .context("GeneratedResolver.Instance")?;
    assert_eq!(game.vector_elements(29522, 2)?, vec![vec![generated, 0]]);
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; tests installed LINQ publication prefix"]
fn installed_linq_materializes_resolvers_into_separate_static_array() -> Result<()> {
    use crysirror_resource::pe::PeData;
    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    let mut image = fs::read(root.join("GameAssembly.dll"))?;
    let metadata = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
    let pe = PeData::parse_with_file_limit(&image, crate::code::PLAYER_IMAGE_LIMIT)?;
    let offset = |rva, len| -> Result<usize> {
        let s = pe
            .sections()
            .iter()
            .find(|s| crate::code::within_section(s, rva, len))
            .context("invalid fixture range")?;
        Ok((s.file_offset + rva - s.rva) as usize)
    };
    // Terminate this fixture just after StandardResolverAllowPrivate.Resolvers
    // was assigned through the original static-field write barrier.
    let stop = offset(0x1345410, 11)?;
    let epilogue = offset(0x1345541, 10)?;
    let bytes = image[epilogue..epilogue + 10].to_vec();
    assert_eq!(
        bytes,
        [0x48, 0x8b, 0x5c, 0x24, 0x30, 0x48, 0x83, 0xc4, 0x20, 0x5f]
    );
    assert_eq!(&image[stop..stop + 3], &[0x48, 0x8b, 0x0d]);
    image[stop..stop + 10].copy_from_slice(&bytes);
    image[stop + 10] = 0xc3;
    let mut game = LoadedModule::load(metadata, image)?;
    game.invoke_static(
        "MessagePack",
        "MessagePack.Resolvers",
        "StandardResolverAllowPrivate",
        ".cctor",
        &[],
    )?;
    let original = game
        .static_reference(6222, 0x040002c5)?
        .context("DefaultResolvers")?;
    let result = game
        .static_reference(6144, 0x04000187)?
        .context("Resolvers")?;
    assert_ne!(original, result);
    let lists = game.vector_elements(29522, 3)?;
    assert_eq!(lists.len(), 2);
    assert_eq!(lists[0], lists[1]);
    assert!(lists[0].iter().all(|id| *id != 0));
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT"]
fn installed_timespan_ctor_writes_all_bits_and_keeps_domains_separate() -> Result<()> {
    let mut module = player()?;
    let other = player()?;
    module.invoke_static("mscorlib", "System", "TimeSpan", ".cctor", &[])?;
    for (field, expected) in [
        (0x0400_0578, 0),
        (0x0400_0579, i64::MAX as u64),
        (0x0400_057a, i64::MIN as u64),
    ] {
        assert_eq!(module.static_qword(338, field)?, Some(expected));
        assert_eq!(other.static_qword(338, field)?, None);
    }
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT"]
fn installed_infinite_timespan_preserves_negative_immediate() -> Result<()> {
    let mut module = player()?;
    module.invoke_static("mscorlib", "System.Threading", "Timeout", ".cctor", &[])?;
    assert_eq!(
        module.static_qword(851, 0x0400_10ff)?,
        Some((-10000i64) as u64)
    );
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; patches an in-memory copy"]
fn qword_field_copy_and_xmm_literal_payload_reach_managed_statics() -> Result<()> {
    use crysirror_resource::pe::PeData;
    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    let md = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
    let mut image = fs::read(root.join("GameAssembly.dll"))?;
    let pe = PeData::parse_with_file_limit(&image, crate::code::PLAYER_IMAGE_LIMIT)?;
    let at = |rva, len| -> Result<usize> {
        let section = pe
            .sections()
            .iter()
            .find(|s| crate::code::within_section(s, rva, len))
            .context("qword fixture RVA")?;
        Ok((rva - section.rva + section.file_offset) as usize)
    };
    let constant = 0x029e_afe8;
    let code = 0x01b5_4613;
    let file = at(code, 0x2a)?;
    let literal = at(constant, 8)?;
    let bits = 0xfff8_1234_aabb_ccddu64;
    image[literal..literal + 8].copy_from_slice(&bits.to_le_bytes());
    // Retain TimeSpan's own metadata prologue and original Zero assignment.
    // Load the exact literal bits into XMM0, transfer them to RAX and store
    // in MaxValue. Then copy the static from offset 8 to offset 16.
    let mut instructions = vec![0xf2, 0x0f, 0x10, 0x05];
    instructions.extend((constant as i32 - (code + 8) as i32).to_le_bytes());
    instructions.extend([
        0x66, 0x48, 0x0f, 0x7e, 0xc0, 0x48, 0x89, 0x41, 8, 0x48, 0x8b, 0x41, 8, 0x48, 0x89, 0x41,
        16, 0x48, 0x83, 0xc4, 0x28, 0xc3,
    ]);
    image[file..file + instructions.len()].copy_from_slice(&instructions);
    let mut module = LoadedModule::load(md, image)?;
    module.invoke_static("mscorlib", "System", "TimeSpan", ".cctor", &[])?;
    assert_eq!(module.static_qword(338, 0x04000579)?, Some(bits));
    assert_eq!(module.static_qword(338, 0x0400057a)?, Some(bits));
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT"]
fn installed_double_constructor_sets_negative_zero_with_bit_converter() -> Result<()> {
    let mut module = player()?;
    module.invoke_static("mscorlib", "System", "Double", ".cctor", &[])?;
    assert_eq!(module.static_scalar(203, 0x0400026e)?, Some(1));
    assert_eq!(
        module.static_qword(233, 0x04000397)?,
        Some((-0.0_f64).to_bits())
    );
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; installed constructor prefix in a detached memory copy"]
fn installed_regex_interval_initializes_platform_types_and_exact_timeouts() -> Result<()> {
    use crysirror_resource::pe::PeData;
    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    let md = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
    let original = fs::read(root.join("GameAssembly.dll"))?;
    let pe = PeData::parse_with_file_limit(&original, crate::code::PLAYER_IMAGE_LIMIT)?;
    let pos = |rva, len| -> Result<usize> {
        let section = pe
            .sections()
            .iter()
            .find(|s| crate::code::within_section(s, rva, len))
            .context("interval test RVA")?;
        Ok((section.file_offset + rva - section.rva) as usize)
    };
    let end = pos(0x23ee3ba, 6)?;
    let constant = pos(0x29eafe8, 8)?;
    let round = pos(0x29d04f8, 8)?;
    assert_eq!(&original[end..end + 3], &[0x33, 0xc9, 0xe8]);
    assert_eq!(
        &original[constant..constant + 8],
        &(2147483646_f64.to_le_bytes())
    );
    for (ms, expected) in [
        (2147483646.0, Some(21474836460000i64)),
        (-1.5, Some(-20000)),
        (1.49, Some(10000)),
        (f64::NAN, None),
        (f64::INFINITY, None),
        (1e20, None),
    ] {
        let mut image = original.clone();
        image[end..end + 6].copy_from_slice(&[0x48, 0x83, 0xc4, 0x20, 0x5b, 0xc3]);
        image[constant..constant + 8].copy_from_slice(&ms.to_le_bytes());
        let mut module = LoadedModule::load(md.clone(), image)?;
        let run = module.invoke_static(
            "System",
            "System.Text.RegularExpressions",
            "Regex",
            ".cctor",
            &[],
        );
        match expected {
            Some(ticks) => {
                run?;
                assert_eq!(module.static_qword(2676, 0x04000237)?, Some(ticks as u64));
                assert_eq!(
                    module.static_qword(2676, 0x04000238)?,
                    Some((-10000_i64) as u64)
                );
                assert_eq!(
                    module.static_qword(2676, 0x0400023b)?,
                    Some((-10000_i64) as u64)
                );
                assert_eq!(
                    module.static_qword(233, 0x04000397)?,
                    Some((-0.0_f64).to_bits())
                );
            }
            None => assert!(format!("{:#}", run.unwrap_err()).contains("exceptional input")),
        }
    }
    let mut modified = original;
    modified[end..end + 6].copy_from_slice(&[0x48, 0x83, 0xc4, 0x20, 0x5b, 0xc3]);
    modified[round..round + 8].copy_from_slice(&0.4_f64.to_le_bytes());
    let mut module = LoadedModule::load(md, modified)?;
    let error = module
        .invoke_static(
            "System",
            "System.Text.RegularExpressions",
            "Regex",
            ".cctor",
            &[],
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("rounding profile"));
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; original Regex constructor through DefaultMatchTimeout publication"]
fn regex_domain_data_controls_default_and_preserves_managed_exceptions() -> Result<()> {
    use crysirror_resource::pe::PeData;
    let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
    let md = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
    let mut image = fs::read(root.join("GameAssembly.dll"))?;
    let pe = PeData::parse_with_file_limit(&image, crate::code::PLAYER_IMAGE_LIMIT)?;
    let end = 0x23ee3d3;
    let s = pe
        .sections()
        .iter()
        .find(|s| crate::code::within_section(s, end, 6))
        .context("missing constructor body")?;
    let at = (s.file_offset + end - s.rva) as usize;
    assert_eq!(&image[at - 4..at], &[0x48, 0x89, 0x42, 0x18]);
    image[at..at + 6].copy_from_slice(&[0x48, 0x83, 0xc4, 0x20, 0x5b, 0xc3]);
    let key = "REGEX_DEFAULT_MATCH_TIMEOUT";
    enum Config {
        None,
        Span(i64),
        String,
    }
    for (config, expected) in [
        (Config::None, Ok(-10000i64)),
        (Config::Span(1), Ok(1)),
        (Config::Span(-10000), Ok(-10000)),
        (Config::Span(21474836460000), Ok(21474836460000)),
        (
            Config::Span(21474836460001),
            Err("ArgumentOutOfRangeException"),
        ),
        (Config::Span(0), Err("ArgumentOutOfRangeException")),
        (Config::Span(-1), Err("ArgumentOutOfRangeException")),
        (Config::String, Err("InvalidCastException")),
    ] {
        let mut module = LoadedModule::load(md.clone(), image.clone())?;
        {
            let rt = module.shared_runtime();
            let mut vm = rt.lock()?;
            let domain = vm.current_app_domain()?;
            assert_eq!(domain, vm.current_app_domain()?);
            let v = match config {
                Config::None => crate::clr::Value::Null,
                Config::Span(t) => vm.boxed_timespan_ticks(t)?,
                Config::String => crate::clr::Value::Object(vm.string("100")?),
            };
            if v != crate::clr::Value::Null {
                vm.set_app_domain_value(key, v.clone())?;
            }
            vm.collect_garbage()?;
            assert_eq!(v, vm.app_domain_value(key)?);
        }
        let result = module.run_class_guard(2676);
        match expected {
            Ok(t) => {
                result?;
                assert_eq!(module.static_qword(2676, 0x0400023c)?, Some(t as u64));
            }
            Err(name) => {
                let error = result.unwrap_err();
                let message = format!("{error:#}");
                assert!(message.contains(name), "{message}");
                // The one-string InvalidCastException stores Message. The
                // corresponding OutOfRange overload stores ParamName instead.
                if name == "InvalidCastException" {
                    assert!(message.contains(key), "{message}");
                }
                assert_eq!(module.static_qword(2676, 0x0400023c)?, Some(0));
            }
        }
        {
            let rt = module.shared_runtime();
            let mut vm = rt.lock()?;
            let alternative = vm.boxed_timespan_ticks(999)?;
            vm.set_app_domain_value(key, alternative)?;
        }
        let again = module.run_class_guard(2676);
        match expected {
            Ok(t) => {
                again?;
                assert_eq!(module.static_qword(2676, 0x0400023c)?, Some(t as u64));
            }
            Err(name) => assert!(format!("{:#}", again.unwrap_err()).contains(name)),
        }
    }
    // The registered signature cannot authorize a redirected GetData call.
    let mut damaged = image;
    let call_at = at - (0x23ee3d3usize - 0x23ec4b1);
    assert_eq!(damaged[call_at], 0xe8);
    damaged[call_at + 1] ^= 1;
    let mut module = LoadedModule::load(md, damaged)?;
    let error = module
        .invoke_static(
            "System",
            "System.Text.RegularExpressions",
            "Regex",
            ".cctor",
            &[],
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("invalid domain data call"));
    Ok(())
}

#[test]
#[ignore = "requires ROOM_GIRL_ROOT; original Regex constructor and generic object allocation"]
fn installed_regex_allocates_closed_cache_and_sets_count() -> Result<()> {
    use crate::managed_objects::FieldValue;
    let mut module = player()?;
    module.run_class_guard(2676)?;
    let handle = module
        .static_reference(2676, 0x04000245)?
        .context("missing cached entries")?;
    let snapshot = module.inspect_managed_instance(handle)?;
    assert_eq!(snapshot.type_def, 2835);
    let fields: Vec<_> = snapshot
        .fields
        .into_iter()
        .map(|f| (f.offset, f.value))
        .collect();
    assert_eq!(
        fields,
        vec![
            (16, FieldValue::Reference(None)),
            (24, FieldValue::Scalar(vec![0; 4])),
            (28, FieldValue::Scalar(vec![0; 4])),
            (32, FieldValue::Reference(None)),
            (40, FieldValue::Reference(None))
        ]
    );
    assert_eq!(module.static_scalar(2676, 0x04000246)?, Some(15));
    module.run_class_guard(2676)?;
    assert_eq!(module.static_reference(2676, 0x04000245)?, Some(handle));
    Ok(())
}
