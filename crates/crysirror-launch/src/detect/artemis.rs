//! Artemis Engine launch plan: the `pf8` pack magic plus the pack's own
//! `system.ini` start-up contract. Payloads are never extracted and the
//! original executable is never run.
use super::*;
use crysirror_artemis::pfs;
use std::io::Read;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(base) = find(names, pfs::BASE_VOLUME) else {
        return Ok(None);
    };
    let mut magic = [0u8; 3];
    let mut head = crate::source_path::SourceFile::open(dir.join(base))?;
    if head.read_exact(&mut magic).is_err() || &magic != b"pf8" {
        return Ok(None);
    }
    // Mount order is `root.pfs` first, then `root.pfs.NNN` ascending: a later
    // volume overrides an earlier name, so the list handed to the VM keeps that
    // order rather than the directory listing order.
    let mut patches = Vec::new();
    for candidate in names {
        let Some(suffix) = candidate
            .strip_prefix(pfs::BASE_VOLUME)
            .and_then(|rest| rest.strip_prefix('.'))
        else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(number) = suffix.parse::<u64>() else {
            continue;
        };
        patches.push((number, candidate.clone()));
    }
    patches.sort_by_key(|(number, _)| *number);
    let mut volumes = vec![base.clone()];
    volumes.extend(patches.into_iter().map(|(_, name)| name));
    ensure!(volumes.len() <= 8, "Artemis volume count");
    let mut readers = Vec::with_capacity(volumes.len());
    for volume in &volumes {
        let source = crate::source_path::SourceFile::open(dir.join(volume))?.into_reader();
        readers.push((volume.clone(), source));
    }
    // Only the directory of each volume is read here; payloads stay in the
    // pack and are read by offset when the VM asks for an entry.
    let pack = pfs::mount_readers(readers).context("Artemis pack directory")?;
    let boot = crysirror_artemis::vm::Boot::read(&pack).context("Artemis pack start-up contract")?;
    let config = json!({
        "profile": crysirror_artemis::adapter::PROFILE,
        "boot": boot.script,
        "canvas": boot.canvas,
        "fps": boot.fps,
        "save_path": boot.save_path,
        "volumes": volumes,
    });
    Ok(Some(Plan {
        engine: "Artemis",
        project: project(name, boot.canvas, "artemis", config),
        profiles: Default::default(),
        // The VM mounts the pack through the client asset capability itself;
        // a second index/mount here would be a duplicate truth.
        mounts: Vec::new(),
        evidence: vec![FileEvidence {
            path: base.clone(),
            identity: None,
        }],
    }))
}
