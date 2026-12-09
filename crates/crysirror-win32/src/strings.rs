// SPDX-License-Identifier: MPL-2.0
//! NUL-terminated Win32 memory operations. All offsets address guest bytes.
use crate::{crt_memory::Buffers, nls::CodePage, virtual_memory::PAGE_SIZE};

const INVALID_PARAMETER: u32 = 87;

fn byte<B: Buffers<Error = u32>>(b: &mut B, ptr: B::Pointer, at: u32) -> Result<u8, u32> {
    let mut v = [0];
    b.read(ptr, at, &mut v)?;
    Ok(v[0])
}

/// The caller supplies the observed source length excluding the terminator.
/// ANSI lstrcpy uses memmove semantics, including a destination inside source.
pub fn copy_ansi<B: Buffers<Error = u32>>(
    b: &mut B,
    dst: B::Pointer,
    start: u32,
    src: B::Pointer,
    len: u32,
    backwards: bool,
) -> Result<(), u32> {
    let count = len.checked_add(1).ok_or(INVALID_PARAMETER)?;
    start.checked_add(count).ok_or(INVALID_PARAMETER)?;
    let mut buf = [0; PAGE_SIZE as usize];
    let mut done = 0;
    while done < count {
        let n = (count - done).min(PAGE_SIZE);
        let off = if backwards { count - done - n } else { done };
        let chunk = &mut buf[..n as usize];
        b.read(src, off, chunk)?;
        b.write(dst, start + off, chunk)?;
        done += n;
    }
    Ok(())
}

/// The limit counts bytes including the terminator. At capacity one, the
/// source need not be readable. At zero neither pointer is accessed.
pub fn copy_bounded<B: Buffers<Error = u32>>(
    b: &mut B,
    dst: B::Pointer,
    src: B::Pointer,
    capacity: u32,
) -> Result<(), u32> {
    if capacity == 0 {
        return Ok(());
    }
    let mut at = 0;
    while at < capacity - 1 {
        let v = byte(b, src, at)?;
        if v == 0 {
            break;
        }
        b.write(dst, at, &[v])?;
        at += 1;
    }
    b.write(dst, at, &[0])
}

/// Copy WCHARs without Unicode conversion. Isolated surrogates and unaligned
/// guest addresses have exactly the same representation as any other word.
pub fn copy_wide<B: Buffers<Error = u32>>(
    b: &mut B,
    dst: B::Pointer,
    src: B::Pointer,
) -> Result<(), u32> {
    let mut at = 0;
    loop {
        let mut unit = [0; 2];
        b.read(src, at, &mut unit)?;
        b.write(dst, at, &unit)?;
        if unit == [0; 2] {
            return Ok(());
        }
        at = at.checked_add(2).ok_or(INVALID_PARAMETER)?;
    }
}

/// Return the offset of the separator to terminate, or the first byte after
/// the drive/root prefix when removing the sole component. This is ANSI shell
/// path syntax; it does not look up, normalize or open a host filesystem path.
pub fn file_spec_offset<B: Buffers<Error = u32>>(
    b: &mut B,
    path: B::Pointer,
    cp: &CodePage,
) -> Result<Option<u32>, u32> {
    let mut head = [0; 6];
    for (index, c) in head.iter_mut().enumerate() {
        *c = byte(b, path, index as u32)?;
        if *c == 0 {
            break;
        }
    }
    let drive = |index: usize| head[index].is_ascii_alphabetic() && head[index + 1] == b':';
    let root = if drive(0) {
        2 + usize::from(head[2] == b'\\')
    } else {
        let mut n = usize::from(head[0] == b'\\');
        if head[n + 1] != b'?' {
            if head[n] == b'\\' {
                n += 1
            }
            if n == 2 && drive(n) {
                n += 2
            }
            if head[n] == b'\\' && head[n + 1] != 0 && head[n + 1] != b'\\' {
                n += 1
            }
        }
        n
    } as u32;
    let mut at = root;
    let mut last = None;
    let mut previous_separator = None;
    loop {
        let c = byte(b, path, at)?;
        if c == 0 {
            break;
        }
        if c == b'\\' {
            last = Some(previous_separator.unwrap_or(at));
            previous_separator = Some(at);
        } else {
            previous_separator = None;
            if cp.lead_byte(c) && byte(b, path, at.checked_add(1).ok_or(INVALID_PARAMETER)?)? != 0 {
                at += 1;
            }
        }
        at = at.checked_add(1).ok_or(INVALID_PARAMETER)?;
    }
    Ok((at != root).then_some(last.unwrap_or(root)))
}
