// SPDX-License-Identifier: MPL-2.0
use super::*;

#[test]
#[ignore = "requires original UnityEngine assemblies and isolated QA state"]
fn installed_texture_mip_edits_and_bilinear_sampling() -> Result<()> {
    let (live, _) = boot("texture-mip-sampling")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let t2 = e.managed_type(&vm, "UnityEngine.Texture2D")?;
    let texture = e.managed_type(&vm, "UnityEngine.Texture")?;
    let obj = vm.new_object(&t2)?;
    let _root = vm.root(obj)?;
    let tex = Value::Object(obj);
    let call = |vm: &mut Runtime, name: &str, params: &[Value]| -> Result<Option<Value>> {
        let method = vm
            .find_method(t2.assembly, "UnityEngine.Texture2D", name, params.len())
            .or_else(|_| {
                vm.find_method(texture.assembly, "UnityEngine.Texture", name, params.len())
            })?;
        let mut args = vec![tex.clone()];
        args.extend_from_slice(params);
        Ok(vm.invoke(method, &args)?)
    };
    let i = Value::I32;
    let int = crysirror_dotnet::clr::TypeHandle::builtin(8);
    let flag = crysirror_dotnet::clr::TypeHandle::builtin(2);
    let format = e.managed_type(&vm, "UnityEngine.TextureFormat")?;
    let ctor = vm.find_method_by_signature(&t2, ".ctor", &[int.clone(), int, format, flag])?;
    vm.invoke(ctor, &[tex.clone(), i(2), i(2), i(4), i(1)])?;
    let updates = vm
        .find_method(
            texture.assembly,
            "UnityEngine.Texture",
            "get_updateCount",
            0,
        )
        .is_ok();
    if vm
        .find_method(
            t2.assembly,
            "UnityEngine.Texture2D",
            "GetRawImageDataSize",
            0,
        )
        .is_ok()
    {
        ensure!(call(&mut vm, "GetRawImageDataSize", &[])? == Some(Value::I64(20)));
    }
    let initial = if updates {
        call(&mut vm, "get_updateCount", &[])?.unwrap().as_i32()?
    } else {
        0
    };
    ensure!(
        call(&mut vm, "get_mipmapCount", &[])? == Some(i(2)),
        "wrong allocated mip count"
    );
    for (x, y, c) in [
        (0, 0, [1., 0., 0., 1.]),
        (1, 0, [0., 1., 0., 1.]),
        (0, 1, [0., 0., 1., 1.]),
        (1, 1, [1., 1., 1., 1.]),
    ] {
        let color = e.layouts.new_color(&mut vm, c)?;
        call(&mut vm, "SetPixel", &[i(x), i(y), color])?;
    }
    let sample = |vm: &mut Runtime, u, v| -> Result<[f32; 4]> {
        let c = call(vm, "GetPixelBilinear", &[Value::F32(u), Value::F32(v)])?.context("sample")?;
        Ok(e.layouts.color(vm, &c)?)
    };
    let approx = |a: [f32; 4], b: [f32; 4]| -> Result<()> {
        ensure!(
            a.iter().zip(b).all(|(x, y)| (*x - y).abs() < 0.003),
            "{a:?} vs {b:?}"
        );
        Ok(())
    };
    approx(sample(&mut vm, 0.25, 0.25)?, [0.5, 0.5, 0.5, 1.])?;
    approx(sample(&mut vm, 0., 0.)?, [1., 0., 0., 1.])?;
    approx(sample(&mut vm, 0.5, 0.5)?, [1.; 4])?;
    approx(sample(&mut vm, 1., 0.)?, [1., 0., 0., 1.])?;
    call(&mut vm, "set_wrapMode", &[i(1)])?;
    approx(sample(&mut vm, 1., 1.)?, [1.; 4])?;
    call(&mut vm, "set_wrapModeU", &[i(0)])?;
    approx(sample(&mut vm, 1., 1.)?, [0., 0., 1., 1.])?;
    let purple = e.layouts.new_color(&mut vm, [1., 0., 1., 1.])?;
    let color_type = e.managed_type(&vm, "UnityEngine.Color")?;
    let array = Value::Object(vm.new_array(color_type, vec![purple])?);
    let _array_root = vm.root(array.as_object()?)?;
    call(&mut vm, "SetPixels", &[i(0), i(0), i(1), i(1), array, i(1)])?;
    let level = |vm: &mut Runtime| -> Result<[f32; 4]> {
        let a = call(vm, "GetPixels", &[i(0), i(0), i(1), i(1), i(1)])?.context("level")?;
        let rows = vm.array_values(&a)?;
        ensure!(rows.len() == 1);
        Ok(e.layouts.color(vm, &rows[0])?)
    };
    approx(level(&mut vm)?, [1., 0., 1., 1.])?;
    call(&mut vm, "Apply", &[i(0), i(0)])?;
    approx(level(&mut vm)?, [1., 0., 1., 1.])?;
    call(&mut vm, "Apply", &[i(1), i(0)])?;
    approx(level(&mut vm)?, [128. / 255., 128. / 255., 128. / 255., 1.])?;
    if updates {
        ensure!(
            call(&mut vm, "get_updateCount", &[])? == Some(i(initial + 2)),
            "Apply update count"
        );
        call(&mut vm, "IncrementUpdateCount", &[])?;
        ensure!(
            call(&mut vm, "get_updateCount", &[])? == Some(i(initial + 3)),
            "explicit update count"
        );
    }
    let asm = vm.assembly(t2.assembly)?;
    let raw = asm
        .type_def(t2.token)?
        .methods
        .iter()
        .copied()
        .find(|&token| {
            asm.method(token).is_ok_and(|m| {
                m.name == "GetRawTextureData"
                    && m.signature.generic_arity == 0
                    && m.signature.params.is_empty()
            })
        })
        .context("byte[] GetRawTextureData()")?;
    let raw = vm
        .invoke(
            crysirror_dotnet::clr::MethodHandle::new(t2.assembly, raw),
            std::slice::from_ref(&tex),
        )?
        .context("raw texture bytes")?;
    ensure!(
        vm.byte_array(raw.as_object()?)?
            == [
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255, 128, 128, 128,
                255
            ]
    );
    let get32 = call(&mut vm, "GetPixels32", &[i(1)])?.context("Color32 array")?;
    ensure!(
        vm.array_values(&get32)?.len() == 1,
        "base extent leaked into mip 1"
    );
    let asm = vm.assembly(t2.assembly)?;
    let load = asm
        .type_def(t2.token)?
        .methods
        .iter()
        .copied()
        .find(|&t| {
            asm.method(t).is_ok_and(|m| {
                m.name == "LoadRawTextureData"
                    && m.signature.generic_arity == 0
                    && m.signature.params.len() == 1
            })
        })
        .context("LoadRawTextureData(byte[])")?;
    let load = crysirror_dotnet::clr::MethodHandle::new(t2.assembly, load);
    let id = e.world()?.id(&tex)?;
    let data = Value::Object(vm.new_byte_array(vec![32; 20])?);
    vm.invoke(load.clone(), &[tex.clone(), data])?;
    approx(level(&mut vm)?, [32. / 255.; 4])?;
    ensure!(
        crate::native::bind::material::pixels(e, id)?.unwrap().rgba[0] == 0,
        "raw upload published without Apply"
    );
    let truncated = Value::Object(vm.new_byte_array(vec![64; 19])?);
    ensure!(
        vm.invoke(load, &[tex.clone(), truncated]).is_err(),
        "accepted a truncated final mip"
    );
    approx(level(&mut vm)?, [32. / 255.; 4])?;
    call(&mut vm, "Apply", &[i(0), i(0)])?;
    ensure!(crate::native::bind::material::pixels(e, id)?.unwrap().rgba[0] == 32);
    approx(level(&mut vm)?, [32. / 255.; 4])?;
    let changed = e.layouts.new_color(&mut vm, [0., 0., 0., 0.])?;
    call(&mut vm, "SetPixel", &[i(0), i(0), changed])?;
    approx(level(&mut vm)?, [32. / 255.; 4])?;
    call(&mut vm, "Apply", &[i(0), i(1)])?;
    ensure!(format!("{}", sample(&mut vm, 0., 0.).unwrap_err()).contains("not readable"));
    Ok(())
}

#[test]
#[ignore = "requires original installed streamed textures"]
fn installed_streamed_texture_reads_authored_mip_range() -> Result<()> {
    use crysirror_core::service::AssetReader;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Counted(Arc<dyn AssetReader>, AtomicUsize);
    impl AssetReader for Counted {
        fn len(&self) -> crysirror_core::Result<u64> {
            self.0.len()
        }
        fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
            let n = self.0.read_at(at, out)?;
            self.1.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    let (live, _) = boot("installed-stream-mip")?;
    let e = &live.session.as_ref().context("session")?.engine;
    let mut files = e.files()?;
    for name in [
        "resources.assets",
        "sharedassets0.assets",
        "sharedassets1.assets",
        "sharedassets2.assets",
        "sharedassets3.assets",
    ] {
        let Ok(idx) = files.player_file(name) else {
            continue;
        };
        let store = &files.files[idx];
        for obj in store.file.objects.iter().filter(|o| o.class_id == 28) {
            let Ok(f) = files.decode(crate::native::assets::Source {
                file: idx,
                path_id: obj.path_id,
            }) else {
                continue;
            };
            if !matches!(f.int("m_TextureFormat"), Some(4 | 10 | 12))
                || crate::unity6::mip_count(&f) < 3
            {
                continue;
            }
            let Some(stream) = f.fields("m_StreamData") else {
                continue;
            };
            let len = stream.int("size").unwrap_or(0);
            if !(1024..=4 * 1024 * 1024).contains(&len) {
                continue;
            }
            let path = stream.string("path").context("stream path")?;
            let key = crate::native::assets::key(path);
            let Some(source) = store
                .streams
                .get(&key)
                .or_else(|| store.streams.get(key.rsplit('/').next().unwrap_or(&key)))
            else {
                continue;
            };
            let item = Arc::new(Counted(source.clone(), AtomicUsize::new(0)));
            let resolve = |_: &str| Some(item.clone() as Arc<dyn AssetReader>);
            let mip = 2;
            let p = crate::unity6::TextureLevel::select(&f, mip)?.decode(&resolve)?;
            let (w, h) = (
                f.int("m_Width").unwrap() as u32,
                f.int("m_Height").unwrap() as u32,
            );
            ensure!((p.width, p.height) == ((w >> mip).max(1), (h >> mip).max(1)));
            let measured = item.1.load(Ordering::Relaxed);
            let expected = match f.int("m_TextureFormat") {
                Some(4) => p.width * p.height * 4,
                Some(10) => p.width.div_ceil(4) * p.height.div_ceil(4) * 8,
                _ => p.width.div_ceil(4) * p.height.div_ceil(4) * 16,
            };
            ensure!(measured == expected as usize && (measured as i64) < len);
            let full =
                crate::unity6::stream_or_inline(&f, "image data", &|_| Some(source.clone()))?;
            let mut inline = f.clone();
            inline
                .0
                .retain(|(k, _)| k != "m_StreamData" && k != "image data");
            inline
                .0
                .push(("image data".into(), crate::managed::Value::Bytes(full)));
            ensure!(
                crate::unity6::TextureLevel::select(&inline, mip)?
                    .decode(&|_| None)?
                    .rgba
                    == p.rgba
            );
            eprintln!(
                "retail texture {name} path ID {}: {w}x{h}, format {:?}, mip {mip} read {measured} of {len} bytes",
                obj.path_id,
                f.int("m_TextureFormat")
            );
            return Ok(());
        }
    }
    anyhow::bail!("no matching streamed multi-mip texture in sampled player files")
}

#[test]
#[ignore = "requires the installed 2019.4 player with both SetPixelData overloads"]
fn installed_compressed_mips_from_array_and_native_array() -> Result<()> {
    let (live, _) = boot("encoded-pixel-data")?;
    let mut vm = live.domain.lock()?;
    let fixture = vm.load_assembly(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/TexturePixelData.dll.bytes"
    )))?;
    ensure!(vm.invoke_static(fixture, "TexturePixelData", "Run", &[])? == Some(Value::I32(0)));
    Ok(())
}
