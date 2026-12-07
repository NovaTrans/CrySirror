// SPDX-License-Identifier: MPL-2.0
//! Per-guest named kernel events and cancellable waits. Signal, consume, and
//! wake are one operation under the owning guest scheduler's serialization.
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub const TIMEOUT: u32 = 258;
const BASE: u32 = 0x4800_0000;
type Result<T> = std::result::Result<T, u32>;

struct Event {
    refs: usize,
    manual: bool,
    signaled: bool,
}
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
        if self.handles.len() >= 65536 {
            return Err(8);
        }
        self.next = self
            .next
            .checked_add(4)
            .filter(|n| *n < 0x01000000)
            .ok_or(8u32)?;
        let h = BASE + self.next;
        let found = self.names.get(key).copied();
        let object = found.unwrap_or(h);
        self.events
            .entry(object)
            .or_insert(Event {
                refs: 0,
                manual,
                signaled: initial,
            })
            .refs += 1;
        self.handles.insert(h, object);
        if !key.is_empty() && found.is_none() {
            self.names.insert(key.to_vec(), object);
        }
        Ok((h, found.is_some()))
    }
    pub fn close(&mut self, h: u32) -> Result<()> {
        let id = self.handles.remove(&h).ok_or(6u32)?;
        let event = self.events.get_mut(&id).expect("live event");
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
            if !ids
                .iter()
                .all(|id| events.get(id).is_some_and(|e| e.signaled))
            {
                return None;
            }
            for id in ids {
                let e = events.get_mut(id).expect("ready event");
                if !e.manual {
                    e.signaled = false;
                }
            }
            Some(0)
        } else {
            let index = ids
                .iter()
                .position(|id| events.get(id).is_some_and(|e| e.signaled))?;
            let e = events.get_mut(&ids[index]).expect("ready event");
            if !e.manual {
                e.signaled = false;
            }
            Some(index as u32)
        }
    }
    pub fn reset(&mut self, h: u32) -> Result<()> {
        let id = self.handles.get(&h).ok_or(6u32)?;
        self.events.get_mut(id).expect("live event").signaled = false;
        Ok(())
    }
    fn signal(&mut self, h: u32, pulse: bool) -> Result<()> {
        let id = *self.handles.get(&h).ok_or(6u32)?;
        self.events.get_mut(&id).expect("live event").signaled = true;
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
        if pulse {
            self.events.get_mut(&id).expect("live event").signaled = false;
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
