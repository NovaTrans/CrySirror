// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::source_path::SourceFile;
use crysirror_core::path::{Mount, VfsPath};
use sha2::{Digest, Sha256};
use std::io::Read;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(ini) = find(names, "Game.ini") else {
        return Ok(None);
    };
    let root = dir.canonicalize()?;
    let checked = |relative: &str| -> Result<SourcePath> {
        let path = dir.join(relative).canonicalize()?;
        ensure!(
            path.starts_with(&root),
            "RGSS resource outside installation"
        );
        Ok(path)
    };
    let mut bytes = Vec::new();
    SourceFile::open(checked(ini)?)?
        .take(65537)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Ok(None);
    }
    let text = if bytes.starts_with(&[0xff, 0xfe]) {
        String::from_utf16(
            &bytes[2..]
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )?
    } else if let Ok(text) = std::str::from_utf8(&bytes) {
        text.trim_start_matches('\u{feff}').to_owned()
    } else {
        encoding_rs::SHIFT_JIS
            .decode_without_bom_handling(&bytes)
            .0
            .into_owned()
    };
    let mut game = false;
    let mut scripts = None;
    let mut library = None;
    let mut packages = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            game = line.eq_ignore_ascii_case("[Game]");
        } else if game && let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"').replace('\\', "/");
            if key.trim().eq_ignore_ascii_case("Scripts") {
                scripts = Some(value);
            } else if ["rtp", "rtp1", "rtp2", "rtp3"]
                .iter()
                .any(|k| key.trim().eq_ignore_ascii_case(k))
            {
                packages.push(value);
            } else if key.trim().eq_ignore_ascii_case("Library") {
                library = Some(value);
            }
        }
    }
    let Some(scripts) = scripts else {
        return Ok(None);
    };
    let extension = scripts
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let (version, engine, archive_ext, archive_format, canvas) = match extension.as_str() {
        "rxdata" => (1, "RPG Maker XP", "rgssad", "rpgmaker/rgssad", [640, 480]),
        "rvdata" => (2, "RPG Maker VX", "rgss2a", "rpgmaker/rgssad", [544, 416]),
        "rvdata2" => (
            3,
            "RPG Maker VX Ace",
            "rgss3a",
            "rpgmaker/rgss3a",
            [544, 416],
        ),
        _ => return Ok(None),
    };
    if let Some(library) = library {
        let dll = library
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some(v) = dll
            .strip_prefix("rgss")
            .and_then(|s| s.as_bytes().first())
            .filter(|v| matches!(v, b'1' | b'2' | b'3'))
        {
            ensure!(
                version == v - b'0',
                "RGSS library and script version disagree"
            );
        }
    }
    let path = VfsPath::new(Mount::Asset, &scripts)?;
    let mut mounts = Vec::new();
    let mut archive = false;
    if let Some(pack) = find(names, &format!("Game.{archive_ext}")) {
        let mut signature = [0; 8];
        SourceFile::open(checked(pack)?)?.read_exact(&mut signature)?;
        ensure!(
            signature.starts_with(b"RGSSAD\0") && signature[7] == if version == 3 { 3 } else { 1 },
            "invalid RGSS archive signature"
        );
        mounts.push(ArchiveMount {
            fallback: false,
            source: pack.clone(),
            target: "rgss-archive".into(),
            options: json!({"format":archive_format}),
        });
        archive = true;
    }
    if !archive {
        let mut signature = [0; 2];
        SourceFile::open(checked(path.relative())?)?.read_exact(&mut signature)?;
        ensure!(signature == [4, 8], "invalid RGSS script Marshal version");
    }
    let standard_rtp = packages
        .iter()
        .any(|p| p.eq_ignore_ascii_case(["Standard", "RPGVX", "RPGVXAce"][(version - 1) as usize]));
    let mut project = project(
        name,
        canvas,
        "rgss",
        json!({"version":version,"scripts":path.relative(),"archive":archive,"standard_rtp": standard_rtp}),
    );
    if let Some(folder) = find(names, "Fonts") {
        let directory = checked(folder)?;
        if directory.is_dir() {
            let mut fonts = serde_json::Map::new();
            for filename in listing(&directory)? {
                let Some((stem, ext)) = filename.rsplit_once('.') else { continue };
                if ["otf", "ttf", "ttc"].iter().any(|v| ext.eq_ignore_ascii_case(v)) {
                    let path = format!("{folder}/{filename}");
                    VfsPath::new(Mount::Asset, &path)?;
                    checked(&path)?;
                    ensure!(fonts.len()<40, "RGSS project font count exceeds host catalog");
                    fonts.insert(stem.to_owned(),json!(path));
                }
            }
            project["fonts"] = json!(fonts);
        }
    }
    // Original slots are per installation. Do not collide on Save01 in the default player data root.
    let mut scope = Sha256::new();
    scope.update(root.to_string().as_bytes());
    scope.update([0, version]);
    let scope = format!("{:x}", scope.finalize());
    project["clients"][0]["game"] = json!(format!("rgss-{}", &scope[..24]));
    Ok(Some(Plan {
        engine,
        project,
        profiles: Default::default(),
        mounts,
        evidence: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn rgss_selects_profile_from_ini_and_validated_data() {
        for (ext, v) in [("rxdata", 1), ("rvdata", 2), ("rvdata2", 3)] {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir(dir.path().join("Data")).unwrap();
            fs::write(
                dir.path().join("Game.ini"),
                format!("[Game]\nLibrary=System\\RGSS{v}01.dll\nScripts=Data\\Boot.{ext}"),
            )
            .unwrap();
            fs::write(dir.path().join(format!("Data/Boot.{ext}")), [4, 8, b'[', 0]).unwrap();
            let plan = super::super::detect(dir.path()).unwrap();
            assert_eq!(plan.project["clients"][0]["config"]["version"], v);
            assert_eq!(plan.project["canvas"][0], if v == 1 { 640 } else { 544 });
        }
    }
    #[test]
    fn rgss_rejects_cross_generation_and_parent_paths() {
        for scripts in ["Data/Boot.rxdata", "../Boot.rvdata2"] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(
                dir.path().join("Game.ini"),
                format!("[Game]\nLibrary=RGSS301.dll\nScripts={scripts}"),
            )
            .unwrap();
            let root = SourcePath::local(dir.path());
            assert!(detect(&root, &listing(&root).unwrap(), "fixture").is_err());
        }
    }
    #[test]
    fn rgss_ignores_unrelated_ini() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("Game.ini"),
            "[Other]\nScripts=Data/Scripts.rvdata",
        )
        .unwrap();
        let root = SourcePath::local(dir.path());
        assert!(
            detect(&root, &listing(&root).unwrap(), "fixture")
                .unwrap()
                .is_none()
        );
    }
}
