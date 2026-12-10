//! Pasture install layout and title-archive selection.
//!
//! The engine is recognised from the folder's **structure**, not from one
//! build's digest: loose files only (no archive container), 210 `.tad`
//! pictures, the HLSL shader pair and a `system\system.dat` word blob
//! (`docs/native-api/pasture.md` §1.2). The executable's SHA-256 then selects
//! the **title archive** whose rules and RVA tables the port implements; an
//! unknown digest is refused by name with the implemented archives listed,
//! because the binary carries no version resource and no export directory to
//! key on. Nothing here executes the executable: only its bytes are read, and
//! only to hash them.
use super::*;
use std::io::Read;

/// Engine ABI profile the title archives share.
const PROFILE: &str = crysirror_pasture::text::PROFILE_ID;
/// The native executable inside the game folder.
const EXECUTABLE: &str = "game.exe";
/// Byte budget of the digest read; the reference build measures 926,720 B.
const EXE_BUDGET: u64 = 8 * 1024 * 1024;
/// Subdirectories one `pic` scan visits.
const PIC_BUDGET: usize = 64;
/// Archive container extensions that mean the layout is not this build.
const ARCHIVE_EXTENSIONS: [&str; 5] = ["xp3", "arc", "pck", "pak", "int"];

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    // Structural fingerprint first: these facts are the engine's, so a folder
    // that carries them is a Pasture title even before its digest is read.
    let Some(executable) = find(names, EXECUTABLE) else {
        return Ok(None);
    };
    // `system/system.dat`: one blob of 261 little-endian words.
    if !directory_has(dir, "system", "system.dat")? {
        return Ok(None);
    }
    // `Shaders/*.hlsl`: the pass-through vertex shader and the sprite pixel
    // shader the port replaces with shared rendering.
    if !directory_has_extension(dir, "Shaders", "hlsl")? {
        return Ok(None);
    }
    // `pic/*.tad`: the frame containers, in any of the picture subdirectories.
    if !pic_has_tad(dir)? {
        return Ok(None);
    }
    // An archive container means the resources live inside a pack and this
    // loose-file layout is some other build.
    if find(names, "arc").is_some()
        || ARCHIVE_EXTENSIONS
            .iter()
            .any(|extension| with_ext(names, extension).next().is_some())
    {
        return Ok(None);
    }
    let root = dir.canonicalize()?;
    let path = dir.join(executable).canonicalize()?;
    ensure!(path.starts_with(&root), "Pasture executable escapes the game folder");
    let mut bytes = Vec::new();
    crate::source_path::SourceFile::open(path)?
        .take(EXE_BUDGET + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= EXE_BUDGET, "Pasture executable byte budget");
    let digest = crysirror_pasture::text::exe_sha256(&bytes);
    // Digest selects the title archive, never the engine: the structure above
    // already did that. An unknown digest is refused by name (with every
    // implemented archive) instead of running under the implemented archive's
    // offsets.
    crysirror_pasture::text::title_archive(&digest)?;
    let canvas = crysirror_pasture::adapter::CANVAS;
    Ok(Some(Plan {
        engine: "Pasture",
        project: project(
            name,
            canvas,
            "pasture",
            json!({
                "profile": PROFILE,
                "executable": executable.as_str(),
                "canvas": canvas,
            }),
        ),
        profiles: Default::default(),
        mounts: Vec::new(),
        evidence: Vec::new(),
    }))
}

/// Whether `dir/<subdir>/<file>` exists.
fn directory_has(dir: &SourcePath, subdir: &str, file: &str) -> Result<bool> {
    let path = dir.join(subdir);
    if !path.is_dir() {
        return Ok(false);
    }
    Ok(find(&listing(&path)?, file).is_some())
}

/// Whether `dir/<subdir>` holds a file with `extension`.
fn directory_has_extension(dir: &SourcePath, subdir: &str, extension: &str) -> Result<bool> {
    let path = dir.join(subdir);
    if !path.is_dir() {
        return Ok(false);
    }
    Ok(with_ext(&listing(&path)?, extension).next().is_some())
}

/// Whether `dir/pic` holds a `.tad` container, at its root or one level down.
fn pic_has_tad(dir: &SourcePath) -> Result<bool> {
    let pic = dir.join("pic");
    if !pic.is_dir() {
        return Ok(false);
    }
    let entries = listing(&pic)?;
    if with_ext(&entries, "tad").next().is_some() {
        return Ok(true);
    }
    for entry in entries.iter().take(PIC_BUDGET) {
        let nested = pic.join(entry);
        if !nested.is_dir() {
            continue;
        }
        if with_ext(&listing(&nested)?, "tad").next().is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}
