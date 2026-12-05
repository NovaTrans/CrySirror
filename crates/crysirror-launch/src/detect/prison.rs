//! Prison install layout and executable identity.
//!
//! The sample build ships loose files only: no archive container, 210 `.tad`
//! pictures, two HLSL shaders and a `system\system.dat` blob. Those three
//! layout facts plus the executable's SHA-256 identify the build, because the
//! binary carries no version resource and no export directory
//! (`docs/native-api/prison.md` §1.2). Nothing here executes the executable:
//! only its bytes are read, and only to hash them.
use super::*;
use std::io::Read;

/// Profile the port's RVA tables are bound to.
const PROFILE: &str = crysirror_prison::text::PROFILE_ID;
/// The native executable inside the game folder.
const EXECUTABLE: &str = "game.exe";
/// Byte budget of the identity read; the reference build measures 926,720 B.
const EXE_BUDGET: u64 = 8 * 1024 * 1024;
/// Subdirectories one `pic` scan visits.
const PIC_BUDGET: usize = 64;
/// Archive container extensions that mean the layout is not this build.
const ARCHIVE_EXTENSIONS: [&str; 5] = ["xp3", "arc", "pck", "pak", "int"];

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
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
    ensure!(path.starts_with(&root), "Prison executable escapes the game folder");
    let mut bytes = Vec::new();
    crate::source_path::SourceFile::open(path)?
        .take(EXE_BUDGET + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= EXE_BUDGET, "Prison executable byte budget");
    let digest = crysirror_prison::text::exe_sha256(&bytes);
    if digest != crysirror_prison::text::PROFILE_EXE_SHA256 {
        // The layout matched but the build did not: every RVA table in the port
        // is bound to one digest, so this is a visible refusal rather than a
        // session that fails later against the wrong offsets.
        bail!("unsupported Prison build {digest}");
    }
    let canvas = crysirror_prison::adapter::CANVAS;
    Ok(Some(Plan {
        engine: "Prison",
        project: project(
            name,
            canvas,
            "prison",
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
