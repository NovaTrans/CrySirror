// SPDX-License-Identifier: Apache-2.0
//! Win32 RECT operations adapted from retrowin32's user32/src/rect.rs.
//! Coordinates are signed 32-bit LONGs; right and bottom edges are exclusive.

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn inflate(self, dx: i32, dy: i32) -> Self {
        Self {
            left: self.left.wrapping_sub(dx),
            top: self.top.wrapping_sub(dy),
            right: self.right.wrapping_add(dx),
            bottom: self.bottom.wrapping_add(dy),
        }
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let result = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (!result.empty()).then_some(result)
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let words: &[u8; 16] = bytes.get(..16)?.try_into().ok()?;
        let [left, top, right, bottom] = std::array::from_fn(|i| {
            i32::from_le_bytes(words[4 * i..4 * i + 4].try_into().unwrap())
        });
        Some(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    pub fn to_bytes(self) -> [u8; 16] {
        [self.left, self.top, self.right, self.bottom]
            .map(i32::to_le_bytes)
            .as_flattened()
            .try_into()
            .unwrap()
    }
}
