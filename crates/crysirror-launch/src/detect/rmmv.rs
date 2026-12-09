// SPDX-License-Identifier: MPL-2.0
//! RPG Maker MV and MZ: `index.html` with `js/rpg_core.js` (MV) or
//! `js/rmmz_core.js` (MZ), in the game folder or its `www` folder.
use super::*;
use crate::source_path::SourceFile;
use sha2::{Digest, Sha256};
use std::io::Read;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let root = dir.canonicalize()?;
    let www = find(names, "www").filter(|w| root.join(w).is_dir()).cloned();
    let (prefix, local) = match &www {
        Some(w) if listing(&root.join(w))?.iter().any(|n| n.eq_ignore_ascii_case("index.html")) => (format!("{w}/"), listing(&root.join(w))?),
        _ => (String::new(), names.to_vec()),
    };
    if find(&local, "index.html").is_none() {
        return Ok(None);
    }
    let Some(js) = find(&local, "js") else { return Ok(None) };
    let js_names = listing(&root.join(format!("{prefix}{js}")))?;
    let profile = if find(&js_names, "rmmz_core.js").is_some() {
        "mz"
    } else if find(&js_names, "rpg_core.js").is_some() {
        "mv"
    } else {
        return Ok(None);
    };
    let checked = |relative: &str| -> Result<SourcePath> {
        let p = root.join(relative).canonicalize()?;
        ensure!(p.starts_with(&root), "RPG Maker MV/MZ resource outside installation");
        Ok(p)
    };
    let (mut width, mut height) = (816u32, 624u32);
    if let Some(data) = find(&local, "data")
        && let Ok(p) = checked(&format!("{prefix}{data}/System.json"))
    {
        let mut b = Vec::new();
        SourceFile::open(p)?.take(8 << 20).read_to_end(&mut b)?;
        if let Ok(v) = serde_json::from_slice::<Value>(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)) {
            if let (Some(w), Some(h)) = (v["advanced"]["screenWidth"].as_u64(), v["advanced"]["screenHeight"].as_u64()) {
                (width, height) = (w.clamp(1, 4096) as u32, h.clamp(1, 4096) as u32);
            }
        }
    }
    let root_rel = prefix.trim_end_matches('/').to_owned();
    let mut project = project(name, [width, height], "rmmv", json!({"profile": profile, "root": root_rel, "width": width, "height": height}));
    if let Some(fonts_dir) = find(&local, "fonts") {
        let dir_path = checked(&format!("{prefix}{fonts_dir}"))?;
        if dir_path.is_dir() {
            let mut fonts = serde_json::Map::new();
            for f in listing(&dir_path)? {
                let Some((stem, ext)) = f.rsplit_once('.') else { continue };
                if ["ttf", "otf", "ttc", "woff", "woff2"].iter().any(|e| ext.eq_ignore_ascii_case(e)) && fonts.len() < 40 {
                    let rel = format!("{prefix}{fonts_dir}/{f}");
                    checked(&rel)?;
                    fonts.insert(stem.to_owned(), json!(rel));
                }
            }
            project["fonts"] = json!(fonts);
        }
    }
    let mut scope = Sha256::new();
    scope.update(root.to_string().as_bytes());
    scope.update(profile.as_bytes());
    let scope = format!("{:x}", scope.finalize());
    project["clients"][0]["game"] = json!(format!("rmmv-{}", &scope[..24]));
    Ok(Some(Plan { engine: if profile == "mz" { "RPG Maker MZ" } else { "RPG Maker MV" }, project, profiles: Default::default(), mounts: Vec::new(), evidence: Vec::new() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn rmmv_detects_mv_in_www_and_mz_with_screen_size() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("www/js")).unwrap();
        fs::write(dir.path().join("www/index.html"), "<script src=\"js/main.js\"></script>").unwrap();
        fs::write(dir.path().join("www/js/rpg_core.js"), "").unwrap();
        let plan = super::super::detect(dir.path()).unwrap();
        assert_eq!(plan.project["clients"][0]["config"]["profile"], "mv");
        assert_eq!(plan.project["clients"][0]["config"]["root"], "www");
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("js")).unwrap();
        fs::create_dir_all(dir.path().join("data")).unwrap();
        fs::write(dir.path().join("index.html"), "").unwrap();
        fs::write(dir.path().join("js/rmmz_core.js"), "").unwrap();
        fs::write(dir.path().join("data/System.json"), r#"{"advanced":{"screenWidth":1280,"screenHeight":720}}"#).unwrap();
        let plan = super::super::detect(dir.path()).unwrap();
        assert_eq!(plan.project["clients"][0]["config"]["profile"], "mz");
        assert_eq!(plan.project["canvas"][0], 1280);
    }
}
