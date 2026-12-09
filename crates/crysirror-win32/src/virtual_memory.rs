// SPDX-License-Identifier: MPL-2.0
//! A worker's private 32-bit user address space. Zero pages acquire backing on
//! first write. Guest addresses never point into the player or its code.
use std::collections::BTreeMap;

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android",
    target_os = "ios"
))]
mod pin;
#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android",
    target_os = "ios"
)))]
mod pin {
    use super::Result;
    // No host memory-wiring service is available on these targets.
    pub(super) struct PinnedPage {
        pub(super) bytes: Vec<u8>,
    }
    impl PinnedPage {
        pub(super) fn new(_: Option<&[u8]>) -> Result<Self> {
            Err(50)
        }
        pub(super) fn into_page(self) -> Vec<u8> {
            self.bytes
        }
    }
}

pub const PAGE_SIZE: u32 = 4096;
pub const GRANULARITY: u32 = 65536;
const LIMIT: u32 = 0x7fff0000;
const COMMIT: u32 = 0x1000;
const RESERVE: u32 = 0x2000;
const DECOMMIT: u32 = 0x4000;
const RELEASE: u32 = 0x8000;
const FREE: u32 = 0x10000;
const PRIVATE: u32 = 0x20000;
const RESET: u32 = 0x80000;
const TOP_DOWN: u32 = 0x100000;
const RESET_UNDO: u32 = 0x1000000;
const INVALID: u32 = 87;
const ADDRESS: u32 = 487;
const NO_MEMORY: u32 = 8;
pub const ACCESS_FAULT: u32 = 998;
pub const GUARD_FAULT: u32 = 0x80000001;
type Result<T> = std::result::Result<T, u32>;

struct Reservation {
    generation: u64,
    end: u32,
    original_protect: u32,
    // Zero means reserved. Nonzero is the committed page's protection.
    protections: Vec<u16>,
    backing: BTreeMap<u32, Vec<u8>>,
}

#[derive(Default)]
pub struct AddressSpace {
    generation: u64,
    reservations: BTreeMap<u32, Reservation>,
    pinned: BTreeMap<u32, pin::PinnedPage>,
}

fn down(addr: u32, align: u32) -> u32 {
    addr & !(align - 1)
}
fn end_page(addr: u32, size: u32) -> Result<u32> {
    if size == 0 {
        return Err(INVALID);
    }
    addr.checked_add(size)
        .and_then(|n| n.checked_next_multiple_of(PAGE_SIZE))
        .filter(|&end| end <= LIMIT)
        .ok_or(ADDRESS)
}
fn protection(flags: u32) -> Result<u16> {
    let base = flags & 0xff;
    let modifier = flags & !0xff;
    if !matches!(base, 1 | 2 | 4 | 0x10 | 0x20 | 0x40)
        || !matches!(modifier, 0 | 0x100 | 0x200 | 0x400)
        || (base == 1 && modifier != 0)
    {
        return Err(INVALID);
    }
    Ok(flags as u16)
}

impl AddressSpace {
    pub(crate) fn reservation_id(&self, base: u32) -> Option<u64> {
        self.reservations.get(&base).map(|r| r.generation)
    }

    fn placement(&self, size: u32, descending: bool) -> Result<u32> {
        let mut lo = GRANULARITY;
        let mut last = None;
        for (hi, next) in self
            .reservations
            .iter()
            .map(|(&b, r)| (b, r.end))
            .chain([(LIMIT, LIMIT)])
        {
            let base = lo.next_multiple_of(GRANULARITY);
            if base.checked_add(size).is_some_and(|end| end <= hi) {
                if !descending {
                    return Ok(base);
                }
                last = Some(down(hi - size, GRANULARITY));
            }
            lo = next;
        }
        last.ok_or(NO_MEMORY)
    }
    fn owner(&self, addr: u32) -> Result<u32> {
        self.reservations
            .range(..=addr)
            .next_back()
            .filter(|(_, r)| addr < r.end)
            .map(|(&base, _)| base)
            .ok_or(ADDRESS)
    }
    fn page_range(
        &mut self,
        addr: u32,
        size: u32,
    ) -> Result<(&mut Reservation, std::ops::Range<usize>)> {
        let end = end_page(addr, size)?;
        let base = self.owner(addr)?;
        let r = self.reservations.get_mut(&base).unwrap();
        if end > r.end {
            return Err(ADDRESS);
        }
        Ok((
            r,
            ((addr - base) / PAGE_SIZE) as usize..((end - base) / PAGE_SIZE) as usize,
        ))
    }
    /// Reserve an address range that is never placed or committed: guest
    /// CPU trap addresses (DLL export thunks and return sentinels).
    pub fn reserve_system(&mut self, base: u32, end: u32) -> Result<()> {
        if base % GRANULARITY != 0 || end <= base || end > LIMIT {
            return Err(INVALID);
        }
        if self.reservations.range(..end).next_back().is_some_and(|(_, r)| r.end > base) {
            return Err(ADDRESS);
        }
        self.generation = self.generation.checked_add(1).ok_or(NO_MEMORY)?;
        let count = ((end - base) / PAGE_SIZE) as usize;
        self.reservations.insert(base, Reservation {
            generation: self.generation,
            end,
            original_protect: 1,
            protections: vec![0; count],
            backing: BTreeMap::new(),
        });
        Ok(())
    }

    pub fn alloc(&mut self, addr: u32, size: u32, flags: u32, protect: u32) -> Result<u32> {
        let access = protection(protect)?;
        if matches!(flags, RESET | RESET_UNDO) {
            // This guest always retains the committed data across MEM_RESET.
            self.page_range(addr, size)?;
            return Ok(down(addr, PAGE_SIZE));
        }
        if flags & !(COMMIT | RESERVE | TOP_DOWN) != 0 || flags & (COMMIT | RESERVE) == 0 {
            return Err(INVALID);
        }
        if addr != 0 && flags & RESERVE == 0 {
            let (r, range) = self.page_range(addr, size)?;
            r.protections[range].fill((access & !0x600) | (r.original_protect as u16 & 0x600));
            return Ok(down(addr, PAGE_SIZE));
        }
        let (base, end) = if addr == 0 {
            let len = end_page(0, size)?;
            let base = self.placement(len, flags & TOP_DOWN != 0)?;
            (base, base + len)
        } else {
            (down(addr, GRANULARITY), end_page(addr, size)?)
        };
        if base < GRANULARITY
            || self
                .reservations
                .range(..end)
                .next_back()
                .is_some_and(|(_, r)| r.end > base)
        {
            return Err(ADDRESS);
        }
        let count = ((end - base) / PAGE_SIZE) as usize;
        let mut pages = Vec::new();
        pages.try_reserve_exact(count).map_err(|_| NO_MEMORY)?;
        pages.resize(count, if flags & COMMIT != 0 { access } else { 0 });
        self.generation = self.generation.checked_add(1).ok_or(NO_MEMORY)?;
        self.reservations.insert(
            base,
            Reservation {
                generation: self.generation,
                end,
                original_protect: protect,
                protections: pages,
                backing: BTreeMap::new(),
            },
        );
        Ok(base)
    }
    pub fn free(&mut self, addr: u32, size: u32, flags: u32) -> Result<()> {
        match flags {
            RELEASE if size == 0 => {
                let r = self.reservations.remove(&addr).ok_or(ADDRESS)?;
                self.pinned
                    .retain(|&page, _| !(addr..r.end).contains(&page));
                Ok(())
            }
            DECOMMIT => {
                let size = if size == 0 {
                    self.reservations.get(&addr).ok_or(ADDRESS)?.end - addr
                } else {
                    size
                };
                let (r, range) = self.page_range(addr, size)?;
                r.backing
                    .retain(|&page, _| !range.contains(&(page as usize)));
                r.protections[range].fill(0);
                let end = end_page(addr, size)?;
                self.pinned
                    .retain(|&page, _| !(down(addr, PAGE_SIZE)..end).contains(&page));
                Ok(())
            }
            _ => Err(INVALID),
        }
    }
    /// Wire every touched guest page into host RAM, keeping prior locks on failure.
    pub fn lock(&mut self, addr: u32, size: u32) -> Result<()> {
        let end = end_page(addr, size)?;
        let pages = (down(addr, PAGE_SIZE)..end).step_by(PAGE_SIZE as usize);
        // Bound the non-pageable working set per script process before mapping.
        const MAX_LOCKED_PAGES: usize = 256;
        let mut pending = Vec::new();
        for page in pages {
            let base = self.owner(page).map_err(|_| ACCESS_FAULT)?;
            let r = self.reservations.get_mut(&base).unwrap();
            let index = (page - base) / PAGE_SIZE;
            let flags = &mut r.protections[index as usize];
            if *flags & 0x100 != 0 {
                *flags &= !0x100;
                return Err(GUARD_FAULT);
            }
            if *flags == 0 || *flags & 0xff == 1 {
                return Err(ACCESS_FAULT);
            }
            if self.pinned.contains_key(&page) {
                continue;
            }
            if self.pinned.len() + pending.len() >= MAX_LOCKED_PAGES {
                return Err(1453);
            }
            let pin = pin::PinnedPage::new(r.backing.get(&index).map(Vec::as_slice))?;
            pending.push((page, base, index, pin));
        }
        for (page, base, index, pin) in pending {
            let r = self.reservations.get_mut(&base).unwrap();
            if let Some(mut old) = r.backing.remove(&index) {
                old.fill(0);
            }
            self.pinned.insert(page, pin);
        }
        Ok(())
    }

    pub fn unlock(&mut self, addr: u32, size: u32) -> Result<()> {
        let end = end_page(addr, size)?;
        let pages = (down(addr, PAGE_SIZE)..end).step_by(PAGE_SIZE as usize);
        if pages.clone().any(|page| !self.pinned.contains_key(&page)) {
            return Err(158); // ERROR_NOT_LOCKED
        }
        for page in pages {
            let base = self.owner(page)?;
            let pin = self.pinned.remove(&page).unwrap();
            let r = self.reservations.get_mut(&base).unwrap();
            r.backing.insert((page - base) / PAGE_SIZE, pin.into_page());
        }
        Ok(())
    }

    pub fn protect(&mut self, addr: u32, size: u32, flags: u32) -> Result<u32> {
        let access = protection(flags)?;
        let (r, range) = self.page_range(addr, size)?;
        let pages = &mut r.protections[range];
        if pages.contains(&0) {
            return Err(ADDRESS);
        }
        let old = pages[0];
        pages.fill((access & !0x600) | (r.original_protect as u16 & 0x600));
        Ok(old.into())
    }
    /// Seven little-endian DWORDs of the x86 MEMORY_BASIC_INFORMATION.
    pub fn query(&self, addr: u32) -> Result<[u32; 7]> {
        if addr >= LIMIT {
            return Err(INVALID);
        }
        let page = down(addr, PAGE_SIZE);
        let Ok(base) = self.owner(page) else {
            let end = self
                .reservations
                .range(page..)
                .next()
                .map_or(LIMIT, |(&b, _)| b);
            return Ok([page, 0, 0, end - page, FREE, 1, 0]);
        };
        let r = &self.reservations[&base];
        let remaining = &r.protections[((page - base) / PAGE_SIZE) as usize..];
        let flags = remaining[0];
        let count = remaining.iter().take_while(|&&p| p == flags).count() as u32;
        Ok([
            page,
            base,
            r.original_protect,
            count * PAGE_SIZE,
            if flags == 0 { RESERVE } else { COMMIT },
            flags.into(),
            PRIVATE,
        ])
    }
    /// Validate the entire span before copying. Consuming a guard is a
    /// one-shot guest fault, independent of the access required on retry.
    pub fn check(&mut self, addr: u32, len: u32, write: bool) -> Result<()> {
        if len == 0 {
            return Ok(());
        }
        let end = end_page(addr, len).map_err(|_| ACCESS_FAULT)?;
        let mut page = down(addr, PAGE_SIZE);
        while page < end {
            let base = self.owner(page).map_err(|_| ACCESS_FAULT)?;
            let r = self.reservations.get_mut(&base).unwrap();
            let stop = end.min(r.end);
            for p in &mut r.protections
                [((page - base) / PAGE_SIZE) as usize..((stop - base) / PAGE_SIZE) as usize]
            {
                if *p & 0x100 != 0 {
                    *p &= !0x100;
                    return Err(GUARD_FAULT);
                }
                let access = *p & 0xff;
                if !(matches!(access, 4 | 0x40) || !write && matches!(access, 2 | 0x20)) {
                    return Err(ACCESS_FAULT);
                }
            }
            page = stop;
        }
        Ok(())
    }
    pub fn read(&mut self, addr: u32, out: &mut [u8]) -> Result<()> {
        self.check(addr, out.len().try_into().map_err(|_| ACCESS_FAULT)?, false)?;
        let mut cursor = addr;
        let mut remain = out;
        while !remain.is_empty() {
            let base = self.owner(cursor)?;
            let r = &self.reservations[&base];
            let offset = (cursor % PAGE_SIZE) as usize;
            let n = remain.len().min(PAGE_SIZE as usize - offset);
            let (dst, tail) = remain.split_at_mut(n);
            if let Some(pin) = self.pinned.get(&down(cursor, PAGE_SIZE)) {
                dst.copy_from_slice(&pin.bytes[offset..offset + n]);
            } else {
                match r.backing.get(&((cursor - base) / PAGE_SIZE)) {
                    Some(bytes) => dst.copy_from_slice(&bytes[offset..offset + n]),
                    None => dst.fill(0),
                }
            }
            cursor += n as u32;
            remain = tail;
        }
        Ok(())
    }
    pub fn write(&mut self, addr: u32, src: &[u8]) -> Result<()> {
        self.check(addr, src.len().try_into().map_err(|_| ACCESS_FAULT)?, true)?;
        let mut cursor = addr;
        let mut remain = src;
        while !remain.is_empty() {
            let base = self.owner(cursor)?;
            let r = self.reservations.get_mut(&base).unwrap();
            let offset = (cursor % PAGE_SIZE) as usize;
            let n = remain.len().min(PAGE_SIZE as usize - offset);
            let (bytes, tail) = remain.split_at(n);
            if let Some(pin) = self.pinned.get_mut(&down(cursor, PAGE_SIZE)) {
                pin.bytes[offset..offset + n].copy_from_slice(bytes);
                cursor += n as u32;
                remain = tail;
                continue;
            }
            let entry = r.backing.entry((cursor - base) / PAGE_SIZE);
            let page = match entry {
                std::collections::btree_map::Entry::Occupied(e) => Some(e.into_mut()),
                std::collections::btree_map::Entry::Vacant(e) if bytes.iter().any(|&b| b != 0) => {
                    let mut page = Vec::new();
                    page.try_reserve_exact(PAGE_SIZE as usize)
                        .map_err(|_| NO_MEMORY)?;
                    page.resize(PAGE_SIZE as usize, 0);
                    Some(e.insert(page))
                }
                _ => None,
            };
            if let Some(page) = page {
                page[offset..offset + n].copy_from_slice(bytes);
            }
            cursor += n as u32;
            remain = tail;
        }
        Ok(())
    }
}
