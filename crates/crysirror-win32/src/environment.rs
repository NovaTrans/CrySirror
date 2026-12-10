// SPDX-License-Identifier: MPL-2.0
//! Process-owned NT environment entries and independent, caller-freed snapshots.
use crate::{
    heap::Heap,
    nls::{cp932, ordinal_upper},
    virtual_memory::AddressSpace,
};
use std::collections::BTreeMap;

pub const NOT_FOUND: u32 = 203;
pub const MAX_UNITS: usize = 32767;

pub struct Variable<T> {
    name: Vec<u16>,
    pub value: Vec<u16>,
    /// Optional caller state, replaced together with the native value.
    pub source: T,
}

pub struct Environment<T> {
    entries: BTreeMap<Vec<u16>, Variable<T>>,
    snapshots: BTreeMap<u32, bool>,
}
impl<T> Default for Environment<T> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            snapshots: BTreeMap::new(),
        }
    }
}
fn folded(name: &[u16]) -> Vec<u16> {
    name.iter().copied().map(ordinal_upper).collect()
}

impl<T> Environment<T> {
    pub fn get(&self, name: &[u16]) -> Result<&Variable<T>, u32> {
        self.entries.get(&folded(name)).ok_or(NOT_FOUND)
    }
    pub fn set(&mut self, name: Vec<u16>, value: Option<(Vec<u16>, T)>) -> Result<(), u32> {
        // NT uses names starting with '=' for per-drive current directories.
        if name.is_empty()
            || name.len() > MAX_UNITS
            || name.contains(&0)
            || name[1..].contains(&(b'=' as u16))
        {
            return Err(87);
        }
        let key = folded(&name);
        if let Some((value, source)) = value {
            if value.len() >= MAX_UNITS {
                return Err(206);
            }
            if value.contains(&0) {
                return Err(87);
            }
            self.entries.insert(
                key,
                Variable {
                    name,
                    value,
                    source,
                },
            );
        } else {
            self.entries.remove(&key);
        }
        Ok(())
    }

    /// Entries are ordered by their case-insensitive UTF-16 names. A snapshot
    /// remains readable across subsequent variable changes and other snapshots.
    pub fn snapshot(
        &mut self,
        heap: &mut Heap,
        mem: &mut AddressSpace,
        wide: bool,
    ) -> Result<u32, u32> {
        let mut bytes = Vec::new();
        for entry in self.entries.values() {
            let words = entry.name.len() + entry.value.len() + 2;
            bytes.try_reserve(words * 2).map_err(|_| 8u32)?;
            if wide {
                bytes.extend(entry.name.iter().copied().flat_map(u16::to_le_bytes));
                bytes.extend_from_slice(&(b'=' as u16).to_le_bytes());
                bytes.extend(entry.value.iter().copied().flat_map(u16::to_le_bytes));
                bytes.extend_from_slice(&[0, 0]);
            } else {
                bytes.extend_from_slice(&cp932::encode(&entry.name));
                bytes.push(b'=');
                bytes.extend_from_slice(&cp932::encode(&entry.value));
                bytes.push(0);
            }
        }
        let terminators = if bytes.is_empty() { 2 } else { 1 };
        let end = bytes
            .len()
            .checked_add(terminators * if wide { 2 } else { 1 })
            .ok_or(8u32)?;
        let n = u32::try_from(end).map_err(|_| 8u32)?;
        bytes.try_reserve(end - bytes.len()).map_err(|_| 8u32)?;
        bytes.resize(end, 0);
        let ptr = heap.alloc(mem, 0, n)?;
        if let Err(error) = mem.write(ptr, &bytes) {
            heap.free(ptr)?;
            return Err(error);
        }
        self.snapshots.insert(ptr, wide);
        Ok(ptr)
    }
    pub fn release(&mut self, heap: &mut Heap, ptr: u32, wide: bool) -> Result<(), u32> {
        if ptr == 0 {
            return Ok(());
        }
        if self.snapshots.get(&ptr) != Some(&wide) {
            return Err(87);
        }
        heap.free(ptr)?;
        self.snapshots.remove(&ptr);
        Ok(())
    }
}

/// The i686 dynamic UCRT initializes its narrow environment on DLL attach.
/// The writable char*** cell and both levels of pointers are guest addresses.
#[derive(Default)]
pub struct NarrowCrt {
    cell: u32,
    initial: u32,
}

impl NarrowCrt {
    pub fn attach<T>(
        &mut self,
        env: &Environment<T>,
        heap: &mut Heap,
        mem: &mut AddressSpace,
    ) -> Result<(), u32> {
        if self.cell != 0 {
            return Ok(());
        }
        self.cell = heap.alloc(mem, 8, 4)?;
        if let Err(e) = self.initialize(env, heap, mem) {
            heap.free(self.cell)?;
            self.cell = 0;
            return Err(e);
        }
        Ok(())
    }

    pub fn environ_address(&self) -> u32 {
        self.cell
    }
    pub fn initial_environment(&self) -> u32 {
        self.initial
    }

    pub fn initialize<T>(
        &mut self,
        env: &Environment<T>,
        heap: &mut Heap,
        mem: &mut AddressSpace,
    ) -> Result<(), u32> {
        let mut current = [0; 4];
        mem.read(self.cell, &mut current)?;
        if current != [0; 4] {
            return Ok(());
        }

        let entries = env
            .entries
            .values()
            .filter(|v| v.name.first() != Some(&u16::from(b'=')));
        let count = entries.clone().count();
        let size = u32::try_from(count)
            .ok()
            .and_then(|n| n.checked_add(1))
            .and_then(|n| n.checked_mul(4))
            .ok_or(8u32)?;
        let mut allocations = Vec::new();
        allocations.try_reserve_exact(count).map_err(|_| 8u32)?;
        let vector = heap.alloc(mem, 8, size)?;
        let result = (|| {
            for (i, entry) in entries.enumerate() {
                let mut bytes = cp932::encode(&entry.name);
                bytes.push(b'=');
                bytes.extend(cp932::encode(&entry.value));
                bytes.push(0);
                let ptr = heap.alloc(mem, 0, bytes.len() as u32)?;
                allocations.push(ptr);
                mem.write(ptr, &bytes)?;
                mem.write(vector + i as u32 * 4, &ptr.to_le_bytes())?;
            }
            mem.write(self.cell, &vector.to_le_bytes())
        })();
        if let Err(error) = result {
            for ptr in allocations {
                heap.free(ptr)?;
            }
            heap.free(vector)?;
            return Err(error);
        }
        self.initial = vector;
        Ok(())
    }
}
