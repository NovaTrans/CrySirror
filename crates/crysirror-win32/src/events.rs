// SPDX-License-Identifier: MPL-2.0
//! Per-guest named kernel events, mutexes and semaphores with cancellable
//! waits. Signal, consume, and wake are one operation under the owning guest
//! scheduler's serialization. The object namespace is shared by all kinds.
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub const TIMEOUT: u32 = 258;
const BASE: u32 = 0x4800_0000;
type Result<T> = std::result::Result<T, u32>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Event { manual: bool, signaled: bool },
    /// Owning guest thread and recursion count.
    Mutex { owner: Option<u32>, count: u32 },
    Semaphore { count: u32, max: u32 },
}
struct Event {
    refs: usize,
    kind: Kind,
}
impl Event {
    fn ready(&self, thread: u32) -> bool {
        match self.kind {
            Kind::Event { signaled, .. } => signaled,
            Kind::Mutex { owner, .. } => owner.is_none_or(|t| t == thread),
            Kind::Semaphore { count, .. } => count > 0,
        }
    }
    fn acquire(&mut self, thread: u32) {
        match &mut self.kind {
            Kind::Event { manual, signaled } => {
                if !*manual {
                    *signaled = false;
                }
            }
            Kind::Mutex { owner, count } => {
                *owner = Some(thread);
                *count += 1;
            }
            Kind::Semaphore { count, .. } => *count -= 1,
        }
    }
}
/// The waiting guest thread; this profile runs one guest thread.
const THREAD: u32 = crate::process::THREAD_ID;
struct Wait {
    objects: Vec<u32>,
    all: bool,
    result: Option<Result<u32>>,
    deadline: Option<Instant>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum WaitStart {
    Ready(u32),
    Pending(u64),
}

#[derive(Default)]
pub struct Events {
    handles: BTreeMap<u32, u32>,
    events: BTreeMap<u32, Event>,
    names: BTreeMap<Vec<u16>, u32>,
    waits: BTreeMap<u64, Wait>,
    next: u32,
    next_wait: u64,
}
impl Events {
    pub fn handles(&self, h: u32) -> bool {
        self.handles.contains_key(&h)
    }

    /// A second CreateEvent opens the existing object without changing its
    /// state or reset mode. Every successful open owns its own handle.
    pub fn create(&mut self, name: &[u16], manual: bool, initial: bool) -> Result<(u32, bool)> {
        self.create_object(name, Kind::Event { manual, signaled: initial })
    }

    /// CreateMutex; an initial owner is the calling guest thread.
    pub fn create_mutex(&mut self, name: &[u16], owned: bool) -> Result<(u32, bool)> {
        let (h, existed) = self.create_object(
            name,
            Kind::Mutex { owner: owned.then_some(THREAD), count: u32::from(owned) },
        )?;
        Ok((h, existed))
    }

    pub fn create_semaphore(&mut self, name: &[u16], initial: u32, max: u32) -> Result<(u32, bool)> {
        if max == 0 || initial > max || max > i32::MAX as u32 {
            return Err(87);
        }
        self.create_object(name, Kind::Semaphore { count: initial, max })
    }

    /// OpenEvent/OpenMutex/OpenSemaphore by name and expected kind.
    pub fn open(&mut self, name: &[u16], kind: u8) -> Result<u32> {
        if name.is_empty() {
            return Err(87);
        }
        let key = Self::key(name)?;
        let id = *self.names.get(&key).ok_or(2u32)?;
        let actual = match self.events[&id].kind {
            Kind::Event { .. } => 0,
            Kind::Mutex { .. } => 1,
            Kind::Semaphore { .. } => 2,
        };
        if actual != kind {
            return Err(6);
        }
        self.new_handle(id)
    }

    pub fn duplicate(&mut self, h: u32) -> Result<u32> {
        let id = *self.handles.get(&h).ok_or(6u32)?;
        self.new_handle(id)
    }

    fn new_handle(&mut self, id: u32) -> Result<u32> {
        if self.handles.len() >= 65536 {
            return Err(8);
        }
        self.next = self.next.checked_add(4).filter(|n| *n < 0x01000000).ok_or(8u32)?;
        let h = BASE + self.next;
        self.events.get_mut(&id).expect("live object").refs += 1;
        self.handles.insert(h, id);
        Ok(h)
    }

    pub fn release_mutex(&mut self, h: u32) -> Result<()> {
        let id = *self.handles.get(&h).ok_or(6u32)?;
        let object = self.events.get_mut(&id).expect("live object");
        let Kind::Mutex { owner, count } = &mut object.kind else {
            return Err(6);
        };
        if *owner != Some(THREAD) {
            return Err(288);
        }
        *count -= 1;
        if *count == 0 {
            *owner = None;
            self.wake(id);
        }
        Ok(())
    }

    /// ReleaseSemaphore; returns the previous count.
    pub fn release_semaphore(&mut self, h: u32, n: u32) -> Result<u32> {
        let id = *self.handles.get(&h).ok_or(6u32)?;
        let object = self.events.get_mut(&id).expect("live object");
        let Kind::Semaphore { count, max } = &mut object.kind else {
            return Err(6);
        };
        let previous = *count;
        if n == 0 || u64::from(previous) + u64::from(n) > u64::from(*max) {
            return Err(298);
        }
        *count += n;
        self.wake(id);
        Ok(previous)
    }

    fn key(name: &[u16]) -> Result<Vec<u16>> {
        if name.len() > 260 || name.contains(&0) {
            return Err(123);
        }
        let local: Vec<_> = "Local\\".encode_utf16().collect();
        let global: Vec<_> = "Global\\".encode_utf16().collect();
        let (key, leaf) = if let Some(s) = name.strip_prefix(local.as_slice()) {
            (s, s)
        } else if let Some(s) = name.strip_prefix(global.as_slice()) {
            (name, s)
        } else {
            (name, name)
        };
        if leaf.contains(&u16::from(b'\\')) || (!name.is_empty() && leaf.is_empty()) {
            return Err(3);
        }
        Ok(key.to_vec())
    }

    fn create_object(&mut self, name: &[u16], kind: Kind) -> Result<(u32, bool)> {
        let key = Self::key(name)?;
        if self.handles.len() >= 65536 {
            return Err(8);
        }
        if let Some(&id) = self.names.get(&key) {
            let same = std::mem::discriminant(&self.events[&id].kind) == std::mem::discriminant(&kind);
            if !same {
                return Err(6);
            }
            return self.new_handle(id).map(|h| (h, true));
        }
        self.next = self.next.checked_add(4).filter(|n| *n < 0x01000000).ok_or(8u32)?;
        let h = BASE + self.next;
        self.events.insert(h, Event { refs: 1, kind });
        self.handles.insert(h, h);
        if !key.is_empty() {
            self.names.insert(key, h);
        }
        Ok((h, false))
    }
    pub fn close(&mut self, h: u32) -> Result<()> {
        let id = self.handles.remove(&h).ok_or(6u32)?;
        let event = self.events.get_mut(&id).expect("live object");
        event.refs -= 1;
        if event.refs == 0 {
            self.events.remove(&id);
            self.names.retain(|_, v| *v != id);
            for w in self
                .waits
                .values_mut()
                .filter(|w| w.result.is_none() && w.objects.contains(&id))
            {
                w.result = Some(Err(6));
            }
        }
        Ok(())
    }

    fn consume(events: &mut BTreeMap<u32, Event>, ids: &[u32], all: bool) -> Option<u32> {
        if all {
            if !ids.iter().all(|id| events.get(id).is_some_and(|e| e.ready(THREAD))) {
                return None;
            }
            for id in ids {
                events.get_mut(id).expect("ready object").acquire(THREAD);
            }
            Some(0)
        } else {
            let index = ids
                .iter()
                .position(|id| events.get(id).is_some_and(|e| e.ready(THREAD)))?;
            events.get_mut(&ids[index]).expect("ready object").acquire(THREAD);
            Some(index as u32)
        }
    }
    fn event(&mut self, h: u32) -> Result<(u32, &mut bool)> {
        let id = *self.handles.get(&h).ok_or(6u32)?;
        match &mut self.events.get_mut(&id).expect("live object").kind {
            Kind::Event { signaled, .. } => Ok((id, signaled)),
            _ => Err(6),
        }
    }
    pub fn reset(&mut self, h: u32) -> Result<()> {
        *self.event(h)?.1 = false;
        Ok(())
    }
    fn wake(&mut self, id: u32) {
        let now = Instant::now();
        for w in self
            .waits
            .values_mut()
            .filter(|w| w.result.is_none() && w.objects.contains(&id))
        {
            if w.deadline.is_some_and(|d| now >= d) {
                w.result = Some(Ok(TIMEOUT));
                continue;
            }
            if let Some(index) = Self::consume(&mut self.events, &w.objects, w.all) {
                w.result = Some(Ok(index));
            }
        }
    }
    fn signal(&mut self, h: u32, pulse: bool) -> Result<()> {
        let (id, signaled) = self.event(h)?;
        *signaled = true;
        self.wake(id);
        if pulse {
            *self.event(h)?.1 = false;
        }
        Ok(())
    }
    pub fn set(&mut self, h: u32) -> Result<()> {
        self.signal(h, false)
    }
    pub fn pulse(&mut self, h: u32) -> Result<()> {
        self.signal(h, true)
    }

    pub fn wait(&mut self, handles: &[u32], all: bool, timeout: u32) -> Result<WaitStart> {
        if handles.is_empty() || handles.len() > 64 {
            return Err(87);
        }
        let ids: Vec<u32> = handles
            .iter()
            .map(|h| self.handles.get(h).copied().ok_or(6u32))
            .collect::<Result<_>>()?;
        if all && ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
            return Err(87);
        }
        if let Some(index) = Self::consume(&mut self.events, &ids, all) {
            return Ok(WaitStart::Ready(index));
        }
        if timeout == 0 {
            return Ok(WaitStart::Ready(TIMEOUT));
        }
        if self.waits.len() >= 65536 {
            return Err(8);
        }
        self.next_wait = self.next_wait.checked_add(1).ok_or(8u32)?;
        let deadline =
            (timeout != u32::MAX).then(|| Instant::now() + Duration::from_millis(timeout.into()));
        self.waits.insert(
            self.next_wait,
            Wait {
                objects: ids,
                all,
                result: None,
                deadline,
            },
        );
        Ok(WaitStart::Pending(self.next_wait))
    }
    /// Poll on a scheduler wake. A signal latched for this waiter survives a
    /// subsequent ResetEvent; committing a timeout also removes the waiter.
    pub fn poll(&mut self, ticket: u64) -> Result<Option<u32>> {
        let wait = self.waits.get(&ticket).ok_or(6u32)?;
        let expired = wait.deadline.is_some_and(|t| Instant::now() >= t);
        let result = wait.result;
        if result.is_none() && !expired {
            return Ok(None);
        }
        self.waits.remove(&ticket);
        result.unwrap_or(Ok(TIMEOUT)).map(Some)
    }
}
