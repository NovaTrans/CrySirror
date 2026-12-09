//! The mounted `pf8` pack as one client's asset provider.
//!
//! The native layer tree draws pack entries in place: `lyc` (handler RVA
//! 0x166f90) hands the name to the image manager, which reads the entry from
//! the mounted pack and keeps it until the node is erased. Publishing each
//! frame's bytes through `upload_encoded_image` instead copies every transient
//! tachie frame (GPU texture, resident lease and encoded bytes) and the device
//! run exhausted the bounded image store. Mounting the pack once and letting
//! the sprite reference the entry keeps the shared renderer and the shared
//! image metadata answering for pack paths, exactly like loose files.
use crate::pfs::{BASE_VOLUME, Pack};
use crysirror_core::Error;
use crysirror_core::Result;
use crysirror_core::vfs::VfsProvider;
use crysirror_resource::Archive;
use std::sync::Arc;

/// A `pf8` pack published in one client's asset namespace.
///
/// Lookups are the pack's own directory: `Pack::resolve` is the single
/// path→id index, so the provider keeps no second copy of the name table.
pub struct PackProvider {
    pack: Arc<Pack>,
}

impl PackProvider {
    pub fn new(pack: Arc<Pack>) -> Self {
        Self { pack }
    }
}

impl VfsProvider for PackProvider {
    fn kind(&self) -> &'static str {
        "artemis-pf8"
    }
    /// Every volume is one logical input of this pack; the reader opened
    /// `root.pfs` and its numbered volumes together.
    fn container_source(&self) -> Option<&str> {
        Some(BASE_VOLUME)
    }
    fn read(&self, relative: &str) -> Result<Vec<u8>> {
        if self.pack.resolve(relative).is_none() {
            return Err(Error::NotFound);
        }
        self.pack
            .open(relative)
            .map_err(|error| Error::Io(format!("{error:#}")))
    }
    fn exists(&self, relative: &str) -> bool {
        self.pack.resolve(relative).is_some()
    }
    fn list(&self) -> Result<Vec<String>> {
        Ok(self
            .pack
            .entries()
            .iter()
            .map(|entry| entry.path.clone())
            .collect())
    }
}
