//! LiveMaker: a `TVrFileCollection` archive appended to the game executable
//! (`lv` trailer) or stored as `*.dat` (+ `*.ext` index, `*.001..` parts)
//! holding the `*.lpb` project and `*.lsb` charts. The archive is mounted in
//! place through the shared `livemaker/vf` reader; nothing is executed.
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
            .map_err(|_| crysirror_core::Error::Invalid("LiveMaker reader lock"))?
            .metadata()
            .map(|m| m.len())
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut file = self.0.lock().map_err(|_| crysirror_core::Error::Invalid("LiveMaker reader lock"))?;
        file.seek(SeekFrom::Start(at))
            .and_then(|_| file.read(out))
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}

fn open(dir: &SourcePath, root: &SourcePath, name: &str) -> Result<Arc<dyn AssetReader>> {
    let full = dir.join(name).canonicalize()?;
    ensure!(full.starts_with(root), "LiveMaker archive escapes the game root");
    Ok(Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(full)?))))
}

/// Canvas when the project file gives no screen size (its first size pair,
/// see `crysirror_livemaker::lsb::Project::screen`).
const CANVAS: [u32; 2] = [800, 600];

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let root = dir.canonicalize()?;
    let format = crysirror_formats_arc::livemaker::Vf;
    // Candidate sources: executables with an `lv` trailer, `.ext` indexes,
    // and `.dat` bodies that are not described by an `.ext`.
    let mut candidates: Vec<String> = Vec::new();
    for file in names {
        let lower = file.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".ext") {
            candidates.push(file.clone());
        } else if lower.ends_with(".dat") {
            let ext = format!("{}.ext", &lower[..lower.len() - 4]);
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&ext)) {
                candidates.push(file.clone());
            }
        }
    }
    ensure!(candidates.len() <= 256, "LiveMaker probe budget");
    let mut mounts = Vec::new();
    let mut assets = std::collections::BTreeMap::new();
    let mut project = None;
    let mut canvas = CANVAS;
    for file in candidates {
        let lower = file.to_ascii_lowercase();
        let source = open(dir, &root, &file)?;
        // `.ext` indexes start with the same `vf` directory header.
        if format.probe(source.as_ref())?.confidence == 0 {
            continue;
        }
        let mut context = DecodeContext::new(ClientId(1));
        context.limits.max_entries = 500_000;
        context.limits.max_index_size = 64 * 1024 * 1024;
        context.source_name = Some(file.clone());
        let companion_dir = dir.to_path_buf();
        let companion_root = root.clone();
        let listed: Vec<String> = names.to_vec();
        context.resolver = Some(Arc::new(move |wanted: &str| -> Result<Arc<dyn AssetReader>> {
            let found = find(&listed, wanted).with_context(|| format!("{wanted} missing"))?;
            open(&companion_dir, &companion_root, found)
        }));
        let archive = match format.open(source, &context) {
            Ok(archive) => archive,
            Err(error) if lower.ends_with(".exe") => {
                log::debug!("{file}: not a LiveMaker executable archive: {error:#}");
                continue;
            }
            Err(error) => return Err(error.context(format!("LiveMaker archive {file}"))),
        };
        let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s).to_owned();
        let target = format!("__livemaker/{stem}");
        for entry in archive.entries() {
            let logical = entry.path.replace('\\', "/").to_ascii_lowercase();
            let mounted = format!("{target}/{}", entry.path.replace('\\', "/"));
            if logical.ends_with(".lpb") {
                ensure!(project.is_none(), "LiveMaker installation has more than one project file");
                project = Some(mounted.clone());
                let bytes = crysirror_resource::read_all(archive.open(entry.id, &context)?.as_ref(), 16 << 20)?;
                let lpb = crysirror_livemaker::lsb::Project::parse(&bytes).with_context(|| format!("LiveMaker project in {file}"))?;
                if (1..=8192).contains(&lpb.screen[0]) && (1..=8192).contains(&lpb.screen[1]) {
                    canvas = [lpb.screen[0] as u32, lpb.screen[1] as u32];
                }
            }
            ensure!(assets.len() < 500_000, "LiveMaker asset catalog budget");
            // Later archives (patches) replace earlier names (inferred order).
            assets.insert(logical, mounted);
        }
        mounts.push(ArchiveMount {
            fallback: false,
            source: file.clone(),
            target,
            options: json!({"format":"livemaker/vf","profile":"livemaker"}),
        });
    }
    let Some(project) = project else {
        return Ok(None);
    };
    if !assets.keys().any(|k| k.ends_with(".lsb")) {
        return Ok(None);
    }
    let config = json!({"project": project, "assets": assets, "canvas": canvas, "font": "default"});
    Ok(Some(Plan {
        engine: "LiveMaker",
        project: super::project(name, canvas, crysirror_livemaker::ENGINE_ID, config),
        profiles: std::collections::BTreeMap::from([(
            "livemaker".into(),
            json!({"limits":{"max_entry_size":256u64*1024*1024,"max_entries":500_000,"max_index_size":64u64*1024*1024}}),
        )]),
        mounts,
        evidence: vec![],
    }))
}
