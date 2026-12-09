//! Aoi/AGS detection: `AGS.dll` next to at least one `*.vfs` archive.
//!
//! The pair is the profile's own signature — every retail install ships the
//! engine library beside its 19 archives — and it does not collide with another
//! adapter's marker. Nothing is executed: `AGS.dll` is only *named*, and the
//! archives are opened by the adapter at boot through the shared `aoi/vfs`
//! reader. The boot script is the native one (`0x422d72` opens
//! `pro.box/pro00.txt`), so detection does not guess an entry.
use super::*;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(_) = find(names, "AGS.dll") else {
        return Ok(None);
    };
    let archives: Vec<&String> = with_ext(names, "vfs").collect();
    if archives.is_empty() {
        return Ok(None);
    }
    let root = dir.canonicalize()?;
    let mut mounts = Vec::new();
    let mut mounted = Vec::new();
    for file in archives {
        let full = dir.join(file).canonicalize()?;
        ensure!(full.starts_with(&root), "Aoi archive escapes the game root");
        let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s).to_owned();
        let target = format!("__aoi/{stem}");
        mounted.push(target.clone());
        mounts.push(ArchiveMount {
            fallback: false,
            source: file.clone(),
            target,
            options: json!({"format":"aoi/vfs","profile":"aoi"}),
        });
    }
    ensure!(mounted.len() <= 64, "Aoi archive probe budget");
    // The retail canvas: 640x480 (the title entry decodes to 640x1440, a
    // three-screen tall title).
    let canvas = [640u32, 480u32];
    let config = json!({
        "root": root.display().to_string(),
        "container": crysirror_aoi::native::BOOT_CONTAINER,
        "entry": crysirror_aoi::native::BOOT_ENTRY,
    });
    Ok(Some(Plan {
        engine: "Aoi",
        project: project(name, canvas, "aoi", config),
        profiles: std::collections::BTreeMap::from([(
            "aoi".into(),
            json!({"limits":{"max_entry_size":64u64*1024*1024}}),
        )]),
        mounts,
        evidence: vec![],
    }))
}
