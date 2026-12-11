// SPDX-License-Identifier: MPL-2.0
//! WOLF RPG Editor: `Data/BasicData/Game.dat` below the game folder.
//! Packed `.wolf` archives are not yet supported and fail by name.
use super::*;
use crate::source_path::SourceFile;
use sha2::{Digest, Sha256};
use std::io::Read;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(data) = find(names, "Data") else {
        if find(names, "Data.wolf").is_some() {
            bail!("WOLF RPG Editor game with packed Data.wolf archives: not supported yet");
        }
        return Ok(None);
    };
    let root = dir.canonicalize()?;
    let data_dir = dir.join(data);
    let inner = listing(&data_dir).unwrap_or_default();
    let Some(basic) = find(&inner, "BasicData") else {
        if inner.iter().any(|n| n.to_ascii_lowercase().ends_with(".wolf")) {
            bail!("WOLF RPG Editor game with packed .wolf archives: not supported yet");
        }
        return Ok(None);
    };
    let basic_dir = data_dir.join(basic);
    let files = listing(&basic_dir).unwrap_or_default();
    let Some(game_dat) = find(&files, "Game.dat") else { return Ok(None) };
    if find(&files, "CommonEvent.dat").is_none() {
        return Ok(None);
    }
    let path = basic_dir.join(game_dat).canonicalize()?;
    ensure!(path.starts_with(&root), "WOLF Game.dat outside installation");
    let mut bytes = Vec::new();
    SourceFile::open(path)?.take(16 << 20).read_to_end(&mut bytes)?;
    let game = crysirror_wolf::data::game_dat::GameDat::parse(&bytes).context("WOLF Game.dat")?;
    let tile = u32::from(game.settings.first().copied().unwrap_or(16));
    let canvas = match (game.words.get(16), game.words.get(17)) {
        (Some(&w), Some(&h)) if w >= 160 && h >= 120 => [u32::from(w), u32::from(h)],
        _ if tile >= 32 => [640, 480],
        _ => [320, 240],
    };
    let mut project = project(name, canvas, "wolf", json!({}));
    let mut scope = Sha256::new();
    scope.update(root.to_string().as_bytes());
    let scope = format!("{:x}", scope.finalize());
    project["clients"][0]["game"] = json!(format!("wolf-{}", &scope[..24]));
    Ok(Some(Plan { engine: "WOLF RPG Editor", project, profiles: Default::default(), mounts: Vec::new(), evidence: Vec::new() }))
}
