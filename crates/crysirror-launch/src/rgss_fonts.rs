// SPDX-License-Identifier: MPL-2.0
//! Installed desktop faces used by RGSS projects. Guest family names never
//! become host paths. Project fonts take precedence over installed faces.
use anyhow::{Result, ensure};
use crysirror_runtime::Runtime;
use std::{fs::File, io::Read, path::PathBuf};

pub(crate) fn load(rt: &mut Runtime) -> Result<()> {
    let (directory, windows) = if cfg!(target_os = "macos") {
        (PathBuf::from("/System/Library/Fonts/Supplemental"), false)
    } else if cfg!(target_os = "windows") {
        let Some(root) = std::env::var_os("WINDIR") else {
            return Ok(());
        };
        (PathBuf::from(root).join("Fonts"), true)
    } else {
        return Ok(());
    };
    for (family, files) in [
        ("Arial", ["arial", "arialbd", "ariali", "arialbi"]),
        ("Arial Black", ["ariblk", "", "", ""]),
        ("Verdana", ["verdana", "verdanab", "verdanai", "verdanaz"]),
        ("Tahoma", ["tahoma", "tahomabd", "", ""]),
        ("Courier New", ["cour", "courbd", "couri", "courbi"]),
    ] {
        if rt.host.text.static_font_alias(family).is_some() {
            continue;
        }
        for (style, filename) in ["", " Bold", " Italic", " Bold Italic"]
            .into_iter()
            .zip(files)
        {
            if filename.is_empty() {
                continue;
            }
            let name = format!("{family}{style}");
            let face = if windows { filename } else { &name };
            let path = directory.join(format!("{face}.ttf"));
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let mut bytes = Vec::new();
            file.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= 32 * 1024 * 1024,
                "installed font exceeds 32 MiB"
            );
            rt.host.text.add_font(&name, bytes.clone())?;
            rt.assets.text.add_font(&name, bytes)?;
        }
    }
    Ok(())
}

/// The 12-pixel message font of RPG Maker 2000/2003 is a desktop font the
/// owner supplies (`CRYSIRROR_RPG2K_FONT`, a TTF/OTF/TTC path); it is
/// registered as "RPG2000". Without it the adapter uses the host default.
pub(crate) fn load_rpg2k(rt: &mut Runtime) -> Result<()> {
    let Some(path) = std::env::var_os("CRYSIRROR_RPG2K_FONT") else { return Ok(()) };
    let mut bytes = Vec::new();
    File::open(PathBuf::from(&path))?.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 32 * 1024 * 1024, "font exceeds 32 MiB");
    rt.host.text.add_font("RPG2000", bytes.clone())?;
    rt.assets.text.add_font("RPG2000", bytes)?;
    Ok(())
}
