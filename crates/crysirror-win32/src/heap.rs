// SPDX-License-Identifier: MPL-2.0
//! Win32 x86 heaps suballocate real guest-address-space reservations. Allocator
//! metadata belongs to the VM worker; the bytes are shared by all guest imports.
use crate::virtual_memory::{AddressSpace, GRANULARITY, PAGE_SIZE};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, u32>;
const INVALID: u32 = 87;
const NO_MEMORY: u32 = 8;
const INVALID_HANDLE: u32 = 6;
const HEADER: u32 = 64;
const ZERO: u32 = 8;
const IN_PLACE: u32 = 16;
const EXEC: u32 = 0x40000;
pub const STATUS_NO_MEMORY: u32 = 0xc0000017;

fn span(n: u32) -> Result<u32> {
    n.max(1).checked_next_multiple_of(8).ok_or(NO_MEMORY)
}
fn pages(n: u32) -> Result<u32> {
    n.max(1)
        .checked_next_multiple_of(PAGE_SIZE)
        .ok_or(NO_MEMORY)
}

struct Segment {
    base: u32,
    end: u32,
    committed: u32,
    initial: u32,
    generation: u64,
    free: BTreeMap<u32, u32>, // start -> exclusive end
    live: BTreeMap<u32, u32>, // start -> requested bytes
}
impl Segment {
    fn new(mem: &mut AddressSpace, capacity: u32, initial: u32, protect: u32) -> Result<Self> {
        let base = mem.alloc(0, capacity, 0x2000, protect)?;
        if let Err(e) = mem.alloc(base, initial, 0x1000, protect) {
            mem.free(base, 0, 0x8000)?;
            return Err(e);
        }
        Ok(Self {
            base,
            end: base + capacity,
            committed: base + initial,
            initial: base + initial,
            generation: mem.reservation_id(base).unwrap(),
            free: BTreeMap::from([(base + HEADER, base + capacity)]),
            live: BTreeMap::new(),
        })
    }
    fn check(&self, mem: &AddressSpace) -> Result<()> {
        if mem.reservation_id(self.base) == Some(self.generation) {
            Ok(())
        } else {
            Err(INVALID_HANDLE)
        }
    }
    fn commit(&mut self, mem: &mut AddressSpace, end: u32, protect: u32) -> Result<()> {
        self.check(mem)?;
        if end > self.committed {
            let next = pages(end)?;
            mem.alloc(self.committed, next - self.committed, 0x1000, protect)?;
            self.committed = next;
        }
        Ok(())
    }
    fn take(&mut self, start: u32, end: u32) {
        if start == end {
            return;
        }
        let limit = self.free.remove(&start).expect("validated free span");
        if limit > end {
            self.free.insert(end, limit);
        }
    }
    fn give(&mut self, mut start: u32, mut end: u32) {
        if start == end {
            return;
        }
        if let Some((&prev, &limit)) = self.free.range(..start).next_back()
            && limit == start
        {
            self.free.remove(&prev);
            start = prev;
        }
        if let Some(limit) = self.free.remove(&end) {
            end = limit;
        }
        self.free.insert(start, end);
    }
    fn committed_range(&self, mem: &AddressSpace, start: u32, end: u32) -> bool {
        if end > self.committed {
            return false;
        }
        let mut cursor = start;
        while cursor < end {
            let Ok(region) = mem.query(cursor) else {
                return false;
            };
            if region[1] != self.base || region[4] != 0x1000 {
                return false;
            }
            cursor = region[0] + region[3];
        }
        true
    }
    fn valid(&self, mem: &AddressSpace) -> bool {
        if self.check(mem).is_err() {
            return false;
        }
        if !self.committed_range(mem, self.base, self.committed) {
            return false;
        }
        let mut at = self.base + HEADER;
        while at < self.end {
            if let Some(&end) = self.free.get(&at) {
                at = end;
            } else if let Some(&n) = self.live.get(&at) {
                at += span(n).unwrap();
            } else {
                return false;
            }
        }
        at == self.end
    }
}

fn zero(mem: &mut AddressSpace, start: u32, len: u32) -> Result<()> {
    mem.check(start, len, true)?;
    let buf = [0; PAGE_SIZE as usize];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(PAGE_SIZE);
        mem.write(start + done, &buf[..n as usize])?;
        done += n;
    }
    Ok(())
}
fn copy(mem: &mut AddressSpace, dst: u32, src: u32, len: u32) -> Result<()> {
    mem.check(src, len, false)?;
    mem.check(dst, len, true)?;
    let mut buf = [0; PAGE_SIZE as usize];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(PAGE_SIZE);
        let part = &mut buf[..n as usize];
        mem.read(src + done, part)?;
        mem.write(dst + done, part)?;
        done += n;
    }
    Ok(())
}

pub struct Heap {
    segments: BTreeMap<u32, Segment>,
    first: u32,
    growable: bool,
    flags: u32,
    protection: u32,
}
impl Heap {
    fn new(mem: &mut AddressSpace, flags: u32, initial: u32, max: u32) -> Result<Self> {
        if flags & !(EXEC | 1 | 4) != 0 || max != 0 && initial > max {
            return Err(INVALID);
        }
        let initial = pages(initial)?;
        let capacity = if max == 0 {
            initial.max(GRANULARITY)
        } else {
            pages(max)?
        };
        let protection = if flags & EXEC != 0 { 0x40 } else { 4 };
        let segment = Segment::new(mem, capacity, initial, protection)?;
        let first = segment.base;
        Ok(Self {
            segments: BTreeMap::from([(first, segment)]),
            first,
            growable: max == 0,
            flags,
            protection,
        })
    }
    fn segment_mut(&mut self, ptr: u32) -> Result<&mut Segment> {
        self.segments
            .range_mut(..=ptr)
            .next_back()
            .map(|(_, s)| s)
            .filter(|s| ptr < s.end)
            .ok_or(INVALID)
    }
    pub fn exceptions(&self, flags: u32) -> bool {
        (self.flags | flags) & 4 != 0
    }
    pub fn size(&self, ptr: u32) -> Result<u32> {
        self.segments
            .range(..=ptr)
            .next_back()
            .and_then(|(_, s)| s.live.get(&ptr))
            .copied()
            .ok_or(INVALID)
    }
    pub fn validate(&self, mem: &AddressSpace, ptr: u32) -> bool {
        if ptr == 0 {
            return self.segments.values().all(|s| s.valid(mem));
        }
        self.segments
            .range(..=ptr)
            .next_back()
            .is_some_and(|(_, s)| {
                s.check(mem).is_ok()
                    && s.live
                        .get(&ptr)
                        .is_some_and(|&n| s.committed_range(mem, ptr, ptr + span(n).unwrap()))
            })
    }
    pub fn alloc(&mut self, mem: &mut AddressSpace, flags: u32, n: u32) -> Result<u32> {
        if flags & !(1 | 4 | ZERO) != 0 {
            return Err(INVALID);
        }
        let needed = span(n)?;
        if !self.growable && n >= 0x7fff8 {
            return Err(NO_MEMORY);
        }
        let existing = self.segments.iter().find_map(|(&base, s)| {
            s.free
                .iter()
                .find(|(p, e)| **e - **p >= needed)
                .map(|(&p, _)| (base, p))
        });
        let (base, ptr) = if let Some(found) = existing {
            found
        } else {
            if !self.growable {
                return Err(NO_MEMORY);
            }
            let capacity = pages(needed.checked_add(HEADER).ok_or(NO_MEMORY)?)?.max(GRANULARITY);
            let segment = Segment::new(mem, capacity, PAGE_SIZE, self.protection)?;
            let base = segment.base;
            self.segments.insert(base, segment);
            (base, base + HEADER)
        };
        let seg = self.segments.get_mut(&base).unwrap();
        let prepared = seg
            .commit(mem, ptr + needed, self.protection)
            .and_then(|()| {
                if flags & ZERO != 0 {
                    zero(mem, ptr, n)
                } else {
                    Ok(())
                }
            });
        if let Err(e) = prepared {
            if existing.is_none() {
                mem.free(base, 0, 0x8000)?;
                self.segments.remove(&base);
            }
            return Err(e);
        }
        seg.take(ptr, ptr + needed);
        seg.live.insert(ptr, n);
        Ok(ptr)
    }
    pub fn free(&mut self, ptr: u32) -> Result<()> {
        if ptr == 0 {
            return Ok(());
        }
        let seg = self.segment_mut(ptr)?;
        let len = seg.live.remove(&ptr).ok_or(INVALID)?;
        seg.give(ptr, ptr + span(len)?);
        Ok(())
    }
    pub fn realloc(&mut self, mem: &mut AddressSpace, flags: u32, ptr: u32, n: u32) -> Result<u32> {
        if flags & !(1 | 4 | ZERO | IN_PLACE) != 0 {
            return Err(INVALID);
        }
        if !self.growable && n >= 0x7fff8 {
            return Err(NO_MEMORY);
        }
        let prot = self.protection;
        let seg = self.segment_mut(ptr)?;
        seg.check(mem)?;
        let old = *seg.live.get(&ptr).ok_or(INVALID)?;
        let old_end = ptr + span(old)?;
        let end = ptr.checked_add(span(n)?).ok_or(NO_MEMORY)?;
        if end <= old_end || seg.free.get(&old_end).is_some_and(|&e| end <= e) {
            seg.commit(mem, end, prot)?;
            if flags & ZERO != 0 && n > old {
                zero(mem, ptr + old, n - old)?;
            }
            if end < old_end {
                seg.give(end, old_end);
            } else {
                seg.take(old_end, end);
            }
            seg.live.insert(ptr, n);
            return Ok(ptr);
        }
        if flags & IN_PLACE != 0 {
            return Err(NO_MEMORY);
        }
        let dest = self.alloc(mem, flags & !ZERO, n)?;
        let preserved = old.min(n);
        let copied = copy(mem, dest, ptr, preserved).and_then(|()| {
            if flags & ZERO != 0 {
                zero(mem, dest + preserved, n - preserved)
            } else {
                Ok(())
            }
        });
        if let Err(e) = copied {
            self.free(dest)?;
            return Err(e);
        }
        self.free(ptr)?;
        Ok(dest)
    }
    /// Advance a PROCESS_HEAP_ENTRY cursor in the x86 guest layout. Free and
    /// busy extents are reported separately from the reserved uncommitted tail.
    pub fn walk(&self, mem: &AddressSpace, previous: u32) -> Result<[u8; 28]> {
        let mut next;
        if previous != 0 {
            let (_, seg) = self
                .segments
                .range(..=previous)
                .next_back()
                .ok_or(INVALID)?;
            seg.check(mem)?;
            next = if previous == seg.base {
                seg.base + HEADER
            } else if previous == seg.committed && previous < seg.end {
                seg.end
            } else if let Some(&n) = seg.live.get(&previous) {
                previous + span(n)?
            } else if let Some(&end) = seg.free.get(&previous) {
                end.min(seg.committed)
            } else {
                return Err(INVALID);
            };
            if next == seg.end {
                next = *self
                    .segments
                    .range((
                        std::ops::Bound::Excluded(seg.base),
                        std::ops::Bound::Unbounded,
                    ))
                    .next()
                    .ok_or(259u32)?
                    .0;
            }
        } else {
            next = *self.segments.first_key_value().ok_or(INVALID)?.0;
        }
        let (&base, s) = self.segments.range(..=next).next_back().ok_or(INVALID)?;
        s.check(mem)?;
        let index = u8::try_from(self.segments.range(..base).count()).map_err(|_| 534u32)?;
        let mut out = [0; 28];
        let (len, overhead, flags) = if next == s.base {
            let region = [
                s.committed - base,
                s.end - s.committed,
                base + HEADER,
                s.end,
            ];
            out[12..].copy_from_slice(region.map(u32::to_le_bytes).as_flattened());
            (s.end - base, HEADER as u8, 1u16)
        } else if next == s.committed {
            (s.end - next, 0, 2)
        } else if let Some(&len) = s.live.get(&next) {
            (len, (span(len)? - len) as u8, 4)
        } else {
            (
                s.free.get(&next).copied().ok_or(INVALID)?.min(s.committed) - next,
                0,
                0,
            )
        };
        out[..4].copy_from_slice(&next.to_le_bytes());
        out[4..8].copy_from_slice(&len.to_le_bytes());
        out[8] = overhead;
        out[9] = index;
        out[10..12].copy_from_slice(&flags.to_le_bytes());
        Ok(out)
    }
    pub fn compact(&mut self, mem: &mut AddressSpace) -> Result<u32> {
        let mut largest = 0;
        let mut remove = Vec::new();
        for (&base, seg) in &mut self.segments {
            seg.check(mem)?;
            if seg.live.is_empty() && base != self.first {
                remove.push(base);
                continue;
            }
            if let Some((&start, &end)) = seg.free.last_key_value()
                && end == seg.end
            {
                let keep = pages(start)?.max(seg.initial);
                if keep < seg.committed {
                    mem.free(keep, seg.committed - keep, 0x4000)?;
                    seg.committed = keep;
                }
            }
            for (&p, &e) in &seg.free {
                largest = largest.max(e.min(seg.committed).saturating_sub(p));
            }
        }
        for base in remove {
            mem.free(base, 0, 0x8000)?;
            self.segments.remove(&base);
        }
        Ok(largest)
    }
}
#[derive(Default)]
pub struct Heaps {
    process: Option<u32>,
    heaps: BTreeMap<u32, Heap>,
}
impl Heaps {
    pub fn create(
        &mut self,
        mem: &mut AddressSpace,
        flags: u32,
        initial: u32,
        max: u32,
    ) -> Result<u32> {
        let heap = Heap::new(mem, flags, initial, max)?;
        let handle = heap.first;
        self.heaps.insert(handle, heap);
        Ok(handle)
    }
    pub fn process(&mut self, mem: &mut AddressSpace) -> Result<u32> {
        if let Some(h) = self.process {
            return Ok(h);
        }
        let h = self.create(mem, 0, 0, 0)?;
        self.process = Some(h);
        Ok(h)
    }
    pub fn get(&mut self, h: u32) -> Result<&mut Heap> {
        self.heaps.get_mut(&h).ok_or(INVALID_HANDLE)
    }
    pub fn destroy(&mut self, mem: &mut AddressSpace, h: u32) -> Result<()> {
        if self.process == Some(h) {
            return Err(INVALID);
        }
        let heap = self.heaps.get(&h).ok_or(INVALID_HANDLE)?;
        for s in heap.segments.values() {
            s.check(mem)?;
        }
        for &base in heap.segments.keys() {
            mem.free(base, 0, 0x8000)?;
        }
        self.heaps.remove(&h);
        Ok(())
    }
}
