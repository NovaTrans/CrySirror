// SPDX-License-Identifier: MPL-2.0
//! RPG Maker 2000 and 2003: `RPG_RT.ldb` and `RPG_RT.lmt` in the game folder.
use super::*;
use crate::source_path::SourceFile;
use sha2::{Digest, Sha256};
use std::io::Read;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let (Some(ldb), Some(_lmt)) = (find(names, "RPG_RT.ldb"), find(names, "RPG_RT.lmt")) else {
        return Ok(None);
    };
    let root = dir.canonicalize()?;
    let path = dir.join(ldb).canonicalize()?;
    ensure!(path.starts_with(&root), "RPG Maker database outside installation");
    let mut bytes = Vec::new();
    SourceFile::open(path)?.take(crysirror_rpg2k::lcf::MAX_FILE as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= crysirror_rpg2k::lcf::MAX_FILE, "RPG Maker database exceeds the size limit");
    // The reader tolerates a renamed header; detection does not.
    ensure!(bytes.starts_with(b"\x0bLcfDataBase"), "RPG_RT.ldb is not an LCF database");
    let db = crysirror_rpg2k::lcf::Database::load(&bytes).context("RPG_RT.ldb")?;
    let edition: u16 = if db.is2k3() { 2003 } else { 2000 };
    let mut config = json!({ "edition": edition });
    let mut full_package = false;
    if let Some(ini) = find(names, "RPG_RT.ini") {
        let p = dir.join(ini).canonicalize()?;
        ensure!(p.starts_with(&root), "RPG_RT.ini outside installation");
        let mut b = Vec::new();
        SourceFile::open(p)?.take(65537).read_to_end(&mut b)?;
        if b.len() <= 65536 {
            let ini = crysirror_rpg2k::assets::Ini::parse(&b, encoding_rs::SHIFT_JIS);
            full_package = ini.full_package;
            if let Some(e) = ini.encoding.filter(|e| !e.is_empty()) {
                config["encoding"] = json!(e);
            }
        }
    }
    if let Ok(font) = std::env::var("CRYSIRROR_RPG2K_FONT_NAME") {
        config["font"] = json!(font);
    }
    let mut project = project(name, [320, 240], "rpg2k", config);
    project["clients"][0]["config"]["edition"] = json!(edition);
    // Saves are per installation.
    let mut scope = Sha256::new();
    scope.update(root.to_string().as_bytes());
    scope.update(edition.to_le_bytes());
    let scope = format!("{:x}", scope.finalize());
    project["clients"][0]["game"] = json!(format!("rpg2k-{}", &scope[..24]));
    project["clients"][0]["config"]["full_package"] = json!(full_package);
    Ok(Some(Plan { engine: if edition == 2003 { "RPG Maker 2003" } else { "RPG Maker 2000" }, project, profiles: Default::default(), mounts: Vec::new(), evidence: Vec::new() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn rpg2k_selects_edition_from_database() {
        for (ldb_id, edition) in [(0, 2000), (2003, 2003)] {
            let dir = tempfile::tempdir().unwrap();
            let mut db = crysirror_rpg2k::lcf::Database::default();
            db.system.ldb_id = ldb_id;
            fs::write(dir.path().join("RPG_RT.ldb"), db.save()).unwrap();
            fs::write(dir.path().join("RPG_RT.lmt"), crysirror_rpg2k::lcf::TreeMap::default().save(false)).unwrap();
            fs::write(dir.path().join("RPG_RT.ini"), "[RPG_RT]\r\nGameTitle=Fixture\r\nFullPackageFlag=1\r\n").unwrap();
            let plan = super::super::detect(dir.path()).unwrap();
            assert_eq!(plan.project["clients"][0]["adapter"], "rpg2k");
            assert_eq!(plan.project["clients"][0]["config"]["edition"], edition);
            assert_eq!(plan.project["canvas"][0], 320);
        }
    }
    #[test]
    fn rpg2k_rejects_non_lcf_database() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("RPG_RT.ldb"), b"\x0bNotDataBase").unwrap();
        fs::write(dir.path().join("RPG_RT.lmt"), b"").unwrap();
        let root = SourcePath::local(dir.path());
        assert!(detect(&root, &listing(&root).unwrap(), "fixture").is_err());
    }
}
