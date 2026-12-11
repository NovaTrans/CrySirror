// SPDX-License-Identifier: MPL-2.0
//! Game-relative file access for the commands that read and write files
//! (122 file read/write/list/Base64, hidden file codes).
//!
//! Paths are relative to the game folder (`Data/test.txt`). The game
//! folder is read-only here: writes go to a user overlay in the save mount
//! (`files/<path>`), and reads see that overlay before the game files.
//! Names that `Game.exe` refuses to write (manual `04ev_string`: `//`,
//! `\\`, `..`, `./`, `.\`, `%`, `:`, `*`, `?`, `"`, `<`, `>`, `|`) are
//! refused here too.

use crate::gfx::Assets;
use crysirror_core::path::{Mount, VfsPath};

const OVERLAY: &str = "files";
const MAX_FILE: u64 = 256 << 20;

/// A normalised game-relative path (forward slashes, no empty parts), or
/// `None` for paths that leave the game folder.
pub fn normalise(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.iter().any(|p| *p == "..") {
        return None;
    }
    Some(parts.join("/"))
}

/// Whether `Game.exe` accepts `path` as a write target.
pub fn writable_name(path: &str) -> bool {
    const BAD: [&str; 13] = ["//", "\\\\", "..", "./", ".\\", "%", ":", "*", "?", "\"", "<", ">", "|"];
    !path.is_empty() && !BAD.iter().any(|b| path.contains(b))
}

fn overlay(path: &str) -> Option<VfsPath> {
    VfsPath::new(Mount::Save, &format!("{OVERLAY}/{}", path.to_lowercase())).ok()
}

impl Assets {
    /// Reads a game-relative file, the user overlay first.
    pub fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let path = normalise(path)?;
        if let Some(p) = overlay(&path)
            && let Ok(r) = self.storage.open_read(&p)
            && let Ok(b) = crysirror_resource::io::read_all(r.as_ref(), MAX_FILE)
        {
            return Some(b);
        }
        self.read(&path).ok()
    }

    /// Writes a game-relative file into the user overlay.
    pub fn write_file(&self, path: &str, data: &[u8]) -> anyhow::Result<()> {
        anyhow::ensure!(writable_name(path), "WOLF refuses the file name {path:?}");
        let norm = normalise(path).ok_or_else(|| anyhow::anyhow!("invalid path {path:?}"))?;
        let target = overlay(&norm).ok_or_else(|| anyhow::anyhow!("invalid path {path:?}"))?;
        // Parent directories of the overlay.
        let mut dir = String::from(OVERLAY);
        let lower = norm.to_lowercase();
        let parts: Vec<&str> = lower.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            dir.push('/');
            dir.push_str(part);
            if let Ok(p) = VfsPath::new(Mount::Save, &dir)
                && self.storage.list(Mount::Save, &dir).is_err()
            {
                let _ = self.storage.create_directory(&p);
            }
        }
        self.storage.write_atomic(&target, data)?;
        Ok(())
    }

    /// Whether a file or folder exists (overlay or game).
    pub fn file_exists(&self, path: &str) -> bool {
        let Some(norm) = normalise(path) else { return false };
        overlay(&norm).is_some_and(|p| self.storage.exists(&p)) || self.find(&norm).is_some() || self.dir_exists(&norm)
    }

    pub fn dir_exists(&self, path: &str) -> bool {
        let Some(norm) = normalise(path) else { return false };
        self.listing_of(&norm).is_some()
            || self.storage.list(Mount::Save, &format!("{OVERLAY}/{}", norm.to_lowercase())).is_ok()
    }

    /// Names in a folder (files and folders, game and overlay), sorted
    /// without duplicates; `None` for a missing folder.
    pub fn list_dir(&self, path: &str) -> Option<Vec<String>> {
        let norm = normalise(path)?;
        let mut names: Vec<String> = self.listing_of(&norm).unwrap_or_default();
        let mut found = !names.is_empty() || self.listing_of(&norm).is_some();
        if let Ok(extra) = self.storage.list(Mount::Save, &format!("{OVERLAY}/{}", norm.to_lowercase())) {
            found = true;
            for n in extra {
                let file = n.rsplit('/').next().unwrap_or(&n).to_owned();
                if !names.iter().any(|m| m.eq_ignore_ascii_case(&file)) {
                    names.push(file);
                }
            }
        }
        names.sort();
        found.then_some(names)
    }

    fn listing_of(&self, norm: &str) -> Option<Vec<String>> {
        let dir = self.find(norm)?;
        let names = self.storage.list(Mount::Asset, dir.relative()).ok()?;
        Some(names.into_iter().map(|n| n.rsplit('/').next().unwrap_or(&n).to_owned()).collect())
    }
}

/// Decodes file text as `Game.exe` does for "file read": a UTF-8 BOM or
/// valid UTF-8 is UTF-8, otherwise Shift_JIS (the automatic mode; the
/// explicit modes force one decoding). CR LF becomes LF.
pub fn decode_text(bytes: &[u8], mode: u8) -> String {
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = match mode {
        1 => encoding_rs::SHIFT_JIS.decode(body).0.into_owned(),
        0 => String::from_utf8_lossy(body).into_owned(),
        _ => match std::str::from_utf8(body) {
            Ok(s) => s.to_owned(),
            Err(_) => encoding_rs::SHIFT_JIS.decode(body).0.into_owned(),
        },
    };
    text.replace("\r\n", "\n")
}

/// Encodes text for "write to file" (UTF-8 with or without a BOM, CR LF
/// line ends as Windows files).
pub fn encode_text(text: &str, bom: bool) -> Vec<u8> {
    let mut out = if bom { b"\xEF\xBB\xBF".to_vec() } else { Vec::new() };
    out.extend_from_slice(text.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_manual() {
        assert_eq!(normalise("Data\\a\\b.txt").as_deref(), Some("Data/a/b.txt"));
        assert_eq!(normalise("Data/../x"), None);
        assert!(writable_name("Data/save.txt"));
        assert!(!writable_name("Data/../x"));
        assert!(!writable_name("C:/x"));
        assert!(!writable_name("Data/a?.txt"));
    }

    #[test]
    fn text_decodes_automatically() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFa\r\nb", 2), "a\nb");
        assert_eq!(decode_text(b"\x82\xa0", 2), "あ");
        assert_eq!(encode_text("a\nb", false), b"a\r\nb");
    }
}
