// SPDX-License-Identifier: MPL-2.0
//! CRT byte operations over a caller's guest-address or managed-buffer adapter.
use crate::virtual_memory::PAGE_SIZE;

pub trait Buffers {
    type Pointer: Copy;
    type Error;
    fn check(&mut self, p: Self::Pointer, len: u32, write: bool) -> Result<(), Self::Error>;
    fn read(&mut self, p: Self::Pointer, offset: u32, dst: &mut [u8]) -> Result<(), Self::Error>;
    fn write(&mut self, p: Self::Pointer, offset: u32, src: &[u8]) -> Result<(), Self::Error>;
}

pub fn copy<B: Buffers>(
    b: &mut B,
    dst: B::Pointer,
    src: B::Pointer,
    len: u32,
) -> Result<(), B::Error> {
    b.check(src, len, false)?;
    b.check(dst, len, true)?;
    let mut scratch = [0; PAGE_SIZE as usize];
    let mut offset = 0;
    while offset < len {
        let n = (len - offset).min(PAGE_SIZE);
        let bytes = &mut scratch[..n as usize];
        b.read(src, offset, bytes)?;
        b.write(dst, offset, bytes)?;
        offset += n;
    }
    Ok(())
}
/// memmove/RtlMoveMemory: overlapping ranges copy as if through a buffer.
pub fn move_bytes<B: Buffers>(b: &mut B, dst: B::Pointer, src: B::Pointer, len: u32) -> Result<(), B::Error> {
    b.check(src, len, false)?;
    b.check(dst, len, true)?;
    let mut bytes = vec![0; len as usize];
    b.read(src, 0, &mut bytes)?;
    b.write(dst, 0, &bytes)
}
/// RtlCompareMemory: the number of leading bytes that match.
pub fn matching<B: Buffers>(b: &mut B, a: B::Pointer, other: B::Pointer, len: u32) -> Result<u32, B::Error> {
    b.check(a, len, false)?;
    b.check(other, len, false)?;
    let (mut l, mut r) = (vec![0; len as usize], vec![0; len as usize]);
    b.read(a, 0, &mut l)?;
    b.read(other, 0, &mut r)?;
    Ok(l.iter().zip(&r).take_while(|(x, y)| x == y).count() as u32)
}
pub fn fill<B: Buffers>(b: &mut B, dst: B::Pointer, val: u8, len: u32) -> Result<(), B::Error> {
    b.check(dst, len, true)?;
    let bytes = [val; PAGE_SIZE as usize];
    let mut offset = 0;
    while offset < len {
        let n = (len - offset).min(PAGE_SIZE);
        b.write(dst, offset, &bytes[..n as usize])?;
        offset += n;
    }
    Ok(())
}
pub fn compare<B: Buffers>(
    b: &mut B,
    a: B::Pointer,
    other: B::Pointer,
    len: u32,
) -> Result<i32, B::Error> {
    b.check(a, len, false)?;
    b.check(other, len, false)?;
    let mut left = [0; PAGE_SIZE as usize];
    let mut right = [0; PAGE_SIZE as usize];
    let mut offset = 0;
    while offset < len {
        let n = (len - offset).min(PAGE_SIZE);
        let l = &mut left[..n as usize];
        let r = &mut right[..n as usize];
        b.read(a, offset, l)?;
        b.read(other, offset, r)?;
        if let Some((&x, &y)) = l.iter().zip(r.iter()).find(|(x, y)| x != y) {
            return Ok(i32::from(x) - i32::from(y));
        }
        offset += n;
    }
    Ok(0)
}
