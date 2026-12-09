// SPDX-License-Identifier: MPL-2.0
//! Read-only fallback for an owner-installed, edition-specific Run Time Package.
use crate::source_path::{SourceFile, SourcePath};
use crysirror_core::{
    Error, Result,
    path::{Mount, VfsPath},
    service::AssetReader,
    state::ClientId,
    vfs::VfsProvider,
};
use std::{path::PathBuf, sync::Arc};

struct MaterialDirectory(PathBuf);
impl MaterialDirectory {
    fn path(&self, relative: &str) -> Result<PathBuf> {
        let name = VfsPath::new(Mount::Asset, relative)?;
        let target = self
            .0
            .join(name.relative())
            .canonicalize()
            .map_err(|_| Error::NotFound)?;
        if !target.starts_with(&self.0) {
            return Err(Error::Invalid("RTP path escaped root"));
        }
        Ok(target)
    }
}
impl VfsProvider for MaterialDirectory {
    fn kind(&self) -> &'static str {
        "rgss-rtp"
    }
    fn open(&self, p: &str) -> Result<Arc<dyn AssetReader>> {
        let path = self.path(p)?;
        if !path.is_file() {
            return Err(Error::NotFound);
        }
        Ok(SourceFile::open(SourcePath::local(path))
            .map_err(|e| Error::Io(e.to_string()))?
            .into_reader())
    }
    fn read(&self, p: &str) -> Result<Vec<u8>> {
        crysirror_resource::read_all(self.open(p)?.as_ref(), 64 << 20)
            .map_err(|e| Error::Io(e.to_string()))
    }
    fn exists(&self, p: &str) -> bool {
        self.path(p).is_ok_and(|p| p.exists())
    }
    fn list_dir(&self, p: &str) -> Result<Vec<String>> {
        let dir = if p.is_empty() {
            self.0.clone()
        } else {
            self.path(p)?
        };
        let mut names = Vec::new();
        for item in std::fs::read_dir(dir).map_err(|_| Error::NotFound)? {
            let name = item.map_err(|e| Error::Io(e.to_string()))?.file_name();
            if let Some(name) = name.to_str() {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }
}
struct SoundBank(PathBuf);
impl VfsProvider for SoundBank {
    fn kind(&self) -> &'static str {
        "midi-soundfont"
    }
    fn open(&self, p: &str) -> Result<Arc<dyn AssetReader>> {
        if p != "GeneralMidi.sf2" {
            return Err(Error::NotFound);
        }
        Ok(SourceFile::open(SourcePath::local(&self.0))
            .map_err(|e| Error::Io(e.to_string()))?
            .into_reader())
    }
    fn read(&self, p: &str) -> Result<Vec<u8>> {
        crysirror_resource::read_all(self.open(p)?.as_ref(), 64 << 20)
            .map_err(|e| Error::Io(e.to_string()))
    }
    fn exists(&self, p: &str) -> bool {
        p == "GeneralMidi.sf2"
    }
    fn list(&self) -> Result<Vec<String>> {
        Ok(vec!["GeneralMidi.sf2".to_owned()])
    }
}
pub fn mount(rt: &mut crysirror_runtime::Runtime) -> anyhow::Result<()> {
    if !rt.project.clients.iter().any(|c| c.adapter == "rgss") {
        return Ok(());
    }
    if let Some(bank) = std::env::var_os("CRYSIRROR_MIDI_SOUNDFONT") {
        let bank = Arc::new(SoundBank(PathBuf::from(bank).canonicalize()?));
        for i in 0..rt.project.clients.len() {
            if rt.project.clients[i].adapter == "rgss" {
                rt.mount_provider(ClientId(i as u32 + 1), "__midi", bank.clone())?;
            }
        }
    }
    let clients: Vec<_> = rt
        .project
        .clients
        .iter()
        .enumerate()
        .filter(|(_, c)| c.adapter == "rgss" && c.config["standard_rtp"].as_bool() == Some(true))
        .filter_map(|(i, c)| Some((ClientId(i as u32 + 1), c.config["version"].as_u64()?)))
        .collect();
    for (client, v) in clients {
        let Some(path) = std::env::var_os(format!("CRYSIRROR_RGSS{v}_RTP")) else {
            continue;
        };
        let root = PathBuf::from(path).canonicalize()?;
        for name in ["Graphics", "Audio", "Fonts"] {
            let dir = root.join(name);
            if dir.is_dir() {
                let dir = dir.canonicalize()?;
                anyhow::ensure!(
                    dir.starts_with(&root),
                    "RTP material directory outside configured root"
                );
                rt.mount_fallback_provider(client, name, Arc::new(MaterialDirectory(dir)))?;
            }
        }
    }
    Ok(())
}

/// RPG Maker 2000/2003 Run Time Package: a directory with the standard
/// material folders (`CRYSIRROR_RPG2K_RTP`, `CRYSIRROR_RPG2K3_RTP`), mounted
/// as a read-only fallback below the game folder. A full-package game skips it.
pub fn mount_rpg2k(rt: &mut crysirror_runtime::Runtime) -> anyhow::Result<()> {
    const FOLDERS: &[&str] = &["Backdrop", "Battle", "Battle2", "BattleCharSet", "BattleWeapon", "CharSet", "ChipSet", "FaceSet", "Frame", "GameOver", "Monster", "Movie", "Music", "Panorama", "Picture", "Sound", "System", "System2", "Title"];
    let clients: Vec<_> = rt
        .project
        .clients
        .iter()
        .enumerate()
        .filter(|(_, c)| c.adapter == "rpg2k" && c.config["full_package"].as_bool() != Some(true))
        .filter_map(|(i, c)| Some((ClientId(i as u32 + 1), c.config["edition"].as_u64()?)))
        .collect();
    for (client, edition) in clients {
        let var = if edition == 2003 { "CRYSIRROR_RPG2K3_RTP" } else { "CRYSIRROR_RPG2K_RTP" };
        let Some(path) = std::env::var_os(var) else { continue };
        let root = PathBuf::from(path).canonicalize()?;
        for entry in std::fs::read_dir(&root)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            let Some(folder) = FOLDERS.iter().find(|f| f.eq_ignore_ascii_case(&name)) else { continue };
            let dir = entry.path().canonicalize()?;
            anyhow::ensure!(dir.starts_with(&root), "RTP material directory outside configured root");
            if dir.is_dir() {
                rt.mount_fallback_provider(client, folder, Arc::new(MaterialDirectory(dir)))?;
            }
        }
    }
    if let Some(bank) = std::env::var_os("CRYSIRROR_MIDI_SOUNDFONT")
        && rt.project.clients.iter().any(|c| c.adapter == "rpg2k")
    {
        let bank = Arc::new(SoundBank(PathBuf::from(bank).canonicalize()?));
        for i in 0..rt.project.clients.len() {
            if rt.project.clients[i].adapter == "rpg2k" {
                rt.mount_provider(ClientId(i as u32 + 1), "__midi", bank.clone())?;
            }
        }
    }
    Ok(())
}
