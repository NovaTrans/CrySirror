//! Bishop/BSXX install layout: `bsxx.ini`, the `data/*.bsa` volumes and a
//! `BSXScript 3.3` scenario pack.
//!
//! The gates are the ones `docs/native-api/bishop.md` records, and none of them
//! is the executable: the engine image is packed (`bishop-packed`), so a name or
//! a digest would be a guess. `bsxx.ini` is the title file every install keeps
//! beside the engine, `data/embed.bsa` is the one-entry boot volume that must
//! open as `bishop/bsa` and carry `boot.lua`, and `data/bsxx.dat` must begin
//! with the container header. Nothing is executed: the boot volume's index is
//! read through the shared format registry, and the pack is read for its 16-byte
//! prefix only.
//!
//! No archive mount is published. The boot volume and the scenario pack are read
//! as files from the asset root, and the engine's own resource registry has no
//! `bishop/bsa` entry, so an unindexable mount would abort the launch instead of
//! helping it.
use super::*;
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_tasks::Cancellation;
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};

/// Archive budget: the sample ships 15 volumes.
const ARCHIVE_BUDGET: usize = 64;

/// Positioned reader over one file for the shared index probe. `SourceFile`
/// already handles a local or network path; this only adds the seek the
/// `AssetReader` contract needs.
struct Reader(Mutex<crate::source_path::SourceFile>);

impl AssetReader for Reader {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("Bishop reader lock"))?
            .metadata()
            .map(|meta| meta.len())
            .map_err(|error| crysirror_core::Error::Io(error.to_string()))
    }

    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut file = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("Bishop reader lock"))?;
        file.seek(SeekFrom::Start(at))
            .and_then(|_| file.read(out))
            .map_err(|error| crysirror_core::Error::Io(error.to_string()))
    }
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    if find(names, crysirror_bishop::bootstrap::BISHOP_SIGNATURES[0]).is_none() {
        return Ok(None);
    }
    let data = dir.join("data");
    if !data.is_dir() {
        return Ok(None);
    }
    let data_names = listing(&data)?;
    let mut archives: Vec<&String> = with_ext(&data_names, "bsa").collect();
    if archives.is_empty() {
        return Ok(None);
    }
    archives.sort_by_key(|file| file.to_ascii_lowercase());
    ensure!(
        archives.len() <= ARCHIVE_BUDGET,
        "Bishop archive probe budget"
    );

    // The boot volume has to be a real `BSArc` index with the boot script in it;
    // a `data/` folder of same-named files is not this engine.
    let Some(boot) = find(&data_names, "embed.bsa") else {
        return Ok(None);
    };
    let root = dir.canonicalize()?;
    let boot_path = data.join(boot).canonicalize()?;
    ensure!(
        boot_path.starts_with(&root),
        "Bishop boot volume escapes the game root"
    );
    let cancel = Cancellation::default();
    let source: Arc<dyn AssetReader> = Arc::new(Reader(Mutex::new(
        crate::source_path::SourceFile::open(boot_path)?,
    )));
    let Some(probe) = crysirror_bishop::bootstrap::probe_archive(ClientId(1), source, &cancel)?
    else {
        return Ok(None);
    };
    ensure!(
        probe.has_boot_lua,
        "Bishop boot volume `data/{boot}` carries {} entries and no boot.lua",
        probe.entries
    );

    // `data/bsxx.dat` is the scenario container; its header is the container
    // profile, and any other version is a different engine build.
    let Some(pack) = find(&data_names, "bsxx.dat") else {
        return Ok(None);
    };
    let pack_path = data.join(pack).canonicalize()?;
    ensure!(
        pack_path.starts_with(&root),
        "Bishop script pack escapes the game root"
    );
    let mut prefix = Vec::new();
    crate::source_path::SourceFile::open(pack_path)?
        .take(crysirror_bishop::bootstrap::SCRIPT_SIGNATURE.len() as u64)
        .read_to_end(&mut prefix)?;
    ensure!(
        crysirror_bishop::bootstrap::has_script_signature(&prefix),
        "Bishop scenario container `data/{pack}` is not BSXScript 3.3"
    );

    // The machine reads the boot volume and the scenario pack; the remaining
    // volumes are declared in native mount order for the graphics and voice
    // mount that is still `Open`.
    let declared: Vec<String> = archives
        .iter()
        .map(|file| format!("data/{file}"))
        .collect();
    let canvas = crysirror_bishop::vm::CANVAS;
    Ok(Some(Plan {
        engine: "Bishop",
        project: project(
            name,
            canvas,
            crysirror_bishop::adapter::ENGINE_ID,
            json!({"archives": declared, "canvas": canvas}),
        ),
        profiles: Default::default(),
        mounts: Vec::new(),
        evidence: Vec::new(),
    }))
}
