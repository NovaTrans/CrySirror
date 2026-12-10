// SPDX-License-Identifier: MPL-2.0
//! Bounded little-endian reader over effect data. A short read fails the
//! load (Effekseer's BinaryReader with validation).
use anyhow::{Result, bail, ensure};

#[derive(Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pub pos: usize,
}

pub trait Pod: Sized + Copy {
    const SIZE: usize;
    fn from_le(b: &[u8]) -> Self;
}
macro_rules! pod {
    ($($t:ty),*) => {$(
        impl Pod for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            fn from_le(b: &[u8]) -> Self { <$t>::from_le_bytes(b.try_into().unwrap()) }
        }
    )*};
}
pod!(u8, i8, u16, i16, u32, i32, u64, f32);

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    pub fn read<T: Pod>(&mut self) -> Result<T> {
        let Some(b) = self.data.get(self.pos..self.pos + T::SIZE) else { bail!("effect data ends at {} (need {} bytes)", self.pos, T::SIZE) };
        self.pos += T::SIZE;
        Ok(T::from_le(b))
    }
    pub fn i32(&mut self) -> Result<i32> {
        self.read()
    }
    pub fn u32(&mut self) -> Result<u32> {
        self.read()
    }
    pub fn f32(&mut self) -> Result<f32> {
        self.read()
    }
    pub fn u8(&mut self) -> Result<u8> {
        self.read()
    }
    /// A 32-bit boolean (`int` flags of the C structures).
    pub fn bool32(&mut self) -> Result<bool> {
        Ok(self.i32()? != 0)
    }
    /// An `i32` count within `0..=max`.
    pub fn count(&mut self, max: i32) -> Result<usize> {
        let n = self.i32()?;
        ensure!((0..=max).contains(&n), "effect count {n} outside 0..={max}");
        Ok(n as usize)
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let Some(b) = self.data.get(self.pos..self.pos.checked_add(n).unwrap_or(usize::MAX)) else { bail!("effect data ends at {} (need {n} bytes)", self.pos) };
        self.pos += n;
        Ok(b)
    }
    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.bytes(n).map(|_| ())
    }
    pub fn f32s<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }
    pub fn i32s<const N: usize>(&mut self) -> Result<[i32; N]> {
        let mut out = [0; N];
        for v in &mut out {
            *v = self.i32()?;
        }
        Ok(out)
    }
    /// A UTF-16 string of `length` code units including the terminator.
    pub fn utf16(&mut self, length: usize) -> Result<String> {
        let mut units = Vec::with_capacity(length);
        for _ in 0..length {
            units.push(self.read::<u16>()?);
        }
        while units.last() == Some(&0) {
            units.pop();
        }
        Ok(String::from_utf16_lossy(&units))
    }
}
