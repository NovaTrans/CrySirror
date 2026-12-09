// SPDX-License-Identifier: MPL-2.0
//! A private guest page gets an exclusive host mapping before being wired.
//! Independent mappings avoid unlocking a neighbour on hosts with 16 KiB pages.
use super::{NO_MEMORY, PAGE_SIZE, Result};
use memmap2::MmapMut;

pub(super) struct PinnedPage {
    // Field order releases the Windows guard before its mapping.
    #[cfg(windows)]
    _guard: region::LockGuard,
    pub(super) bytes: MmapMut,
    // Reserve the destination before locking so unlock cannot fail allocating.
    restore: Vec<u8>,
}

impl PinnedPage {
    pub(super) fn new(previous: Option<&[u8]>) -> Result<Self> {
        let size = PAGE_SIZE as usize;
        let mut restore = Vec::new();
        restore.try_reserve_exact(size).map_err(|_| NO_MEMORY)?;
        restore.resize(size, 0);
        let mut bytes = MmapMut::map_anon(size).map_err(|_| NO_MEMORY)?;
        #[cfg(windows)]
        let guard = region::lock(bytes.as_ptr(), size).map_err(|_| 1453u32)?;
        #[cfg(unix)]
        bytes.lock().map_err(|_| 1453u32)?;
        if let Some(old) = previous {
            bytes.copy_from_slice(old);
        }
        Ok(Self {
            #[cfg(windows)]
            _guard: guard,
            bytes,
            restore,
        })
    }

    pub(super) fn into_page(mut self) -> Vec<u8> {
        self.restore.copy_from_slice(&self.bytes);
        self.restore
    }
}
