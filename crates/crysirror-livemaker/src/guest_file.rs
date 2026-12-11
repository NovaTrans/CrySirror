//! Memory files live for this process. Save files use the game's writable
//! capability and cannot collide with the adapter's slots and status records.
use crysirror_core::path::{Mount, VfsPath};
pub(crate) enum File {
    Memory(String),
    Saved(String),
    TemporaryExport(String),
}
impl File {
    pub fn parse(path: &str) -> Option<Self> {
        let (scheme, name) = path.split_once(':')?;
        let normalized =
            VfsPath::new(Mount::Save, &name.replace('\\', "/").to_ascii_lowercase()).ok()?;
        let name = normalized.relative().to_owned();
        if scheme.eq_ignore_ascii_case("mem") {
            Some(Self::Memory(name))
        } else if scheme.eq_ignore_ascii_case("save") {
            Some(Self::Saved(format!("files/{name}")))
        } else {
            None
        }
    }
}

/// Physical screenshot files use the per-game writable root. Directory names
/// are not accepted by the native SaveScreen command.
pub(crate) fn export_name(path: &str) -> Option<String> {
    if path.contains(['/', '\\', ':']) || !path.to_ascii_lowercase().ends_with(".gal") {
        return None;
    }
    VfsPath::new(Mount::Save, path).ok()?;
    Some(format!("exports/{}", path.to_ascii_lowercase()))
}
