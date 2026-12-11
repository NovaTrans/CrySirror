//! Original FilePack bootstrap. Reads indexes and engine settings only; no
//! installer, external extractor, generated scenario or Windows DLL is run.
use super::*;
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_resource::{ArchiveFormat, DecodeContext};
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};
struct Reader(Mutex<crate::source_path::SourceFile>);
impl AssetReader for Reader {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("QLIE reader lock"))?
            .metadata()
            .map(|m| m.len())
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut f = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("QLIE reader lock"))?;
        f.seek(SeekFrom::Start(at))
            .and_then(|_| f.read(out))
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}
pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let prefix = find(names, "GameData").map(String::as_str).unwrap_or("");
    let capability = dir.canonicalize()?;
    let root = dir.join(prefix).canonicalize()?;
    ensure!(
        root.starts_with(&capability),
        "QLIE resource root escapes selected game"
    );
    if !root.is_dir() {
        return Ok(None);
    }
    let local = listing(&root)?;
    let format =
        crysirror_formats_arc::legacy_archive("qlie/pack").context("QLIE shared format missing")?;
    let mut primary = with_ext(&local, "pack").cloned().collect::<Vec<_>>();
    // Native dataN then update/patch archives, with numeric comparison.
    primary.sort_by_key(|s| pack_sort_key(s));
    let mut pack_sources: Vec<(SourcePath, String)> = primary
        .into_iter()
        .map(|file| {
            let relative = if prefix.is_empty() {
                file.clone()
            } else {
                format!("{prefix}/{file}")
            };
            (root.join(&file), relative)
        })
        .collect();
    if !prefix.is_empty() {
        let mut root_packs = with_ext(names, "pack").cloned().collect::<Vec<_>>();
        root_packs.sort_by_key(|s| pack_sort_key(s));
        for file in root_packs {
            pack_sources.push((dir.join(&file), file));
        }
    }
    ensure!(pack_sources.len() <= 128, "QLIE archive count budget");
    if pack_sources.is_empty() {
        return Ok(None);
    }
    let mut mounts = Vec::new();
    let mut assets = std::collections::BTreeMap::new();
    let mut settings = None;
    let mut legacy_settings = None;
    let mut cx = DecodeContext::new(ClientId(1));
    cx.limits.max_entry_size = 1024 * 1024 * 1024;
    // Key companions remain scoped resources, not bytes serialized into the
    // launch plan. The same profile is retained by every runtime mount.
    let mut parameters = json!({});
    let executable = qlie_main_exe(dir, names);
    let lane_feedback_only = executable
        .as_deref()
        .is_some_and(|e| is_qlie_lane_feedback_only(dir, &capability, e));
    if lane_feedback_only {
        parameters["basic"] = true.into();
    } else {
        if let Some(executable) = &executable {
            parameters["executable"] = executable.clone().into();
        }
        let fkey = find(names, "key.fkey").cloned().or_else(|| {
            let dll = find(names, "DLL")?;
            let files = listing(&dir.join(dll)).ok()?;
            find(&files, "key.fkey").map(|file| format!("{dll}/{file}"))
        });
        if let Some(fkey) = fkey {
            parameters["fkey"] = fkey.into();
        } else if executable.is_none() {
            // No companion fkey and no executable key source: the native engine
            // falls back to its default (basic) cipher for encrypted entries.
            // A plain embedded pack_keyfile still takes precedence; an encrypted
            // one that cannot be decoded keeps entries Unsupported (see pack()).
            parameters["basic"] = true.into();
        }
    }
    cx.parameters.insert("qlie/pack".into(), parameters.clone());
    let resolver_root = capability.clone();
    cx.resolver = Some(Arc::new(move |name: &str| -> Result<Arc<dyn AssetReader>> {
        let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, name)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let full = resolver_root.join(path.relative()).canonicalize()?;
        ensure!(full.starts_with(&resolver_root), "QLIE key companion escapes game root");
        Ok(Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(full)?))))
    }));
    for (candidate_path, relative_source) in pack_sources {
        let full = candidate_path.canonicalize()?;
        ensure!(
            full.starts_with(&capability),
            "QLIE archive escapes capability root"
        );
        let source = Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(
            full,
        )?)));
        if format.probe(source.as_ref())?.confidence == 0 {
            continue;
        }
        cx.source_name = Some(relative_source.clone());
        let archive = format.open(source, &cx)?;
        for e in archive.entries() {
            let path = e.path.replace('\\', "/");
            let logical = crysirror_qlie::program::canonical(&path)?;
            ensure!(assets.len() < 65536, "QLIE resource catalog limit");
            assets.insert(logical.clone(), path);
            if logical == "system/etc/game.txt" {
                settings = Some(crysirror_qlie::program::decode_text(
                    &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                )?);
            } else if logical == "system/etc/game.dat" {
                // Older FilePack3.0 titles use the same CP932 INI payload
                // under game.dat. The archive cipher already decoded it.
                legacy_settings = Some(crysirror_qlie::program::decode_text(
                    &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                )?);
            }
        }
        mounts.push(ArchiveMount {
            fallback: false,
            source: relative_source,
            target: "".into(),
            options: json!({"format":"qlie/pack","profile":"game"}),
        });
    }
    if mounts.is_empty() {
        return Ok(None);
    }
    if let Some(evb_format) = crysirror_formats_arc::legacy_archive("evb/container") {
        let mut evb_candidates: Vec<String> = with_ext(names, "exe")
            .filter(|n| !is_tool_exe(n))
            .chain(with_ext(names, "evb"))
            .cloned()
            .collect();
        ensure!(evb_candidates.len() <= 128, "QLIE overlay count budget");
        evb_candidates.sort_by_key(|s| s.to_ascii_lowercase());
        for file in evb_candidates {
            let full = dir.join(&file).canonicalize()?;
            ensure!(
                full.starts_with(&capability),
                "QLIE EVB container escapes capability root"
            );
            let source = Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(
                full,
            )?)));
            if evb_format.probe(source.as_ref())?.confidence == 0 {
                continue;
            }
            cx.source_name = Some(file.clone());
            let archive = evb_format.open(source, &cx)?;
            for e in archive.entries() {
                let path = e.path.replace('\\', "/");
                let lower = path.to_ascii_lowercase();
                if [".exe", ".dll", ".bat", ".cmd", ".pdb", ".rar", ".zip", ".7z"]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
                {
                    continue;
                }
                let Ok(logical) = crysirror_qlie::program::canonical(&path) else {
                    continue;
                };
                ensure!(assets.len() < 65536, "QLIE resource catalog limit");
                assets.insert(logical.clone(), path);
                if logical == "system/etc/game.txt" {
                    settings = Some(crysirror_qlie::program::decode_text(
                        &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                    )?);
                } else if logical == "system/etc/game.dat" {
                    legacy_settings = Some(crysirror_qlie::program::decode_text(
                        &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                    )?);
                }
            }
            mounts.push(ArchiveMount {
                fallback: false,
                source: file,
                target: "".into(),
                options: json!({"format":"evb/container","profile":"game"}),
            });
        }
    }
    // FilePack enumerates packed assets only. Native movie loaders also open
    // loose files below the installed Movie directory; keep actual names for
    // storage (notably macOS NFD) and composed/case-folded lookup keys.
    let mut movie_dirs = Vec::new();
    if let Some(movie) = find(names, "Movie") {
        movie_dirs.push(movie.clone());
    }
    if !prefix.is_empty() {
        if let Some(movie) = find(&local, "Movie") {
            movie_dirs.push(format!("{prefix}/{movie}"));
        }
    }
    for movie in movie_dirs {
        catalog_movies(dir, &movie, &mut assets)?;
    }
    ensure!(
        assets.contains_key("startup.s"),
        "QLIE original startup.s missing"
    );
    let settings = settings.or(legacy_settings)
        .context("QLIE original system/etc/game.txt or game.dat missing")?;
    let values = settings
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let width = values
        .get("screenwidth")
        .context("QLIE ScreenWidth")?
        .parse::<u32>()?;
    let height = values
        .get("screenheight")
        .context("QLIE ScreenHeight")?
        .parse::<u32>()?;
    ensure!(
        (1..=8192).contains(&width) && (1..=8192).contains(&height),
        "QLIE screen geometry"
    );
    Ok(Some(Plan {
        engine: "QLIE",
        project: project(
            name,
            [width, height],
            "qlie",
            json!({"script":"startup.s","assets":assets,"canvas":[width,height],"executable":executable}),
        ),
        mounts,
        profiles: std::collections::BTreeMap::from([(
            "game".into(),
            json!({"limits":{"max_entry_size":1024u64*1024*1024},"parameters":{"qlie/pack":parameters}}),
        )]),
        evidence: Vec::new(),
    }))
}

fn catalog_movies(
    dir: &SourcePath,
    movie: &str,
    assets: &mut std::collections::BTreeMap<String, String>,
) -> Result<()> {
    let capability = dir.canonicalize()?;
    let mut pending = vec![(movie.to_owned(), 0)];
    let mut visited = std::collections::BTreeSet::new();
    let mut files = std::collections::BTreeMap::new();
    while let Some((relative, depth)) = pending.pop() {
        ensure!(depth <= 8 && visited.len() < 1024, "QLIE movie directory budget");
        let directory = dir.join(&relative).canonicalize()?;
        ensure!(directory.starts_with(&capability), "QLIE movie directory escapes game root");
        ensure!(visited.insert(directory.to_string()), "QLIE cyclic movie directory");
        for entry in directory.read_dir()? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("QLIE non-Unicode movie filename"))?;
            let actual = format!("{relative}/{name}");
            let full = dir.join(&actual).canonicalize()?;
            ensure!(full.starts_with(&capability), "QLIE movie file escapes game root");
            let metadata = full.metadata()?;
            if metadata.is_dir() {
                pending.push((actual, depth + 1));
            } else if metadata.is_file() {
                ensure!(files.len() < 4096, "QLIE movie file count budget");
                let logical = crysirror_qlie::program::canonical(&actual)?;
                ensure!(!files.contains_key(&logical), "QLIE ambiguous normalized movie filename: {logical}");
                files.insert(logical, actual);
            }
        }
    }
    for (logical, actual) in files {
        ensure!(assets.len() < 65536, "QLIE resource catalog limit");
        assets.entry(logical).or_insert(actual);
    }
    Ok(())
}

fn pack_sort_key(file: &str) -> (bool, u32, String) {
    let lower = file.to_ascii_lowercase();
    let number = lower
        .strip_prefix("data")
        .and_then(|rest| rest.strip_suffix(".pack"))
        .and_then(|digits| digits.parse::<u32>().ok());
    (number.is_none(), number.unwrap_or(0), lower)
}

fn is_tool_exe(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "support", "setup", "config", "uninst", "launcher", "update", "crash",
        "エンジン設定",
    ]
    .iter()
    .any(|t| lower.contains(t))
}

fn read_pe_bytes(dir: &SourcePath, capability: &SourcePath, name: &str) -> Option<Vec<u8>> {
    let full = dir.join(name).canonicalize().ok()?;
    if !full.starts_with(capability) {
        return None;
    }
    let file = crate::source_path::SourceFile::open(full).ok()?;
    let source = Reader(Mutex::new(file));
    let bytes = crysirror_resource::read_all(
        &source,
        crysirror_resource::pe::MAX_PE_BYTES as u64,
    )
    .ok()?;
    crysirror_resource::pe::PeData::parse(&bytes).ok()?;
    Some(bytes)
}

fn has_icon_key_in_pe_bytes(bytes: &[u8]) -> bool {
    let Ok(pe) = crysirror_resource::pe::PeData::parse(bytes) else {
        return false;
    };
    let Ok(resources) = pe.raw_resources(
        &crysirror_resource::pe::PeResourceName::Id(10),
        &|| Ok(()),
    ) else {
        return false;
    };
    const COMPONENT: &[u8] = b"\x06TImage\x0cIconKeyImage";
    resources.into_iter().any(|r| {
        matches!(
            r.name,
            crysirror_resource::pe::PeResourceName::Name(ref n)
                if n.eq_ignore_ascii_case("TFORM1")
        ) && r.bytes.starts_with(b"TPF0")
            && r.bytes.windows(COMPONENT.len()).any(|w| w == COMPONENT)
    })
}

fn has_qlie_icon_key(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    read_pe_bytes(dir, capability, name)
        .is_some_and(|bytes| has_icon_key_in_pe_bytes(&bytes))
}

fn has_qlie_engine_markers(bytes: &[u8]) -> bool {
    bytes.windows(4).any(|w| w == b"1PC\xff")
        && (bytes.windows(10).any(|w| w == b"HashVer1.3")
            || bytes.windows(10).any(|w| w == b"HashVer1.4")
            || bytes.windows(11).any(|w| w == b"FilePackVer"))
}

fn has_qlie_engine_markers_file(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    read_pe_bytes(dir, capability, name).is_some_and(|bytes| has_qlie_engine_markers(&bytes))
}

fn is_qlie_lane_feedback_only(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    let Some(bytes) = read_pe_bytes(dir, capability, name) else {
        return false;
    };
    has_qlie_engine_markers(&bytes)
        && bytes
            .windows(4)
            .any(|w| w == &0xFEC9_753Eu32.to_le_bytes())
        && !bytes
            .windows(4)
            .any(|w| w == &0x0085_F532u32.to_le_bytes())
        && !has_icon_key_in_pe_bytes(&bytes)
}

fn is_evb_exe(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    let Some(evb_format) = crysirror_formats_arc::legacy_archive("evb/container") else {
        return false;
    };
    let Ok(full) = dir.join(name).canonicalize() else {
        return false;
    };
    if !full.starts_with(capability) {
        return false;
    }
    let Ok(file) = crate::source_path::SourceFile::open(full) else {
        return false;
    };
    let source = Reader(Mutex::new(file));
    evb_format
        .probe(&source)
        .is_ok_and(|probe| probe.confidence > 0)
}

fn qlie_main_exe(dir: &SourcePath, names: &[String]) -> Option<String> {
    let exes: Vec<&String> = with_ext(names, "exe")
        .filter(|n| !is_tool_exe(n))
        .collect();
    if exes.len() <= 1 {
        return exes.first().map(|e| (*e).clone());
    }
    let sized: Vec<(String, u64)> = exes
        .into_iter()
        .map(|e| {
            let len = dir.join(e).metadata().map(|m| m.len()).unwrap_or(0);
            (e.clone(), len)
        })
        .collect();
    let max_pe = crysirror_resource::pe::MAX_PE_BYTES as u64;
    if let Some((exe, _)) = sized.iter().find(|(exe, len)| {
        *len <= max_pe && (find(names, &format!("{exe}.sig")).is_some()
            || find(names, &format!("{exe}.emb")).is_some())
    }) {
        return Some(exe.clone());
    }
    if let Ok(capability) = dir.canonicalize() {
        if let Some((best, _)) = sized
            .iter()
            .filter(|(n, len)| {
                *len <= max_pe
                    && !is_evb_exe(dir, &capability, n)
                    && has_qlie_icon_key(dir, &capability, n)
            })
            .min_by_key(|(_, len)| *len)
        {
            return Some(best.clone());
        }
        if let Some((best, _)) = sized
            .iter()
            .filter(|(n, len)| {
                *len <= max_pe
                    && !is_evb_exe(dir, &capability, n)
                    && has_qlie_engine_markers_file(dir, &capability, n)
            })
            .min_by_key(|(_, len)| *len)
        {
            return Some(best.clone());
        }
    }
    if let Some((best, _)) = sized
        .iter()
        .filter(|(_, len)| *len <= max_pe)
        .max_by_key(|(_, len)| *len)
    {
        return Some(best.clone());
    }
    sized.into_iter().max_by_key(|(_, len)| *len).map(|(n, _)| n)
}


#[cfg(test)]
mod pack_tests {
    use super::*;
    #[test]
    fn play_detection_reads_encrypted_settings_and_keeps_the_mount_profile() {
        // FilePack 1.0 without an executable or key companion.
        let game = tempfile::tempdir().unwrap();
        let mut payload = Vec::new();
        let mut table = Vec::new();
        for (name, plain) in [
            ("startup.s", b"; start".as_slice()),
            ("system/etc/game.txt", b"ScreenWidth=672\r\nScreenHeight=432\r\n"),
        ] {
            let mut data = plain.to_vec();
            crysirror_resource::lane_feedback::encrypt(&mut data, 0);
            let n = data.len() as u32;
            let seed = (0xc4u8 ^ 0x3e).wrapping_add(name.len() as u8);
            table.extend((name.len() as u16).to_le_bytes());
            table.extend(name.bytes().enumerate().map(|(index, byte)| {
                let i = (index + 1) as u8;
                byte ^ (i ^ seed).wrapping_add(i)
            }));
            table.extend((payload.len() as u64).to_le_bytes());
            for word in [n, n, 0, 1, 0] { table.extend(word.to_le_bytes()); }
            payload.extend(data);
        }
        let offset = payload.len() as u64;
        payload.extend(table);
        payload.extend(b"FilePackVer1.0\0\0");
        payload.extend(2u32.to_le_bytes());
        payload.extend(offset.to_le_bytes());
        std::fs::write(game.path().join("data1.pack"), payload).unwrap();
        let plan = crate::detect::detect(game.path()).unwrap();
        assert_eq!(plan.engine, "QLIE");
        assert_eq!(plan.mounts.len(), 1);
        let profile = plan.mounts[0].options["profile"].as_str().unwrap();
        assert_eq!(plan.profiles[profile]["parameters"]["qlie/pack"]["basic"], true);
        assert_eq!(plan.project["clients"][0]["config"]["canvas"], json!([672, 432]));
    }

    #[test]
    fn qlie_main_exe_skips_oversized_packed_exe_and_prefers_in_budget_candidate() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        std::fs::write(p.join("native_game.exe"), vec![0u8; 1000]).unwrap();
        let oversized = std::fs::File::create(p.join("packed_cn.exe")).unwrap();
        oversized
            .set_len(crysirror_resource::pe::MAX_PE_BYTES as u64 + 1024)
            .unwrap();
        std::fs::write(p.join("UnInstall.exe"), vec![0u8; 2000]).unwrap();

        let source = SourcePath::local(p);
        let names = listing(&source).unwrap();
        assert_eq!(qlie_main_exe(&source, &names).as_deref(), Some("native_game.exe"));
    }

    #[test]
    fn pack_sort_key_orders_data_numeric_before_named_and_handles_a_prefix() {
        let mut names = vec![
            "patch.pack",
            "ata.pack",
            "data10.pack",
            "Data2.pack",
            "data0.pack",
            "a_extra.pack",
        ];
        names.sort_by_key(|s| pack_sort_key(s));
        assert_eq!(
            names,
            vec![
                "data0.pack",
                "Data2.pack",
                "data10.pack",
                "a_extra.pack",
                "ata.pack",
                "patch.pack",
            ]
        );
    }

    #[test]
    fn qlie_main_exe_prefers_native_engine_markers_and_detects_lane_feedback_only() {
        let make_pe = |payload: &[u8]| -> Vec<u8> {
            let mut pe = vec![0u8; 0x200 + payload.len().max(0x200)];
            pe[0..2].copy_from_slice(b"MZ");
            pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            pe[0x80..0x84].copy_from_slice(b"PE\0\0");
            pe[0x84..0x86].copy_from_slice(&0x014cu16.to_le_bytes()); // x86
            pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // 1 section
            pe[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes()); // SizeOfOptionalHeader
            pe[0x96..0x98].copy_from_slice(&0x0102u16.to_le_bytes()); // EXECUTABLE_IMAGE | 32BIT
            let opt = 0x98usize;
            pe[opt..opt + 2].copy_from_slice(&0x010bu16.to_le_bytes()); // PE32
            pe[opt + 0x1c..opt + 0x20].copy_from_slice(&0x0040_0000u32.to_le_bytes());
            pe[opt + 0x20..opt + 0x24].copy_from_slice(&0x1000u32.to_le_bytes());
            pe[opt + 0x24..opt + 0x28].copy_from_slice(&0x200u32.to_le_bytes());
            pe[opt + 0x38..opt + 0x3c].copy_from_slice(&0x2000u32.to_le_bytes());
            pe[opt + 0x3c..opt + 0x40].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfHeaders
            let sec = opt + 0xe0;
            pe[sec..sec + 5].copy_from_slice(b".text");
            let raw_len = payload.len().max(0x200) as u32;
            pe[sec + 8..sec + 12].copy_from_slice(&raw_len.to_le_bytes());
            pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
            pe[sec + 16..sec + 20].copy_from_slice(&raw_len.to_le_bytes());
            pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
            pe[0x200..0x200 + payload.len()].copy_from_slice(payload);
            pe
        };

        let root = tempfile::tempdir().unwrap();
        let p = root.path();

        let mut lf_payload = Vec::new();
        lf_payload.extend_from_slice(b"1PC\xff");
        lf_payload.extend_from_slice(b"HashVer1.3");
        lf_payload.extend_from_slice(&0xFEC9_753Eu32.to_le_bytes());

        let mut mt_payload = lf_payload.clone();
        mt_payload.extend_from_slice(&0x0085_F532u32.to_le_bytes());

        let mut wrapper_payload = vec![0u8; 4096];
        wrapper_payload[..4].copy_from_slice(b"NOPE");

        std::fs::write(p.join("エンジン設定.exe"), make_pe(&lf_payload)).unwrap();
        std::fs::write(p.join("native.exe"), make_pe(&lf_payload)).unwrap();
        std::fs::write(p.join("mt.exe"), make_pe(&mt_payload)).unwrap();
        std::fs::write(p.join("wrapper.exe"), make_pe(&wrapper_payload)).unwrap();

        let source = SourcePath::local(p);
        let capability = source.canonicalize().unwrap();
        // Exclude mt.exe to simulate a folder with tool + native + larger wrapper.
        let names = vec![
            "エンジン設定.exe".to_owned(),
            "native.exe".to_owned(),
            "wrapper.exe".to_owned(),
        ];
        assert_eq!(qlie_main_exe(&source, &names).as_deref(), Some("native.exe"));
        assert!(is_qlie_lane_feedback_only(&source, &capability, "native.exe"));
        assert!(!is_qlie_lane_feedback_only(&source, &capability, "mt.exe"));
        assert!(!is_qlie_lane_feedback_only(&source, &capability, "wrapper.exe"));
    }
}
