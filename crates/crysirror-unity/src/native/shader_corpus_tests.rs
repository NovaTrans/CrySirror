// SPDX-License-Identifier: MPL-2.0
//! Dump the D3D11 programs of every Shader in an installed player's files
//! (corpus for the DXBC translator). Output files are local test state.
use super::assets::{Files, Source};
use anyhow::{Context, Result, ensure};
use crysirror_core::state::ClientId;
use std::path::PathBuf;

/// DXBC containers in a decompressed per-platform shader blob.
pub(crate) fn containers(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(pos) = bytes[at..].windows(4).position(|w| w == b"DXBC") {
        let start = at + pos;
        let size = bytes.get(start + 24..start + 28).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
        match size.and_then(|n| bytes.get(start..start + n)) {
            Some(c) if c.len() >= 32 => {
                out.push(c);
                at = start + c.len();
            }
            _ => at = start + 4,
        }
    }
    out
}

/// Decompressed D3D11 (platform 4) programs of a Shader's fields.
pub(crate) fn d3d11_blob(fields: &crate::managed::Fields) -> Option<Vec<u8>> {
    use crate::managed::Value;
    let element = |key: &str, i: usize| match fields.array(key)?.get(i)? {
        Value::Int(n) => usize::try_from(*n).ok(),
        _ => None,
    };
    let index = fields.array("platforms")?.iter().position(|p| matches!(p, Value::Int(4)))?;
    let (offset, compressed, length) = (element("offsets", index)?, element("compressedLengths", index)?, element("decompressedLengths", index)?);
    let Value::Bytes(blob) = fields.get("compressedBlob")? else { return None };
    lz4_flex::block::decompress(blob.get(offset..offset + compressed)?, length).ok()
}

#[test]
#[ignore = "set UNITY_DATA, UNITY_QA_STATE and UNITY_DXBC_OUT"]
fn installed_shaders_dump_d3d11_programs() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let out = PathBuf::from(std::env::var_os("UNITY_DXBC_OUT").context("UNITY_DXBC_OUT")?);
    std::fs::create_dir_all(&out)?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-corpus")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().unwrap().to_str().unwrap().to_owned();
    let mut log = Vec::new();
    let registry = super::trees::build(&*storage, &data_dir, &|| Ok(()), &mut log)?;
    let mut files = Files::new(storage.clone(), &data_dir, registry);
    let mut names = super::trees::player_file_names(&*storage, &data_dir)?;
    names.push("Resources/unity default resources".into());
    let (mut shaders, mut programs) = (0, 0);
    for name in names {
        let Ok(file) = files.player_file(&name) else { continue };
        let ids: Vec<i64> = files.files[file].file.objects.iter().filter(|o| o.class_id == 48).map(|o| o.path_id).collect();
        for path_id in ids {
            let Ok(fields) = files.decode(Source { file, path_id }) else { continue };
            let Some(blob) = d3d11_blob(&fields) else { continue };
            shaders += 1;
            let shader = fields.fields("m_ParsedForm").and_then(|f| f.string("m_Name").map(str::to_owned)).unwrap_or_default();
            for (i, c) in containers(&blob).into_iter().enumerate() {
                programs += 1;
                let stem = format!("{}_{path_id}_{i:03}", name.replace(['/', ' '], "_"));
                std::fs::write(out.join(format!("{stem}.dxbc")), c)?;
                std::fs::write(out.join(format!("{stem}.name")), &shader)?;
            }
        }
    }
    eprintln!("{shaders} shaders, {programs} D3D11 programs");
    assert!(programs > 0);
    Ok(())
}

fn outline(v: &crate::managed::Value, depth: usize, max: usize, out: &mut String) {
    use crate::managed::Value;
    use std::fmt::Write;
    match v {
        Value::Struct(f) => {
            for (k, x) in &f.0 {
                let kind = match x {
                    Value::Struct(_) => "{}".to_owned(),
                    Value::Array(a) => format!("[{}]", a.len()),
                    Value::String(s) => format!("{s:?}"),
                    Value::Int(i) => i.to_string(),
                    Value::Float(f) => f.to_string(),
                    Value::Bool(b) => b.to_string(),
                    Value::Floats(f) => format!("{f:?}"),
                    Value::Bytes(b) => format!("bytes({})", b.len()),
                    Value::PPtr(p) => format!("pptr({},{})", p.file_id, p.path_id),
                };
                let _ = writeln!(out, "{}{k}: {kind}", "  ".repeat(depth));
                if depth < max {
                    match x {
                        Value::Struct(_) => outline(x, depth + 1, max, out),
                        Value::Array(a) if !a.is_empty() => outline(&a[0], depth + 1, max, out),
                        _ => {}
                    }
                }
            }
        }
        Value::Array(a) if !a.is_empty() => outline(&a[0], depth, max, out),
        _ => {}
    }
}

#[test]
#[ignore = "set UNITY_DATA, UNITY_QA_STATE and UNITY_SHADER_NAME"]
fn installed_shader_outline() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let wanted = std::env::var("UNITY_SHADER_NAME").context("UNITY_SHADER_NAME")?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-corpus")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().unwrap().to_str().unwrap().to_owned();
    let mut log = Vec::new();
    let registry = super::trees::build(&*storage, &data_dir, &|| Ok(()), &mut log)?;
    let mut files = Files::new(storage.clone(), &data_dir, registry);
    let mut all = super::trees::player_file_names(&*storage, &data_dir)?;
    all.push("Resources/unity default resources".into());
    for name in all {
        let Ok(file) = files.player_file(&name) else { continue };
        let ids: Vec<i64> = files.files[file].file.objects.iter().filter(|o| o.class_id == 48).map(|o| o.path_id).collect();
        for path_id in ids {
            let Ok(fields) = files.decode(Source { file, path_id }) else { continue };
            if fields.fields("m_ParsedForm").and_then(|f| f.string("m_Name")) != Some(wanted.as_str()) {
                continue;
            }
            let mut out = String::new();
            outline(&crate::managed::Value::Struct(fields.clone()), 0, 9, &mut out);
            eprintln!("{out}");
            let blob = d3d11_blob(&fields).context("d3d11 blob")?;
            let words: Vec<u32> = blob[..64.min(blob.len())].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            eprintln!("blob {} bytes, head {words:?}", blob.len());
            let count = words[0] as usize;
            for i in 0..count {
                let off = u32::from_le_bytes(blob[4 + 8 * i..8 + 8 * i].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(blob[8 + 8 * i..12 + 8 * i].try_into().unwrap()) as usize;
                let entry = &blob[off..off + len];
                let head: Vec<u32> = entry[..24.min(entry.len())].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                let dxbc = entry.windows(4).position(|w| w == b"DXBC");
                let stage = dxbc.and_then(|p| crysirror_dxbc::Shader::parse(&entry[p..]).ok()).map(|s| format!("{:?}", s.program.stage));
                eprintln!("entry {i}: off {off} len {len} head {head:?} dxbc at {dxbc:?} stage {stage:?}");
            }
            return Ok(());
        }
    }
    anyhow::bail!("shader {wanted} not found")
}

/// Link and translate every pass variant pair of every shader; validate
/// both stages with naga and check their varyings and Unity's bindings.
#[test]
#[ignore = "set UNITY_DATA and UNITY_QA_STATE"]
fn installed_shader_passes_translate() -> Result<()> {
    use crate::shader::{ShaderInfo, d3d11_blob as blob_of, program};
    use crysirror_dxbc::{Binding, Linkage, Shader};
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-corpus")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().unwrap().to_str().unwrap().to_owned();
    let mut log = Vec::new();
    let registry = super::trees::build(&*storage, &data_dir, &|| Ok(()), &mut log)?;
    let mut files = Files::new(storage.clone(), &data_dir, registry);
    let mut names = super::trees::player_file_names(&*storage, &data_dir)?;
    names.push("Resources/unity default resources".into());
    let (mut ok, mut unsupported) = (0usize, 0usize);
    let mut failures: std::collections::BTreeMap<String, (usize, String)> = Default::default();
    let validate = |wgsl: &str| -> Result<()> {
        let m = naga::front::wgsl::parse_str(wgsl).map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(wgsl)))?;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&m).map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(wgsl)))?;
        Ok(())
    };
    for name in names {
        let Ok(file) = files.player_file(&name) else { continue };
        let ids: Vec<i64> = files.files[file].file.objects.iter().filter(|o| o.class_id == 48).map(|o| o.path_id).collect();
        for path_id in ids {
            let Ok(fields) = files.decode(Source { file, path_id }) else { continue };
            let Ok(blob) = blob_of(&fields) else { continue };
            let info = ShaderInfo::decode(&fields)?;
            // Editor-only frame debugger display.
            if info.name.starts_with("Hidden/FrameDebugger") {
                continue;
            }
            for (si, ss) in info.sub_shaders.iter().enumerate() {
                for (pi, pass) in ss.passes.iter().enumerate() {
                    if pass.kind != 0 {
                        continue;
                    }
                    for vs in &pass.vertex {
                        let Some(ps) = pass.fragment.iter().find(|f| f.keywords == vs.keywords && f.tier == vs.tier) else { continue };
                        let label = format!("{} sub{si} pass{pi} [{}]", info.name, vs.keywords.iter().cloned().collect::<Vec<_>>().join(" "));
                        let r = (|| -> Result<()> {
                            ensure!(!pass.extra_stages, "unsupported: pass with geometry/tessellation programs");
                            let v = Shader::parse(program(&blob, vs.blob_index)?)?;
                            let f = Shader::parse(program(&blob, ps.blob_index)?)?;
                            let varyings = Linkage::varyings(&v.outputs, &f.inputs);
                            let vt = v.to_wgsl(0, &Linkage { inputs: Default::default(), outputs: varyings.clone(), reversed_depth: true })?;
                            let ft = f.to_wgsl(1, &Linkage { inputs: varyings, outputs: Default::default(), reversed_depth: false })?;
                            validate(&vt.wgsl).context("vertex")?;
                            validate(&ft.wgsl).context("fragment")?;
                            for i in &ft.inputs {
                                if let Some(loc) = i.location {
                                    let o = vt.outputs.iter().find(|o| o.location == Some(loc)).with_context(|| format!("fragment input {}{} without a vertex output (vertex writes {:?})", i.element.semantic, i.element.index, vt.outputs.iter().map(|o| format!("{}{}", o.element.semantic, o.element.index)).collect::<Vec<_>>()))?;
                                    ensure!(o.element.component == i.element.component, "varying {} type mismatch", i.element.semantic);
                                }
                            }
                            for (sub, t) in [(vs, &vt), (ps, &ft)] {
                                for cb in &sub.buffers {
                                    ensure!(t.bindings.iter().any(|b| matches!(b, Binding::Uniform { slot, .. } if *slot == cb.slot)) || cb.params.is_empty(), "constant buffer {} b{} not declared", cb.name, cb.slot);
                                }
                                let declared: Vec<u32> = t.bindings.iter().filter_map(|b| match b { Binding::Texture { slot, .. } | Binding::Storage { slot, .. } => Some(*slot), _ => None }).collect();
                                crate::shader::resolve_textures(sub, &declared)?;
                            }
                            Ok(())
                        })();
                        match r {
                            Ok(()) => ok += 1,
                            Err(e) if format!("{e:#}").contains("unsupported:") => unsupported += 1,
                            Err(e) => {
                                let msg = format!("{e:#}");
                                let key: String = msg.lines().next().unwrap_or("").chars().take(140).collect();
                                failures.entry(key).or_insert((0, label)).0 += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    let failed: usize = failures.values().map(|f| f.0).sum();
    eprintln!("pass variants: {ok} translated, {failed} failed, {unsupported} need features WebGPU lacks");
    for (k, (n, ex)) in failures.iter().take(30) {
        eprintln!("{n:6} {k}  e.g. {ex}");
    }
    assert_eq!(failed, 0);
    Ok(())
}
