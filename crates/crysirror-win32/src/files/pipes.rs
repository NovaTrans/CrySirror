// SPDX-License-Identifier: MPL-2.0
//! Anonymous pipes inside the guest process. A read from an empty pipe
//! whose write end is open would block the only guest thread forever, so it
//! is reported as a deadlock instead.
use std::collections::{BTreeMap, VecDeque};

pub const BASE: u32 = 0x4a00_0000;
pub const DEADLOCK: u32 = 0xc000_0194;
const CAPACITY: usize = 1 << 20;
type Result<T> = std::result::Result<T, u32>;

struct Pipe {
    data: VecDeque<u8>,
    reader: bool,
    writer: bool,
}

#[derive(Default)]
pub struct Pipes {
    next: u32,
    pipes: BTreeMap<u32, Pipe>,
    /// handle -> (pipe, is write end)
    ends: BTreeMap<u32, (u32, bool)>,
}

impl Pipes {
    pub fn handles(&self, h: u32) -> bool {
        self.ends.contains_key(&h)
    }

    pub fn create(&mut self) -> Result<(u32, u32)> {
        if self.pipes.len() >= 1024 {
            return Err(8);
        }
        self.next = self.next.checked_add(8).filter(|n| *n < 0x0100_0000).ok_or(8u32)?;
        let id = self.next;
        self.pipes.insert(id, Pipe { data: VecDeque::new(), reader: true, writer: true });
        let (r, w) = (BASE + id, BASE + id + 4);
        self.ends.insert(r, (id, false));
        self.ends.insert(w, (id, true));
        Ok((r, w))
    }

    pub fn close(&mut self, h: u32) -> Result<()> {
        let (id, write) = self.ends.remove(&h).ok_or(6u32)?;
        let pipe = self.pipes.get_mut(&id).expect("live pipe");
        if write {
            pipe.writer = false;
        } else {
            pipe.reader = false;
        }
        if !pipe.reader && !pipe.writer {
            self.pipes.remove(&id);
        }
        Ok(())
    }

    pub fn duplicate(&mut self, h: u32) -> Result<u32> {
        // Each end keeps one handle in this profile.
        self.ends.get(&h).ok_or(6u32)?;
        Err(50)
    }

    pub fn read(&mut self, h: u32, n: usize) -> Result<Vec<u8>> {
        let (id, write) = *self.ends.get(&h).ok_or(6u32)?;
        if write {
            return Err(5);
        }
        let pipe = self.pipes.get_mut(&id).expect("live pipe");
        if pipe.data.is_empty() {
            return Err(if pipe.writer { DEADLOCK } else { 109 });
        }
        let n = n.min(pipe.data.len());
        Ok(pipe.data.drain(..n).collect())
    }

    pub fn write(&mut self, h: u32, bytes: &[u8]) -> Result<u32> {
        let (id, write) = *self.ends.get(&h).ok_or(6u32)?;
        if !write {
            return Err(5);
        }
        let pipe = self.pipes.get_mut(&id).expect("live pipe");
        if !pipe.reader {
            return Err(232);
        }
        if pipe.data.len() + bytes.len() > CAPACITY {
            return Err(DEADLOCK);
        }
        pipe.data.extend(bytes);
        Ok(bytes.len() as u32)
    }

    /// PeekNamedPipe: up to `n` bytes without consuming, and the total.
    pub fn peek(&self, h: u32, n: usize) -> Result<(Vec<u8>, u32)> {
        let (id, _) = *self.ends.get(&h).ok_or(6u32)?;
        let pipe = &self.pipes[&id];
        if pipe.data.is_empty() && !pipe.writer {
            return Err(109);
        }
        Ok((pipe.data.iter().take(n).copied().collect(), pipe.data.len() as u32))
    }
}

/// File-mapping (section) objects. Views are outside this profile's
/// upstream export set; the object carries its size, protection and name.
#[derive(Default)]
pub struct Mappings {
    next: u32,
    objects: BTreeMap<u32, (u64, u32, Vec<u16>)>,
}
pub const MAPPING_BASE: u32 = 0x4b00_0000;
impl Mappings {
    pub fn handles(&self, h: u32) -> bool {
        self.objects.contains_key(&h)
    }
    /// Returns the handle and whether a named mapping already existed.
    pub fn create(&mut self, file_size: Option<u64>, size: u64, protect: u32, name: &[u16]) -> Result<(u32, bool)> {
        let base = protect & 0xff;
        if !matches!(base, 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80) {
            return Err(87);
        }
        if !name.is_empty()
            && let Some((&h, _)) = self.objects.iter().find(|(_, o)| o.2 == name)
        {
            return Ok((h, true));
        }
        let size = match (file_size, size) {
            (None, 0) => return Err(87),
            (Some(0), 0) => return Err(1006),
            (Some(f), 0) => f,
            (Some(f), s) if s > f && base == 0x02 => return Err(8),
            (_, s) => s,
        };
        if self.objects.len() >= 1024 {
            return Err(8);
        }
        self.next = self.next.checked_add(4).filter(|n| *n < 0x0100_0000).ok_or(8u32)?;
        let h = MAPPING_BASE + self.next;
        self.objects.insert(h, (size, protect, name.to_vec()));
        Ok((h, false))
    }
    pub fn close(&mut self, h: u32) -> Result<()> {
        self.objects.remove(&h).map(|_| ()).ok_or(6)
    }
}
