// SPDX-License-Identifier: MPL-2.0
//! User-mode synchronization records that live in guest memory: x86
//! CRITICAL_SECTION (24 bytes), SRWLOCK, INIT_ONCE and SLIST_HEADER. Field
//! encodings follow Vista+ ntdll. One guest thread runs, so contention that
//! would block forever is reported as a deadlock instead of hanging.
pub const STATUS_RESOURCE_NOT_OWNED: u32 = 0xc000_0264;
pub const STATUS_POSSIBLE_DEADLOCK: u32 = 0xc000_0194;
type Result<T> = std::result::Result<T, u32>;

fn get(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn put(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub const CRITICAL_SECTION_NO_DEBUG_INFO: u32 = 0x0100_0000;

pub fn initialize_critical_section(cs: &mut [u8; 24], spin: u32) {
    put(cs, 0, u32::MAX); // no RTL_CRITICAL_SECTION_DEBUG record
    put(cs, 4, u32::MAX);
    put(cs, 8, 0);
    put(cs, 12, 0);
    put(cs, 16, 0);
    put(cs, 20, spin & 0x00ff_ffff);
}

pub fn enter_critical_section(cs: &mut [u8; 24], thread: u32) -> Result<()> {
    match get(cs, 12) {
        0 => {
            put(cs, 4, (-2i32) as u32);
            put(cs, 8, 1);
            put(cs, 12, thread);
            Ok(())
        }
        owner if owner == thread => {
            let n = get(cs, 8).wrapping_add(1);
            put(cs, 8, n);
            Ok(())
        }
        _ => Err(STATUS_POSSIBLE_DEADLOCK),
    }
}

pub fn leave_critical_section(cs: &mut [u8; 24], thread: u32) -> Result<()> {
    if get(cs, 12) != thread || get(cs, 8) == 0 {
        return Err(STATUS_RESOURCE_NOT_OWNED);
    }
    let n = get(cs, 8) - 1;
    put(cs, 8, n);
    if n == 0 {
        put(cs, 12, 0);
        put(cs, 4, u32::MAX);
    }
    Ok(())
}

pub fn delete_critical_section(cs: &mut [u8; 24]) {
    put(cs, 0, 0);
    put(cs, 4, u32::MAX);
    put(cs, 8, 0);
    put(cs, 12, 0);
    put(cs, 16, 0);
}

const SRW_LOCKED: u32 = 1;
const SRW_SHARE: u32 = 0x10;

pub fn acquire_srw_exclusive(lock: u32) -> Result<u32> {
    if lock & SRW_LOCKED != 0 {
        return Err(STATUS_POSSIBLE_DEADLOCK);
    }
    Ok(SRW_LOCKED)
}
pub fn try_acquire_srw_exclusive(lock: u32) -> Option<u32> {
    (lock & SRW_LOCKED == 0).then_some(SRW_LOCKED)
}
pub fn acquire_srw_shared(lock: u32) -> Result<u32> {
    if lock == SRW_LOCKED {
        return Err(STATUS_POSSIBLE_DEADLOCK);
    }
    lock.checked_add(SRW_SHARE).map(|n| n | SRW_LOCKED).ok_or(STATUS_POSSIBLE_DEADLOCK)
}
pub fn release_srw_exclusive(lock: u32) -> Result<u32> {
    if lock != SRW_LOCKED {
        return Err(STATUS_RESOURCE_NOT_OWNED);
    }
    Ok(0)
}
pub fn release_srw_shared(lock: u32) -> Result<u32> {
    if lock & SRW_LOCKED == 0 || lock < SRW_SHARE {
        return Err(STATUS_RESOURCE_NOT_OWNED);
    }
    let n = lock - SRW_SHARE;
    Ok(if n < SRW_SHARE { 0 } else { n })
}

pub const INIT_ONCE_CHECK_ONLY: u32 = 1;
pub const INIT_ONCE_ASYNC: u32 = 2;
pub const INIT_ONCE_INIT_FAILED: u32 = 4;
const ONCE_BUSY: u32 = 1;
const ONCE_DONE: u32 = 2;
const ONCE_ASYNC_BUSY: u32 = 3;

pub enum Begin {
    /// Completed earlier; the context is the stored value.
    Done(u32),
    /// The caller performs the initialization.
    Pending,
}

/// InitOnceBeginInitialize. Errors are Win32 codes.
pub fn init_once_begin(state: &mut u32, flags: u32) -> Result<Begin> {
    if flags & !(INIT_ONCE_CHECK_ONLY | INIT_ONCE_ASYNC) != 0 {
        return Err(1004);
    }
    match *state & 3 {
        ONCE_DONE => Ok(Begin::Done(*state & !3)),
        _ if flags & INIT_ONCE_CHECK_ONLY != 0 => Err(31),
        0 => {
            *state = if flags & INIT_ONCE_ASYNC != 0 { ONCE_ASYNC_BUSY } else { ONCE_BUSY };
            Ok(Begin::Pending)
        }
        ONCE_ASYNC_BUSY if flags & INIT_ONCE_ASYNC != 0 => Ok(Begin::Pending),
        ONCE_ASYNC_BUSY => Err(87),
        // A synchronous initialization in progress on the only guest thread.
        _ => Err(STATUS_POSSIBLE_DEADLOCK),
    }
}

/// InitOnceComplete.
pub fn init_once_complete(state: &mut u32, flags: u32, context: u32) -> Result<()> {
    if flags & !(INIT_ONCE_ASYNC | INIT_ONCE_INIT_FAILED) != 0
        || flags == INIT_ONCE_ASYNC | INIT_ONCE_INIT_FAILED
        || context & 3 != 0
    {
        return Err(87);
    }
    let async_ = flags & INIT_ONCE_ASYNC != 0;
    match *state & 3 {
        ONCE_BUSY if !async_ => {}
        ONCE_ASYNC_BUSY if async_ => {}
        ONCE_DONE if async_ => return Err(183),
        _ => return Err(87),
    }
    *state = if flags & INIT_ONCE_INIT_FAILED != 0 { 0 } else { context | ONCE_DONE };
    Ok(())
}
