// SPDX-License-Identifier: MPL-2.0
//! Local and global memory share the process heap. A movable handle addresses
//! a guest DWORD containing the current data pointer. Moving the data preserves
//! the handle and updates the pointer returned by GlobalHandle.
use crate::{heap::Heap, virtual_memory::AddressSpace};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, u32>;
const MOVE: u32 = 2;
const MODIFY: u32 = 0x80;
const DISCARDABLE: u32 = 0x100;
const DISCARD_MASK: u32 = 0xf00;
const DISCARDED: u32 = 0x4000;
const DDE: u32 = 0x2000;
const INVALID: u32 = 6;

#[derive(Clone, Copy)]
struct Movable {
    ptr: u32,
    flags: u32,
    locks: u8,
}

#[derive(Default)]
pub struct GlobalMemory {
    movable: BTreeMap<u32, Movable>,
    owners: BTreeMap<u32, u32>,
}

fn heap_flags(flags: u32) -> u32 {
    if flags & 0x40 != 0 { 8 } else { 0 }
}
impl GlobalMemory {
    fn wrap(
        &mut self,
        heap: &mut Heap,
        mem: &mut AddressSpace,
        ptr: u32,
        flags: u32,
    ) -> Result<u32> {
        let cell = heap.alloc(mem, 0, 8)?;
        let h = cell + 4;
        // Keep the handle page resident even when the initial data is discarded.
        let mut record = [0u8; 8];
        record[..4].copy_from_slice(&MOVE.to_le_bytes());
        record[4..].copy_from_slice(&ptr.to_le_bytes());
        if let Err(e) = mem.write(cell, &record) {
            heap.free(cell)?;
            return Err(e);
        }
        let flags = (flags & DDE)
            | if flags & DISCARD_MASK != 0 {
                DISCARDABLE
            } else {
                0
            };
        self.movable.insert(
            h,
            Movable {
                ptr,
                flags,
                locks: 0,
            },
        );
        if ptr != 0 {
            self.owners.insert(ptr, h);
        }
        Ok(h)
    }
    pub fn alloc(
        &mut self,
        heap: &mut Heap,
        mem: &mut AddressSpace,
        flags: u32,
        size: u32,
        global: bool,
    ) -> Result<u32> {
        if flags & MOVE == 0 {
            return heap.alloc(
                mem,
                heap_flags(flags),
                if global { size.max(1) } else { size },
            );
        }
        let ptr = if size == 0 {
            0
        } else {
            heap.alloc(mem, heap_flags(flags), size)?
        };
        let result = self.wrap(heap, mem, ptr, if global { flags } else { flags & !DDE });
        if result.is_err() {
            heap.free(ptr)?;
        }
        result
    }
    pub fn free(&mut self, heap: &mut Heap, h: u32) -> Result<()> {
        if let Some(m) = self.movable.get(&h).copied() {
            heap.free(m.ptr).map_err(|_| INVALID)?;
            self.owners.remove(&m.ptr);
            heap.free(h - 4).map_err(|_| INVALID)?;
            self.movable.remove(&h);
            Ok(())
        } else if self.owners.contains_key(&h) {
            Err(INVALID)
        } else {
            heap.free(h).map_err(|_| INVALID)
        }
    }
    pub fn handle(&self, heap: &Heap, ptr: u32) -> Result<u32> {
        if ptr == 0 {
            return Err(87);
        }
        heap.size(ptr).map_err(|_| INVALID)?;
        Ok(self.owners.get(&ptr).copied().unwrap_or(ptr))
    }
    pub fn size(&self, heap: &Heap, h: u32) -> Result<u32> {
        let ptr = self.movable.get(&h).map_or(h, |m| m.ptr);
        if ptr == 0 && h != 0 {
            return Ok(0);
        }
        heap.size(ptr).map_err(|_| INVALID)
    }
    pub fn flags(&self, heap: &Heap, h: u32) -> Result<u32> {
        if let Some(m) = self.movable.get(&h) {
            return Ok(m.flags | u32::from(m.locks) | if m.ptr == 0 { DISCARDED } else { 0 });
        }
        heap.size(h).map(|_| 0).map_err(|_| INVALID)
    }
    pub fn lock(&mut self, heap: &Heap, h: u32) -> Result<u32> {
        if let Some(m) = self.movable.get_mut(&h) {
            if m.ptr == 0 {
                return Err(157);
            }
            m.locks = m.locks.saturating_add(1);
            return Ok(m.ptr);
        }
        if h == 0 {
            return Ok(0);
        }
        heap.size(h).map(|_| h).map_err(|_| INVALID)
    }
    pub fn unlock(&mut self, heap: &Heap, h: u32) -> Result<u32> {
        if let Some(m) = self.movable.get_mut(&h) {
            if m.locks == 0 {
                return Err(158);
            }
            m.locks -= 1;
            return Ok(u32::from(m.locks != 0));
        }
        heap.size(h).map(|_| 1).map_err(|_| INVALID)
    }
    pub fn owner_flags(&self, ptr: u32) -> Option<(u32, bool)> {
        let h = *self.owners.get(&ptr)?;
        Some((h, self.movable.get(&h)?.flags & DDE != 0))
    }
    pub fn realloc(
        &mut self,
        heap: &mut Heap,
        mem: &mut AddressSpace,
        h: u32,
        n: u32,
        flags: u32,
    ) -> Result<u32> {
        let Some(m) = self.movable.get(&h).copied() else {
            heap.size(h).map_err(|_| INVALID)?;
            if self.owners.contains_key(&h) {
                return Err(INVALID);
            }
            if flags & MODIFY != 0 {
                return if flags & MOVE != 0 {
                    self.wrap(heap, mem, h, flags & !DDE)
                } else {
                    Ok(h)
                };
            }
            if flags & DISCARD_MASK != 0 {
                return Err(87);
            }
            let allocation_flags = heap_flags(flags) | if flags & MOVE == 0 { 16 } else { 0 };
            return heap.realloc(mem, allocation_flags, h, n);
        };
        if flags & MODIFY != 0 {
            if flags & DISCARD_MASK != 0 {
                self.movable.get_mut(&h).unwrap().flags |= DISCARDABLE;
            }
            return Ok(h);
        }
        if m.locks != 0 && (n == 0 || flags & DISCARD_MASK != 0) {
            return Ok(0);
        }
        if flags & DISCARD_MASK != 0 || n == 0 && flags & MOVE == 0 {
            return Err(87);
        }
        // Materialize and check the handle cell before changing ownership.
        mem.write(h, &m.ptr.to_le_bytes())?;
        let ptr = if n == 0 {
            heap.free(m.ptr)?;
            0
        } else if m.ptr == 0 {
            heap.alloc(mem, heap_flags(flags), n)?
        } else {
            heap.realloc(
                mem,
                heap_flags(flags)
                    | if m.locks != 0 && flags & MOVE == 0 {
                        16
                    } else {
                        0
                    },
                m.ptr,
                n,
            )?
        };
        mem.write(h, &ptr.to_le_bytes())?;
        self.owners.remove(&m.ptr);
        if ptr != 0 {
            self.owners.insert(ptr, h);
        }
        self.movable.get_mut(&h).unwrap().ptr = ptr;
        Ok(h)
    }
}
