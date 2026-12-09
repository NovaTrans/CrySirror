// SPDX-License-Identifier: MPL-2.0
//! Scalar and thread-local operations in the 32-bit guest ABI.
use std::collections::BTreeMap;

const TLS_SLOTS: u32 = 1088;
const INVALID_PARAMETER: u32 = 87;
const ERROR_NO_MORE_ITEMS: u32 = 259;

/// The allocation bitmap belongs to the process. Slot contents belong to a
/// guest thread and hold opaque 32-bit guest values.
#[derive(Default)]
pub struct ThreadLocalStorage {
    allocated: [u64; 17],
    values: BTreeMap<(u32, u32), u32>,
}

impl ThreadLocalStorage {
    pub fn alloc(&mut self) -> Result<u32, u32> {
        for (word, bits) in self.allocated.iter_mut().enumerate() {
            if *bits != u64::MAX {
                let bit = bits.trailing_ones();
                *bits |= 1u64 << bit;
                let index = word as u32 * 64 + bit;
                self.values.retain(|&(_, slot), _| slot != index);
                return Ok(index);
            }
        }
        Err(ERROR_NO_MORE_ITEMS)
    }

    pub fn free(&mut self, index: u32) -> Result<(), u32> {
        let word = self
            .allocated
            .get_mut((index / 64) as usize)
            .ok_or(INVALID_PARAMETER)?;
        let mask = 1u64 << (index % 64);
        if *word & mask == 0 {
            return Err(INVALID_PARAMETER);
        }
        *word &= !mask;
        self.values.retain(|&(_, slot), _| slot != index);
        Ok(())
    }

    pub fn get(&self, thread: u32, index: u32) -> Result<u32, u32> {
        if index >= TLS_SLOTS {
            return Err(INVALID_PARAMETER);
        }
        Ok(*self.values.get(&(thread, index)).unwrap_or(&0))
    }

    pub fn set(&mut self, thread: u32, index: u32, value: u32) -> Result<(), u32> {
        if index >= TLS_SLOTS {
            return Err(INVALID_PARAMETER);
        }
        if value == 0 {
            self.values.remove(&(thread, index));
        } else {
            self.values.insert((thread, index), value);
        }
        Ok(())
    }

    pub fn detach_thread(&mut self, thread: u32) {
        self.values.retain(|&(owner, _), _| owner != thread);
    }
}

/// Wide intermediate product, rounding exact half units away from zero.
pub fn mul_div(a: i32, b: i32, divisor: i32) -> i32 {
    if divisor == 0 {
        return -1;
    }
    let product = i64::from(a) * i64::from(b);
    let divisor = i64::from(divisor);
    let magnitude = (product.abs() + divisor.abs() / 2) / divisor.abs();
    if magnitude > i64::from(i32::MAX) {
        return -1;
    }
    if (product < 0) ^ (divisor < 0) {
        -(magnitude as i32)
    } else {
        magnitude as i32
    }
}
